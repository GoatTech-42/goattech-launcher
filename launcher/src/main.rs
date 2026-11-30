//! GoatTech launcher (a fork of the Horizon launcher): installs Horizon builds, prepares them from the player's own Minecraft,
//! and starts the client or a dedicated server.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod agents_page;
mod art;
mod blocks;
mod client_install_page;
mod collection;
mod console;
mod console_page;
mod cull;
mod datapacks_page;
mod dev_options;
mod export_page;
mod github_mods_page;
mod home;
mod home_tabs;
mod import_page;
mod instance_icons;
mod instance_mods;
mod instances_page;
mod internet;
mod language_page;
mod launch_page;
mod line_edit;
mod markdown;
mod microsoft;
mod modpacks_page;
mod mods_page;
mod mods_project;
mod multiplayer_page;
mod native_log_page;
mod new_instance;
mod owner_page;
mod packs_page;
mod player_model;
// The upstream partner implementation and assets stay in source, outside this build.
mod plate;
mod profile_heads;
mod screenshots_page;
mod scrollbar;
mod servers_page;
#[cfg(windows)]
mod setup_page;
mod shell;
mod shortcut_page;
mod skin_page;
mod sky;
mod specimen;
mod switch_page;
mod theme;
mod themes_page;
mod titlebar;
mod while_playing;
mod worlds_page;

use gpui::{
    actions, div, ease_out_quint, prelude::*, px, relative, size, Animation, AnimationExt,
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, Hsla,
    KeyBinding, KeyDownEvent, Menu, MenuItem, MouseDownEvent, PathPromptOptions, Pixels, Point,
    SharedString, Stateful, Subscription, Window, WindowBounds, WindowOptions,
};
use horizon_launcher::account::{self, Accounts, SignIn, SignInState};
use horizon_launcher::backend::{self, Job, Msg, Release, Running, Settings, Updates};
use horizon_launcher::build_import;
use horizon_launcher::i18n::{self, tr, trf};
use horizon_launcher::instances;
use horizon_launcher::java;
use horizon_launcher::native_mods;
use horizon_launcher::native_status;
use horizon_launcher::telemetry;
use horizon_launcher::{cli, perf};
use scrollbar::Scrollbar;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use theme::Theme;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Play,
    Instances,
    Versions,
    /// Mods, resource packs and modpacks (imported ones and the browser's).
    Mods,
    Servers,
    Notes,
    Settings,
}

impl Page {
    /// `HORIZON_LAUNCHER_PAGE=mods` (or `modpacks`, `resourcepacks`, `shaders`, `servers`, `versions`, `notes`,
    /// `settings`) opens on that page, for screenshots; Home otherwise (`getting-ready`: Home
    /// preparing, `home::getting_ready_preview`; `sign-in`: the owner gate's sheet with a
    /// made-up code, `owner_page::sign_in_preview`; `new-instance`: Home with the New instance
    /// dialog open on Modded; `edit-instance`: the selected one's Edit dialog; `worlds`, `packs`...: Home on that tab, `HomeTab::from_env`).
    fn from_env() -> Page {
        match std::env::var("HORIZON_LAUNCHER_PAGE").as_deref() {
            Ok("instances") => Page::Instances,
            Ok("mods" | "modpacks" | "resourcepacks" | "shaders" | "datapacks") => Page::Mods,
            Ok("servers") => Page::Servers,
            Ok("versions") => Page::Versions,
            Ok("notes") => Page::Notes,
            Ok("settings") => Page::Settings,
            _ => Page::Play,
        }
    }

    /// Every page, with its name and icon: the sidebar's nav shows them all.
    const ALL: [(Page, &'static str, &'static str); 7] = [
        (Page::Play, "play", "play"),
        (Page::Instances, "instances", "box"),
        (Page::Mods, "mods", "puzzle"),
        (Page::Servers, "servers", "server"),
        (Page::Versions, "versions", "archive"),
        (Page::Notes, "patch notes", "notes"),
        (Page::Settings, "settings", "sliders"),
    ];
}

/// The launcher's own update, as the footer and Settings show it.
#[derive(Clone, PartialEq)]
enum SelfUpdate {
    Idle,
    Downloading(String, f32),
    Ready(String),
    Failed(String),
}

/// The last game the launcher started ended badly: what it left behind.
#[derive(Clone)]
struct Crash {
    /// The crash report the run wrote, if it wrote one.
    report: Option<std::path::PathBuf>,
    /// One line on what went wrong: the report's error, else how the process ended.
    summary: String,
    copied: bool,
}

/// The opening: the wordmark holds at least `OPENING_HOLD` (until the release
/// list is in, at most `OPENING_MAX`), then the launcher appears over `OPENING_REVEAL`.
const OPENING_HOLD: Duration = horizon_theme::OPENING_HOLD;
const OPENING_MAX: Duration = horizon_theme::OPENING_MAX;
const OPENING_REVEAL: Duration = horizon_theme::OPENING_REVEAL;

/// The phase of the opening at one moment: how far the reveal has gone, 0 to 1.
struct Opening {
    /// Set on the first frame, so a slow start does not eat into the hold.
    started: Option<Instant>,
    reveal: Option<Instant>,
    focus: FocusHandle,
}

fn ease_out_cubic(x: f32) -> f32 {
    horizon_theme::ease_out_cubic(x)
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// What the Prepare error's notice offers to do about it.
#[derive(Clone, Debug, PartialEq)]
enum PrepareFix {
    /// The version was deleted while the window was open: install it again.
    Reinstall(String),
    /// The Minecraft folders lack a library of the game: download the version's from Mojang.
    Mojang(String),
}

const LOG_LINES: usize = 2000;

/// Settings > Reduce motion, cached: the render path cannot read settings.json every frame.
static REDUCE_MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn reduce_motion() -> bool {
    REDUCE_MOTION.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_reduce_motion(on: bool) {
    REDUCE_MOTION.store(on, std::sync::atomic::Ordering::Relaxed);
}

struct Launcher {
    theme: Theme,
    page: Page,
    /// How many times the page changed, for the page transition.
    switches: usize,
    content_scroll: Scrollbar,
    /// The rows of the page's long list (Versions, Patch notes) last drawn.
    long_list: cull::Cull,
    opening: Option<Opening>,
    updates: Updates,
    checked: Option<Instant>,
    update_error: Option<String>,
    self_update: SelfUpdate,
    /// The Horizon version being installed as an update, and whether it becomes the selected one.
    update_install: Option<(String, bool)>,
    /// The install bar's previous and current fraction, so it moves rather than jumps.
    bar: (f32, f32),
    releases: Load<Vec<Release>>,
    /// The Versions error's raw text behind its details button; collapsed on a retry.
    versions_error_detail: bool,
    notes_error_detail: bool,
    /// The same details toggle for the new instance dialog's Mojang list error, the Mods
    /// page's registry error, the settings About update error and the home ping notice.
    new_version_error_detail: bool,
    mods_error_detail: bool,
    update_error_detail: bool,
    ping_notice_detail: bool,
    installed: Vec<String>,
    installing: Option<(String, f32)>,
    /// The versions being deleted on background threads. Each is already out of `installed`, so
    /// nothing can launch, select or prepare it, and its row can't install or remove it again.
    /// More than one may run at once: a row's Remove stays usable while another version goes.
    removing: Vec<String>,
    /// What each installed version takes on disk, measured on a thread for the Versions page, and
    /// the installed list it was measured for.
    disk: Vec<(String, u64)>,
    disk_for: Vec<String>,
    install_error: Option<(String, String)>,
    /// Import a game build (`build_import`, on the Versions page): whether one is being copied in,
    /// and why the last one failed.
    importing_build: bool,
    import_error: Option<String>,
    /// Native mods (`native_mods`, on the Mods page): the build's step while it runs, why it
    /// failed, and the warning before a build while it is open, with the mods it names.
    native_step: Option<String>,
    /// When the running native build started, and the whole seconds last drawn (the status shows
    /// the time it has taken).
    native_started: Option<(Instant, u64)>,
    /// How the last native build ended ("Built in 42 s (fast, incremental)", or "Up to date").
    native_done: Option<String>,
    /// The last native build-profile save failed; the prior local settings were restored.
    native_profile_save_error: Option<String>,
    native_error: Option<String>,
    native_confirm: Option<Result<Vec<native_mods::Bundle>, String>>,
    /// The instance (id) the build under way, or the last one's error, is for.
    native_for: Option<String>,
    /// The newer Horizon the open warning's build moves to (Update), else None: a build stays
    /// on the Horizon the instance plays.
    native_update: Option<String>,
    /// What each installed native build was made from, by version. A build's version names its
    /// contents, so an entry never goes stale.
    native_builds:
        std::cell::RefCell<std::collections::HashMap<String, Option<native_status::Build>>>,
    /// The mods of a build made for other Horizon versions (`native_mods::MISMATCH`): the build
    /// waits for "Build anyway".
    native_mismatch: Option<String>,
    /// The top bar's Build log panel (`native_log_page.rs`).
    native_log: native_log_page::NativeLog,
    confirm_remove: Option<String>,
    picker_open: bool,
    /// Where the accent picker's hue strip is on screen (`themes_page.rs`), to map a click to a
    /// hue.
    hue_area: std::rc::Rc<std::cell::Cell<Option<Bounds<gpui::Pixels>>>>,
    /// A drag on that strip is in flight, so a release anywhere writes the accent down.
    hue_dragging: bool,
    /// Settings > Language's dropdown (`language_page.rs`).
    language_menu: bool,
    /// The last language picker save failed; the previous local choice was restored.
    language_save_error: Option<String>,
    /// The top bar's quick switch of who plays (`switch_page.rs`).
    account_menu: bool,
    /// Which opener owns the open account menu: the top bar's pill (true) or the rail's chip
    /// (false). The menu renders only at that anchor.
    account_menu_top: bool,
    /// Where the mouse went down to close a menu by pressing outside it, so that the
    /// same press, ending on the menu's own button, doesn't open it again.
    menu_closed_at: Option<Point<Pixels>>,
    /// Settings > Account's skin panel for an offline name (`skin_page.rs`).
    skin: Option<skin_page::SkinPanel>,
    /// Why the last picture for Home's background was refused.
    background_error: Option<String>,
    /// The latest appearance, accent or Home-background settings save failed.
    theme_save_error: Option<String>,
    /// The last automatic-install picker save failed; the prior local choice was restored.
    auto_install_save_error: Option<String>,
    /// The last automatic-prune toggle save failed; the prior local choice was restored.
    auto_prune_save_error: Option<String>,
    /// The last reduce-motion save failed; the prior local choice was restored.
    reduce_motion_save_error: Option<String>,
    /// The last developer offline-option save failed; the prior local value was restored.
    dev_offline_save_error: Option<String>,
    /// The last desktop-entry settings save or menu update failed.
    desktop_entry_error: Option<String>,
    /// The last Minecraft folder save failed; the prior local path was restored.
    minecraft_folder_save_error: Option<String>,
    /// The last opening-animation save failed; the prior local choice was restored.
    opening_save_error: Option<String>,
    /// Settings' Java runtimes row: (downloaded by the launcher, installed on this computer),
    /// counted on a thread; None until the count answers and again each time Settings opens.
    java_runtimes: Option<(usize, usize)>,
    /// That count is running.
    java_runtimes_busy: bool,
    settings: Settings,
    /// The Discord, sponsor and website links: built in until links.json on main has been read.
    links: backend::Links,
    preparing: bool,
    prepare_log: VecDeque<String>,
    prepare_error: Option<String>,
    /// What `prepare_error`'s notice offers, when something can be done about it.
    prepare_fix: Option<PrepareFix>,
    /// The version the running or last preparation was for.
    prepare_tag: Option<String>,
    client: Option<Running>,
    client_error: Option<String>,
    /// When the running client started, to tell its crash report from older ones.
    client_started: Option<std::time::SystemTime>,
    /// The folder the running game keeps its settings in: the game home, or a modpack's.
    client_home: Option<std::path::PathBuf>,
    crash: Option<Crash>,
    /// The Servers page (`servers_page.rs`).
    servers: servers_page::Servers,
    /// Its Friends over the internet panel (`internet.rs`).
    internet: internet::Internet,
    /// The window's own focus, so Tab reaches the controls when nothing else has the keyboard.
    root_focus: FocusHandle,
    /// The consent question's keyboard set: while it asks, Tab cycles these and nothing else.
    consent_keys: ConsentKeys,
    /// Edge marker so an answered question hands the keyboard back to the window once.
    consent_open: bool,
    /// The account sheet was up on the last render: when it goes, focus returns to the window.
    owner_was_open: bool,
    /// The open dialog's keyboard set (`ModalKeys`): filled by the dialog as it renders,
    /// cleared each render before the dialogs build. None when no dialog is up.
    modal_keys: Option<ModalKeys>,
    /// Microsoft accounts (accounts.json), the sign-in under way and what it last showed.
    accounts: Accounts,
    auth_status: HashMap<String, account::session::Status>,
    /// Sign-out failures belong to their account, not the Microsoft sign-in flow.
    account_removal_errors: HashMap<String, String>,
    auth_progress: HashMap<String, account::session::Phase>,
    profile_heads: profile_heads::Heads,
    /// When page switches last checked every account's sign-in.
    auth_checked: Option<Instant>,
    sign_in_target: Option<account::Account>,
    auth_busy: HashMap<String, u64>,
    auth_next: u64,
    sign_in: Option<SignIn>,
    sign_in_state: Option<SignInState>,
    /// The last offline-name Forget failed; independent of background Microsoft sign-in.
    offline_forget_error: Option<String>,
    /// The last Play offline account save failed; independent of Microsoft sign-in.
    offline_play_error: Option<String>,
    /// The last player-selection save failed; independent of Microsoft sign-in.
    player_selection_error: Option<String>,
    /// The last generated game-name save failed; independent of Microsoft sign-in.
    game_name_error: Option<String>,
    /// What to say when the keychain doesn't keep sign-ins ([`account::no_keychain`]).
    keychain: Option<String>,
    /// Whether an account here owns the game, by the keychain's last answers (the owner gate);
    /// none until the keychain has been read.
    owner: Option<bool>,
    /// Play was refused (or Home's Sign in pressed): the owner gate's screen is open.
    owner_screen_open: bool,
    /// Clicks on the sidebar's launcher version, and whether they revealed the developer options
    /// (`dev_options`) for this run.
    dev_clicks: u8,
    dev_options: bool,
    /// The game is waiting for its session (a token renewal), or a Java instance for its files
    /// and Java (`start_java`), before it starts. The string is the version tag on the Horizon
    /// path and the instance's id on the Java path; the second element is the starting
    /// instance's id on the Horizon path - the selection when the start fires (Play's pick, or
    /// the pick when a queued start runs as its preparation ends, matching what `client_run`
    /// records at spawn). The tag alone cannot name the instance: two instances can share a
    /// version, and an instance id (a name slug) can equal a tag. Home's status word scopes by
    /// that id, never by the tag.
    starting_client: Option<(String, Option<String>)>,
    /// Play was pressed on a version not prepared yet: it starts once this preparation ends well.
    play_when_prepared: Option<String>,
    /// Join a friend: the code typed on the Play page, and the one the game
    /// starting now joins.
    #[allow(dead_code)] // read once the join-a-friend flow lands
    friend_code: line_edit::LineEdit,
    friend_focused: bool,
    friend_focus: FocusHandle,
    joining: Option<String>,
    /// Where the next start goes at once: `--world <folder>` or `--server <address>`.
    quick_play: Option<(&'static str, String)>,
    /// The instance the running game plays and when it started: its play time grows on exit.
    client_run: Option<(String, Instant)>,
    /// The running-game mark held while this client's game process is up; released when
    /// the job reports its exit, so a crashed launcher never leaves a stale mark.
    client_sync_mark: Option<horizon_launcher::config_sync::RunMark>,
    /// Sequence of the client spawn being tracked: a late exit report from a run that was
    /// already cleaned up must never release a NEWER run's mark.
    client_seq: Option<u64>,
    next_client_seq: u64,
    /// Set while a tracked client's sync guard is LOST (could not be verified on disk):
    /// `sync_guard_tick` keeps retrying the durable hold until the game is protected
    /// again or its observed exit lands - the run never stays unguarded for want of a
    /// retry.
    client_sync_guard_lost: bool,
    client_sync_guard_retry: Option<Instant>,
    /// The running game's basic-summaries session, when the switch is on (`basic_stats`).
    basic_session: Option<horizon_launcher::basic_stats::Session>,
    /// The basic-summaries choice status last drawn: the save worker completes off the
    /// UI thread, and `drain` repaints when its word moves.
    basic_choice_status: u64,
    /// The running game's instance variables, for its post-exit command.
    client_vars: horizon_launcher::launch::Vars,
    /// Settings' Game arguments field: the line, whether it has focus, and its focus handle.
    args_input: line_edit::LineEdit,
    /// The last game-arguments save failed; typed input stays available to edit or retry.
    game_args_save_error: Option<String>,
    args_focused: bool,
    args_focus: FocusHandle,
    /// Settings' Proxy field, the same way (`proxy`).
    proxy_input: line_edit::LineEdit,
    /// The last proxy save failed; typed input stays available to edit or retry.
    proxy_save_error: Option<String>,
    proxy_focused: bool,
    proxy_focus: FocusHandle,
    /// Opt-in data collection: the player's answer and Settings' section (`collection`).
    collection: collection::Collection,
    /// Settings' "Connect an AI agent" (`agents_page`).
    agents: agents_page::AgentsUi,
    /// How many play Horizon now, while the server answers ("N playing now" on the Play page).
    playing: Option<u64>,
    /// How many play on the official server now, while it answers ("M on the official SMP").
    official_players: Option<u64>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    _appearance: Subscription,
    /// Redraws when the window gains or loses focus: the sky moves only in front.
    _activation: Subscription,
    /// The session's measurements (`perf.rs`), and when the steps they time began.
    perf: perf::Perf,
    install_started: Option<Instant>,
    prepare_started: Option<Instant>,
    /// The download under way as first seen (when, files done), for the time left.
    download_seen: Option<(Instant, usize)>,
    /// The tab open under Home's hero (`home_tabs.rs`).
    home_tab: home_tabs::HomeTab,
    /// The selected instance's mods, for Home's Mods tab (`instance_mods.rs`).
    instance_mods: instance_mods::InstanceMods,
    /// Modrinth projects' icon URLs (`instance_mods.rs`).
    project_icons: instance_mods::ProjectIcons,
    play_pressed: Option<Instant>,
    /// `horizon-launcher benchmark` started this window to measure it.
    bench: Option<perf::Bench>,
    /// The Modpacks page: the imported packs (read when the page first opens), the one shown,
    /// the report's filter, and the pipeline step running now with its log.
    packs: Vec<horizon_launcher::modpacks::Imported>,
    /// Modpacks installed from Horizon's registry, each its own profile.
    registry_packs: Vec<horizon_launcher::browser::horizon::pack::Installed>,
    packs_loaded: Option<Instant>,
    pack_open: Option<String>,
    pack_filter: Option<horizon_port_pack::report::Status>,
    pack_busy: bool,
    pack_log: VecDeque<String>,
    pack_error: Option<String>,
    /// The game starting now plays this pack's profile (its work folder).
    starting_pack: Option<std::path::PathBuf>,
    /// The Mods page: the browser's search, installs and updates (`mods_page.rs`).
    mods: mods_page::Mods,
    github: github_mods_page::Github,
    /// The instances, for the sidebar and Play, and their dialog (`instances_page.rs`).
    instances: instances_page::Instances,
    /// Home's Worlds section, of the selected instance (`worlds_page.rs`).
    worlds: worlds_page::Worlds,
    multiplayer: multiplayer_page::Multiplayer,
    screenshots: screenshots_page::Screenshots,
    game_packs: packs_page::Packs,
    world_packs: datapacks_page::WorldPacks,
    export: Option<export_page::ExportPanel>,
    launch: Option<launch_page::LaunchPanel>,
    /// The memory row on Home.
    memory_slider: launch_page::MemorySlider,
    importing: import_page::Importing,
    console: console_page::Console,
    /// What the window did when the game started (`while_playing.rs`).
    aside: while_playing::Aside,
    /// The selected instance's desktop shortcut (`shortcut_page.rs`).
    shortcuts: shortcut_page::Shortcuts,
    /// The name the game made up for an offline player (`horizon-player.txt`), for the top bar.
    offline_name: Option<String>,
    /// The player's servers, for the sidebar until the Servers page has read them.
    side_servers: Vec<horizon_launcher::servers::Entry>,
    /// The pixel art made for this window (`art.rs`), and pictures downloaded by URL.
    sky: sky::Sky,
    /// When the sky next asks for a frame, and the timer that will draw it.
    sky_wake: Option<(Instant, gpui::Task<()>)>,
    /// The window's scale, as of its last frame, for art drawn outside `render`'s reach.
    scale: f32,
    /// The window's logical size, as of its last frame: the home stage's model and the
    /// opening wordmark size from it (bigger layouts on 27"+ monitors, unchanged on small
    /// or narrow windows).
    viewport_w: f32,
    viewport_h: f32,
    /// The home stage's baked model, keyed by scale and the selected account texture.
    /// The home stage's live player: turn/pitch from dragging, the animation clock, and an
    /// in-progress drag's last pointer position.
    stage_yaw: f32,
    stage_pitch: f32,
    stage_t: f32,
    /// Where the stage clock starts: it reads the wall clock, so a slow or dropped frame skips
    /// ahead instead of slowing the sway and the wave.
    stage_epoch: std::time::Instant,
    /// The last time the player was turning the model: a drag move, a key turn, or any frame
    /// while a drag is held (so a press, a hold and a release all count). The model eases back
    /// to face the camera once this is STAGE_EASE_DELAY old and no drag is held, so the wait
    /// runs from when the player lets go, however long they held.
    stage_touched: std::time::Instant,
    /// When the previous stage frame ran, for the ease's step.
    stage_tick_at: std::time::Instant,
    /// Whether the Play-only repaint timer is running.
    stage_timer: bool,
    stage_drag: StageDrag,
    /// The stage clock reading when a click asked for a wave; None at rest.
    stage_click_wave: Option<f32>,
    /// The stage image on screen, and the ones it replaced: the sprite atlas keeps an image
    /// until it is dropped there, so each replaced frame is freed on the next render.
    stage_image: Option<std::sync::Arc<gpui::RenderImage>>,
    stage_replaced: Vec<std::sync::Arc<gpui::RenderImage>>,
    /// The stage's decoded skin, kept until its file changes (the stage repaints every 33 ms).
    stage_skin: home::StageSkin,
    /// The last stage picture and the key it was made for.
    stage_frame: home::StageFrame<std::sync::Arc<gpui::RenderImage>>,
}

/// Milliseconds between stage repaints while Play is showing.
const STAGE_FRAME_MS: u64 = 33;

/// Seconds after the last turn before the model eases back to face the camera.
const STAGE_EASE_DELAY: f32 = 2.5;
/// How fast it eases back, per second (the gap closes by 1 - e^-rate each second).
const STAGE_EASE_RATE: f32 = 1.8;

/// One ease step of `dt` seconds toward facing the camera: the nearest whole turn for yaw (the
/// short way round, never unwinding extra turns) and level for pitch. Exponential, so the
/// path does not depend on the frame gap.
fn ease_back(yaw: f32, pitch: f32, dt: f32) -> (f32, f32) {
    let turn = std::f32::consts::TAU;
    let k = 1. - (-STAGE_EASE_RATE * dt).exp();
    let step = |v: f32, target: f32| {
        let n = v + (target - v) * k;
        if (target - n).abs() < 0.002 {
            target
        } else {
            n
        }
    };
    (step(yaw, (yaw / turn).round() * turn), step(pitch, 0.))
}

/// The longest frame gap one ease step may take. A stalled or dropped frame advances the ease
/// by this much, not by the whole gap, so the model glides on after a stall instead of
/// jumping. Gaps up to this are frame-gap independent (the ease is exponential); longer ones
/// are not, by design.
const STAGE_EASE_MAX_DT: f32 = 0.1;

/// The stage frame's ease decision, with the clock injected. `idle` is the seconds since the
/// player last turned the model and `gap` the raw seconds since the previous frame. Holding a
/// drag, Reduce motion, or less than STAGE_EASE_DELAY of idling leaves the turn as it is.
fn stage_ease(
    yaw: f32,
    pitch: f32,
    held: bool,
    reduce_motion: bool,
    idle: f32,
    gap: f32,
) -> (f32, f32) {
    if held || reduce_motion || idle < STAGE_EASE_DELAY {
        return (yaw, pitch);
    }
    ease_back(yaw, pitch, gap.clamp(0., STAGE_EASE_MAX_DT))
}

/// The idle clock's last touch as of this frame. While a drag is held the player is still
/// turning, so it is `now`; otherwise it is the latest of the old touch and any press, move
/// or release the drag recorded since the last frame (`pending`), so a release between frames
/// starts the wait at the release, not at the next frame.
fn stage_touch(
    held: bool,
    touched: std::time::Instant,
    pending: Option<std::time::Instant>,
    now: std::time::Instant,
) -> std::time::Instant {
    if held {
        now
    } else {
        pending.map_or(touched, |p| p.max(touched))
    }
}

/// Whether the stage's repaint timer runs on this page: Play only.
fn stage_repaints(page: Page) -> bool {
    page == Page::Play
}

/// The home stage's drag-to-turn state.
///
/// The vendored GPUI dispatches mouse events only along the hovered hitbox's
/// chain (third_party/gpui div.rs), so the drag cannot live on the stage's own
/// hitbox: a pointer that left it mid-drag froze the turn and lost the release.
/// The stage's mousedown begins the drag (home.rs); the full-window root element
/// tracks moves and ends the drag on any release it reports (render); navigation
/// ends it (Launcher::go); and a hover move without the button clears a drag
/// whose release the window never reported.
#[derive(Clone, Copy, Default)]
struct StageDrag {
    last: Option<(f32, f32)>,
    /// How far the pointer has travelled this press: a release inside the slack is a
    /// click, not a turn.
    moved: f32,
    /// When the player last pressed, moved or let go, for the ease-back's idle clock; the
    /// stage frame takes it. Kept here so every press and release path records it, not just
    /// the frames that run while a drag is held.
    touch: Option<std::time::Instant>,
}

/// A press that moves less than this (in pixels) counts as a click.
const CLICK_SLACK: f32 = 3.;

/// What a key does on the home stage's model when it holds the keyboard.
#[derive(Debug, PartialEq)]
enum StageKey {
    /// Enter or Space: wave, like a click.
    Wave,
    /// Left or Right: turn the model this many radians (the drag turns the same axis).
    Turn(f32),
}

/// One arrow press turns the model about 11 degrees.
const STAGE_KEY_TURN: f32 = 0.2;

/// Maps a key press on the focused model. A shortcut chord (Ctrl, Alt, Command or Fn held) is
/// not ours and falls through. A held Enter or Space does not wave again (one wave per press);
/// a held arrow keeps turning, which is the point of holding it. Shift changes nothing.
fn stage_key(key: &str, held: bool, chord: bool) -> Option<StageKey> {
    if chord {
        return None;
    }
    match key {
        "enter" | "space" if !held => Some(StageKey::Wave),
        "left" => Some(StageKey::Turn(-STAGE_KEY_TURN)),
        "right" => Some(StageKey::Turn(STAGE_KEY_TURN)),
        _ => None,
    }
}

/// What one pointer move means for a drag.
enum Track {
    /// Dragging: the pointer moved this far since the previous point.
    Turn(f32, f32),
    /// No button held: a leftover drag, whose release the window missed, ended.
    Ended,
    /// Nothing changed.
    Idle,
}

impl StageDrag {
    /// Only the stage's own mousedown starts a turn.
    fn begin(&mut self, at: (f32, f32)) {
        self.begin_at(at, std::time::Instant::now());
    }

    fn begin_at(&mut self, at: (f32, f32), now: std::time::Instant) {
        self.last = Some(at);
        self.moved = 0.;
        self.touch = Some(now);
    }

    /// A move with the left button held during an active drag turns from the
    /// last point. Without an active drag a held-button move turns nothing (no
    /// stale coordinates); without the button it ends a leftover drag.
    fn track(&mut self, at: (f32, f32), left_held: bool) -> Track {
        self.track_at(at, left_held, std::time::Instant::now())
    }

    fn track_at(&mut self, at: (f32, f32), left_held: bool, now: std::time::Instant) -> Track {
        if !left_held {
            return match self.last.take() {
                Some(_) => {
                    self.touch = Some(now);
                    Track::Ended
                }
                None => Track::Idle,
            };
        }
        match self.last {
            Some((lx, ly)) => {
                self.last = Some(at);
                self.touch = Some(now);
                self.moved += (at.0 - lx).abs() + (at.1 - ly).abs();
                Track::Turn(at.0 - lx, at.1 - ly)
            }
            None => Track::Idle,
        }
    }

    /// The button came up, wherever the window reported it. Returns whether a
    /// drag actually ended, so callers redraw only on a real change.
    fn release(&mut self) -> bool {
        self.release_at(std::time::Instant::now())
    }

    fn release_at(&mut self, now: std::time::Instant) -> bool {
        let ended = self.last.take().is_some();
        if ended {
            self.touch = Some(now);
        }
        ended
    }

    /// The button came up inside the window: None when no drag was active, else
    /// whether the press never left the click slack (a click, not a turn).
    fn release_click(&mut self) -> Option<bool> {
        let ended = self.release();
        ended.then_some(self.moved <= CLICK_SLACK)
    }
}

impl Launcher {
    /// Repairs a tracked run's lost sync guard: while the game is tracked and the
    /// guard is lost, retry the durable hold (restore, else re-establish, never
    /// overwriting another run's claim) every couple of seconds until storage permits
    /// again. The run never stays unguarded for want of a retry; its observed exit
    /// still ends the tracking either way.
    fn sync_guard_tick(&mut self) -> bool {
        if !self.client_sync_guard_lost {
            return false;
        }
        if self.client_seq.is_none() {
            self.client_sync_guard_lost = false;
            self.client_sync_guard_retry = None;
            return true;
        }
        let now = Instant::now();
        if !guard_retry_due(self.client_sync_guard_retry, now) {
            return false;
        }
        self.client_sync_guard_retry = Some(now);
        if let Some(mark) = &self.client_sync_mark {
            if mark.fail_closed().or_else(|_| mark.ensure_hold()).is_ok() {
                self.client_sync_guard_lost = false;
                self.client_sync_guard_retry = None;
                self.client_error = Some(
                    "sync: the guard is restored; sync for this instance is held until \
                     the game has fully quit and the mark file is removed"
                        .to_string(),
                );
                return true;
            }
        }
        false
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = channel();
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = this.settings_theme(window);
            cx.notify();
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            if this.update(cx, |this, cx| this.drain(cx)).is_err() {
                break;
            }
        })
        .detach();
        // GoatTech is ad-free (Luke, 2026-10-31): no partner banner or card renders anywhere,
        // so upstream's on-screen timer for it does not run either.
        let mut settings = Settings::load();
        i18n::set(settings.language());
        set_reduce_motion(settings.reduce_motion());
        if settings.minecraft_dir.is_none() {
            settings.minecraft_dir = backend::default_minecraft_dir();
        }
        // Release builds on Linux put their entry back in the applications menu when there is
        // none or it starts a program that is gone (a moved or deleted binary), never over one
        // that works; `HORIZON_LAUNCHER_DESKTOP_ENTRY=1` does it in a development build.
        if cfg!(target_os = "linux")
            && settings.desktop_entry()
            && (!cfg!(debug_assertions)
                || std::env::var_os("HORIZON_LAUNCHER_DESKTOP_ENTRY").is_some())
        {
            std::thread::spawn(|| {
                let _ = horizon_launcher::desktop::repair(backend::exe_path());
            });
        }
        let installed = backend::installed();
        if settings
            .selected
            .as_ref()
            .is_none_or(|s| !installed.contains(s))
        {
            settings.selected = installed.first().cloned();
        }
        // Pin the window's chrome (macOS title bar) to the choice before the theme reads
        // `window.appearance()`, so both draw the same look.
        titlebar::apply_appearance(window, settings.appearance);
        let mut this = Self {
            theme: Theme::for_appearance(settings.appearance, settings.accent, window.appearance()),
            page: Page::from_env(),
            switches: 0,
            content_scroll: Scrollbar::default(),
            long_list: cull::Cull::default(),
            opening: (!settings.skip_opening).then(|| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                Opening {
                    started: None,
                    reveal: None,
                    focus,
                }
            }),
            updates: Updates::default(),
            checked: None,
            update_error: None,
            self_update: SelfUpdate::Idle,
            update_install: None,
            bar: (0., 0.),
            releases: Load::Loading,
            versions_error_detail: false,
            notes_error_detail: false,
            new_version_error_detail: false,
            mods_error_detail: false,
            update_error_detail: false,
            ping_notice_detail: false,
            installed,
            installing: None,
            removing: Vec::new(),
            disk: Vec::new(),
            disk_for: Vec::new(),
            install_error: None,
            importing_build: false,
            import_error: None,
            native_step: None,
            native_started: None,
            native_done: None,
            native_profile_save_error: None,
            native_error: None,
            native_confirm: None,
            native_for: None,
            native_update: None,
            native_builds: Default::default(),
            native_mismatch: None,
            native_log: Default::default(),
            confirm_remove: None,
            picker_open: false,
            hue_area: std::rc::Rc::new(std::cell::Cell::new(None)),
            hue_dragging: false,
            language_menu: false,
            language_save_error: None,
            account_menu: false,
            account_menu_top: false,
            menu_closed_at: None,
            skin: None,
            // Face the camera by default (Luke, Nov 3): yaw 0 is the model's
            // front toward the viewer; dragging still turns it from there.
            stage_yaw: 0.,
            stage_pitch: 0.,
            stage_t: 0.,
            stage_epoch: std::time::Instant::now(),
            stage_touched: std::time::Instant::now(),
            stage_tick_at: std::time::Instant::now(),
            stage_timer: false,
            stage_drag: StageDrag::default(),
            stage_click_wave: None,
            stage_image: None,
            stage_replaced: Vec::new(),
            stage_skin: home::StageSkin::default(),
            stage_frame: home::StageFrame::default(),
            background_error: None,
            theme_save_error: None,
            auto_install_save_error: None,
            auto_prune_save_error: None,
            reduce_motion_save_error: None,
            dev_offline_save_error: None,
            desktop_entry_error: None,
            minecraft_folder_save_error: None,
            opening_save_error: None,
            java_runtimes: None,
            java_runtimes_busy: false,
            game_args_save_error: None,
            args_input: line_edit::LineEdit::new(settings.game_args.clone(), 1024, 38),
            args_focused: false,
            args_focus: cx.focus_handle(),
            proxy_save_error: None,
            proxy_input: line_edit::LineEdit::new(
                settings.proxy.clone().unwrap_or_default(),
                256,
                44,
            ),
            proxy_focused: false,
            proxy_focus: cx.focus_handle(),
            settings,
            links: backend::Links::default(),
            preparing: false,
            prepare_log: VecDeque::new(),
            prepare_error: None,
            prepare_fix: None,
            prepare_tag: None,
            client: None,
            client_error: None,
            client_started: None,
            client_home: None,
            crash: None,
            servers: servers_page::Servers::new(),
            internet: internet::Internet::new(),
            root_focus: cx.focus_handle(),
            consent_keys: ConsentKeys::new(cx),
            consent_open: false,
            owner_was_open: false,
            modal_keys: None,
            accounts: Accounts::load(),
            auth_status: HashMap::new(),
            account_removal_errors: HashMap::new(),
            auth_progress: HashMap::new(),
            profile_heads: profile_heads::Heads::default(),
            auth_checked: None,
            sign_in_target: None,
            auth_busy: HashMap::new(),
            auth_next: 0,
            sign_in: None,
            sign_in_state: None,
            offline_forget_error: None,
            offline_play_error: None,
            player_selection_error: None,
            game_name_error: None,
            keychain: None,
            owner: None,
            owner_screen_open: false,
            dev_clicks: 0,
            dev_options: false,
            starting_client: None,
            play_when_prepared: None,
            friend_code: line_edit::LineEdit::new(String::new(), 256, 32),
            friend_focused: false,
            friend_focus: cx.focus_handle(),
            joining: None,
            quick_play: None,
            client_run: None,
            client_sync_mark: None,
            client_seq: None,
            next_client_seq: 0,
            client_sync_guard_lost: false,
            client_sync_guard_retry: None,
            basic_session: None,
            basic_choice_status: 0,
            client_vars: Vec::new(),
            collection: collection::Collection::load(),
            agents: agents_page::AgentsUi::default(),
            playing: None,
            official_players: None,
            tx,
            rx,
            _appearance: appearance,
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                // If the window goes inactive mid-drag, the release is another
                // app's event; end the turn here, not on stale coordinates.
                if !window.is_window_active() {
                    this.stage_drag.release();
                }
                cx.notify();
            }),
            perf: perf::Perf::new("session"),
            install_started: None,
            prepare_started: None,
            download_seen: None,
            home_tab: home_tabs::HomeTab::from_env(),
            instance_mods: Default::default(),
            project_icons: Default::default(),
            play_pressed: None,
            bench: perf::Bench::from_env(),
            packs: Vec::new(),
            registry_packs: Vec::new(),
            packs_loaded: None,
            pack_open: None,
            pack_filter: None,
            pack_busy: false,
            pack_log: VecDeque::new(),
            pack_error: None,
            starting_pack: None,
            mods: mods_page::Mods::new(cx),
            github: github_mods_page::Github::new(cx),
            instances: instances_page::Instances::default(),
            worlds: worlds_page::Worlds::default(),
            multiplayer: multiplayer_page::Multiplayer::default(),
            screenshots: screenshots_page::Screenshots::default(),
            game_packs: packs_page::Packs::default(),
            world_packs: datapacks_page::WorldPacks::default(),
            export: None,
            launch: None,
            memory_slider: Default::default(),
            importing: Default::default(),
            console: Default::default(),
            aside: while_playing::Aside::new(window.window_handle()),
            shortcuts: Default::default(),
            offline_name: offline_name(),
            side_servers: horizon_launcher::servers::list(),
            sky: sky::Sky::default(),
            sky_wake: None,
            scale: window.scale_factor(),
            viewport_w: window.viewport_size().width.into(),
            viewport_h: window.viewport_size().height.into(),
        };
        this.reload_instances();
        if this.bench.is_some() {
            this.perf.keep_local_log(false);
        }
        let tx = this.tx.clone();
        let keychain_tx = this.tx.clone();
        // Asking the keychain can block (D-Bus), so not on this thread.
        let accounts = this.accounts.clone();
        std::thread::spawn(move || {
            let store = account::store();
            let _ = keychain_tx.send(Msg::Keychain(account::no_keychain()));
            let _ = keychain_tx.send(Msg::Owner(accounts.has_owner(store)));
        });
        std::thread::spawn(move || {
            let reused = backend::reuse_prepared_everywhere();
            if !reused.is_empty() {
                let _ = tx.send(Msg::Reused(reused));
            }
        });
        this.load_profile_heads();
        this.load_auth_statuses(true);
        this.fetch_startup_releases();
        this.fetch_links();
        if home::getting_ready_preview() {
            this.preparing = true;
            this.play_when_prepared = this.selected().cloned();
        }
        // `HORIZON_LAUNCHER_PAGE=new-instance`: the dialog open on Modded, for screenshots.
        if std::env::var("HORIZON_LAUNCHER_PAGE").as_deref() == Ok("new-instance") {
            this.open_instance_dialog(None, cx);
            this.pick_kind(new_instance::NewKind::Modded, cx);
        }
        if std::env::var("HORIZON_LAUNCHER_PAGE").as_deref() == Ok("edit-instance") {
            this.open_instance_dialog(this.selected_instance().cloned(), cx);
        }
        // What the game and the launcher kept, if the player allows it and there is a server.
        telemetry::send_in_background();
        telemetry::watch_playing(this.tx.clone());
        telemetry::watch_official(this.tx.clone());
        this
    }

    fn go(&mut self, page: Page) {
        // The game may have made up a name since, and the CLI or another window may have
        // changed the accounts: read them again (small files, once a switch).
        self.offline_name = offline_name();
        self.accounts = Accounts::load();
        // Settings' Java runtimes row counts again when the page opens (a launch may have
        // downloaded one since).
        self.java_runtimes = None;
        // Any navigation ends a stage drag in progress: the drag belongs to the
        // page the pointer started on.
        self.stage_drag.release();
        // Each check reads the keychain (a prompt on macOS): page switches check every account
        // at most once a minute, and an account added meanwhile at once.
        if self
            .auth_checked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
            || (self.accounts.accounts.iter()).any(|a| !self.auth_status.contains_key(&a.uuid))
        {
            self.load_auth_statuses(false);
        }
        self.load_profile_heads();
        if page != self.page {
            self.page = page;
            self.switches += 1;
            self.content_scroll = Scrollbar::default();
            self.long_list = cull::Cull::default();
            if page == Page::Mods {
                self.mods.reset_lists();
            }
        }
        self.picker_open = false;
        self.language_menu = false;
        self.mods.browse.sort_menu = false;
        self.account_menu = false;
    }

    fn check_updates(&mut self) {
        self.checked = Some(Instant::now());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Updates(backend::check_updates().map(Box::new)));
        });
    }

    fn update_launcher(&mut self, release: Release) {
        if !backend::self_update_allowed()
            || matches!(
                self.self_update,
                SelfUpdate::Downloading(..) | SelfUpdate::Ready(_)
            )
        {
            return;
        }
        let version = backend::launcher_version(&release.tag)
            .unwrap_or_default()
            .to_string();
        self.self_update = SelfUpdate::Downloading(version, 0.);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = |p| {
                let _ = tx.send(Msg::LauncherProgress(p));
            };
            let _ = tx.send(Msg::LauncherUpdated(backend::self_update(
                &release, progress,
            )));
        });
    }

    /// Installs the Horizon version the last check found, keeping the player's choice of
    /// version unless they were on the newest one.
    fn install_update(&mut self) {
        let Some(release) = self.updates.horizon.clone() else {
            return;
        };
        if self.installing.is_some() || self.removing.contains(&release.tag) {
            return;
        }
        let select =
            backend::select_after_update(self.settings.selected.as_deref(), &self.installed);
        self.update_install = Some((release.tag.clone(), select));
        self.install(&release);
    }

    /// The native mods turned on in the instance Play starts, unpacked and checked, with their
    /// bundles: what the warning names and the build compiles.
    fn native_mods_to_build(
        &self,
    ) -> Result<(std::path::PathBuf, Vec<native_mods::Bundle>), String> {
        let folder = native_mods::installed_mods(&instances::selected().home)?;
        let found = native_mods::bundles(&folder)?;
        Ok((folder, found))
    }

    /// What installed native build `version` was made from (`native_status::Build`), read once.
    fn native_build_of(&self, version: &str) -> Option<native_status::Build> {
        if !native_mods::is_native(version) {
            return None;
        }
        self.native_builds
            .borrow_mut()
            .entry(version.to_owned())
            .or_insert_with(|| native_status::Build::read(version))
            .clone()
    }

    /// Builds the selected instance's native mods, once the player accepted the warning. The
    /// build stays on the Horizon the instance plays (`native_mods::base_for`), unless the
    /// warning was Update's: then it moves to that newer Horizon.
    /// `anyway`: the player agreed to build mods made for other Horizon versions together.
    fn build_native(&mut self, anyway: bool) {
        if self.native_step.is_some() {
            return;
        }
        self.native_confirm = None;
        self.native_error = None;
        self.native_mismatch = None;
        // This attempt's own log, starting empty: an open panel shows it rather than the last
        // attempt's (`native_log_page`).
        self.native_log_reset();
        let instance = instances::selected();
        self.native_for = Some(instance.id.clone());
        let plays = self.version_of(&instance).cloned();
        let base = match self.native_update.take() {
            Some(newer) => Some(newer),
            None => native_mods::base_for(plays.as_deref(), &self.installed, false),
        };
        let Some(base) = base else {
            let error = tr("install GoatTech first.").to_string();
            self.native_log_preflight(&error);
            self.native_error = Some(error);
            return;
        };
        let folder = match self.native_mods_to_build() {
            Ok((folder, _)) => folder,
            Err(e) => {
                self.native_log_preflight(&e);
                self.native_error = Some(e);
                return;
            }
        };
        self.native_step = Some(tr("starting the build").into());
        self.native_started = Some((Instant::now(), 0));
        self.native_done = None;
        let profile = native_mods::Profile::chosen(&self.settings);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = native_mods::build(&base, &folder, &instance, anyway, profile, |step| {
                let _ = tx.send(Msg::NativeProgress(step.label()));
            });
            let _ = tx.send(Msg::Native(result));
        });
    }

    fn fetch_releases(&mut self) {
        self.releases = Load::Loading;
        self.versions_error_detail = false;
        self.notes_error_detail = false;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Releases(backend::releases()));
        });
    }

    fn fetch_startup_releases(&mut self) {
        self.checked = Some(Instant::now());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let updates = backend::releases_and_updates(|releases| {
                let _ = tx.send(Msg::Releases(releases));
            });
            let _ = tx.send(Msg::Updates(updates.map(Box::new)));
        });
    }

    fn fetch_links(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Links(backend::links()));
        });
    }

    /// One stage frame: the clock reads now and the page repaints.
    fn tick_stage(&mut self, cx: &mut Context<Self>) {
        self.stage_t = self.stage_epoch.elapsed().as_secs_f32();
        let now = std::time::Instant::now();
        let gap = now.duration_since(self.stage_tick_at).as_secs_f32();
        self.stage_tick_at = now;
        let held = self.stage_drag.last.is_some();
        self.stage_touched =
            stage_touch(held, self.stage_touched, self.stage_drag.touch.take(), now);
        // A turned model eases back to face the camera once the player lets go for a while.
        (self.stage_yaw, self.stage_pitch) = stage_ease(
            self.stage_yaw,
            self.stage_pitch,
            held,
            reduce_motion(),
            now.duration_since(self.stage_touched).as_secs_f32(),
            gap,
        );
        cx.notify();
    }

    /// While Play is the page, a timer repaints the stage every STAGE_FRAME_MS. It starts from
    /// render when Play shows and ends itself on the first tick after Play is left, so no
    /// other page is woken by it.
    fn ensure_stage_timer(&mut self, cx: &mut Context<Self>) {
        if !stage_repaints(self.page) || self.stage_timer {
            return;
        }
        self.stage_timer = true;
        self.stage_t = self.stage_epoch.elapsed().as_secs_f32();
        // The first frame after returning to Play has no previous frame to measure from.
        self.stage_tick_at = std::time::Instant::now();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(STAGE_FRAME_MS))
                .await;
            let go_on = this.update(cx, |this, cx| {
                if stage_repaints(this.page) {
                    this.tick_stage(cx);
                    true
                } else {
                    this.stage_timer = false;
                    false
                }
            });
            if !matches!(go_on, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        self.perf.tick();
        match self.bench.as_mut().map(|b| b.tick(&self.perf)) {
            Some(perf::Step::Go(page)) => {
                self.go(Page::ALL[page % Page::ALL.len()].0);
                changed = true;
            }
            Some(perf::Step::Scroll) => {
                self.go(Page::Versions);
                changed = true;
            }
            Some(perf::Step::Quit) => cx.quit(),
            Some(perf::Step::Wait) | None => {}
        }
        // The running build's clock moves on each second.
        if let Some((started, shown)) = &mut self.native_started {
            if started.elapsed().as_secs() != *shown {
                *shown = started.elapsed().as_secs();
                changed = true;
            }
        }
        while let Ok(msg) = self.rx.try_recv() {
            changed = true;
            match msg {
                Msg::Releases(r) => {
                    if let (Ok(_), Some(checked)) = (&r, self.checked) {
                        self.perf.record_since("launcher.release_list_ms", checked);
                    }
                    self.releases = r.map_or_else(Load::Failed, Load::Ready)
                }
                Msg::Links(links) => {
                    // The official server may have moved: its list entry and its count follow.
                    self.multiplayer.stale();
                    telemetry::set_official_server(&links.official_server);
                    self.links = links;
                }
                // The page reads is_prepared when drawn; `changed` redraws it.
                Msg::Reused(_) => self.installed = backend::installed(),
                Msg::Keychain(said) => self.keychain = said,
                Msg::Owner(owns) => self.owner = Some(owns),
                Msg::AccountHead(uuid, url, face, failed) => {
                    self.profile_heads.loaded(&uuid, &url, face, failed)
                }
                Msg::AccountProgress(uuid, generation, phase) => {
                    if self.auth_busy.get(&uuid) == Some(&generation) {
                        self.auth_progress.insert(uuid, phase);
                    }
                }
                Msg::AccountStatus(uuid, generation, status) => {
                    if self.auth_busy.get(&uuid) != Some(&generation) {
                        continue;
                    }
                    self.auth_busy.remove(&uuid);
                    self.auth_progress.remove(&uuid);
                    if self.accounts.find(&uuid).is_some() {
                        if status.state == account::session::State::Ready {
                            self.owner = Some(true);
                        }
                        self.auth_status.insert(uuid, status);
                        // A refresh may have saved a new name or skin: show it now.
                        let saved = Accounts::load();
                        if saved != self.accounts {
                            self.accounts = saved;
                            self.load_profile_heads();
                        }
                    }
                }
                Msg::AccountRemoved(uuid, generation, result) => {
                    if self.auth_busy.get(&uuid) != Some(&generation) {
                        continue;
                    }
                    self.auth_busy.remove(&uuid);
                    self.auth_progress.remove(&uuid);
                    if let Some(owns) =
                        account_removal_result(&mut self.account_removal_errors, &uuid, result)
                    {
                        self.accounts = Accounts::load();
                        self.auth_status.remove(&uuid);
                        self.owner = Some(owns);
                    }
                }
                Msg::Playing(playing) => self.playing = playing,
                Msg::OfficialPlayers(players) => self.official_players = players,
                Msg::JavaGame(id, home, cmd) => {
                    self.starting_client = None;
                    // Claimed before the game starts: a sync pass must never write into a
                    // running instance's settings, and a run that cannot claim the mark
                    // does not start.
                    let sync_mark = match claim_sync_mark(&id, &home) {
                        Ok(mark) => mark,
                        Err(e) => {
                            self.client_error = Some(e);
                            return;
                        }
                    };
                    self.next_client_seq += 1;
                    let seq = self.next_client_seq;
                    let spawned = cmd.and_then(|(cmd, vars)| {
                        self.client_vars = vars;
                        backend::spawn(Job::Client, cmd, self.tx.clone(), seq)
                    });
                    match spawned {
                        Ok(r) => {
                            let record_err = match &sync_mark {
                                Some(mark) => set_mark_child(mark, &r).err(),
                                None => None,
                            };
                            if let Some(e) = record_err {
                                // Recording failed. The durable hold is claimed only
                                // after VERIFYING it on disk (ensure_hold re-establishes
                                // a lost mark file, never overwriting another run's
                                // claim); a guard that cannot be verified is reported as
                                // lost, never claimed.
                                match stop_confirmed(&r) {
                                    Ok(()) => {
                                        if let Some(mark) = sync_mark {
                                            match mark.ensure_hold() {
                                                Ok(()) => {
                                                    if let Err(re) = mark.release() {
                                                        eprintln!("sync: {re}");
                                                        self.client_error = Some(format!(
                                                            "sync: {e} - the game was confirmed stopped, but the sync mark could not be cleared: {re}. remove the mark file before syncing"
                                                        ));
                                                    } else {
                                                        self.client_error = Some(format!(
                                                            "sync: {e} - the game was \
                                                             confirmed stopped before it \
                                                             could run unprotected; \
                                                             launching again retries"
                                                        ));
                                                    }
                                                }
                                                Err(he) => {
                                                    self.client_error = Some(format!(
                                                        "sync: {e} - the game was confirmed stopped, but the sync guard is lost: {he}. launching again retries; if sync misbehaves, remove the mark file"
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    Err(se) => {
                                        // The game may still be running: keep tracking THIS
                                        // run; its observed exit later releases only its
                                        // own mark. The hold is claimed only if verified
                                        // on disk right now.
                                        let held = match &sync_mark {
                                            Some(mark) => mark.ensure_hold(),
                                            None => Ok(()),
                                        };
                                        let lost = held.is_err();
                                        self.client = Some(r);
                                        self.client_seq = Some(seq);
                                        self.client_sync_mark = sync_mark;
                                        self.client_sync_guard_lost = lost;
                                        self.client_error = Some(match held {
                                            Ok(()) => format!(
                                                "sync: {e}; the game could not be confirmed stopped ({se}). sync for this instance is held until it has fully quit"
                                            ),
                                            Err(he) => format!(
                                                "sync: {e}; the game could not be confirmed stopped ({se}), and sync is not guarded yet: {he}. the guard is retried until it holds; make sure the game is fully quit before syncing this instance"
                                            ),
                                        });
                                        self.step_aside(cx);
                                    }
                                }
                                return;
                            }
                            self.client = Some(r);
                            self.client_seq = Some(seq);
                            self.basic_session = None; // no session events on the Java path
                            self.client_home = Some(home);
                            self.client_sync_mark = sync_mark;
                            self.client_run = Some((id, Instant::now()));
                            self.client_error = account::take_unsaved();
                            self.step_aside(cx);
                        }
                        Err(e) => {
                            if let Some(mark) = sync_mark {
                                if let Err(re) = mark.release() {
                                    eprintln!("sync: {re}");
                                }
                            }
                            if e == account::NoOwner::default().to_string() {
                                self.owner = Some(false);
                                self.owner_screen_open = true;
                            }
                            self.client_error = Some(e);
                        }
                    }
                }
                Msg::Session(session) => {
                    self.load_auth_statuses(false);
                    if let Some((tag, _)) = self.starting_client.take() {
                        let mut cmd = backend::client_command(&tag);
                        let (file, offline) = match session {
                            Ok(pass) => pass,
                            Err(refused) => {
                                if refused.keyring.is_none() {
                                    self.owner = Some(false);
                                    self.owner_screen_open = true;
                                }
                                self.client_error =
                                    Some(refused.keyring.unwrap_or_else(|| {
                                        format!("{}.", tr(account::NEEDS_OWNER))
                                    }));
                                self.starting_pack = None;
                                self.joining = None;
                                self.quick_play = None;
                                continue;
                            }
                        };
                        // Past the gate by the developer option alone is no owner.
                        if !self.settings.dev_offline {
                            self.owner = Some(true);
                        }
                        if let Some(file) = file {
                            cmd.arg("--session-file").arg(file);
                        }
                        // Still play, offline, and say why.
                        if let Some(e) = offline {
                            self.client_error = Some(format!("playing offline: {e}"));
                        } else if let Some(e) = account::take_unsaved() {
                            self.client_error = Some(e);
                        }
                        self.accounts = Accounts::load();
                        // An offline name the player picked (the quick switch).
                        if let Some(name) = self.accounts.name_arg() {
                            cmd.arg("--name").arg(name);
                        }
                        cmd.envs(self.accounts.look_env());
                        // A pack's Play button plays that pack; Play plays the selected instance.
                        let (profile, run) = match self.starting_pack.take() {
                            Some(work) => {
                                let id = instances::list()
                                    .into_iter()
                                    .find(|i| i.work == work)
                                    .map(|i| i.id);
                                let applied =
                                    horizon_launcher::modpacks::apply_profile(&mut cmd, &work);
                                (applied, id)
                            }
                            None => {
                                let instance = instances::selected();
                                (instances::apply(&mut cmd, &instance), Some(instance.id))
                            }
                        };
                        if let Err(e) = profile {
                            self.client_error = Some(e);
                            continue;
                        }
                        if let Some(code) = self.joining.take() {
                            if let Err(e) = backend::join_friend(&mut cmd, &code) {
                                self.client_error = Some(e);
                            }
                        }
                        if let Some((flag, value)) = self.quick_play.take() {
                            cmd.arg(flag).arg(value);
                        }
                        backend::append_game_args(&mut cmd);
                        // Last, around every argument: the instance's pre-launch command,
                        // wrapper and variables.
                        let instance = run
                            .as_ref()
                            .and_then(|id| instances::list().into_iter().find(|i| &i.id == id));
                        self.client_vars = instance
                            .as_ref()
                            .map(|i| i.vars(cmd.get_program()))
                            .unwrap_or_default();
                        cmd.envs(self.client_vars.iter().map(|(k, v)| (k, v)));
                        let launch = instance.map(|i| i.launch).unwrap_or_default();
                        horizon_launcher::launch::limit_memory(&mut cmd, &launch);
                        let mut cmd = horizon_launcher::launch::wrap(cmd, &launch);
                        self.client_home = cmd.get_current_dir().map(|d| d.to_path_buf());
                        // The game emits its session events only when asked here.
                        let events = horizon_launcher::basic_stats::command_with_events(&mut cmd);
                        let started = Instant::now();
                        let sync_mark = match (&run, &self.client_home) {
                            (Some(id), Some(home)) => match claim_sync_mark(id, home) {
                                Ok(mark) => mark,
                                Err(e) => {
                                    self.client_error = Some(e);
                                    return;
                                }
                            },
                            _ => None,
                        };
                        self.next_client_seq += 1;
                        let seq = self.next_client_seq;
                        match backend::spawn(Job::Client, cmd, self.tx.clone(), seq) {
                            Ok(r) => {
                                let record_err = match &sync_mark {
                                    Some(mark) => set_mark_child(mark, &r).err(),
                                    None => None,
                                };
                                if let Some(e) = record_err {
                                    // Recording failed. The durable hold is claimed only
                                    // after VERIFYING it on disk (ensure_hold
                                    // re-establishes a lost mark file, never overwriting
                                    // another run's claim); a guard that cannot be
                                    // verified is reported as lost, never claimed.
                                    match stop_confirmed(&r) {
                                        Ok(()) => {
                                            if let Some(mark) = sync_mark {
                                                match mark.ensure_hold() {
                                                    Ok(()) => {
                                                        if let Err(re) = mark.release() {
                                                            eprintln!("sync: {re}");
                                                            self.client_error = Some(format!(
                                                                "sync: {e} - the game was confirmed stopped, but the sync mark could not be cleared: {re}. remove the mark file before syncing"
                                                            ));
                                                        } else {
                                                            self.client_error = Some(format!(
                                                                "sync: {e} - the game was \
                                                                 confirmed stopped before it \
                                                                 could run unprotected; \
                                                                 launching again retries"
                                                            ));
                                                        }
                                                    }
                                                    Err(he) => {
                                                        self.client_error = Some(format!(
                                                            "sync: {e} - the game was confirmed stopped, but the sync guard is lost: {he}. launching again retries; if sync misbehaves, remove the mark file"
                                                        ));
                                                    }
                                                }
                                            }
                                        }
                                        Err(se) => {
                                            // The game may still be running: keep tracking
                                            // THIS run; its observed exit later releases
                                            // only its own mark. The hold is claimed only
                                            // if verified on disk right now.
                                            let held = match &sync_mark {
                                                Some(mark) => mark.ensure_hold(),
                                                None => Ok(()),
                                            };
                                            let lost = held.is_err();
                                            self.client = Some(r);
                                            self.client_seq = Some(seq);
                                            self.client_sync_mark = sync_mark;
                                            self.client_sync_guard_lost = lost;
                                            self.client_error = Some(match held {
                                                Ok(()) => format!(
                                                    "sync: {e}; the game could not be confirmed stopped ({se}). sync for this instance is held until it has fully quit"
                                                ),
                                                Err(he) => format!(
                                                    "sync: {e}; the game could not be confirmed stopped ({se}), and sync is not guarded yet: {he}. the guard is retried until it holds; make sure the game is fully quit before syncing this instance"
                                                ),
                                            });
                                            self.step_aside(cx);
                                        }
                                    }
                                    return;
                                }
                                self.client = Some(r);
                                self.client_seq = Some(seq);
                                self.basic_session = events.then(|| {
                                    horizon_launcher::basic_stats::Session::start(started)
                                });
                                self.client_sync_mark = sync_mark;
                                self.client_run = run.map(|id| (id, Instant::now()));
                                self.step_aside(cx);
                            }
                            Err(e) => {
                                if let Some(mark) = sync_mark {
                                    if let Err(re) = mark.release() {
                                        eprintln!("sync: {re}");
                                    }
                                }
                                self.client_error = Some(e);
                            }
                        }
                    }
                }
                Msg::Progress(tag, p) => {
                    self.bar = (self.bar.1, p);
                    self.installing = Some((tag, p));
                }
                Msg::Installed(tag, result) => {
                    self.installing = None;
                    self.bar = (0., 0.);
                    self.installed = backend::installed();
                    let as_update = self.update_install.take().filter(|(t, _)| *t == tag);
                    if let (Ok(()), Some(started)) = (&result, self.install_started.take()) {
                        let name = if as_update.is_some() {
                            "launcher.update_ms"
                        } else {
                            "launcher.install_ms"
                        };
                        self.perf.record_since(name, started);
                    }
                    match result {
                        Ok(()) => {
                            if self.updates.horizon.as_ref().is_some_and(|r| r.tag == tag) {
                                self.updates.horizon = None;
                            }
                            if as_update.is_none_or(|(_, select)| select) {
                                self.settings.selected = Some(tag.clone());
                            }
                            match self.settings.save() {
                                Ok(()) => {
                                    // Pruning reloads settings: only start after selection was saved.
                                    let tx = self.tx.clone();
                                    std::thread::spawn(move || {
                                        let _ = tx.send(Msg::Pruned(backend::prune_old_versions()));
                                    });
                                }
                                Err(e) => self.install_error = Some((tag, e.to_string())),
                            }
                        }
                        Err(e) => self.install_error = Some((tag, e)),
                    }
                }
                Msg::Removed(tag, result) => {
                    self.removing.retain(|t| *t != tag);
                    self.installed = backend::installed();
                    self.settings.selected =
                        selection_after_removal(&self.installed, Settings::load().selected);
                    if let Err(e) = result {
                        self.install_error = Some((tag, e));
                    }
                }
                Msg::DiskUse(disk) => self.disk = disk,
                Msg::Imported(result) => {
                    self.importing_build = false;
                    self.installed = backend::installed();
                    match result {
                        // `build_import::import` saved the selection; this keeps the window's copy.
                        Ok(tag) => self.settings.selected = Some(tag),
                        Err(e) => self.import_error = Some(e),
                    }
                }
                Msg::Pruned(gone) => {
                    if !gone.is_empty() {
                        self.installed = backend::installed();
                    }
                }
                Msg::Updates(Ok(updates)) => {
                    self.update_error = None;
                    self.updates = *updates;
                    if self.settings.auto_install() {
                        self.install_update();
                    }
                    if let Some(release) = self.updates.launcher.clone() {
                        self.update_launcher(release);
                    }
                }
                Msg::Updates(Err(e)) => self.update_error = Some(e),
                Msg::NativeProgress(step) => self.native_step = Some(step),
                Msg::Native(result) => {
                    // The last step of a build that worked says how it went.
                    let last = self.native_step.take();
                    self.native_started = None;
                    self.native_done = result.is_ok().then_some(last).flatten();
                    self.installed = backend::installed();
                    self.reload_instances();
                    // A build attempt ended: an open panel reads the log it left.
                    self.native_log.stale = true;
                    match result.map_err(|e| match e.strip_prefix(native_mods::MISMATCH) {
                        Some(list) => Ok(list.to_owned()),
                        None => Err(e),
                    }) {
                        Err(Ok(list)) => self.native_mismatch = Some(list),
                        Err(Err(e)) => self.native_error = Some(e),
                        Ok(_) => {}
                    }
                }
                Msg::LauncherProgress(p) => {
                    if let SelfUpdate::Downloading(_, f) = &mut self.self_update {
                        *f = p;
                    }
                }
                Msg::LauncherUpdated(result) => {
                    let version = match &self.self_update {
                        SelfUpdate::Downloading(v, _) => v.clone(),
                        _ => String::new(),
                    };
                    self.self_update = match result {
                        Ok(()) => SelfUpdate::Ready(version),
                        Err(e) => SelfUpdate::Failed(e),
                    };
                }
                Msg::PackLine(line) => {
                    self.pack_log.push_back(line);
                    if self.pack_log.len() > LOG_LINES {
                        self.pack_log.pop_front();
                    }
                }
                Msg::PackDone(result) => self.pack_done(result),
                // Old versions log their session; it never reaches the window.
                Msg::Line(_, line) if line.contains("Session ID is") => {}
                Msg::Line(job, line) => {
                    // A basic-summaries protocol frame is consumed by the session and never
                    // reaches the user's log or anything shared from it (console Copy/Share).
                    if !horizon_launcher::basic_stats::consume_event_line(
                        &mut self.basic_session,
                        job == Job::Client,
                        &line,
                    ) {
                        if job == Job::Client && line.starts_with(perf::GAME_FIRST_FRAME) {
                            if let Some(pressed) = self.play_pressed.take() {
                                self.perf
                                    .record_since("launcher.play_to_game_frame_ms", pressed);
                            }
                        }
                        // The MCP server keeps its own server's log; the launcher's are the
                        // preparer's and the game's.
                        if job != Job::Server {
                            self.prepare_log.push_back(line);
                            if self.prepare_log.len() > LOG_LINES {
                                self.prepare_log.pop_front();
                            }
                        }
                    }
                }
                Msg::Exit(job, result, seq) => {
                    let error = result.err();
                    match job {
                        Job::Prepare => {
                            self.preparing = false;
                            // Play pressed before the version was prepared plays now.
                            if let Some(tag) = self.play_when_prepared.take() {
                                let running =
                                    self.client.is_some() || self.starting_client.is_some();
                                if queued_play_starts(
                                    error.is_some(),
                                    backend::is_prepared(&tag),
                                    running,
                                ) {
                                    self.starting_pack = None;
                                    let starting = self.selected_instance().map(|i| i.id.clone());
                                    self.start_client(tag, starting);
                                } else if queued_play_canceled(
                                    error.is_some(),
                                    backend::is_prepared(&tag),
                                    running,
                                ) {
                                    // Said on Home's notice line, not silently dropped.
                                    self.client_error = Some(QUEUED_PLAY_CANCELED.to_string());
                                }
                            }
                            if let (None, Some(started)) = (&error, self.prepare_started.take()) {
                                self.perf.record_since("launcher.prepare_ms", started);
                            }
                            // A preparer process's exit status says little, so its last line
                            // follows; the launcher's own errors are full sentences already.
                            self.prepare_error = error.map(|e| {
                                let tail = self
                                    .prepare_log
                                    .iter()
                                    .rev()
                                    .find(|l| !l.trim().is_empty())
                                    .filter(|_| e.starts_with("Exited with"));
                                let said = tail.map_or(e.clone(), |t| format!("{e}: {t}"));
                                if e.starts_with("Exited with") {
                                    format!("{said} (try again with the prepare button)")
                                } else {
                                    said
                                }
                            });
                            self.prepare_fix = prepare_fix_after(
                                self.prepare_error.is_some(),
                                backend::prepare_offers_mojang(),
                                self.prepare_tag.as_deref(),
                            );
                            // Deleted while it was being prepared: said as Prepare says it. The
                            // gone check, not MOJANG_OFFERED, classifies that: the flag can hold
                            // an older incomplete failure's true (backend::preparer resets it only
                            // after its own installed guard), and this overwrites the fix.
                            if let Some(tag) = self
                                .prepare_tag
                                .clone()
                                .filter(|_| self.prepare_error.is_some())
                            {
                                self.version_still_installed(&tag);
                            }
                        }
                        Job::Client => {
                            // A late exit report from a run that was already cleaned up
                            // must not touch a NEWER run's state.
                            if self.client_seq != Some(seq) {
                                return;
                            }
                            self.client_seq = None;
                            self.client = None;
                            self.client_sync_guard_lost = false;
                            self.client_sync_guard_retry = None;
                            if let Some(mark) = self.client_sync_mark.take() {
                                if let Err(e) = mark.release() {
                                    // The leftover mark holds sync; the player must know.
                                    eprintln!("sync: {e}");
                                    if self.client_error.is_none() {
                                        self.client_error = Some(e);
                                    }
                                }
                            }
                            if let Some(session) = self.basic_session.take() {
                                // A crash or a kill (an error exit, or no normal-end marker)
                                // sends nothing; both gates are inside.
                                session.session_ended(error.is_none());
                            }
                            self.come_back(cx);
                            // The game saved: last played, sizes and pictures changed.
                            self.worlds.stale();
                            self.multiplayer.stale();
                            self.screenshots.stale();
                            self.game_packs.stale();
                            let vars = std::mem::take(&mut self.client_vars);
                            if let Some((id, started)) = self.client_run.take() {
                                if let Err(e) = instances::record_play(&id, started.elapsed()) {
                                    eprintln!("Play time not saved: {e}");
                                }
                                if let Some(i) = instances::list().into_iter().find(|i| i.id == id)
                                {
                                    // A clean exit syncs its settings to its group; a crash
                                    // or kill never pushes a possibly-torn file.
                                    if error.is_none() {
                                        instances::sync_once(
                                            &i,
                                            horizon_launcher::config_sync::Pass::CleanExit,
                                        );
                                    }
                                    horizon_launcher::launch::run_after_exit(
                                        &i.launch, &i.home, &vars,
                                    );
                                }
                                self.reload_instances();
                            }
                            // The run's own game folder: an instance's or a pack's keeps its reports.
                            let home = self.client_home.clone().unwrap_or_else(backend::game_home);
                            let report = self
                                .client_started
                                .take()
                                .and_then(|since| backend::crash_report_since(&home, since));
                            if error.is_some() && report.is_none() && self.switched_to_dx12() {
                                self.client_error = Some(
                                    "horizon's vulkan renderer crashed while starting on this graphics card, so the game now uses directx 12. press play to start it again. video settings > graphics api switches back."
                                        .into(),
                                );
                            } else if error.is_some() || report.is_some() {
                                let summary = report
                                    .as_ref()
                                    .and_then(|p| backend::read_crash_report(p).ok())
                                    .and_then(|text| backend::crash_summary(&text))
                                    .or_else(|| {
                                        let tail = self
                                            .prepare_log
                                            .iter()
                                            .rev()
                                            .find(|l| !l.trim().is_empty());
                                        error.as_ref().map(|e| {
                                            tail.map_or(e.clone(), |t| format!("{e}: {t}"))
                                        })
                                    })
                                    .unwrap_or_default();
                                self.crash = Some(Crash {
                                    report,
                                    summary,
                                    copied: false,
                                });
                            }
                        }
                        Job::Server => {}
                    }
                }
                Msg::ExitUnknown(job, seq, e) => {
                    // Observation failed: the process may still be running. Never treated
                    // as an exit; the guard and tracking stay until an OBSERVED exit.
                    // The backend observer keeps polling after a transient error, so a
                    // later observed exit still releases this run's mark; only a poisoned
                    // process lock ends observation, and then the hold simply stays.
                    match job {
                        Job::Client => {
                            if self.client_seq != Some(seq) {
                                return;
                            }
                            if let Some(mark) = &self.client_sync_mark {
                                // Restore the recorded mark to the durable hold; if the
                                // mark file itself is lost, re-establish the same hold
                                // (never overwriting another run's claim). A hold is
                                // claimed only when one of those VERIFIED it on disk.
                                match mark.fail_closed().or_else(|_| mark.ensure_hold()) {
                                    Ok(()) => {
                                        self.client_sync_guard_lost = false;
                                        self.client_error = Some(format!(
                                            "sync: the game's exit could not be observed ({e}). sync for this instance is held until the game has fully quit and the mark file is removed"
                                        ));
                                    }
                                    Err(fe) => {
                                        // The guard is retried by sync_guard_tick until
                                        // it holds again or the observed exit lands.
                                        self.client_sync_guard_lost = true;
                                        self.client_error = Some(format!(
                                            "sync: the game's exit could not be observed ({e}), and sync is not guarded yet: {fe}. the guard is retried until it holds; make sure the game is fully quit before syncing this instance"
                                        ));
                                    }
                                }
                                // Tracking stays: the client and its mark are never
                                // silently dropped for an unobserved process.
                            } else {
                                self.client_error = Some(format!(
                                    "the game's exit could not be observed: {e}. if it is still running, quit it before continuing"
                                ));
                            }
                        }
                        Job::Prepare | Job::Server => {
                            self.preparing = false;
                            let again = if job == Job::Prepare {
                                "try again with the prepare button."
                            } else {
                                "try starting the server again."
                            };
                            self.prepare_error = Some(format!(
                                "the process's exit could not be observed: {e}. {again}"
                            ));
                        }
                    }
                }
            }
        }
        changed |= self.servers_tick();
        changed |= self.sync_guard_tick();
        changed |= self.mods_tick();
        changed |= self.github_tick();
        changed |= self.native_log_read(cx);
        if let Some(sign_in) = &self.sign_in {
            if let Some(state) = sign_in_change(&mut self.sign_in_state, sign_in.state()) {
                if let SignInState::Done(Ok(ref account)) = state {
                    self.auth_busy.remove(&account.uuid);
                    self.sign_in_target = None;
                    self.accounts = Accounts::load();
                    self.load_profile_heads();
                    self.load_auth_statuses(false);
                    // Sign-in refuses accounts that don't own the game.
                    self.owner = Some(true);
                    self.owner_screen_open = false;
                    self.client_error = None;
                    if !self.settings.owner_notice_seen {
                        self.settings.owner_notice_seen = true;
                        let _ = self.settings.save();
                    }
                }
                changed = true;
            }
        }
        if self
            .checked
            .is_some_and(|at| at.elapsed() > backend::CHECK_EVERY)
        {
            self.check_updates();
        }
        // A basic-summaries choice save completed (or failed) off the UI thread: repaint
        // so the switch's row tells the truth even when nothing else moved.
        let choice_status = horizon_launcher::basic_stats::choice_status_word();
        if choice_status != self.basic_choice_status {
            self.basic_choice_status = choice_status;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// After a crash with no report: when the game's output ends while its Vulkan renderer
    /// started, a native crash in the graphics driver (#746), switches the game to DirectX 12
    /// (Windows only; only where the player left the graphics API on Auto). True when it did.
    fn switched_to_dx12(&self) -> bool {
        if !cfg!(windows) || !backend::vulkan_start_crashed(&self.prepare_log) {
            return false;
        }
        // The GPU is the same for every profile: the game home's setting and the crashed run's.
        let home = backend::game_home();
        let mut homes = vec![home.clone()];
        homes.extend(self.client_home.clone().filter(|h| *h != home));
        let mut switched = false;
        for home in homes {
            match backend::switch_to_dx12(&home) {
                Ok(changed) => switched |= changed,
                Err(e) => eprintln!("GoatTech Launcher: could not switch to DirectX 12: {e}"),
            }
        }
        switched
    }

    /// The version Play starts: the selected instance's own, else the launcher's. None while the
    /// instance's pinned version isn't installed ([`instances::Instance::missing_pin`]): Home says
    /// so, and its worlds never open in another version.
    fn selected(&self) -> Option<&String> {
        match self.selected_instance() {
            Some(i) if i.missing_pin(&self.installed).is_some() => None,
            i => i
                .and_then(|i| self.version_of(i))
                .or_else(|| self.launcher_version()),
        }
    }

    /// The launcher's version: what instances without one of their own play.
    fn launcher_version(&self) -> Option<&String> {
        self.settings
            .selected
            .as_ref()
            .filter(|s| self.installed.contains(s))
    }

    fn install(&mut self, release: &Release) {
        if release.asset.is_none() || self.removing.contains(&release.tag) {
            return;
        }
        let (release, tx) = (release.clone(), self.tx.clone());
        let tag = release.tag.clone();
        self.installing = Some((tag.clone(), 0.0));
        self.install_started = Some(Instant::now());
        self.bar = (0., 0.);
        self.install_error = None;
        std::thread::spawn(move || {
            let progress = |p| {
                let _ = tx.send(Msg::Progress(tag.clone(), p));
            };
            let result = backend::install(&release, progress);
            let _ = tx.send(Msg::Installed(tag, result));
        });
    }

    /// Deletes an installed version on a background thread: a version is thousands of files and
    /// the window must keep drawing meanwhile. `Msg::Removed` ends it.
    fn remove(&mut self, tag: &str) {
        self.confirm_remove = None;
        let installing = self.installing.as_ref().map(|(t, _)| t.as_str());
        if !removable(&self.installed, installing, &self.removing, tag) {
            return;
        }
        self.install_error = None;
        self.removing.push(tag.to_string());
        self.installed.retain(|t| t != tag);
        self.settings.selected =
            selection_after_removal(&self.installed, self.settings.selected.take());
        let (tag, tx) = (tag.to_string(), self.tx.clone());
        std::thread::spawn(move || {
            let result = backend::remove_version(&tag);
            let _ = tx.send(Msg::Removed(tag, result));
        });
    }

    /// Asks for a game program (or a zip holding one) and installs it as its own version on a
    /// thread: a version is thousands of files. `Msg::Imported` ends it.
    fn import_build(&mut self, cx: &mut Context<Self>) {
        // A removal still running could take the folder of the same program imported again.
        if self.importing_build || !self.removing.is_empty() {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("import").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                // Another picker's import, or a removal, may have started meanwhile.
                if this.importing_build || !this.removing.is_empty() {
                    return;
                }
                this.importing_build = true;
                this.import_error = None;
                let tx = this.tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Msg::Imported(build_import::import(&path, None)));
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Prepares the selected version, its Minecraft files from the player's install or, for an
    /// owner who asks, from Mojang.
    fn prepare(&mut self, from: backend::MinecraftFrom) {
        let Some(tag) = self.selected().cloned() else {
            return;
        };
        self.prepare_version(tag, from);
    }

    /// [`Self::prepare`] for `tag` rather than the selected version. False when it didn't start:
    /// the version is gone, and `prepare_error` says so.
    fn prepare_version(&mut self, tag: String, from: backend::MinecraftFrom) -> bool {
        if !self.version_still_installed(&tag) {
            return false;
        }
        self.prepare_tag = Some(tag.clone());
        horizon_launcher::mojang::CANCEL.store(false, Ordering::Relaxed);
        let minecraft = self
            .settings
            .minecraft_dir
            .clone()
            .unwrap_or_else(|| horizon_prepare::artifacts::minecraft_dir(None));
        self.prepare_log.clear();
        self.prepare_error = None;
        self.prepare_fix = None;
        self.prepare_log
            .push_back("checking java and your minecraft install".into());
        let tx = self.tx.clone();
        // The checks may download the server jar, so they run on the thread too.
        std::thread::spawn(move || {
            let log = |line| {
                let _ = tx.send(Msg::Line(Job::Prepare, line));
            };
            let result = backend::preparer(&tag, &minecraft, from, &log)
                .inspect(|(_, minecraft)| backend::sounds(&tag, minecraft, &log))
                .map(|(p, _)| {
                    backend::set_prepare_step(backend::PrepareStep::Prepare);
                    p
                })
                .and_then(|p| match p {
                    backend::Preparer::Process(cmd) => {
                        backend::spawn(Job::Prepare, cmd, tx.clone(), 0).map(|_running| false)
                    }
                    backend::Preparer::InProcess(options) => {
                        backend::prepare_in_process(&options, &log).map(|_| true)
                    }
                });
            match result {
                // A process sends its own Exit when it ends.
                Ok(false) => {}
                Ok(true) => {
                    let _ = tx.send(Msg::Exit(Job::Prepare, Ok(()), 0));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Exit(Job::Prepare, Err(e), 0));
                }
            }
        });
        self.preparing = true;
        self.prepare_started = Some(Instant::now());
        self.download_seen = None;
        true
    }

    /// Whether `tag` is still installed. The window reads the list once and a player may delete
    /// `versions` while it is open: then the list is read again, the selection moves as after a
    /// removal, and Home says so with Reinstall, never the deleted folder's OS error.
    fn version_still_installed(&mut self, tag: &str) -> bool {
        let Some((gone, installed)) = backend::gone(&[tag]) else {
            return true;
        };
        self.installed = installed;
        self.settings.selected =
            selection_after_removal(&self.installed, Settings::load().selected);
        self.play_when_prepared = None;
        self.prepare_error = Some(backend::version_gone(&self.version_name(&gone)));
        self.prepare_fix = Some(PrepareFix::Reinstall(gone));
        false
    }

    /// Reinstall from the notice of a version that is gone: unless it is back (another launcher or
    /// the command line was only replacing it), then the list is read again and nothing else is
    /// done.
    fn reinstall(&mut self, release: &Release) {
        match backend::installed_again(&release.tag) {
            Some(installed) => {
                self.installed = installed;
                self.settings.selected =
                    selection_after_removal(&self.installed, Settings::load().selected);
                // Back already: the gone notice and its fix no longer say anything true.
                self.prepare_error = None;
                self.prepare_fix = None;
            }
            None => self.install(release),
        }
    }

    /// The release that installs `tag` again, when the loaded list still offers it.
    fn release_to_install(&self, tag: &str) -> Option<Release> {
        match &self.releases {
            Load::Ready(releases) => releases.iter().find(|r| r.tag == tag).cloned(),
            _ => None,
        }
    }

    /// The release's name for `tag` when the list has it, else the tag itself.
    fn version_name(&self, tag: &str) -> String {
        match &self.releases {
            Load::Ready(releases) => releases
                .iter()
                .find(|r| r.tag == tag)
                .map_or_else(|| tag.to_string(), |r| r.name.clone()),
            _ => tag.to_string(),
        }
    }

    fn play(&mut self) {
        let java = self
            .selected_instance()
            .filter(|i| i.java.is_some())
            .cloned();
        if let Some(instance) = java {
            // Mojang's game: no Horizon version or preparation, only no game already running.
            // It joins a server; a friend's code and opening a world are Horizon's.
            self.joining = None;
            let server = self
                .quick_play
                .take()
                .filter(|(flag, _)| *flag == "--server")
                .map(|(_, ip)| ip);
            if self.client.is_some() || self.starting_client.is_some() {
                return;
            }
            self.starting_pack = None;
            self.start_java(instance, server);
            return;
        }
        let Some(tag) = self.selected().cloned() else {
            return;
        };
        if !self.version_still_installed(&tag) || !self.can_start(&tag) {
            return;
        }
        self.starting_pack = None;
        let starting = self.selected_instance().map(|i| i.id.clone());
        self.start_client(tag, starting);
    }

    /// Starts a Java instance's Minecraft, joining `server` if given: its files and Java first
    /// (downloaded the first time, their lines in the log), then `drain` starts the game when
    /// the command arrives.
    fn start_java(&mut self, instance: instances::Instance, server: Option<String>) {
        self.client_error = None;
        self.crash = None;
        self.prepare_log.clear();
        self.client_started =
            Some(std::time::SystemTime::now() - std::time::Duration::from_secs(2));
        self.starting_client = Some((instance.id.clone(), None));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let log = |line: String| {
                let _ = tx.send(Msg::Line(Job::Client, line));
            };
            let cmd = backend::java_game(&instance, server.as_deref(), &log).map(|mut cmd| {
                let vars = instance.vars(cmd.get_program());
                cmd.envs(vars.iter().map(|(k, v)| (k, v)));
                (horizon_launcher::launch::wrap(cmd, &instance.launch), vars)
            });
            let _ = tx.send(Msg::JavaGame(instance.id, instance.home, cmd));
        });
    }

    /// Whether Play is busy: a preparation runs, or a game runs or starts. Home's Play and the
    /// instance cards' Play both gate on this.
    pub(crate) fn play_busy(&self) -> bool {
        self.preparing || self.client.is_some() || self.starting_client.is_some()
    }

    /// Whether `tag` can start now ([`starts_now`]): prepared, no preparation under way, no game
    /// running or starting.
    pub(crate) fn can_start(&self, tag: &str) -> bool {
        let running = self.client.is_some() || self.starting_client.is_some();
        starts_now(backend::is_prepared(tag), self.preparing, running)
    }

    /// Whether the selected instance's version can start now, from a shortcut (a server's Join,
    /// a world's Play, a friend's code): Horizon's only, never a Java instance.
    pub(crate) fn can_start_selected(&self) -> bool {
        self.selected_instance().is_none_or(|i| i.java.is_none())
            && self.selected().is_some_and(|tag| self.can_start(tag))
    }

    /// Whether a server's Join starts the selected instance now: a Java instance too, as Play
    /// would (no game running or starting).
    pub(crate) fn can_join_selected(&self) -> bool {
        match self.selected_instance() {
            Some(i) if i.java.is_some() => self.client.is_none() && self.starting_client.is_none(),
            _ => self.can_start_selected(),
        }
    }

    /// Starts the game: the session first (a network round trip when the token needs
    /// renewing), then `drain` starts the process when it arrives.
    fn start_client(&mut self, tag: String, starting_instance: Option<String>) {
        if !self.version_still_installed(&tag) {
            self.starting_pack = None;
            self.joining = None;
            self.quick_play = None;
            return;
        }
        self.client_error = None;
        self.crash = None;
        self.prepare_log.clear();
        // A little earlier than the spawn: file times can be coarse.
        self.client_started =
            Some(std::time::SystemTime::now() - std::time::Duration::from_secs(2));
        // What the resources lack (built-in packs, panorama, sounds) and the session (a network
        // round trip when the token needs renewing) come first; `drain` starts the game when the
        // session arrives.
        self.starting_client = Some((tag.clone(), starting_instance));
        self.play_pressed = Some(Instant::now());
        let tx = self.tx.clone();
        let offline_without_owner = self.settings.dev_offline;
        std::thread::spawn(move || {
            backend::complete_assets(&tag);
            let session = account::session_for_game(&backend::game_home(), offline_without_owner);
            let _ = tx.send(Msg::Session(session));
        });
    }

    fn load_profile_heads(&mut self) {
        let resources = self
            .selected()
            .or_else(|| self.installed.first())
            .map(|tag| backend::resources(tag))
            .unwrap_or_default();
        self.profile_heads
            .request(&self.accounts.accounts, resources, &self.tx);
    }

    fn begin_auth_job(&mut self, uuid: &str) -> Option<u64> {
        if self.auth_busy.contains_key(uuid) {
            return None;
        }
        self.auth_next += 1;
        self.auth_busy.insert(uuid.into(), self.auth_next);
        self.auth_progress
            .insert(uuid.into(), account::session::Phase::Queued);
        Some(self.auth_next)
    }

    /// Only workers read the keychain or contact authentication services. Cached public status
    /// keeps drawing independent of keychain prompts, network timeouts and refresh operations.
    fn load_auth_statuses(&mut self, renew_due: bool) {
        self.auth_checked = Some(Instant::now());
        for account in self.accounts.accounts.clone() {
            let Some(generation) = self.begin_auth_job(&account.uuid) else {
                continue;
            };
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let progress = |phase| {
                    let _ = tx.send(Msg::AccountProgress(
                        account.uuid.clone(),
                        generation,
                        phase,
                    ));
                };
                progress(account::session::Phase::Keychain);
                let store = account::store();
                let mut status =
                    account::session::status_with_progress(store, &account.uuid, &progress);
                if renew_due && status.state == account::session::State::NeedsRefresh {
                    if let Ok(renewed) =
                        account::session::refresh_with_progress(&account.uuid, &progress)
                    {
                        status = renewed;
                    }
                }
                let _ = tx.send(Msg::AccountStatus(account.uuid, generation, status));
            });
        }
    }

    fn refresh_account(&mut self, uuid: String) {
        let Some(generation) = self.begin_auth_job(&uuid) else {
            return;
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = |phase| {
                let _ = tx.send(Msg::AccountProgress(uuid.clone(), generation, phase));
            };
            progress(account::session::Phase::Keychain);
            if let Ok(status) = account::session::refresh_with_progress(&uuid, &progress) {
                let _ = tx.send(Msg::AccountStatus(uuid, generation, status));
            } else {
                // It may have been removed through the CLI while this window was open.
                let _ = tx.send(Msg::AccountRemoved(
                    uuid,
                    generation,
                    Ok(Accounts::load().has_owner(account::store())),
                ));
            }
        });
    }

    /// Generic Add account and targeted re-sign-in share the launcher-owned device-code flow.
    fn start_sign_in(&mut self) {
        self.begin_sign_in(None);
    }

    fn re_sign_in(&mut self, uuid: &str) {
        if let Some(account) = self.accounts.find(uuid).cloned() {
            self.begin_sign_in(Some(account));
        }
    }

    fn begin_sign_in(&mut self, target: Option<account::Account>) {
        self.cancel_sign_in();
        self.sign_in = Some(match &target {
            Some(account) => SignIn::start_for(account.clone()),
            None => SignIn::start(),
        });
        self.sign_in_target = target;
        self.sign_in_state = Some(SignInState::Starting);
    }

    fn cancel_sign_in(&mut self) {
        if let Some(old) = self.sign_in.take() {
            old.cancel();
        }
        self.sign_in_state = None;
        self.sign_in_target = None;
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = paths.await {
                if let Some(path) = paths.pop() {
                    let _ = this.update(cx, |this, cx| {
                        let previous = this.settings.minecraft_dir.clone();
                        this.settings.minecraft_dir = Some(path);
                        this.minecraft_folder_save_error =
                            this.settings.save().err().map(|e| e.to_string());
                        if this.minecraft_folder_save_error.is_some() {
                            this.settings.minecraft_dir = previous;
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

// ----- Building blocks ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
}

/// The element under the pointer and the one it just left, with when that happened. Hover
/// backgrounds ease in and out from these rather than snapping.
struct HoverState {
    on: Option<(SharedString, Instant)>,
    off: Option<(SharedString, Instant)>,
}

static HOVER: Mutex<HoverState> = Mutex::new(HoverState {
    on: None,
    off: None,
});

fn track_hover(el: Stateful<Div>, id: SharedString) -> Stateful<Div> {
    el.on_hover(move |hovered, window, _| {
        let mut state = HOVER.lock().unwrap();
        let is_on = state.on.as_ref().is_some_and(|(h, _)| *h == id);
        if *hovered && !is_on {
            state.off = state.on.take();
            state.on = Some((id.clone(), Instant::now()));
        } else if !*hovered && is_on {
            state.off = Some((id.clone(), Instant::now()));
            state.on = None;
        }
        window.refresh();
    })
}

/// A layer under an element's content that fades `color` in while it is hovered. `bleed` lets
/// it reach past the element on the left and right, as the hover plate of a list row does.
fn hover_layer(id: &SharedString, color: Hsla, radius: f32, bleed: f32) -> AnyElement {
    let layer = || {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-bleed))
            .right(px(-bleed))
            .rounded(px(radius))
    };
    hover_fade(id, layer, move |d, a| d.bg(color.opacity(color.a * a)))
}

/// The `layer` made while the element `id` (see [`track_hover`]) is hovered, eased in and out:
/// `paint` draws it at a strength from 0 (not shown) to 1. An element not hovered draws nothing,
/// so a long list costs no layers.
fn hover_fade(
    id: &SharedString,
    layer: impl FnOnce() -> Div,
    paint: impl Fn(Div, f32) -> Div + 'static,
) -> AnyElement {
    let state = HOVER.lock().unwrap();
    // Each transition gets its own animation id, from when it started, so it plays once.
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    let key = |dir: &str, at: Instant| {
        ElementId::named_usize(format!("{id}-{dir}"), (at - start).as_micros() as usize)
    };
    let ease = || Animation::new(theme::QUICK).with_easing(ease_out_quint());
    if let Some((_, at)) = state.on.as_ref().filter(|(h, _)| h == id) {
        let shown = layer();
        return match reduce_motion() {
            true => shown.into_any_element(),
            false => shown
                .with_animation(key("in", *at), ease(), paint)
                .into_any_element(),
        };
    }
    if let Some((_, at)) = state
        .off
        .as_ref()
        .filter(|(h, at)| h == id && at.elapsed() < theme::QUICK && !reduce_motion())
    {
        return layer()
            .with_animation(key("out", *at), ease(), move |d, t| paint(d, 1. - t))
            .into_any_element();
    }
    // Not hovered: nothing to draw (out of the flow, so it takes no gap either).
    div().absolute().into_any_element()
}

/// Text set in one step of the type scale: headings (heading, title, display) in the pixel face.
fn text(step: theme::Step) -> Div {
    let d = div()
        .text_size(px(theme::step_px(step)))
        .line_height(px(theme::step_line_px(step)));
    let d = if step.mono {
        d.font_family(theme::MONO)
    } else if step.px >= theme::HEADING.px {
        // Only the heading step snaps its glyphs (20 to 24 px in a 26 px line box set above from
        // the unsnapped size). TITLE (28, 29 px box) and DISPLAY (44, 46 px box) would grow
        // past their boxes, so they keep their scaled size.
        let d = d.font_family(theme::PIXEL);
        if step.px == theme::HEADING.px {
            d.text_size(px(theme::pixel_px(theme::step_px(step))))
        } else {
            d
        }
    } else {
        d
    };
    if step.weight >= 500 {
        d.font_weight(FontWeight::MEDIUM)
    } else {
        d
    }
}

/// A release's tag as a title: mono, so its digits read at a glance.
fn version_tag(tag: &str) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(px(theme::chrome(22.)))
        .line_height(px(theme::chrome(28.)))
        .font_weight(FontWeight::MEDIUM)
        .child(
            horizon_launcher::nightly::label(tag)
                .or_else(|| build_import::label(tag))
                .unwrap_or_else(|| tag.trim_start_matches('v').to_string()),
        )
}

/// GoatTech's summit mark; its counter-free cut stays clear below 48 logical pixels.
fn mark(size: f32, t: &Theme) -> Div {
    let name = if size < 48. {
        "goattech"
    } else {
        "goattech-full"
    };
    div()
        .flex_none()
        .size(px(size))
        .child(blocks::icon(name, size, t.ink))
}

/// The last thing the player did was press Tab: focused controls show a ring (a click focuses them
/// too, without one).
static KEYBOARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The page's scroll handle while the page itself holds the keyboard (not while a dialog
    /// or the consent question does).
    static PAGE_SCROLL: std::cell::RefCell<Option<gpui::ScrollHandle>> =
        const { std::cell::RefCell::new(None) };
    /// The control the keyboard last took into focus: a control is brought into view once, when
    /// the focus arrives, so scrolling with the wheel afterwards stays where the player put it.
    static LAST_FOCUS: std::cell::RefCell<Option<(FocusHandle, u8)>> =
        const { std::cell::RefCell::new(None) };
}

/// Scrolls the page just far enough that a control the keyboard focused is fully in view.
fn scroll_into_view(b: gpui::Bounds<Pixels>, window: &mut Window) {
    let Some(handle) = PAGE_SCROLL.with(|h| h.borrow().clone()) else {
        return;
    };
    let view = handle.bounds();
    if view.size.height <= px(0.) {
        return;
    }
    // Only what sits in the page: the sidebar and other controls outside it move nothing.
    let mid = b.center().x;
    if mid < view.left() || mid > view.right() {
        return;
    }
    let margin = px(16.);
    let mut dy = px(0.);
    if b.bottom() > view.bottom() {
        dy = view.bottom() - b.bottom() - margin;
    }
    if b.origin.y + dy < view.origin.y {
        dy = view.origin.y - b.origin.y + margin;
    }
    if dy != px(0.) {
        let mut o = handle.offset();
        let y = (o.y + dy).min(px(0.)).max(-handle.max_offset().y);
        if y != o.y {
            o.y = y;
            handle.set_offset(o);
            window.refresh();
        }
    }
}

/// Makes a control reachable with Tab, pressed with Enter or Space, with a ring when the keyboard
/// put it in focus.
fn keyboard(mut el: Stateful<Div>, t: &Theme) -> Stateful<Div> {
    let own = el
        .interactivity()
        .element_id
        .clone()
        .and_then(|id| CONTROL_HANDLES.with(|c| c.borrow_mut().handle_for(id)));
    keyboard_with(el, t, own)
}

/// `keyboard()` for a control that already owns a focus handle (it is tracked, and its arrival
/// is watched, through that one).
fn keyboard_with(el: Stateful<Div>, t: &Theme, own: Option<FocusHandle>) -> Stateful<Div> {
    let (ring, gap) = (t.accent, t.page);
    // A ring with a gap of page colour, so it shows around filled buttons too. GPUI draws nothing
    // for a shadow without blur: half a pixel keeps it crisp.
    let shadow = |color, spread: f32| gpui::BoxShadow {
        color,
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.5),
        spread_radius: px(spread),
        inset: false,
    };
    // The control's own focus handle (one per element id, from a pool made while the window is
    // drawn): a handle has no bounds, so the control reports its own drawn position when it is
    // the one the keyboard just moved to, and the page scrolls to it if it is out of view.
    let el = match &own {
        Some(h) => el.track_focus(h),
        None => el,
    };
    el.child(
        gpui::canvas(
            move |bounds, window, _| {
                let Some(h) = own.as_ref() else {
                    return;
                };
                if !h.is_focused(window) || !KEYBOARD.load(Ordering::Relaxed) {
                    return;
                }
                // A few frames from the arrival of the focus, so the control's position has
                // settled; after that the page is the player's again (the wheel stays).
                let tries = LAST_FOCUS.with(|l| {
                    let mut l = l.borrow_mut();
                    match &mut *l {
                        Some((last, n)) if last == h => {
                            *n = n.saturating_sub(1);
                            *n
                        }
                        slot => {
                            *slot = Some((h.clone(), 4));
                            4
                        }
                    }
                });
                if tries > 0 {
                    scroll_into_view(bounds, window);
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full(),
    )
    .tab_index(0)
    .focus(move |s| {
        if KEYBOARD.load(Ordering::Relaxed) {
            s.shadow(vec![shadow(ring, 4.), shadow(gap, 1.5)])
        } else {
            s
        }
    })
}

/// Element id to pool slot, with reclaim: a slot goes back to the pool once its id was not
/// drawn for two renders in a row (and does not hold the focus), so ids that come and go (lists,
/// pickers) never use the pool up.
///
/// Capacity: `size` slots must cover the ids drawn in the current render, plus those drawn in the
/// previous render (they are freed only at the start of the render after), plus the focused one.
/// Past that, a new id gets no slot and its control simply has no reveal (Tab still reaches it).
#[derive(Default)]
struct IdSlots {
    by_id: HashMap<gpui::ElementId, (usize, u64, u64)>,
    free: Vec<usize>,
    size: usize,
    generation: u64,
    drawn: u64,
}

impl IdSlots {
    fn new(size: usize) -> Self {
        Self {
            free: (0..size).rev().collect(),
            size,
            ..Self::default()
        }
    }

    /// Start of a render: age the ids, free the ones unseen for two renders unless `keep`.
    fn begin(&mut self, keep: impl Fn(usize) -> bool) {
        self.generation += 1;
        let g = self.generation;
        let stale: Vec<_> = self
            .by_id
            .iter()
            .filter(|(_, (slot, seen, _))| seen + 1 < g && !keep(*slot))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            if let Some((slot, _, _)) = self.by_id.remove(&id) {
                self.free.push(slot);
            }
        }
        self.drawn = 0;
    }

    /// The slot for `id` in this render. An id drawn twice in one render gets one slot for its
    /// first control only (a handle shared by two controls would ring both).
    fn slot_for(&mut self, id: gpui::ElementId) -> Option<usize> {
        let g = self.generation;
        if let Some((slot, seen, at)) = self.by_id.get_mut(&id) {
            if *seen == g && *at != 0 {
                return None;
            }
            *seen = g;
            *at = 1;
            return Some(*slot);
        }
        let slot = self.free.pop()?;
        self.by_id.insert(id, (slot, g, 1));
        Some(slot)
    }

    /// Read a drawn slot without registering a second control or reviving an old one.
    fn registered(&self, id: &gpui::ElementId) -> Option<usize> {
        self.by_id
            .get(id)
            .filter(|(_, seen, _)| seen + 1 >= self.generation)
            .map(|(slot, _, _)| *slot)
    }

    fn len(&self) -> usize {
        self.size
    }
}

/// Focus handles for `keyboard()` controls, one per element id, taken from a pool the window
/// fills while it draws (a control is built without access to the app). The pool belongs to one
/// window; a new window starts a new pool. The pool and the arrival state are thread-local and
/// hold one window's handles at a time: they assume the launcher draws a single current window.
#[derive(Default)]
struct ControlHandles {
    pool: Vec<FocusHandle>,
    slots: IdSlots,
    window: Option<gpui::WindowId>,
}

impl ControlHandles {
    const POOL: usize = 384;

    fn fill(&mut self, window: &Window, cx: &mut Context<Launcher>) {
        let id = window.window_handle().window_id();
        if self.window != Some(id) {
            *self = Self::default();
            self.window = Some(id);
            LAST_FOCUS.with(|l| *l.borrow_mut() = None);
        }
        while self.pool.len() < Self::POOL {
            self.pool
                .push(cx.focus_handle().tab_index(0).tab_stop(true));
        }
        if self.slots.len() == 0 {
            self.slots = IdSlots::new(Self::POOL);
        }
        let pool = &self.pool;
        self.slots
            .begin(|slot| pool.get(slot).is_some_and(|h| h.is_focused(window)));
        // The focus left the control the page was revealing: the next arrival reveals again.
        LAST_FOCUS.with(|l| {
            let mut l = l.borrow_mut();
            if l.as_ref().is_some_and(|(h, _)| !h.is_focused(window)) {
                *l = None;
            }
        });
    }

    fn handle_for(&mut self, id: gpui::ElementId) -> Option<FocusHandle> {
        let slot = self.slots.slot_for(id)?;
        self.pool.get(slot).cloned()
    }

    fn registered(&self, id: gpui::ElementId) -> Option<FocusHandle> {
        let slot = self.slots.registered(&id)?;
        self.pool.get(slot).cloned()
    }
}

thread_local! {
    static CONTROL_HANDLES: std::cell::RefCell<ControlHandles> =
        std::cell::RefCell::new(ControlHandles::default());
}

/// The consent question's focusable controls, in the order Tab walks them. The framework's tab
/// groups order stops but never contain them, so while the question asks, the window's own Tab
/// handling cycles exactly these handles and the launcher behind keeps the keyboard out.
struct ConsentKeys {
    /// The question's own surface, focused while it opens and after any blur.
    container: FocusHandle,
    basic: FocusHandle,
    perf: FocusHandle,
    crashes: FocusHandle,
    bugs: FocusHandle,
    benchmarks: FocusHandle,
    details: FocusHandle,
    keep_off: FocusHandle,
    save: FocusHandle,
}

impl ConsentKeys {
    fn new(cx: &mut Context<Launcher>) -> Self {
        Self {
            container: cx.focus_handle(),
            basic: cx.focus_handle(),
            perf: cx.focus_handle(),
            crashes: cx.focus_handle(),
            bugs: cx.focus_handle(),
            benchmarks: cx.focus_handle(),
            details: cx.focus_handle(),
            keep_off: cx.focus_handle(),
            save: cx.focus_handle(),
        }
    }

    fn for_kind(&self, kind: horizon_telemetry::Kind) -> &FocusHandle {
        match kind {
            horizon_telemetry::Kind::Perf => &self.perf,
            horizon_telemetry::Kind::Crash => &self.crashes,
            horizon_telemetry::Kind::Bug => &self.bugs,
            horizon_telemetry::Kind::Benchmark => &self.benchmarks,
        }
    }

    fn order(&self) -> [&FocusHandle; 8] {
        [
            &self.basic,
            &self.perf,
            &self.crashes,
            &self.bugs,
            &self.benchmarks,
            &self.details,
            &self.keep_off,
            &self.save,
        ]
    }

    /// The consent body child to reveal when this control takes the keyboard, if it is one
    /// of the scrolling rows; the footer buttons live outside the scroll and need none.
    fn ask_child(&self, f: &FocusHandle) -> Option<usize> {
        if *f == self.basic {
            Some(collection::ASK_CHILD_BASIC)
        } else if *f == self.perf {
            Some(collection::ASK_CHILD_BASIC + 1)
        } else if *f == self.crashes {
            Some(collection::ASK_CHILD_BASIC + 2)
        } else if *f == self.bugs {
            Some(collection::ASK_CHILD_BASIC + 3)
        } else if *f == self.benchmarks {
            Some(collection::ASK_CHILD_BASIC + 4)
        } else if *f == self.details {
            Some(collection::ASK_CHILD_DETAILS)
        } else {
            None
        }
    }

    fn contains(&self, f: &FocusHandle) -> bool {
        *f == self.container || self.order().contains(&f)
    }

    /// One step along the question's own controls, wrapping at both ends; from anywhere else
    /// (a click, a blur) the first step lands on a known end instead of wherever the global
    /// tab order would wander.
    fn cycle(&self, back: bool, window: &mut Window, cx: &mut App) {
        let order = self.order();
        let cur = window
            .focused(cx)
            .and_then(|f| order.iter().position(|h| **h == f));
        let next = match cur {
            Some(i) if back => (i + order.len() - 1) % order.len(),
            Some(i) => (i + 1) % order.len(),
            None if back => order.len() - 1,
            None => 0,
        };
        window.focus(order[next], cx);
    }
}

/// An open dialog's keyboard containment, generalized from [`ConsentKeys`]: while one is
/// up, Tab cycles exactly these controls (both directions, wrapping), and - once the
/// keyboard is in use - focus that lands anywhere else comes back on the next render.
/// Unlike the question, a mouse click outside is left alone (no keyboard, no containment).
/// Controls without a handle of their own (segments, steppers, copy rows) stay mouse-only,
/// as before; what changes is that Tab can no longer leave the dialog.
struct ModalKeys {
    /// The dialog's controls in tab order.
    order: Vec<FocusHandle>,
}

impl ModalKeys {
    fn contains(&self, f: &FocusHandle) -> bool {
        self.order.iter().any(|h| h == f)
    }

    /// One step along the dialog's controls, wrapping at both ends; from anywhere else
    /// (a click on an unregistered control) the first step lands on a known end.
    fn cycle(&self, back: bool, window: &mut Window, cx: &mut App) {
        if self.order.is_empty() {
            return;
        }
        let cur = window
            .focused(cx)
            .and_then(|f| self.order.iter().position(|h| *h == f));
        let next = match cur {
            Some(i) if back => (i + self.order.len() - 1) % self.order.len(),
            Some(i) => (i + 1) % self.order.len(),
            None if back => self.order.len() - 1,
            None => 0,
        };
        window.focus(&self.order[next], cx);
    }
}

/// A button: a block with a light bevel on top and a darker lip below, its label in the pixel
/// face. Primary (the one main action) is the accent face; Secondary a raised block; Ghost only
/// its label until the pointer is over it.
fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    kind: Kind,
    t: &Theme,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let label: SharedString = label.into();
    let label = SharedString::from(tr(&label).to_string());
    let t = *t;
    let hover = match kind {
        Kind::Primary => t.on_face.opacity(0.10),
        Kind::Secondary => t.bevel.opacity(if t.dark { 0.10 } else { 0.35 }),
        Kind::Ghost => t.raised,
    };
    let base = div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(theme::control()))
        .px(px(theme::chrome(14.)))
        .font_family(theme::PIXEL)
        .text_size(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(hover_layer(&id, hover, 0., 0.));
    let base = match kind {
        Kind::Primary => base
            .border_2()
            .border_color(t.outline)
            .children(blocks::edges(t.face_bevel, t.face_lip, theme::LIP))
            .bg(t.face)
            .text_color(t.on_face),
        Kind::Secondary => base
            .border_2()
            .border_color(t.outline)
            .children(blocks::edges(t.button_bevel, t.lip, theme::LIP))
            .bg(t.button)
            .text_color(t.ink),
        Kind::Ghost => base.text_color(t.muted).hover(move |s| s.text_color(t.ink)),
    };
    // The label sits on the block's face, above its lip; pressing pushes it down.
    let base = base.child(
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .pb(px(if kind == Kind::Ghost { 0. } else { 2. }))
            .child(label),
    );
    keyboard(track_hover(base, id), &t).active(|s| s.opacity(theme::PRESSED).top(px(1.)))
}

/// A button label for scaled pages. Home retains the original `button` label.
fn scaled_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    kind: Kind,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, kind, t).text_size(px(theme::chrome(16.)))
}

/// Copies to the clipboard, or into `HORIZON_LAUNCHER_CLIPBOARD` when a test run sets it
/// (`horizon_launcher::desktop_seams`).
fn copy_to_clipboard(cx: &mut App, item: gpui::ClipboardItem) {
    if let Some(file) = horizon_launcher::desktop_seams::clipboard_file() {
        let bytes = match item.entries().first() {
            Some(gpui::ClipboardEntry::Image(image)) => image.bytes.clone(),
            _ => item.text().unwrap_or_default().into_bytes(),
        };
        if let Err(e) = std::fs::write(&file, bytes) {
            eprintln!("{}: {e}", file.display());
        }
        return;
    }
    cx.write_to_clipboard(item.clone());
    #[cfg(target_os = "linux")]
    if let Some(text) = item.text() {
        sync_system_clipboard(text);
    }
}

/// GPUI's Wayland clipboard sends the last key press's serial, which a compositor ignores
/// after a mouse click: hand the text to the desktop's own tool too, the first one present
/// for this session (`wl-copy` on Wayland, `xclip` or `xsel` on X11).
#[cfg(target_os = "linux")]
fn sync_system_clipboard(text: String) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    const TOOLS: [(&str, &str, &[&str]); 3] = [
        ("WAYLAND_DISPLAY", "wl-copy", &[]),
        ("DISPLAY", "xclip", &["-selection", "clipboard"]),
        ("DISPLAY", "xsel", &["--clipboard", "--input"]),
    ];
    if text.is_empty() {
        return;
    }
    // Off the UI thread: a tool can take its time.
    std::thread::spawn(move || {
        for (session, tool, args) in TOOLS {
            if std::env::var_os(session).is_none() {
                continue;
            }
            let Ok(mut child) = Command::new(tool)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|status| status.success()) {
                return;
            }
        }
    });
}

/// The switch's size, logical pixels: the track (border included), the square knob, and the knob's
/// travel (track inside the 2px border, less the knob and a 2px margin each side).
const SWITCH_W: f32 = 56.;
const SWITCH_H: f32 = 30.;
const SWITCH_KNOB: f32 = 22.;

/// An on/off switch: a square knob sliding in a sunk track that turns violet when on.
fn switch(id: impl Into<SharedString>, on: bool, t: &Theme) -> Stateful<Div> {
    switch_at_scale(id, on, t, 1.)
}

/// A switch on scaled pages; Home callers retain the original geometry.
fn scaled_switch(id: impl Into<SharedString>, on: bool, t: &Theme) -> Stateful<Div> {
    switch_at_scale(id, on, t, theme::ui_scale_current())
}

fn switch_geometry(scale: f32) -> (f32, f32, f32, f32, f32) {
    let width = SWITCH_W * scale;
    let height = SWITCH_H * scale;
    let knob_side = SWITCH_KNOB * scale;
    // Borders stay 2px; the remaining inset and travel grow inside them.
    let inset = (height - 4. - knob_side) / 2.;
    let travel = width - 4. - knob_side - 2. * inset;
    (width, height, knob_side, inset, travel)
}

fn switch_at_scale(id: impl Into<SharedString>, on: bool, t: &Theme, scale: f32) -> Stateful<Div> {
    let (width, height, knob_side, inset, travel) = switch_geometry(scale);
    let t = *t;
    let id: SharedString = id.into();
    let face = if on { t.on_face } else { t.muted };
    let knob = div()
        .absolute()
        .top(px(inset))
        .size(px(knob_side))
        .bg(face)
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(px(2.))
                .bg(if on { t.face_lip } else { t.lip }),
        );
    // The knob slides where the switch flips, and holds still under Reduce motion.
    let knob = match reduce_motion() {
        true => knob
            .left(px(if on { inset + travel } else { inset }))
            .into_any_element(),
        false => knob
            .with_animation(
                ElementId::named_usize(id.clone(), on as usize),
                Animation::new(theme::MOVE).with_easing(ease_out_quint()),
                move |d, p| {
                    d.left(px(if on {
                        inset + travel * p
                    } else {
                        inset + travel * (1. - p)
                    }))
                },
            )
            .into_any_element(),
    };
    keyboard(div().id(id.clone()), &t)
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .border_2()
        .border_color(t.outline)
        .cursor_pointer()
        .bg(if on { t.face } else { t.well })
        .child(knob)
}

/// A section's title inside a page: a pixel icon in the accent and the name in the pixel face.
fn section_title(label: &'static str, icon: &'static str, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::chrome(10.)))
        .child(blocks::chrome_icon(icon, 20., t.accent))
        .child(
            blocks::pixel(theme::chrome(18.), FontWeight::SEMIBOLD)
                .text_color(t.ink)
                .child(tr(label)),
        )
}

/// A segmented control: a sunk track, the chosen segment a raised block.
fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    t: &Theme,
    on_pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let t = *t;
    div()
        .id(id)
        .flex()
        .flex_none()
        .p(px(theme::chrome(2.)))
        .gap(px(theme::chrome(2.)))
        .border_2()
        .border_color(t.outline)
        .bg(t.well)
        .children(options.iter().map(|&(value, label)| {
            let active = current == value;
            let pick = on_pick.clone();
            keyboard(div().id(SharedString::from(format!("{id}-{label}"))), &t)
                .relative()
                .flex()
                .items_center()
                .h(px(theme::segment()))
                .px(px(theme::chrome(14.)))
                .pb(px(theme::chrome(2.)))
                .font_family(theme::PIXEL)
                .text_size(px(theme::chrome(14.)))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(t.button).text_color(t.ink).children(blocks::edges(
                        t.button_bevel,
                        t.lip,
                        3.,
                    ))
                })
                .when(!active, |d| {
                    d.text_color(t.muted).hover(move |s| s.text_color(t.ink))
                })
                .child(div().relative().child(tr(label)))
                .on_click(move |_: &ClickEvent, window, cx| pick(value, window, cx))
        }))
}

/// What the Play button does for the selected version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayPress {
    Play,
    /// Not prepared, for an account that owns the game: prepare it (from the player's install,
    /// else downloaded from Mojang for that account), then play, as the official launcher does.
    PrepareThenPlay,
    /// Not prepared and no owner (signing in comes first), or busy preparing or playing.
    Nothing,
}

/// Account state uses the same semantic colors as the launcher's other notices. Keep a
/// distinct icon and the full label so color is never the only way to recognize a state.
fn account_status_line(
    status: Option<&account::session::Status>,
    progress: Option<&str>,
    t: &Theme,
) -> Div {
    use account::session::State;
    let (icon, color, label) = if let Some(progress) = progress {
        ("clock", t.muted, progress)
    } else {
        let (icon, color) = match status.map(|s| s.state) {
            Some(State::Ready) => ("check", t.success),
            Some(State::NeedsRefresh | State::Retry) => ("reload", t.warn),
            Some(State::SignInRequired) => ("user", t.danger),
            Some(State::OwnershipRequired) => ("info-box", t.danger),
            None => ("info-box", t.muted),
        };
        (
            icon,
            color,
            status.map_or("sign-in not checked", |s| s.label()),
        )
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(color)
        .child(blocks::icon(icon, 14., color))
        .child(tr(label).to_owned())
}

/// Record each removal's outcome without changing another account's error or sign-in.
fn account_removal_result(
    errors: &mut HashMap<String, String>,
    uuid: &str,
    result: Result<bool, String>,
) -> Option<bool> {
    match result {
        Ok(owns) => {
            errors.remove(uuid);
            Some(owns)
        }
        Err(e) => {
            errors.insert(uuid.into(), e);
            None
        }
    }
}

/// Only a saved game name replaces the one shown; sign-in polling owns neither field.
fn game_name_result(
    name: &mut Option<String>,
    error: &mut Option<String>,
    result: Result<String, String>,
) {
    match result {
        Ok(saved) => {
            *name = Some(saved);
            *error = None;
        }
        Err(e) => *error = Some(e),
    }
}

/// Polling must handle each sign-in transition once. Replaying a completed sign-in
/// restarts every account's status worker and leaves the UI perpetually checking.
fn sign_in_change(shown: &mut Option<SignInState>, next: SignInState) -> Option<SignInState> {
    if shown.as_ref() == Some(&next) {
        return None;
    }
    *shown = Some(next.clone());
    Some(next)
}

/// `owner`: whether an account here owns the game, by the keychain (`Launcher::owner`).
fn play_press(prepared: bool, owner: Option<bool>, busy: bool) -> PlayPress {
    match (prepared, owner) {
        _ if busy => PlayPress::Nothing,
        (true, _) => PlayPress::Play,
        (false, Some(true)) => PlayPress::PrepareThenPlay,
        (false, _) => PlayPress::Nothing,
    }
}

/// Whether a shortcut that starts the game at once (a server's Join, a world's Play, a friend's
/// code, a pack's Play) starts it now: only when Play would play. Never while a preparation runs:
/// the game would open on half-written files.
fn starts_now(prepared: bool, preparing: bool, running: bool) -> bool {
    play_press(prepared, None, preparing || running) == PlayPress::Play
}

/// Whether a Play pressed before its version was prepared starts the game when the preparation
/// ends: the preparation succeeded, the files are there, and no game is running or starting by
/// then (a Java instance or a Join can start while a Horizon version prepares). A queued Play
/// that finds a game up is dropped, never a second game.
fn queued_play_starts(failed: bool, prepared: bool, running: bool) -> bool {
    !failed && prepared && !running
}

/// What Home says when a queued Play is dropped because a game is up.
const QUEUED_PLAY_CANCELED: &str =
    "The queued Play was canceled: a game is already running or starting.";

/// Whether a queued Play is dropped only because a game is up (a good preparation, so the
/// player is told; a failed one already says why).
fn queued_play_canceled(failed: bool, prepared: bool, running: bool) -> bool {
    !failed && prepared && running
}

/// What an instance card's Play does: None while busy, so the press changes nothing (not the
/// selection, not a queued Play, no second preparer); otherwise [`play_press`] for the card.
fn card_play_press(ready: bool, owner: Option<bool>, busy: bool) -> Option<PlayPress> {
    (!busy).then(|| play_press(ready, owner, false))
}

/// Whether Home's status word belongs to the selected instance: only the instance actually
/// started reads "running"/"starting"; any other selection keeps its own "launch" while the
/// global gate (`play_press`'s busy) still blocks a second start, and a Home with no selection
/// shows "launch" too - the word never belongs to an instance that did not start. `starting`
/// is `Launcher::starting_client`: the second element names the starting instance on the
/// Horizon path and decides the match there (the version tag is never compared - two instances
/// can share it, and an instance id, a name slug, can equal a tag); on the Java path the first
/// element already is the instance's id.
fn home_status_active(
    selected: Option<&str>,
    starting: Option<(&str, Option<&str>)>,
    running: Option<&str>,
) -> bool {
    let Some(selected) = selected else {
        return false;
    };
    let starting_hit = match starting {
        Some((_, Some(id))) => id == selected,
        Some((id, None)) => id == selected,
        None => false,
    };
    starting_hit || running == Some(selected)
}

/// Whether `tag` can start being deleted now: it is installed, no install is writing it, and it
/// is not already going. Another version deleting at the same time does not stop it.
fn removable(
    installed: &[String],
    installing: Option<&str>,
    removing: &[String],
    tag: &str,
) -> bool {
    installing != Some(tag)
        && installed.iter().any(|t| t == tag)
        && !removing.iter().any(|t| t == tag)
}

/// The selected version once one has been removed: the saved choice if it is still installed,
/// else the newest left.
fn selection_after_removal(installed: &[String], saved: Option<String>) -> Option<String> {
    saved
        .filter(|s| installed.contains(s))
        .or_else(|| installed.first().cloned())
}

/// What the error of the preparation of `tag` offers: the download from Mojang when the folders
/// lacked a library ([`backend::prepare_offers_mojang`]), for that version even if another is
/// selected by the time it is pressed.
fn prepare_fix_after(failed: bool, offers_mojang: bool, tag: Option<&str>) -> Option<PrepareFix> {
    tag.filter(|_| failed && offers_mojang)
        .map(|tag| PrepareFix::Mojang(tag.to_owned()))
}

/// What Home's Prepare notice says, and the action it offers. The selected instance's pinned
/// version that is missing (`pin`) comes first: Play refuses it, so an older error about another
/// version, with that version's action, would point the player the wrong way. Then the last
/// preparation's `error` with its `fix`; `gone` words the missing version.
fn prepare_notice_choice(
    pin: Option<&str>,
    error: Option<String>,
    fix: Option<PrepareFix>,
    gone: impl Fn(&str) -> String,
) -> Option<(String, Option<PrepareFix>)> {
    match (pin, error) {
        (Some(pin), _) => Some((gone(pin), Some(PrepareFix::Reinstall(pin.to_owned())))),
        (None, Some(error)) => Some((error, fix)),
        (None, None) => None,
    }
}

fn disabled(b: Stateful<Div>) -> Stateful<Div> {
    b.opacity(theme::DISABLED).cursor_default().tab_stop(false)
}

/// A page's title in the pixel face and one line on what it is for.
fn page_header(title: &str, description: &str, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            blocks::pixel(theme::page_title(), FontWeight::SEMIBOLD)
                .text_size(px(theme::pixel_px(theme::page_title())))
                .text_color(t.ink)
                .child(tr(title).to_string()),
        )
        .child(
            text(theme::UI)
                .max_w(px(520.))
                .text_color(t.muted)
                .child(tr(description).to_string()),
        )
}

/// A page header outside Home, with scaled spacing.
fn scaled_page_header(title: &str, description: &str, t: &Theme) -> Div {
    page_header(title, description, t).gap(px(theme::chrome(10.)))
}

/// One row of a list, as its own panel: a name in the pixel face with an optional detail under
/// it, then a value or a control on the right. Rows were numbered in the quiet look; `_n` keeps
/// the call sites as they are.
/// How an available update is named: a Nightly by its title ("Nightly 2026-10-28 · 0c02067"), a
/// release by its tag.
fn update_name(release: &Release) -> &str {
    match release.nightly {
        Some(_) => &release.name,
        None => &release.tag,
    }
}

fn index_row(
    _n: usize,
    name: impl IntoElement,
    detail: Option<AnyElement>,
    right: Option<AnyElement>,
    t: &Theme,
) -> Div {
    slot_row(None, name, detail, right, t)
}

/// A row with an icon slot (`blocks::slot`) on its left: a project in the Mods page's lists.
fn slot_row(
    slot: Option<Div>,
    name: impl IntoElement,
    detail: Option<AnyElement>,
    right: Option<AnyElement>,
    t: &Theme,
) -> Div {
    blocks::panel(t)
        .flex()
        .items_center()
        .gap(px(theme::chrome(16.)))
        .min_h(px(theme::row()))
        .mb(px(theme::chrome(8.)))
        .px(px(theme::chrome(16.)))
        .py(px(theme::chrome(12.)))
        .children(slot)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(theme::chrome(2.)))
                .child(
                    blocks::pixel(theme::chrome(16.), FontWeight::MEDIUM)
                        .text_color(t.ink)
                        .child(name),
                )
                .children(detail.map(|d| {
                    text(theme::CAPTION)
                        .text_color(t.muted)
                        .child(d)
                        .into_any_element()
                })),
        )
        .children(right)
}

/// A plate that stands apart from the page: notices, the console, the agents note.
fn plate(t: &Theme) -> Div {
    blocks::panel(t)
}

fn tab_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    shell::spaced_action(id, shell::Action::Raised, t).child(shell::label(tr(&label).to_string()))
}

/// Floating text with no background
fn quiet_note(text_: impl Into<SharedString>, t: &Theme) -> Div {
    plate(t)
        .px(px(12.))
        .py(px(8.))
        .child(text(theme::CAPTION).text_color(t.muted).child(text_.into()))
}

/// Something went wrong: a dot in the danger colour, then what happened.
fn notice(text_: String, t: &Theme) -> Div {
    notice_with_icon(text_, t, 20.)
}

fn notice_with_icon(text_: String, t: &Theme, icon_side: f32) -> Div {
    plate(t)
        .flex()
        .gap(px(12.))
        .p(px(16.))
        .text_size(px(theme::step_px(theme::UI)))
        .line_height(px(21.))
        .text_color(t.ink)
        .border_l(px(6.))
        .child(
            div()
                .absolute()
                .top(px(-2.))
                .bottom(px(-2.))
                .left(px(-6.))
                .w(px(6.))
                .bg(t.danger),
        )
        .child(blocks::icon("info-box", icon_side, t.danger))
        .child(div().flex_1().min_w_0().child(text_))
}

/// A notice on scaled pages. Home retains the original `notice` geometry.
fn scaled_notice(text_: String, t: &Theme) -> Div {
    notice_with_icon(text_, t, theme::chrome(20.))
        .gap(px(theme::chrome(12.)))
        .p(px(theme::chrome(16.)))
        .line_height(px(theme::chrome(21.)))
}

/// An empty state: a short sentence, and the one thing to do about it.
fn centered(text_: &str, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(16.))
        .py(px(48.))
        .child(text(theme::UI).text_color(t.muted).child(text_.to_string()))
}

/// An empty state outside Home, with scaled spacing.
fn scaled_centered(text_: &str, t: &Theme) -> Div {
    centered(text_, t)
        .gap(px(theme::chrome(16.)))
        .py(px(theme::chrome(48.)))
}

/// The name the game made up for a player without an account, once it has run.
fn offline_name() -> Option<String> {
    player_name(&std::fs::read_to_string(backend::game_home().join("horizon-player.txt")).ok()?)
}

/// The name in `horizon-player.txt`: the game writes `name:Player12345` (horizon-client's
/// offline_name.rs).
fn player_name(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("name:"))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
}

/// `1234` as `1,234`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A mono line in upper case: the status above a title, the footer's links.
fn micro(s: impl AsRef<str>) -> Div {
    text(theme::MICRO).child(s.as_ref().to_lowercase())
}

fn short(path: &std::path::Path) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.0} mb", bytes as f64 / 1_000_000.0)
}

// ----- Pages -------------------------------------------------------------------------------------

impl Launcher {
    /// The sidebar, from the top of the window (concept shell): the wordmark, the pages' nav,
    /// the instances and the player's servers, then the launcher's own update, the community
    /// links, the account card and its version.
    fn sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let n = t.night;
        self.load_packs();
        // The pages' nav under the wordmark (the concept shell has no top bar).
        // The slim icon rail: every page but Settings up top, Settings pinned at the foot.
        // Tighter gaps buy back the height the 56 px rail items (two-line labels) spend,
        // so the whole rail still fits the 960x600 minimum window without scrolling.
        let mut nav = div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(2.))
            .mt(px(4.));
        for (page, label, icon) in Page::ALL {
            if page == Page::Settings {
                continue;
            }
            nav = nav.child(
                shell::rail_item(
                    format!("nav-{label}"),
                    icon,
                    tr(label).to_string(),
                    self.page == page,
                    &t,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.go(page);
                    cx.notify();
                })),
            );
        }
        let link = |id: &'static str, icon: &'static str, label: &'static str, url: String| {
            let id = SharedString::from(id);
            track_hover(
                div()
                    .id(id.clone())
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .w(px(48.))
                    .py(px(4.))
                    .cursor_pointer()
                    .child(hover_layer(&id, shell::c(n.card_hi).opacity(0.5), 0., 0.))
                    .child(
                        div()
                            .relative()
                            .child(blocks::icon(icon, 16., shell::c(n.muted))),
                    )
                    .child(shell::text(theme::night::CAPTION, shell::c(n.muted)).child(label))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                id,
            )
        };
        let mut foot = div()
            .mt_auto()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .pt(px(8.));
        foot = foot.child(
            shell::rail_item(
                "nav-settings",
                "sliders",
                tr("settings").to_string(),
                self.page == Page::Settings,
                &t,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.go(Page::Settings);
                cx.notify();
            })),
        );
        let update = |line: String| {
            plate::plate(&n)
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .mb(px(6.))
                .child(
                    shell::text(theme::night::UI, shell::c(n.ink))
                        .relative()
                        .child(line),
                )
        };
        match &self.self_update {
            SelfUpdate::Downloading(version, f) => {
                foot = foot.child(
                    update(trf(
                        "launcher {version}  {percent}%",
                        &[
                            ("version", version),
                            ("percent", &format!("{:.0}", f * 100.)),
                        ],
                    ))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .child(progress_bar(Some((*f, *f)), &t)),
                    ),
                )
            }
            SelfUpdate::Ready(version) => {
                foot = foot.child(
                    update(trf(
                        "launcher updated to {version}",
                        &[("version", version)],
                    ))
                    .child(div().relative().flex().child(
                        button("restart", "restart", Kind::Primary, &t).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.self_update = SelfUpdate::Failed(backend::restart());
                                cx.notify();
                            },
                        )),
                    )),
                )
            }
            _ => {}
        }
        // No partner slot in the sidebar; the remaining footer links keep their layout.
        // No Discord server exists (Luke, 2026-11-03): the sidebar never shows a
        // Discord entry, whatever the remote links file carries.
        if !self.links.website.is_empty() {
            foot = foot.child(link("website", "globe", "site", self.links.website.clone()));
        }
        // Only a signed-in account says "Microsoft account"; otherwise an offline name, or the
        // one the game made up. A signed-in one shows its face (its UUID's default skin).
        let (name, how) = self.who_plays();
        let face = match self.accounts.player() {
            account::Player::Microsoft(_) => self.accounts.selected().map(|a| a.uuid.clone()),
            _ => None,
        };
        let picture = match face {
            Some(uuid) => self.head(&uuid, 28.).into_any_element(),
            None => div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .bg(plate::alpha(n.card_hi, n.card_hi_alpha))
                // A stroke makes the placeholder read as a frame: on the light look its fill is
                // close to the rail's own, and it showed as a stray white square.
                .border_1()
                .border_color(plate::alpha(n.stroke, n.stroke_alpha))
                .child(blocks::icon("user", 16., shell::c(n.muted)))
                .into_any_element(),
        };
        // The rail carries only the face; the name and its `how` are the menu's header.
        let (name, how) = (name, how);
        let _ = &how;
        let account = keyboard(
            div()
                .id("account")
                .relative()
                .flex_none()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .cursor_pointer()
                .child(div().relative().child(picture))
                .child(
                    shell::text(theme::night::CAPTION, shell::c(n.muted))
                        .max_w(px(64.))
                        .truncate()
                        .child(name.to_lowercase()),
                ),
            &t,
        )
        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
            if this.closed_by_this_press(event) {
                return;
            }
            this.account_menu = !this.account_menu;
            if this.account_menu {
                this.account_menu_top = false;
                // Who can play may have changed elsewhere since the window opened.
                this.accounts = Accounts::load();
            }
            cx.notify();
        }));
        let account = div()
            .relative()
            .child(account)
            .children(self.account_menu(false, cx));
        foot = foot.child(account);
        foot = foot.child(
            shell::text(theme::night::CAPTION, shell::c(n.muted))
                .id("launcher-version")
                .pt(px(2.))
                .child(backend::VERSION)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.version_clicked();
                    cx.notify();
                })),
        );
        // Custom title bars carry the mark and name already. The concept wordmark: the name in
        // the display face over a small "launcher".
        // The GoatTech mark: the pixel goat head glyph.
        let brand = (!titlebar::draws_brand(window)).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(theme::topbar()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(40.))
                        .child(blocks::icon("goattech", 30., shell::c(n.ink))),
                )
        });
        shell::sidebar_plate(&t)
            .id("sidebar")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(theme::sidebar()))
            .h_full()
            .px(px(6.))
            .pb(px(12.))
            .overflow_y_scroll()
            .children(brand)
            .child(nav)
            .child(foot)
    }

    /// Whether `event` is the press that just closed a menu from outside it (on the menu's
    /// own button): the button then leaves the menu closed instead of opening it again.
    fn closed_by_this_press(&mut self, event: &ClickEvent) -> bool {
        closed_by_press(self.menu_closed_at.take(), event)
    }

    /// Escape backs out of an armed inline confirm ("move it to the trash?" and its kin)
    /// on whichever page holds one. Whether any was armed.
    fn confirm_escape(&mut self) -> bool {
        disarm_all(&mut [
            &mut self.confirm_remove,
            &mut self.worlds.confirm_delete,
            &mut self.game_packs.confirm_remove,
            &mut self.world_packs.confirm_remove,
            &mut self.multiplayer.confirm_remove,
            &mut self.github.confirm_remove,
            &mut self.mods.confirm_remove,
            &mut self.instances.confirm_delete,
            &mut self.screenshots.confirm_delete,
            &mut self.collection.confirm_delete,
        ])
    }

    /// Escape closes home's floating chrome with no other keyboard exit: the account menu,
    /// the launch picker, then the ping notice, in that order.
    fn home_chrome_escape(&mut self) -> bool {
        if self.account_menu {
            self.account_menu = false;
            return true;
        }
        if self.picker_open {
            self.picker_open = false;
            return true;
        }
        if !self.settings.ping_notice_seen
            && horizon_telemetry::live_endpoint().is_some()
            && !self.collection.consent.needs_asking()
            && !self.asking_owner()
        {
            self.settings.ping_notice_seen = true;
            let _ = self.settings.save();
            return true;
        }
        false
    }

    // The version button, placed when the play header's row takes it.
    #[allow(dead_code)]
    fn picker(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        // "Nightly · ba6344a", a release's tag: the menu lists the full tags.
        let label = self.selected().map_or_else(
            || tr("no version").into(),
            |tag| {
                horizon_launcher::nightly::label(tag)
                    .or_else(|| build_import::label(tag))
                    .unwrap_or_else(|| tag.clone())
            },
        );
        // As tall as Play: "Version" over the tag, and a chevron.
        let n = t.night;
        let mut wrap = div().relative().child(
            keyboard(div().id("picker"), &t)
                .relative()
                .flex()
                .items_center()
                .gap(px(14.))
                .h(px(theme::play()))
                .pl(px(14.))
                .pr(px(12.))
                .rounded(px(theme::night::RADIUS_CONTROL))
                .bg(plate::alpha(n.card_hi, n.card_hi_alpha))
                .border_1()
                .border_color(plate::alpha(n.stroke, n.stroke_alpha))
                .cursor_pointer()
                .hover(move |s| s.border_color(plate::alpha(n.stroke, 3. * n.stroke_alpha)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            shell::text(theme::night::CAPTION, t.muted)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("version").to_string()),
                        )
                        .child(shell::text(theme::night::UI, t.ink).child(label)),
                )
                .child(blocks::chrome_icon("chevron-down", 20., t.muted))
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    if !this.closed_by_this_press(event) {
                        this.picker_open = !this.picker_open;
                    }
                    cx.notify();
                })),
        );
        if let Some(menu) = self.picker_menu(cx) {
            wrap = wrap.child(menu);
        }
        wrap
    }

    /// The version menu, anchored by its caller (the picker's button, Play's chevron).
    fn picker_menu(&self, cx: &mut Context<Self>) -> Option<gpui::Deferred> {
        let t = self.theme;
        let n = t.night;
        if !self.picker_open {
            return None;
        }
        {
            let mut menu = div()
                .absolute()
                .top(px(if self.page == Page::Play {
                    theme::night::PLAY + theme::chrome(6.)
                } else {
                    theme::chrome(theme::night::PLAY + 6.)
                }))
                .left_0()
                .w(px(theme::chrome(340.)))
                .p(px(theme::chrome(6.)))
                .rounded(px(theme::night::RADIUS_CONTROL))
                .border_1()
                .border_color(plate::alpha(n.stroke, 2. * n.stroke_alpha))
                .bg(t.surface)
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.picker_open = false;
                    this.menu_closed_at = Some(event.position);
                    cx.notify();
                }));
            // Picking a version keeps the selected instance on it; the launcher's own version
            // (newest unless chosen otherwise on Versions) follows updates.
            let follows = self.launcher_version().cloned();
            for tag in &self.installed {
                let selected = self.selected() == Some(tag);
                let tag = tag.clone();
                let latest = follows.as_ref() == Some(&tag);
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("pick-{tag}")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::chrome(12.)))
                        .h(px(theme::chrome(32.)))
                        .px(px(theme::chrome(10.)))
                        .rounded(px(theme::RADIUS))
                        .font_family(theme::MONO)
                        .text_size(px(theme::step_px(theme::CAPTION)))
                        .text_color(t.ink)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.plate_soft))
                        .child(div().min_w_0().truncate().child(tag.clone()))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(theme::chrome(8.)))
                                .when(latest, |d| {
                                    d.child(
                                        micro(tr("auto-update")).flex_none().text_color(t.muted),
                                    )
                                })
                                .when(selected, |d| {
                                    d.child(div().size(px(6.)).rounded_full().bg(t.accent))
                                }),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.pin_version((!latest).then(|| tag.clone()));
                            this.picker_open = false;
                            cx.notify();
                        })),
                );
            }
            menu = menu
                .child(div().my(px(theme::chrome(6.))).h(px(1.)).bg(t.rule))
                .child(
                    div()
                        .id("manage")
                        .flex()
                        .items_center()
                        .h(px(theme::chrome(32.)))
                        .px(px(theme::chrome(10.)))
                        .rounded(px(theme::RADIUS))
                        .text_size(px(theme::step_px(theme::LABEL)))
                        .text_color(t.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.plate_soft).text_color(t.ink))
                        .child(tr("manage versions"))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.go(Page::Versions);
                            this.picker_open = false;
                            cx.notify();
                        })),
                );
            Some(gpui::deferred(menu).with_priority(1))
        }
    }

    fn play_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        // A Java instance plays Mojang's game: no Horizon version, nothing of Horizon's to prepare.
        let java = self.selected_instance().and_then(|i| i.java.clone());
        let Some(tag) = self
            .selected()
            .cloned()
            .or_else(|| java.is_some().then(String::new))
        else {
            // No version picked yet: the stage still shows its player from the first run
            // (the norisk feel Luke asked for, 2026-11-17) - the page's clock, drag and
            // skin load all run on Page::Play already. The call to action is picking one.
            let memory = self.memory_row(cx);
            return div()
                .flex()
                .flex_col()
                .gap(px(24.))
                .pt(px(28.))
                .child(page_header(
                    "play",
                    "start the game, or run a server for others to join.",
                    &t,
                ))
                // A missing pin lands here (selected() is None): its notice and Reinstall
                // must render on this path too, not only below the version's own page.
                .children(self.prepare_notice(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(self.home_stage(cx))
                        .child(
                            // The light look draws its landscape under this line, and a plant
                            // sat on its first letters: the line gets the cards' own fill.
                            div()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(px(16.))
                                .py(px(48.))
                                .child(
                                    text(theme::UI)
                                        .text_color(t.muted)
                                        .px(px(10.))
                                        .py(px(4.))
                                        .bg(plate::alpha(t.night.card_hi, t.night.card_hi_alpha))
                                        .child(tr("no version installed yet.").to_string()),
                                )
                                .child(
                                    button("go-versions", "choose a version", Kind::Secondary, &t)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.go(Page::Versions);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .children(memory);
        };
        let prepared = backend::is_prepared(&tag);
        // Prepared without sounds (#1035): Prepare again is the fix, so it stands out.
        let silent = prepared && !backend::has_sounds(&tag);
        let version = java
            .as_ref()
            .map_or_else(|| backend::game_version(&tag), |j| j.minecraft.clone());
        let hero = match &java {
            // Its own game: the Minecraft version and the loader, never Horizon's.
            Some(j) => {
                let game = match &j.loader {
                    Some(l) => format!("{version} · {} {}", l.kind.name(), l.version),
                    None => version.clone(),
                };
                self.hero("", &game, true, cx)
            }
            None => self.hero(&tag, &version, prepared, cx),
        };
        // The buttons under the hero card; while it prepares, its busy Play owns the moment.
        let left = self.download_left();
        let steps = self.preparing.then(|| self.steps(&version, left));

        // Not prepared: an owner can have Horizon download Minecraft from Mojang; without an
        // owner there is nothing to play, so signing in comes first.
        let first = (!prepared && !self.preparing)
            .then_some(self.owner_shown())
            .flatten();
        // No launcher folder with Minecraft on this computer: an owner needs none.
        let no_install = self.settings.minecraft_dir.is_none();
        let resources_value = match first {
            _ if self.preparing => tr("preparing…").to_string(),
            Some(true) if no_install => trf(
                "not prepared. play downloads minecraft {version} from mojang for your account and prepares it.",
                &[("version", &version)],
            ),
            Some(true) => trf(
                "not prepared. GoatTech can download minecraft {version} from mojang for your account, or use your own install.",
                &[("version", &version)],
            ),
            Some(false) => trf(
                "not prepared. sign in with the microsoft account that owns minecraft {version} first.",
                &[("version", &version)],
            ),
            None => backend::resources_summary(prepared, !silent, &version),
        };
        let mut prepare = button(
            "prepare",
            if prepared { "prepare again" } else { "prepare" },
            if prepared && !silent {
                Kind::Ghost
            } else {
                Kind::Secondary
            },
            &t,
        );
        if self.preparing {
            prepare = disabled(prepare);
        } else {
            prepare = prepare.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.prepare(backend::MinecraftFrom::Install);
                cx.notify();
            }));
        }
        let prepare = match first {
            Some(true) if no_install => div().child(
                button(
                    "prepare-download",
                    "download and prepare",
                    Kind::Secondary,
                    &t,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.prepare(backend::MinecraftFrom::Mojang);
                    cx.notify();
                })),
            ),
            Some(true) => div()
                .flex()
                .gap(px(8.))
                .child(
                    button("prepare-install", "from my install", Kind::Ghost, &t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.prepare(backend::MinecraftFrom::Install);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    button(
                        "prepare-download",
                        "download and prepare",
                        Kind::Secondary,
                        &t,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.prepare(backend::MinecraftFrom::Mojang);
                        cx.notify();
                    })),
                ),
            Some(false) => div().child(microsoft::sign_in_button("prepare-sign-in", &t).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.sign_in_to_play();
                    cx.notify();
                }),
            )),
            None => div().child(prepare),
        };
        let owner = self.owner == Some(true);
        let minecraft = self.settings.minecraft_dir.as_deref().map_or_else(
            || {
                div()
                    .child(if owner {
                        tr("none needed: GoatTech downloads minecraft from mojang for your account.")
                    } else {
                        tr("not found. choose the folder where your launcher keeps minecraft.")
                    })
                    .into_any_element()
            },
            |p| {
                div()
                    .font_family(theme::MONO)
                    .child(short(p))
                    .into_any_element()
            },
        );
        let mut rows = div()
            .flex()
            .flex_col()
            .children(self.instance_row(1, cx))
            .children(self.export_panel(cx))
            .children(self.launch_panel(cx))
            .children(self.memory_row(cx));
        rows = match &java {
            Some(java) => rows.child(index_row(
                2,
                tr("game"),
                Some(
                    div()
                        .child(trf(
                            "minecraft {version} (java edition). play downloads it from mojang for your account the first time, with the java it needs.",
                            &[("version", &java.minecraft)],
                        ))
                        .into_any_element(),
                ),
                None,
                &t,
            )),
            None => rows
                .child(index_row(
                    2,
                    tr("resources"),
                    Some(div().child(resources_value).into_any_element()),
                    Some(prepare.into_any_element()),
                    &t,
                ))
                .child(index_row(
                3,
                tr("minecraft folder"),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::chrome(6.)))
                        .child(minecraft)
                        .children(self.minecraft_folder_save_error.clone().map(|e| {
                            div().text_color(t.danger).child(e)
                        }))
                        .into_any_element(),
                ),
                Some(
                    button("choose-mc", "choose…", Kind::Ghost, &t)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx)))
                        .into_any_element(),
                ),
                &t,
            )),
        };
        {
            // The top bar shows who plays; a row only when there is something to do about it:
            // no account that owns the game (Play needs one), or offline.
            if self.owner_shown() == Some(false) {
                rows = rows.child(index_row(
                    5,
                    tr("microsoft account"),
                    Some(
                        div()
                            .child(format!("{}.", tr(account::NEEDS_OWNER)))
                            .into_any_element(),
                    ),
                    Some(
                        microsoft::sign_in_button("gate-sign-in", &t)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.sign_in_to_play();
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
                    &t,
                ));
            } else if self.accounts.selected().is_none() && account::client_id().is_some() {
                rows = rows.child(index_row(
                    5,
                    tr("playing offline"),
                    Some(
                        div()
                            .child(tr("online servers need a microsoft account."))
                            .into_any_element(),
                    ),
                    Some(
                        button("accounts", "accounts…", Kind::Ghost, &t)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.go(Page::Settings);
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
                    &t,
                ));
            }
        }

        // The banner: the hero and the Play row over the sky (`sky.rs`), or over the player's
        // own picture under a veil of the page colour. It reaches the content's edges and the top
        // bar.
        let veil = |angle: f32, from: f32, to: f32, at: f32| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(gpui::linear_gradient(
                    angle,
                    gpui::linear_color_stop(t.page.opacity(from), 0.),
                    gpui::linear_color_stop(t.page.opacity(to), at),
                ))
        };
        let picture = self.home_background().map(|path| {
            [
                gpui::img(path)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                veil(90., 0.82, 0., 0.62).into_any_element(),
                veil(180., 0., 0.75, 1.).into_any_element(),
            ]
        });
        let banner = div()
            .relative()
            .flex()
            .flex_col()
            .justify_end()
            .min_h(px(200.))
            .mx(px(-theme::page_gutter()))
            .px(px(theme::page_gutter()))
            .pb(px(16.))
            .gap(px(16.))
            .overflow_hidden()
            .children(picture.into_iter().flatten())
            .child(
                div().relative().flex().items_end().gap(px(32.)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(28.))
                        .child(hero)
                        // The preparation's steps right under Play, where the player looks
                        // after pressing it, not below the fold (#666).
                        .children(steps),
                ),
            );
        let topbar = self.home_topbar(cx);
        let next = self.playing_next(cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(topbar)
            .child(banner)
            .child(next);
        if let Some(prepare_notice) = self.prepare_notice(cx) {
            page = page.child(prepare_notice);
        }
        page = page.child(self.home_tabs(rows, cx));
        if let Some(e) = self.client_error.clone() {
            page = page.child(notice(e, &t));
        }
        if let Some(crash) = self.crash.clone() {
            page = page.child(self.crash_notice(crash, cx));
        }
        page
    }

    /// Home's Prepare notice: the selected instance's pinned version that is missing comes first
    /// (Play refuses it), then the last preparation's error, with what can be done about it
    /// ([`prepare_notice_choice`]).
    fn prepare_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let pin = self
            .selected_instance()
            .and_then(|i| i.missing_pin(&self.installed))
            .filter(|pin| self.installing.as_ref().is_none_or(|(tag, _)| tag != pin));
        let (said, fix) = prepare_notice_choice(
            pin,
            self.prepare_error.clone(),
            self.prepare_fix.clone(),
            |pin| backend::version_gone(&self.version_name(pin)),
        )?;
        let t = self.theme;
        let busy = self.preparing || self.installing.is_some();
        let action = match fix {
            Some(PrepareFix::Reinstall(tag)) => self.release_to_install(&tag).map(|release| {
                let b = button("prepare-reinstall", "reinstall", Kind::Secondary, &t).bg(t.plate);
                if busy {
                    disabled(b)
                } else {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.reinstall(&release);
                        cx.notify();
                    }))
                }
            }),
            Some(PrepareFix::Mojang(tag)) => {
                let b = button(
                    "prepare-download-mojang",
                    "download from mojang",
                    Kind::Secondary,
                    &t,
                )
                .bg(t.plate);
                Some(if busy {
                    disabled(b)
                } else {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.prepare_version(tag.clone(), backend::MinecraftFrom::Mojang);
                        cx.notify();
                    }))
                })
            }
            None => None,
        };
        match action {
            None => Some(notice(said, &t)),
            Some(action) => {
                let body = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_color(t.ink).child(said))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .mt(px(8.))
                            .child(action),
                    );
                Some(
                    plate(&t)
                        .flex()
                        .gap(px(12.))
                        .p(px(16.))
                        .text_size(px(theme::step_px(theme::UI)))
                        .line_height(px(21.))
                        .border_l(px(6.))
                        .child(
                            div()
                                .absolute()
                                .top(px(-2.))
                                .bottom(px(-2.))
                                .left(px(-6.))
                                .w(px(6.))
                                .bg(t.danger),
                        )
                        .child(blocks::icon("info-box", 20., t.danger))
                        .child(body),
                )
            }
        }
    }

    /// "GoatTech crashed": the report and the logs, and where to report it.
    fn crash_notice(&self, crash: Crash, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut actions = div().flex().flex_wrap().gap(px(8.)).mt(px(8.));
        if let Some(report) = crash.report.clone() {
            let open = report.clone();
            actions = actions
                .child(
                    button("crash-open", "open report", Kind::Secondary, &t)
                        .bg(t.plate)
                        .on_click(move |_, _, cx| cx.open_with_system(&open)),
                )
                .child(
                    button(
                        "crash-copy",
                        if crash.copied {
                            "copied"
                        } else {
                            "copy report"
                        },
                        Kind::Secondary,
                        &t,
                    )
                    .bg(t.plate)
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            if let Ok(text) = backend::read_crash_report(&report) {
                                copy_to_clipboard(cx, gpui::ClipboardItem::new_string(text));
                                if let Some(c) = &mut this.crash {
                                    c.copied = true;
                                }
                            }
                            cx.notify();
                        },
                    )),
                );
        }
        actions = actions.child(
            button("crash-logs", "open logs folder", Kind::Secondary, &t)
                .bg(t.plate)
                .on_click(|_, _, cx| {
                    let dir = backend::logs_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    cx.open_with_system(&dir);
                }),
        );
        // Luke 2026-11-03: no Discord server exists, so the crash dialog
        // must not send people to a dead Discord destination.
        actions = actions.child(
            button("crash-dismiss", "dismiss", Kind::Ghost, &t).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.crash = None;
                    cx.notify();
                },
            )),
        );
        let help = tr(if crash.report.is_some() {
            "if you report this crash, attach the crash report file (or paste it with copy report) and say what you were doing."
        } else {
            "the game ended without a crash report. if you report the problem, attach latest.log from the logs folder and say what you were doing."
        });
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                text(theme::HEADING)
                    .text_color(t.ink)
                    .child(tr("GoatTech crashed")),
            );
        if !crash.summary.is_empty() {
            body = body.child(div().text_color(t.ink_soft).child(crash.summary));
        }
        if let Some(report) = &crash.report {
            body = body.child(
                text(theme::MICRO)
                    .text_color(t.muted)
                    .truncate()
                    .child(short(report)),
            );
        }
        body = body.child(actions).child(
            text(theme::CAPTION)
                .mt(px(4.))
                .text_color(t.muted)
                .child(help),
        );
        plate(&t)
            .flex()
            .gap(px(14.))
            .p(px(24.))
            .text_size(px(theme::step_px(theme::UI)))
            .line_height(px(21.))
            .text_color(t.ink)
            .child(
                div()
                    .flex_none()
                    .mt(px(11.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(t.danger),
            )
            .child(body)
    }

    fn settings_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        // The runtimes count walks folders, so it runs on a thread and the row shows the
        // sentence alone until it answers.
        if self.java_runtimes.is_none() && !self.java_runtimes_busy {
            self.java_runtimes_busy = true;
            let task = cx.background_executor().spawn(async move {
                let downloaded = java::mojang_runtimes(&java::runtimes_dir()).len();
                let here = java::installed().len();
                (downloaded, here)
            });
            cx.spawn(async move |this, cx| {
                let counted = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.java_runtimes = Some(counted);
                    this.java_runtimes_busy = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let runtimes = match self.java_runtimes {
            Some((0, 0)) => tr(
                "each java instance gets the runtime its version needs. none downloaded yet - mojang's is downloaded when an instance needs it.",
            )
            .to_string(),
            Some((d, h)) => trf(
                "each java instance gets the runtime its version needs, downloaded once and reused where versions match. {downloaded} downloaded · {installed} on this computer.",
                &[("downloaded", &d.to_string()), ("installed", &h.to_string())],
            ),
            None => tr(
                "each java instance gets the runtime its version needs, downloaded once and reused where versions match.",
            )
            .to_string(),
        };
        let toggle = scaled_switch("auto-install", self.settings.auto_install(), &t).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                let previous = this.settings.install_new_versions;
                this.settings.install_new_versions = Some(!this.settings.auto_install());
                this.auto_install_save_error = this.settings.save().err().map(|e| e.to_string());
                if this.auto_install_save_error.is_some() {
                    this.settings.install_new_versions = previous;
                } else if this.settings.auto_install() {
                    this.install_update();
                }
                cx.notify();
            }),
        );
        let prune = scaled_switch("auto-prune", self.settings.auto_prune(), &t).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                let previous = this.settings.prune_old_versions;
                this.settings.prune_old_versions = Some(!this.settings.auto_prune());
                this.auto_prune_save_error = this.settings.save().err().map(|e| e.to_string());
                if this.auto_prune_save_error.is_some() {
                    this.settings.prune_old_versions = previous;
                }
                cx.notify();
            }),
        );
        let opening = scaled_switch("opening", !self.settings.skip_opening, &t).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                let previous = this.settings.skip_opening;
                this.settings.skip_opening = !previous;
                this.opening_save_error = this.settings.save().err().map(|e| e.to_string());
                if this.opening_save_error.is_some() {
                    this.settings.skip_opening = previous;
                }
                cx.notify();
            }),
        );
        let reduce = scaled_switch("reduce-motion", self.settings.reduce_motion(), &t).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                let previous = this.settings.reduce_motion;
                let on = !this.settings.reduce_motion();
                this.settings.reduce_motion = Some(on);
                this.reduce_motion_save_error = this.settings.save().err().map(|e| e.to_string());
                if this.reduce_motion_save_error.is_some() {
                    this.settings.reduce_motion = previous;
                } else {
                    set_reduce_motion(on);
                }
                cx.notify();
            }),
        );
        // Linux: the launcher's entry in the applications menu (`horizon_launcher::desktop`).
        let menu_entry = scaled_switch("desktop-entry", self.settings.desktop_entry(), &t)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let previous = this.settings.desktop_entry;
                let on = !this.settings.desktop_entry();
                this.settings.desktop_entry = Some(on);
                this.desktop_entry_error = this.settings.save().err().map(|e| e.to_string());
                if this.desktop_entry_error.is_some() {
                    this.settings.desktop_entry = previous;
                } else {
                    // Menu files can change before an error; keep the saved requested preference.
                    this.desktop_entry_error = if on {
                        horizon_launcher::desktop::install(backend::exe_path()).map(|_| ())
                    } else {
                        horizon_launcher::desktop::remove()
                    }
                    .err()
                    .map(|e| e.to_string());
                }
                cx.notify();
            }));
        let horizon = match (&self.updates.horizon, &self.update_error) {
            (Some(r), _) => trf("{version} available", &[("version", update_name(r))]),
            (None, Some(_)) => tr(
                "couldn't check for updates. check the connection and try again in a few minutes.",
            )
            .to_string(),
            (None, None) if self.checked.is_some() => tr("up to date").to_string(),
            _ => tr("checking…").to_string(),
        };
        let horizon_action = if self.update_error.is_some() {
            let detail = self.update_error_detail;
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(8.)))
                    .child(
                        scaled_button(
                            "update-error-detail",
                            if detail { "hide details" } else { "details" },
                            Kind::Ghost,
                            &t,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.update_error_detail = !this.update_error_detail;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        scaled_button("retry-update-check", "try again", Kind::Secondary, &t)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.update_error = None;
                                this.update_error_detail = false;
                                this.check_updates();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            self.updates
                .horizon
                .as_ref()
                .filter(|_| self.installing.is_none())
                .map(|_| {
                    scaled_button("settings-install", "install", Kind::Secondary, &t)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.install_update();
                            cx.notify();
                        }))
                        .into_any_element()
                })
        };
        let launcher = match &self.self_update {
            SelfUpdate::Downloading(v, p) => {
                let done = format!("{:.0}", p * 100.);
                let said = trf(
                    "downloading {version}, {percent}%",
                    &[("version", v), ("percent", &done)],
                );
                format!("{}  ·  {said}", backend::VERSION)
            }
            SelfUpdate::Ready(v) => trf(
                "updated to {version}. restart the launcher to use it.",
                &[("version", v)],
            ),
            SelfUpdate::Failed(e) => format!(
                "{}  ·  {}",
                backend::VERSION,
                trf("the update failed: {error}", &[("error", e)])
            ),
            SelfUpdate::Idle => match &self.updates.launcher {
                Some(_) if !backend::self_update_allowed() => format!(
                    "{}  ·  {}",
                    backend::VERSION,
                    tr("this build does not replace itself")
                ),
                Some(r) => format!(
                    "{}  ·  {}",
                    backend::VERSION,
                    trf(
                        "{version} available",
                        &[(
                            "version",
                            backend::launcher_version(&r.tag).unwrap_or_default()
                        )]
                    )
                ),
                None if self.checked.is_some() && self.update_error.is_none() => {
                    format!("{}  ·  {}", backend::VERSION, tr("up to date"))
                }
                None => backend::VERSION.to_string(),
            },
        };
        let launcher_action = match &self.self_update {
            SelfUpdate::Ready(_) => Some(
                scaled_button("restart-settings", "restart", Kind::Secondary, &t)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.self_update = SelfUpdate::Failed(backend::restart());
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            SelfUpdate::Downloading(..) => None,
            _ => Some(
                scaled_button("check", "check now", Kind::Ghost, &t)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.check_updates();
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
        };
        let mono = |s: String| div().font_family(theme::MONO).child(s).into_any_element();
        let plain = |s: &str| div().child(tr(s).to_string()).into_any_element();
        let (accounts, n) = self.account_rows(cx);
        let (offline, n) = self.offline_rows(n, cx);
        let appearance = segments(
            "appearance",
            &[
                (backend::Appearance::Dark, "dark"),
                (backend::Appearance::Light, "light"),
                (backend::Appearance::System, "system"),
            ],
            self.settings.appearance,
            &t,
            {
                let this = cx.entity().downgrade();
                move |choice, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.settings.appearance = choice;
                        this.save_theme_settings();
                        titlebar::apply_appearance(window, choice);
                        this.theme = this.settings_theme(window);
                        cx.notify();
                    });
                }
            },
        );
        let group = |label: &'static str, icon: &'static str| {
            section_title(label, icon, &t)
                .mt(px(theme::chrome(20.)))
                .mb(px(theme::chrome(12.)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(32.)))
            .child(scaled_page_header(
                "settings",
                "accounts, updates, and the launcher itself.",
                &t,
            ))
            .child(self.collection_section(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(group("account", "user").mt_0())
                    .child(accounts)
                    .child(offline)
                    .child(group("updates", "reload"))
                    .child(index_row(
                        n + 1,
                        tr("install new versions automatically"),
                        Some(div().flex().flex_col()
                            .child(tr("your selected version only changes if you were playing the newest one."))
                            .children(self.auto_install_save_error.clone().map(|e| div().text_color(t.danger).child(e)))
                            .into_any_element()),
                        Some(toggle.into_any_element()),
                        &t,
                    ))
                    .child(index_row(
                        n + 2,
                        tr("delete old versions automatically"),
                        Some(
                            div()
                                .flex()
                                .flex_col()
                                .child(trf(
                                    "keeps the {count} newest, the one in use and the ones your instances use. deleted versions install again from the versions page.",
                                    &[("count", &self.settings.keep_newest().to_string())],
                                ))
                                .children(self.auto_prune_save_error.clone().map(|e| div().text_color(t.danger).child(e)))
                                .into_any_element(),
                        ),
                        Some(prune.into_any_element()),
                        &t,
                    ))
                    .child(group("launcher", "monitor"))
                    .child(index_row(
                        n + 3,
                        tr("appearance"),
                        Some(plain("dark by default. system follows your computer's light or dark.")),
                        Some(appearance.into_any_element()),
                        &t,
                    ))
                    .child(self.accent_row(cx))
                    .child(self.home_background_row(cx))
                    .children(self.theme_save_error.clone().map(|e| notice(e, &t)))
                    .child(self.language_row(cx))
                    .child(self.while_playing_row(n + 3, cx))
                    .child(index_row(
                        n + 3,
                        tr("show the opening"),
                        Some(div().flex().flex_col()
                            .child(plain("the wordmark, while the release list loads."))
                            .children(self.opening_save_error.clone().map(|e| div().text_color(t.danger).child(e)))
                            .into_any_element()),
                        Some(opening.into_any_element()),
                        &t,
                    ))
                    .child(index_row(
                        n + 3,
                        tr("reduce motion"),
                        Some(div().flex().flex_col()
                            .child(tr("page changes, switches and moving bars hold still."))
                            .children(self.reduce_motion_save_error.clone().map(|e| div().text_color(t.danger).child(e)))
                            .into_any_element()),
                        Some(reduce.into_any_element()),
                        &t,
                    ))
                    .child(group("network", "globe"))
                    .child(self.proxy_row(n + 4, cx))
                    .child(group("game", "gamepad"))
                    .child(self.game_args_row(n + 5, cx))
                    .child(index_row(
                        n + 5,
                        tr("java runtimes"),
                        Some(plain(&runtimes)),
                        None,
                        &t,
                    ))
                    .child(group("ai", "terminal"))
                    .child(self.no_ai_row(n + 6, cx))
                    .child(group("about", "info-box"))
                    .child(index_row(n + 7, "horizon", Some(plain(&horizon)), horizon_action, &t))
                    .when(
                        self.update_error.is_some() && self.update_error_detail,
                        |d| {
                            let raw = self.update_error.clone().unwrap_or_default();
                            d.child(
                                div()
                                    .max_w(px(560.))
                                    .p(px(theme::chrome(12.)))
                                    .bg(t.well)
                                    .font_family(theme::MONO)
                                    .text_size(px(theme::chrome(12.)))
                                    .text_color(t.muted)
                                    .child(raw),
                            )
                        },
                    )
                    .child(index_row(
                        n + 8,
                        tr("launcher"),
                        Some(plain(&launcher)),
                        launcher_action,
                        &t,
                    ))
                    .child(index_row(
                        n + 9,
                        tr("data folder"),
                        Some(mono(short(&backend::data_dir()))),
                        None,
                        &t,
                    ))
                    .child(index_row(
                        n + 10,
                        tr("logs"),
                        Some(mono(format!(
                            "{}  ·  {}",
                            short(&backend::logs_dir()),
                            tr("crash reports beside it")
                        ))),
                        Some(
                            scaled_button("open-logs", "open", Kind::Secondary, &t)
                                .on_click(|_, _, cx| {
                                    let dir = backend::logs_dir();
                                    let _ = std::fs::create_dir_all(&dir);
                                    cx.open_with_system(&dir);
                                })
                                .into_any_element(),
                        ),
                        &t,
                    ))
                    .child(index_row(
                        n + 10,
                        "GoatTech Launcher",
                        Some(plain(
                            "a fork of horizon (mit). upstream attribution kept. made by GoatTech at goattech.us.",
                        )),
                        None,
                        &t,
                    ))
                    .when(cfg!(target_os = "linux"), |d| {
                        d.child(index_row(
                            n + 11,
                            tr("applications menu"),
                            Some(match &self.desktop_entry_error {
                                Some(e) => div().text_color(t.danger).child(e.clone()).into_any_element(),
                                None => plain(if self.settings.desktop_entry() {
                                    "GoatTech Launcher and its icon are in your desktop's menu."
                                } else {
                                    "not in your desktop's menu."
                                }),
                            }),
                            Some(menu_entry.into_any_element()),
                            &t,
                        ))
                    }),
            )
            .children(self.agents_section(cx))
            .children(self.dev_options_section(cx))
    }

    /// The warning before a native build: what the mods can do and which mods. The build starts
    /// only from its button.
    fn native_warning(
        &self,
        mods: &Result<Vec<native_mods::Bundle>, String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let list = match mods {
            Ok(found) => found
                .iter()
                .map(|b| format!("{} {}", b.id, b.version))
                .collect::<Vec<_>>()
                .join(", "),
            Err(e) => e.clone(),
        };
        let panel = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .mt(px(8.))
            .p(px(12.))
            .bg(t.well)
            .child(div().text_color(t.danger).child(tr("these mods will run with full access to your computer").to_string()))
            .child(tr("they can read, change or delete your files, and use your accounts and network, like any program you run. build them only if you trust their authors: the mods page names them.").to_string())
            .child(trf("mods: {mods}", &[("mods", &list)]))
            .child(tr("the first build takes 20 to 30 minutes and a few gigabytes of disk. it downloads rust. later builds take a few minutes.").to_string())
            .children(self.native_update.as_ref().map(|newer| {
                div().text_color(t.warn).child(trf(
                    "this moves the instance to horizon {version}. it compiles the game from scratch, so it takes longer than a normal rebuild: up to 30 minutes.",
                    &[("version", &native_status::horizon_label(newer))],
                ))
            }));
        let mut buttons = div().flex().gap(px(8.)).mt(px(4.));
        if mods.is_ok() {
            buttons = buttons.child(
                button(
                    "native-trust",
                    "i trust these mods: build",
                    Kind::Primary,
                    &t,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.build_native(false);
                    cx.notify();
                })),
            );
        }
        panel.child(buttons.child(
            button("native-cancel", "cancel", Kind::Secondary, &t).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.native_confirm = None;
                    this.native_update = None;
                    cx.notify();
                },
            )),
        ))
    }

    /// Mods made for other Horizon versions: which, and the version the build uses. They often
    /// still work, so the player may build anyway.
    fn native_mismatch_panel(&self, list: &str, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .mt(px(8.))
            .p(px(12.))
            .bg(t.well)
            .child(div().text_color(t.danger).child(tr("these mods were made for different horizon versions").to_string()))
            .child(list.to_owned())
            .child(tr("they often still work together. if the build fails, install versions made for the same nightly.").to_string())
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .mt(px(4.))
                    .child(
                        button("native-anyway", "build anyway", Kind::Primary, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.build_native(true);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        button("native-mismatch-cancel", "cancel", Kind::Secondary, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.native_mismatch = None;
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }

    /// Settings' Game arguments row: the extra arguments the game starts with, kept in
    /// `settings.json` and appended to the launcher's own (quotes group a word with spaces).
    fn game_args_row(&mut self, n: usize, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        self.args_input.show(line_edit::scaled_budget(
            300.,
            theme::ui_scale_current(),
            7.2,
            Some(38),
        ));
        let focused = self.args_focused;
        let field = div()
            .id("game-args")
            .track_focus(&self.args_focus)
            .flex()
            .items_center()
            .w(px(300.))
            .h(px(theme::chrome(30.)))
            .px(px(theme::chrome(12.)))
            .overflow_hidden()
            .border_2()
            .border_color(if focused { t.accent } else { t.outline })
            .bg(t.well)
            .font_family(theme::MONO)
            .text_size(px(theme::chrome(12.)))
            .cursor_text()
            .child(line_edit::scaled_content(
                &self.args_input,
                &t,
                focused,
                false,
                false,
                tr("for example --server-thread"),
            ))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                window.focus(&this.args_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match line_edit::handle(&mut this.args_input, ev, cx) {
                    line_edit::Key::Pass => return,
                    line_edit::Key::Escape => window.blur(cx),
                    line_edit::Key::Edited => {
                        let previous = this.settings.game_args.clone();
                        this.settings.game_args = this.args_input.text().to_string();
                        this.game_args_save_error =
                            this.settings.save().err().map(|e| e.to_string());
                        if this.game_args_save_error.is_some() {
                            this.settings.game_args = previous;
                        }
                    }
                    _ => {}
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let field = line_edit::mouse(field, cx, |this| &mut this.args_input);
        index_row(
            n,
            tr("game arguments"),
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(6.)))
                    .child(tr("extra options for the game, passed on unchanged. put quotes around anything with spaces. they apply the next time the game starts."))
                    .children(self.game_args_save_error.clone().map(|e| div().text_color(t.danger).child(e)))
                    .into_any_element(),
            ),
            Some(field.into_any_element()),
            &t,
        )
    }

    /// Settings' Proxy row: the HTTP proxy every download and sign-in goes through, kept in
    /// `settings.json` and read back by `proxy.rs` on each request.
    fn proxy_row(&mut self, n: usize, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        self.proxy_input.show(line_edit::scaled_budget(
            300.,
            theme::ui_scale_current(),
            7.2,
            Some(44),
        ));
        let focused = self.proxy_focused;
        let field = div()
            .id("proxy")
            .track_focus(&self.proxy_focus)
            .flex()
            .items_center()
            .w(px(300.))
            .h(px(theme::chrome(30.)))
            .px(px(theme::chrome(12.)))
            .overflow_hidden()
            .border_2()
            .border_color(if focused { t.accent } else { t.outline })
            .bg(t.well)
            .font_family(theme::MONO)
            .text_size(px(theme::chrome(12.)))
            .cursor_text()
            .child(line_edit::scaled_content(
                &self.proxy_input,
                &t,
                focused,
                false,
                false,
                tr("for example http://127.0.0.1:7890"),
            ))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                window.focus(&this.proxy_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match line_edit::handle(&mut this.proxy_input, ev, cx) {
                    line_edit::Key::Pass => return,
                    line_edit::Key::Escape => window.blur(cx),
                    line_edit::Key::Edited => this.save_proxy(),
                    _ => {}
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let field = line_edit::mouse(field, cx, |this| &mut this.proxy_input);
        // A half-typed address is no reason to complain; one left behind is.
        let detail = match (
            focused,
            horizon_launcher::proxy::refuse(self.proxy_input.text()),
        ) {
            (false, Some(why)) => div().text_color(t.danger).child(why).into_any_element(),
            _ => div()
                .child(tr(
                    "downloads, sign-ins and updates go through this http proxy (http://host:port). empty means none: HTTPS_PROXY is used instead when the launcher was started with one.",
                ))
                .into_any_element(),
        };
        index_row(
            n,
            tr("proxy"),
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(6.)))
                    .child(detail)
                    .children(
                        self.proxy_save_error
                            .clone()
                            .map(|e| div().text_color(t.danger).child(e)),
                    )
                    .into_any_element(),
            ),
            Some(field.into_any_element()),
            &t,
        )
    }

    /// Keeps the Proxy field in `settings.json`, and tells the parts that build their own agents
    /// (`horizon-port-pack`) which proxy to use.
    fn save_proxy(&mut self) {
        let value = self.proxy_input.text().trim().to_owned();
        let previous = self.settings.proxy.clone();
        self.settings.proxy = (!value.is_empty()).then_some(value);
        self.proxy_save_error = self.settings.save().err().map(|e| e.to_string());
        if self.proxy_save_error.is_some() {
            self.settings.proxy = previous;
        } else {
            horizon_launcher::proxy::announce(self.settings.proxy.clone());
        }
    }

    /// Settings' Microsoft accounts: who is signed in and plays, the sign-in with its code. The
    /// rows are numbered from 01; returns them and how many there are.
    fn account_rows(&mut self, cx: &mut Context<Self>) -> (Div, usize) {
        let t = self.theme;
        let mut rows = div().flex().flex_col();
        let mut n = 0;
        let selected = self.accounts.selected.clone();
        for (i, a) in self.accounts.accounts.clone().into_iter().enumerate() {
            let plays = selected.as_ref() == Some(&a.uuid);
            let uuid = a.uuid.clone();
            let mut actions = div().flex().gap(px(theme::chrome(4.)));
            if plays {
                actions = actions.child(
                    scaled_button(format!("offline-{i}"), "play offline", Kind::Ghost, &t)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut accounts = Accounts::load();
                            accounts.selected = None;
                            match accounts.save() {
                                Ok(()) => {
                                    this.accounts = accounts;
                                    this.offline_play_error = None;
                                }
                                Err(e) => this.offline_play_error = Some(e),
                            }
                            cx.notify();
                        })),
                );
            } else {
                let uuid = uuid.clone();
                actions = actions.child(
                    scaled_button(format!("select-{i}"), "play as", Kind::Secondary, &t).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.play_as(account::Player::Microsoft(uuid.clone()));
                            cx.notify();
                        }),
                    ),
                );
            }
            let sign_in_progress = self
                .sign_in_target
                .as_ref()
                .filter(|a| a.uuid == uuid)
                .and_then(|_| match self.sign_in_state.as_ref() {
                    Some(SignInState::Starting) => Some("asking microsoft…"),
                    Some(SignInState::Code(_)) => Some("waiting for browser sign-in…"),
                    Some(SignInState::Working(phase)) => Some(phase.label()),
                    _ => None,
                });
            let progress = sign_in_progress
                .or_else(|| self.auth_progress.get(&uuid).map(|phase| phase.label()));
            let busy = self.auth_busy.contains_key(&uuid) || sign_in_progress.is_some();
            let status = self.auth_status.get(&uuid);
            let needs_sign_in =
                status.is_some_and(|s| s.state == account::session::State::SignInRequired);
            let refresh_id = uuid.clone();
            let refresh = scaled_button(
                format!("refresh-{i}"),
                if busy {
                    "checking…"
                } else if needs_sign_in {
                    "sign in again"
                } else {
                    "refresh"
                },
                Kind::Ghost,
                &t,
            );
            actions = actions.child(if busy {
                disabled(refresh)
            } else {
                refresh.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if needs_sign_in {
                        this.re_sign_in(&refresh_id);
                    } else {
                        this.refresh_account(refresh_id.clone());
                    }
                    cx.notify();
                }))
            });
            let sign_out = scaled_button(format!("sign-out-{i}"), "sign out", Kind::Ghost, &t);
            actions = actions.child(if busy {
                disabled(sign_out)
            } else {
                sign_out.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let Some(generation) = this.begin_auth_job(&uuid) else {
                        return;
                    };
                    let (tx, uuid) = (this.tx.clone(), uuid.clone());
                    std::thread::spawn(move || {
                        let mut accounts = Accounts::load();
                        let _ = tx.send(Msg::AccountProgress(
                            uuid.clone(),
                            generation,
                            account::session::Phase::SigningOut,
                        ));
                        let result = accounts
                            .remove(account::store(), &uuid)
                            .and_then(|()| accounts.save())
                            .map(|()| accounts.has_owner(account::store()));
                        let _ = tx.send(Msg::AccountRemoved(uuid, generation, result));
                    });
                    cx.notify();
                }))
            });
            n += 1;
            rows = rows.child(slot_row(
                Some(self.profile_heads.draw(Some(&a.uuid), 32., self.scale, &t)),
                a.name.clone(),
                Some(
                    div()
                        .child(tr(if plays {
                            "microsoft account · plays"
                        } else {
                            "microsoft account"
                        }))
                        .child(account_status_line(status, progress, &t))
                        .children(
                            self.account_removal_errors
                                .get(&a.uuid)
                                .map(|e| div().text_color(t.danger).child(e.clone())),
                        )
                        .when(!busy, |row| {
                            row.when_some(status.filter(|s| s.message != s.label()), |row, s| {
                                row.child(div().child(tr(&s.message).to_string()))
                            })
                        })
                        .into_any_element(),
                ),
                Some(actions.into_any_element()),
                &t,
            ));
        }
        let configured = account::client_id().is_some();
        let busy = matches!(
            self.sign_in_state,
            Some(SignInState::Starting | SignInState::Code(_) | SignInState::Working(_))
        );
        let detail = match &self.sign_in_state {
            _ if !configured => {
                let (plain, details) = account::sign_in_gap(false, crate::i18n::current())
                    .unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(4.)))
                    .child(plain)
                    .children(details)
            }
            Some(SignInState::Starting) => div().child(tr("asking microsoft…")),
            Some(SignInState::Working(phase)) => div().child(tr(phase.label())),
            Some(SignInState::Code(code)) => div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(6.)))
                .child(trf(
                    "open {link} in your browser and enter this code:",
                    &[("link", &code.verification_uri)],
                ))
                .child(
                    text(theme::HEADING)
                        .font_family(theme::MONO)
                        .text_color(t.ink)
                        .child(code.user_code.clone()),
                ),
            Some(SignInState::Done(Ok(a))) => {
                div().child(trf("signed in as {name}.", &[("name", &a.name)]))
            }
            Some(SignInState::Done(Err(e))) => div().text_color(t.danger).child(e.clone()),
            None if self.accounts.accounts.is_empty() => div().child(tr(
                "GoatTech Launcher needs a microsoft account that owns minecraft: java edition, like other launchers. it also plays online servers with your name and skin.",
            )),
            None => div().child(tr("add another account.")),
        };
        let detail = if let Some(target) = &self.sign_in_target {
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(4.)))
                .child(trf(
                    "use the microsoft account for {name}.",
                    &[("name", &target.name)],
                ))
                .child(detail)
        } else {
            detail
        };
        let detail = match self.keychain.clone() {
            Some(said) if !self.accounts.accounts.is_empty() => div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(4.)))
                .child(detail)
                .child(div().child(said)),
            _ => detail,
        };
        let detail = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(4.)))
            .child(detail)
            .children(
                self.offline_play_error
                    .clone()
                    .map(|e| div().text_color(t.danger).child(e)),
            )
            .children(
                self.player_selection_error
                    .clone()
                    .map(|e| div().text_color(t.danger).child(e)),
            );
        let action = if !configured {
            None
        } else if let Some(SignInState::Code(code)) = &self.sign_in_state {
            let (uri, user_code) = (code.verification_uri.clone(), code.user_code.clone());
            Some(
                div()
                    .flex()
                    .gap(px(theme::chrome(4.)))
                    .child(
                        scaled_button("sign-in-copy", "copy code", Kind::Secondary, &t).on_click(
                            move |_, _, cx| {
                                copy_to_clipboard(
                                    cx,
                                    gpui::ClipboardItem::new_string(user_code.clone()),
                                )
                            },
                        ),
                    )
                    .child(
                        scaled_button("sign-in-open", "open link", Kind::Secondary, &t)
                            .on_click(move |_, _, cx| cx.open_url(&uri)),
                    )
                    .child(
                        scaled_button("sign-in-cancel", "cancel", Kind::Ghost, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.cancel_sign_in();
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element(),
            )
        } else if busy {
            Some(
                scaled_button("sign-in-cancel-working", "cancel", Kind::Ghost, &t)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.cancel_sign_in();
                        cx.notify();
                    }))
                    .into_any_element(),
            )
        } else {
            let target = self.sign_in_target.as_ref().map(|a| a.uuid.clone());
            let targeted = target.is_some();
            // Re-signing one account names it; adding one is Microsoft's own button.
            let sign_in = if targeted {
                scaled_button("sign-in", "sign in again", Kind::Secondary, &t)
            } else {
                microsoft::sign_in_button("sign-in", &t)
            };
            let mut actions = div()
                .flex()
                .gap(px(theme::chrome(4.)))
                .child(
                    sign_in.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(uuid) = &target {
                            this.re_sign_in(uuid);
                        } else {
                            this.start_sign_in();
                        }
                        cx.notify();
                    })),
                );
            if targeted {
                actions = actions.child(
                    scaled_button("sign-in-cancel-target", "cancel", Kind::Ghost, &t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.cancel_sign_in();
                            cx.notify();
                        }),
                    ),
                );
            }
            Some(actions.into_any_element())
        };
        n += 1;
        let title = match &self.sign_in_target {
            Some(target) => trf("sign in again as {name}", &[("name", &target.name)]),
            None if self.accounts.accounts.is_empty() => tr("microsoft account").to_owned(),
            None => tr("another account").to_owned(),
        };
        rows = rows.child(index_row(
            n,
            title,
            Some(detail.into_any_element()),
            action,
            &t,
        ));
        (rows, n)
    }

    /// Join a friend: a code field and Join, which starts the game straight
    /// into the friend's world (errors show in the game).
    /// Plays the selected instance straight into a world (`--world`) or a server (`--server`):
    /// flags every Horizon release takes.
    pub(crate) fn quick_play(&mut self, flag: &'static str, value: String) {
        self.quick_play = Some((flag, value));
        self.play();
        if self.starting_client.is_none() {
            self.quick_play = None;
        }
    }

    // Joins the typed friend code; called once the flow's button lands.
    #[allow(dead_code)]
    fn join_friend(&mut self) {
        if horizon_friends::invite::parse(self.friend_code.text()).is_none() {
            return;
        }
        self.joining = Some(self.friend_code.text().to_string());
        self.play();
        if self.starting_client.is_none() {
            self.joining = None;
        }
    }

    /// Use and Remove for an installed version; Remove asks once more before it deletes.
    fn version_actions(&self, tag: &str, selected: bool, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let confirming = self.confirm_remove.as_deref() == Some(tag);
        let (t1, t2) = (tag.to_string(), tag.to_string());
        div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(4.)))
            .when(!selected && !confirming, |d| {
                d.child(
                    scaled_button(format!("use-{tag}"), "use", Kind::Ghost, &t).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let previous = this.settings.selected.clone();
                            this.settings.selected = Some(t1.clone());
                            match this.settings.save() {
                                Ok(()) => this.install_error = None,
                                Err(e) => {
                                    this.settings.selected = previous;
                                    this.install_error = Some((t1.clone(), e.to_string()));
                                }
                            }
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(
                scaled_button(
                    format!("remove-{tag}"),
                    if confirming {
                        "remove for good"
                    } else {
                        "remove"
                    },
                    if confirming {
                        Kind::Secondary
                    } else {
                        Kind::Ghost
                    },
                    &t,
                )
                .when(confirming, |b| b.text_color(t.danger))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.confirm_remove.as_ref() == Some(&t2) {
                        this.remove(&t2);
                    } else {
                        this.confirm_remove = Some(t2.clone());
                    }
                    cx.notify();
                })),
            )
    }

    /// One installed build made here on the Versions page, a native build or an imported one:
    /// what it was made from, and Use and Remove.
    fn local_build_row(
        &self,
        tag: &str,
        on_disk: &dyn Fn(&String) -> Option<u64>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let selected = self.selected().map(String::as_str) == Some(tag);
        let mut meta = Vec::new();
        if let Some(about) = native_mods::about(tag) {
            meta.push(trf("built on {base}", &[("base", &about.base)]));
        }
        if let Some(about) = build_import::about(tag) {
            let base = horizon_launcher::nightly::label(&about.base).unwrap_or(about.base);
            meta.push(trf("game files from {base}", &[("base", &base)]));
            meta.push(about.file);
        }
        if let Some(n) = on_disk(&tag.to_string()) {
            meta.push(trf("{size} on disk", &[("size", &megabytes(n))]));
        }
        let right = if self.removing.iter().any(|r| r == tag) {
            div()
                .flex()
                .items_center()
                .gap(px(theme::chrome(10.)))
                .w(px(theme::chrome(180.)))
                .child(scaled_progress_bar(None, &t))
                .child(text(theme::MICRO).text_color(t.muted).child("removing…"))
        } else {
            self.version_actions(tag, selected, cx)
        };
        let error = self
            .install_error
            .as_ref()
            .filter(|(e, _)| e == tag)
            .map(|(_, e)| e.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(10.)))
            .py(px(theme::chrome(14.)))
            .px(px(theme::chrome(16.)))
            .bg(t.panel)
            .border_2()
            .border_color(t.outline)
            .children(blocks::edges(t.bevel, t.lip, theme::BEVEL))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(16.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::chrome(4.)))
                            .child(version_tag(tag).text_color(t.ink))
                            .child(micro(meta.join("  ·  ")).text_color(t.muted)),
                    )
                    .children(selected.then(|| micro(tr("in use")).text_color(t.accent)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .w(px(theme::chrome(190.)))
                            .flex_none()
                            .child(right),
                    ),
            )
            .children(error.map(|e| scaled_notice(e, &t)))
    }

    /// The installed builds of one kind made here (`is`: native or imported) under their caption,
    /// with a notice above them; None when there are none.
    fn local_builds(
        &self,
        title: &str,
        is: fn(&str) -> bool,
        notice_: Option<&str>,
        on_disk: &dyn Fn(&String) -> Option<u64>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let t = self.theme;
        let tags: Vec<&String> = self
            .installed
            .iter()
            .chain(&self.removing)
            .filter(|v| is(v))
            .collect();
        (!tags.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(8.)))
                .child(micro(tr(title)).text_color(t.muted))
                .children(notice_.map(|n| scaled_notice(n.to_string(), &t)))
                .children(
                    tags.into_iter()
                        .map(|tag| self.local_build_row(tag, on_disk, cx)),
                )
        })
    }

    fn versions_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let header = scaled_page_header(
            "versions",
            "builds from github. each one installs into its own folder.",
            &t,
        );
        // Measured again when the installed versions change.
        if self.disk_for != self.installed {
            self.disk_for = self.installed.clone();
            let (tags, tx) = (self.installed.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let disk = tags.into_iter().map(|t| {
                    let n = backend::disk_use(&t);
                    (t, n)
                });
                let _ = tx.send(Msg::DiskUse(disk.collect()));
            });
        }
        let on_disk = |tag: &String| {
            let found = self.disk.iter().find(|(t, _)| t == tag);
            found
                .filter(|_| self.installed.contains(tag))
                .map(|(_, n)| *n)
        };
        let used: u64 = self.installed.iter().filter_map(on_disk).sum();
        // The list's own action at the end of the line above it: a build the player has.
        let import: AnyElement = if self.importing_build {
            div()
                .flex()
                .items_center()
                .gap(px(theme::chrome(10.)))
                .w(px(theme::chrome(180.)))
                .child(scaled_progress_bar(None, &t))
                .child(
                    text(theme::MICRO)
                        .text_color(t.muted)
                        .child(tr("importing…")),
                )
                .into_any_element()
        } else {
            scaled_button("import-build", "import a game build…", Kind::Secondary, &t)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_build(cx)))
                .into_any_element()
        };
        let page = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(32.)))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(theme::chrome(16.)))
                    .child(text(theme::UI).text_color(t.muted).when(used > 0, |d| {
                        d.child(trf(
                            "installed versions use {size}.",
                            &[("size", &megabytes(used))],
                        ))
                    }))
                    .child(import),
            )
            .children(self.import_error.clone().map(|e| scaled_notice(e, &t)));
        // Builds made here, not downloaded, are listed apart from the releases.
        let page = page
            .children(self.local_builds(
                "native mod builds",
                native_mods::is_native,
                None,
                &on_disk,
                cx,
            ))
            .children(self.local_builds(
                "imported builds",
                build_import::is_imported,
                Some(tr(
                    "unsigned: you picked these programs yourself, and horizon can't check where they came from. updates never replace them.",
                )),
                &on_disk,
                cx,
            ));
        let releases = match &self.releases {
            Load::Loading => return page.child(scaled_centered(tr("loading releases…"), &t)),
            Load::Failed(e) => {
                // One plain line carries the state; the raw error sits behind details.
                let detail = self.versions_error_detail;
                let raw = e.clone();
                return page.child(
                    scaled_centered(
                        tr("couldn't load releases. check the connection and try again in a few minutes."),
                        &t,
                    )
                    .child(
                        scaled_button("retry", "try again", Kind::Secondary, &t).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.fetch_releases();
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        scaled_button(
                            "releases-error-detail",
                            if detail { "hide details" } else { "details" },
                            Kind::Ghost,
                            &t,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.versions_error_detail = !this.versions_error_detail;
                            cx.notify();
                        })),
                    )
                    .when(detail, |d| {
                        d.child(
                            div()
                                .max_w(px(560.))
                                .p(px(theme::chrome(12.)))
                                .bg(t.well)
                                .font_family(theme::MONO)
                                .text_size(px(theme::chrome(12.)))
                                .text_color(t.muted)
                                .child(raw),
                        )
                    }),
                );
            }
            Load::Ready(r) if r.is_empty() => {
                return page.child(scaled_centered(tr("no releases yet."), &t));
            }
            Load::Ready(r) => r,
        };
        // A hundred releases: only the rows near the screen are drawn.
        let keep = |i: usize| {
            let tag = &releases[i].tag;
            self.installing.as_ref().is_some_and(|(t, _)| t == tag)
                || self.install_error.as_ref().is_some_and(|(t, _)| t == tag)
                || self.confirm_remove.as_ref() == Some(tag)
                || self.removing.contains(tag)
        };
        let list = self.long_list.clone().column(
            &self.content_scroll.handle,
            releases.len(),
            theme::chrome(8.),
            keep,
            |i| {
                let release = releases[i].clone();
                let tag = release.tag.clone();
                let installed = self.installed.contains(&tag);
                let selected = self.selected() == Some(&tag);
                let mut meta = vec![release.date.clone()];
                if let Some((_, size)) = release.asset {
                    meta.push(megabytes(size));
                }
                if let Some(n) = on_disk(&tag) {
                    meta.push(trf("{size} on disk", &[("size", &megabytes(n))]));
                }
                let summary = release
                    .name
                    .split_once(": ")
                    .map(|(_, rest)| rest.to_string())
                    .unwrap_or_else(|| release.name.clone());
                let right: gpui::AnyElement =
                    if let Some((_, p)) = self.installing.as_ref().filter(|(t, _)| *t == tag) {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::chrome(10.)))
                            .w(px(theme::chrome(180.)))
                            .child(scaled_progress_bar(Some(self.bar), &t))
                            .child(
                                text(theme::MICRO)
                                    .w(px(theme::chrome(36.)))
                                    .text_color(t.muted)
                                    .child(format!("{:.0}%", p * 100.)),
                            )
                            .into_any_element()
                    } else if self.removing.contains(&tag) {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::chrome(10.)))
                            .w(px(theme::chrome(180.)))
                            .child(scaled_progress_bar(None, &t))
                            .child(text(theme::MICRO).text_color(t.muted).child("removing…"))
                            .into_any_element()
                    } else if installed {
                        self.version_actions(&tag, selected, cx).into_any_element()
                    } else if release.asset.is_none() {
                        text(theme::CAPTION)
                            .text_color(t.muted)
                            .child(tr("no build for this platform"))
                            .into_any_element()
                    } else {
                        let mut b =
                            scaled_button(format!("install-{tag}"), "install", Kind::Secondary, &t);
                        if self.installing.is_some() {
                            b = disabled(b);
                        } else {
                            b = b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.install(&release);
                                cx.notify();
                            }));
                        }
                        b.into_any_element()
                    };
                let status = if selected {
                    Some(micro(tr("in use")).text_color(t.accent))
                } else if installed {
                    Some(micro(tr("installed")).text_color(t.ink_soft))
                } else {
                    None
                };
                let error = self
                    .install_error
                    .as_ref()
                    .filter(|(t, _)| *t == tag)
                    .map(|(_, e)| e.clone());
                let id = SharedString::from(format!("release-{tag}"));
                let row = div()
                    .id(id.clone())
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .py(px(theme::chrome(14.)))
                    .px(px(theme::chrome(16.)))
                    .mb(px(theme::chrome(8.)))
                    .bg(t.panel)
                    .border_2()
                    .border_color(t.outline)
                    .children(blocks::edges(t.bevel, t.lip, theme::BEVEL))
                    .child(hover_layer(&id, t.raised, 0., 0.))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(theme::chrome(16.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(theme::chrome(4.)))
                                    .child(version_tag(&tag).text_color(t.ink))
                                    .child(
                                        text(theme::UI)
                                            .text_color(t.muted)
                                            .truncate()
                                            .child(summary),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .gap(px(theme::chrome(2.)))
                                    .flex_none()
                                    .children(status)
                                    .child(micro(meta.join("  ·  ")).text_color(t.muted)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .w(px(theme::chrome(190.)))
                                    .flex_none()
                                    .child(right),
                            ),
                    )
                    .children(error.map(|e| scaled_notice(e, &t)));
                track_hover(row, id)
            },
        );
        page.child(list)
    }

    fn notes_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let page = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(32.)))
            .child(scaled_page_header(
                "patch notes",
                "what changed in each release, newest first.",
                &t,
            ));
        let releases = match &self.releases {
            Load::Loading => return page.child(scaled_centered(tr("loading patch notes…"), &t)),
            Load::Failed(e) => {
                // One plain line carries the state; the raw error sits behind details.
                let detail = self.notes_error_detail;
                let raw = e.clone();
                return page.child(
                    scaled_centered(
                        tr("couldn't load patch notes. check the connection and try again in a few minutes."),
                        &t,
                    )
                    .child(
                        scaled_button("retry-notes", "try again", Kind::Secondary, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.fetch_releases();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        scaled_button(
                            "notes-error-detail",
                            if detail { "hide details" } else { "details" },
                            Kind::Ghost,
                            &t,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.notes_error_detail = !this.notes_error_detail;
                            cx.notify();
                        })),
                    )
                    .when(detail, |d| {
                        d.child(
                            div()
                                .max_w(px(560.))
                                .p(px(theme::chrome(12.)))
                                .bg(t.well)
                                .font_family(theme::MONO)
                                .text_size(px(theme::chrome(12.)))
                                .text_color(t.muted)
                                .child(raw),
                        )
                    }),
                );
            }
            Load::Ready(r) => r,
        };
        let list = self.long_list.clone().column(
            &self.content_scroll.handle,
            releases.len(),
            theme::chrome(10.),
            |_| false,
            |i| {
                let release = &releases[i];
                let summary = release
                    .name
                    .split_once(": ")
                    .map(|(_, rest)| rest.to_string())
                    .unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .relative()
                    .gap(px(theme::chrome(16.)))
                    .p(px(theme::chrome(20.)))
                    .mb(px(theme::chrome(10.)))
                    .bg(t.panel)
                    .border_2()
                    .border_color(t.outline)
                    .children(blocks::edges(t.bevel, t.lip, theme::BEVEL))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::chrome(16.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(theme::chrome(4.)))
                                    .child(version_tag(&release.tag).text_color(t.ink))
                                    .when(!summary.is_empty(), |d| {
                                        d.child(text(theme::UI).text_color(t.muted).child(summary))
                                    }),
                            )
                            .child(micro(release.date.clone()).flex_none().text_color(t.muted)),
                    )
                    .child(
                        div()
                            .max_w(px(640.))
                            .child(if release.body.trim().is_empty() {
                                text(theme::UI)
                                    .text_color(t.muted)
                                    .child(tr("no notes for this release."))
                                    .into_any_element()
                            } else {
                                markdown::render(&release.body, &t)
                            }),
                    )
            },
        );
        page.child(list)
    }
}

/// A thin bar. A known fraction eases from its previous value; an unknown one shuttles slowly.
/// Progress: a plate-coloured track filling with the accent; work of unknown length shuttles.
fn progress_bar(fraction: Option<(f32, f32)>, t: &Theme) -> Div {
    // Night: a thin accent line on a plate's colour, square like the art.
    let n = t.night;
    let bar = div()
        .absolute()
        .top_0()
        .bottom_0()
        .bg(plate::alpha(n.accent, 1.));
    let track = div()
        .relative()
        .flex_1()
        .h(px(6.))
        .bg(plate::alpha(n.card_hi, n.card_hi_alpha))
        .overflow_hidden();
    match fraction {
        Some((from, to)) => {
            let (from, to) = (from.clamp(0.02, 1.), to.clamp(0.02, 1.));
            if reduce_motion() {
                track.child(bar.left_0().w(relative(to)))
            } else {
                track.child(bar.left_0().with_animation(
                    ElementId::named_usize("bar", (to * 1000.) as usize),
                    Animation::new(theme::MOVE).with_easing(ease_out_quint()),
                    move |d, p| d.w(relative(from + (to - from) * p)),
                ))
            }
        }
        None if reduce_motion() => track.child(bar.left_0().w(relative(0.3))),
        None => track.child(
            bar.w(relative(0.3)).with_animation(
                "shuttle",
                Animation::new(Duration::from_millis(1600))
                    .repeat()
                    .with_easing(gpui::ease_in_out),
                |d, p| d.left(relative(-0.3 + 1.3 * p)),
            ),
        ),
    }
}

/// A progress track on scaled pages. Home retains the original track height.
fn scaled_progress_bar(fraction: Option<(f32, f32)>, t: &Theme) -> Div {
    progress_bar(fraction, t).h(px(theme::chrome(6.)))
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let size = window.viewport_size();
        self.viewport_w = size.width.into();
        self.viewport_h = size.height.into();
        theme::set_ui_scale(self.viewport_w, self.viewport_h);
        if specimen::wanted() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .bg(t.side)
                .children(titlebar::render(&t, window))
                .child(specimen::render(&t));
        }
        self.scale = window.scale_factor();
        self.perf.frame();
        if self.bench.as_ref().is_some_and(perf::Bench::scrolling) {
            self.bench_scroll(window);
        }
        self.servers.note_focus(window, cx);
        self.friend_focused = self.friend_focus.is_focused(window);
        self.mods.note_focus(window);
        self.github.note_focus(window);
        self.args_focused = self.args_focus.is_focused(window);
        self.proxy_focused = self.proxy_focus.is_focused(window);
        let content = match self.page {
            Page::Play => self.play_page(cx),
            Page::Instances => self.instances_page(cx),
            Page::Versions => self.versions_page(cx),
            Page::Mods => self.mods_page(cx),
            Page::Servers => self.servers_page(cx),
            Page::Notes => self.notes_page(cx),
            Page::Settings => self.settings_page(cx),
        };
        self.sky.free_replaced(window);
        self.ensure_stage_timer(cx);
        for image in self.stage_replaced.drain(..) {
            let _ = window.drop_image(image);
        }
        // The new page fades in and rises a few pixels.
        let content = div()
            .relative()
            .w_full()
            // Let the page shrink inside the padded flex row so long notices can wrap.
            .min_w_0()
            .child(content);
        let content = match reduce_motion() {
            true => content.into_any_element(),
            false => content
                .with_animation(
                    ElementId::named_usize("page", self.switches),
                    Animation::new(theme::ENTER).with_easing(ease_out_quint()),
                    |d, p| d.opacity(p).top(px(theme::RISE * (1. - p))),
                )
                .into_any_element(),
        };
        let (reveal, held) = self.opening_phase(window);
        let ui = ease_out_cubic((reveal - 0.3) / 0.7);
        if self.opening.is_none() && window.focused(cx).is_none() {
            window.focus(&self.root_focus, cx);
        }
        let (sky, next) = self.sky.render(
            &t.night,
            (size.width.into(), size.height.into()),
            window.scale_factor(),
            window.is_window_active(),
            Instant::now(),
        );
        if let Some(next) = next {
            self.wake_sky(next, cx);
        }
        CONTROL_HANDLES.with(|c| c.borrow_mut().fill(window, cx));
        let page_keys = self.modal_keys.is_none() && !self.asking_consent() && !self.account_menu;
        PAGE_SCROLL
            .with(|h| *h.borrow_mut() = page_keys.then(|| self.content_scroll.handle.clone()));
        let sidebar = self.sidebar(window, cx);
        let mut root = div()
            .id("root")
            .track_focus(&self.root_focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    // While the consent question covers the window, Tab walks its own controls
                    // only (both directions, wrapping) and the launcher's Escape and arrow
                    // shortcuts stay out of it. Nothing here answers the question.
                    // While it asks, Up/Down read the open example reports.
                    "up" | "down" if this.asking_consent() => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        this.collection.json_key_scroll(k.key.as_str() == "down");
                    }
                    "tab" if this.asking_consent() => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        this.consent_keys.cycle(k.modifiers.shift, window, cx);
                        // Keep the focused control on screen by its own measured
                        // position: every scrollable stop is a direct body child and is
                        // revealed by its child index; the first row is the body's top.
                        // The footer buttons live outside the scroll and need nothing.
                        match window.focused(cx) {
                            Some(f) if f == this.consent_keys.basic => {
                                this.collection.body_to_top()
                            }
                            Some(f) => {
                                if let Some(ix) = this.consent_keys.ask_child(&f) {
                                    this.collection.body_reveal(ix);
                                }
                            }
                            _ => {}
                        }
                    }
                    "escape" | "left" | "right" if this.asking_consent() => {}
                    // The account sheet closes like "not now"; nothing behind it hears the key.
                    "escape" if this.asking_owner() => this.close_owner_screen(),
                    // An open dialog holds the keyboard the way the question does: Tab
                    // walks only its registered controls, wrapping at both ends.
                    "tab" if this.modal_keys.is_some() => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        if let Some(m) = &this.modal_keys {
                            m.cycle(k.modifiers.shift, window, cx);
                        }
                    }
                    // The floating account menu owns Tab, but never clamps pointer focus.
                    "tab" if this.account_menu => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        this.account_menu_keys()
                            .cycle(k.modifiers.shift, window, cx);
                    }
                    "tab" => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        if k.modifiers.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                    }
                    "escape" if this.native_log_escape() => {}
                    "escape" if this.servers_escape() => {}
                    "escape" if this.instance_escape() => {}
                    "escape" if this.screenshot_escape() => {}
                    "escape" if this.confirm_escape() => {}
                    "escape" if this.account_menu => {
                        KEYBOARD.store(true, Ordering::Relaxed);
                        this.account_menu = false;
                        let opener = if this.account_menu_top {
                            "topbar-account"
                        } else {
                            "account"
                        };
                        let focus = CONTROL_HANDLES.with(|c| c.borrow().registered(opener.into()));
                        window.focus(focus.as_ref().unwrap_or(&this.root_focus), cx);
                    }
                    "escape" if this.home_chrome_escape() => {}
                    "left" if this.screenshot_step(false) => {}
                    "right" if this.screenshot_step(true) => {}
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .capture_any_mouse_down(|_, _, _| KEYBOARD.store(false, Ordering::Relaxed))
            // A fresh press anywhere ends a drag the window somehow kept:
            // capture on the root runs before the stage's bubble begin, so a
            // stage press still starts the new turn cleanly.
            .capture_any_mouse_down(cx.listener(|this, _: &gpui::MouseDownEvent, _, _| {
                this.stage_drag.release();
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(theme::FONT)
            .text_color(t.ink)
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .flex()
                    .size_full()
                    .opacity(ui)
                    .top(px(theme::RISE * (1. - ui)))
                    .child(sidebar)
                    .child(
                        div().flex().flex_col().flex_1().min_w_0().child(
                            self.content_scroll
                                .wrap(
                                    div()
                                        .id("content")
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .child(
                                            div()
                                                .flex()
                                                .w_full()
                                                .min_w_0()
                                                .px(px(theme::page_gutter()))
                                                .pt(px(if self.page == Page::Play {
                                                    0.
                                                } else {
                                                    theme::chrome(28.)
                                                }))
                                                .pb(px(theme::chrome(48.)))
                                                .child(content),
                                        ),
                                    &t,
                                )
                                .flex_1()
                                .min_h_0(),
                        ),
                    ),
            );
        // Drag-to-turn on the home stage, tracked at the window root: GPUI
        // dispatches mouse events only along the hovered hitbox's chain, so
        // stage-scoped (then page-scoped) handlers lost moves and releases the
        // moment the pointer left them. The root covers the whole window, so a
        // drag started on the stage keeps turning anywhere inside the window,
        // releases that land on the sidebar or any other element end it
        // (on_mouse_up), releases outside the window during the OS press-grab
        // end it too (on_mouse_up_out), and go() ends it on navigation.
        root = root
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                let at: (f32, f32) = (event.position.x.into(), event.position.y.into());
                match this
                    .stage_drag
                    .track(at, event.pressed_button == Some(gpui::MouseButton::Left))
                {
                    Track::Turn(dx, dy) => {
                        this.stage_touched = std::time::Instant::now();
                        this.stage_yaw += dx * 0.012;
                        this.stage_pitch = (this.stage_pitch + dy * 0.008).clamp(-0.15, 0.9);
                        cx.notify();
                    }
                    Track::Ended => cx.notify(),
                    Track::Idle => {}
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                    if let Some(clicked) = this.stage_drag.release_click() {
                        // A press-release that never turned the model is a click, and
                        // the player waves back (Luke, 2026-11-17).
                        if clicked {
                            this.stage_click_wave = Some(this.stage_t);
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                    if this.stage_drag.release() {
                        cx.notify();
                    }
                }),
            );
        self.modal_keys = None;
        if self.page == Page::Servers {
            if let Some(dialog) = self.create_dialog(cx) {
                root = root.child(dialog);
            }
        }
        root = self.import_drop_target(root, cx);
        root = root.children(self.import_note(cx));
        if let Some(dialog) = self.instance_dialog(cx) {
            root = root.child(dialog);
        }
        if let Some(panel) = self.native_log_panel(cx) {
            root = root.child(panel);
        }
        if self.page == Page::Play {
            if let Some(viewer) = self.screenshot_viewer(cx) {
                root = root.child(viewer);
            }
        }
        if self.asking_consent() {
            // The question holds the keyboard: focus lands inside it, and a blur (or a click
            // that took it elsewhere) comes straight back on this render.
            match window.focused(cx) {
                Some(f) if self.consent_keys.contains(&f) => {}
                _ => window.focus(&self.consent_keys.container, cx),
            }
            root = root.child(self.consent_screen(cx));
            self.consent_open = true;
        } else if self.consent_open {
            // Answered: hand the keyboard back to the window itself, once.
            self.consent_open = false;
            window.focus(&self.root_focus, cx);
        }
        // The account sheet registers its controls last (it is the topmost overlay), so the
        // clamp below sees whichever dialog is really on top.
        let owner_open = self.asking_owner();
        if owner_open {
            root = root.child(self.owner_screen(cx));
        }
        if !owner_open && self.owner_was_open {
            // Closed: hand the keyboard back to the window itself, once, as the data question does.
            window.focus(&self.root_focus, cx);
        }
        self.owner_was_open = owner_open;
        // A dialog gets the same courtesy, but only once the keyboard is in use:
        // a mouse click outside it never has the pointer's focus stolen back. The account
        // sheet holds the keyboard from the moment it shows, like the data question: a
        // first Enter never reaches the page behind it.
        if let Some(m) = &self.modal_keys {
            if owner_open || KEYBOARD.load(Ordering::Relaxed) {
                let inside = window.focused(cx).is_some_and(|f| m.contains(&f));
                if !inside {
                    if let Some(first) = m.order.first() {
                        window.focus(first, cx);
                    }
                }
            }
        }
        if let Some(opening) = &self.opening {
            // The wordmark arrives letter by letter, then gives way to the launcher; a click or
            // a key skips ahead.
            let gone = 1. - ease_out_cubic(reveal / 0.6);
            // Each letter is its own element for the stagger, so shaping spans none of them:
            // the display face's own pair kerns (units per em, from its GPOS) and the wordmark
            // token's tracking go on by hand, or the word reads letter-spaced, not set.
            // The wordmark grows with the window: its fixed size in the default window, up
            // to 190 px on a maximized 27" monitor. Width sets the size (the word must never
            // outgrow the window), height guards squat windows.
            // GPOS pair kerns from the rendered face (Bricolage Grotesque Display ExtraBold, upm 1000):
            // GO 0, OA -35, EC -22 match the font exactly. Two OPTICAL OVERRIDES, not font kerning:
            // AT=0 (font GPOS says -82, which crowds the T into the A at wordmark sizes) and
            // TT=+110 (the font's +23 with the wordmark's tracking left the two crossbars fused
            // into one bar at the opening's size; +110 leaves a clear gap like the other pairs).
            const WORDMARK_KERN: [f32; 7] = [0., -35., 0., 110., 0., -22., 0.]; // GO OA AT TT TE EC CH
            let word_size = (self.viewport_w * 0.072)
                .min(self.viewport_h * 0.19)
                .clamp(theme::WORDMARK.px * 0.5, 190.);
            let word = div()
                .flex()
                // One bundled display face keeps every letter in the wordmark consistent.
                .font_family(theme::DISPLAY_FONT)
                .text_size(px(word_size))
                .line_height(px(word_size))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(t.ink)
                .children("GOATTECH".chars().enumerate().map(|(i, c)| {
                    let at = held - i as f32 * theme::STAGGER.as_secs_f32() * 1.5;
                    let p = ease_out_cubic(at / theme::ENTER.as_secs_f32());
                    let kern = WORDMARK_KERN.get(i.wrapping_sub(1)).copied().unwrap_or(0.);
                    let shift = word_size * (theme::WORDMARK.tracking + kern / 1000.);
                    div()
                        .relative()
                        .opacity(p)
                        .top(px(theme::RISE * 2. * (1. - p)))
                        .when(i > 0, |d| d.ml(px(shift)))
                        .child(c.to_string())
                }));
            root = root.child(
                div()
                    .id("opening")
                    .track_focus(&opening.focus)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(t.page.opacity(gone))
                    .when(opening_blocks_pointer(reveal), |d| {
                        d.cursor_pointer().occlude()
                    })
                    .child(
                        div()
                            .relative()
                            .top(px(-24. * (1. - gone)))
                            .opacity(gone)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(32.))
                            .child(mark(word_size * (112. / 110.), &t))
                            .child(word),
                    )
                    .when(reveal == 0., |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.skip_opening();
                            cx.notify();
                        }))
                        .on_key_down(cx.listener(
                            |this, _: &KeyDownEvent, _, cx| {
                                this.skip_opening();
                                cx.notify();
                            },
                        ))
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .relative()
            .size_full()
            .bg(t.side)
            .child(sky)
            .children(titlebar::render(&t, window))
            .child(root.flex_1().min_h_0())
            .children(titlebar::resize_handles(window))
    }
}

impl Launcher {
    /// Where the opening is: the reveal's progress (1 when there is no opening) and how long
    /// the wordmark has been showing, in seconds.
    fn opening_phase(&mut self, window: &mut Window) -> (f32, f32) {
        let loaded = !matches!(self.releases, Load::Loading);
        let Some(opening) = &mut self.opening else {
            return (1., 10.);
        };
        let held = opening.started.get_or_insert_with(Instant::now).elapsed();
        if opening.reveal.is_none() && ((held >= OPENING_HOLD && loaded) || held >= OPENING_MAX) {
            opening.reveal = Some(Instant::now());
        }
        let reveal = opening.reveal.map_or(0., |at| {
            at.elapsed().as_secs_f32() / OPENING_REVEAL.as_secs_f32()
        });
        if reveal >= 1. {
            self.opening = None;
            return (1., 10.);
        }
        window.request_animation_frame();
        (reveal, held.as_secs_f32())
    }

    /// `horizon-launcher benchmark`: scroll the page a little on every frame, back to the top at
    /// the bottom, so the frame times measure scrolling.
    fn bench_scroll(&mut self, window: &mut Window) {
        let handle = &self.content_scroll.handle;
        let mut offset = handle.offset();
        offset.y -= px(24.);
        if -offset.y > handle.max_offset().y {
            offset.y = px(0.);
        }
        handle.set_offset(offset);
        window.request_animation_frame();
    }

    /// Draws the window again in `after`, when the sky next changes, unless a frame comes sooner.
    fn wake_sky(&mut self, after: Duration, cx: &mut Context<Self>) {
        let at = Instant::now() + after;
        if self.sky_wake.as_ref().is_some_and(|(when, _)| *when <= at) {
            return;
        }
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |this, cx| {
                this.sky_wake = None;
                cx.notify();
            });
        });
        self.sky_wake = Some((at, timer));
    }

    fn skip_opening(&mut self) {
        if let Some(opening) = &mut self.opening {
            opening.reveal.get_or_insert_with(Instant::now);
        }
    }
}

actions!(horizon_launcher, [Quit, CloseWindow]);

/// What closing the last window does: stop the servers this launcher started, send the telemetry,
/// exit. A game that is running keeps running. Cmd+Q goes through here too.
fn shut_down(cx: &mut App) {
    servers_page::stop_on_quit();
    telemetry::send_before_exit();
    cx.quit()
}

/// The macOS shortcuts: Cmd+Q quits, Cmd+W closes the window.
#[cfg(target_os = "macos")]
fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
    ]
}

#[cfg(not(target_os = "macos"))]
fn key_bindings() -> Vec<KeyBinding> {
    Vec::new()
}

/// The menu bar on macOS, where "Quit" belongs to the app menu.
fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "GoatTech Launcher".into(),
            items: vec![MenuItem::action("quit GoatTech Launcher", Quit)],
            disabled: false,
        },
        Menu {
            name: "window".into(),
            items: vec![MenuItem::action("close window", CloseWindow)],
            disabled: false,
        },
    ]
}

/// Claims the running mark for Java games and sync-group instances. A protected instance
/// whose mark cannot be claimed does NOT launch: a second, untracked game in the same
/// folder would be rewritten by a sync pass once the tracked run exits. The player sees
/// the refusal as the launch error.
fn claim_sync_mark(
    id: &str,
    home: &std::path::Path,
) -> Result<Option<horizon_launcher::config_sync::RunMark>, String> {
    let synced = instances::sync_membership_strict(id)
        .map_err(|e| format!("sync: instance store unreadable: {e}"))?
        .is_some();
    horizon_launcher::client_jar::claim_for_launch(
        instances::find(id)?.java.is_some(),
        synced,
        home,
    )
}

/// Records the game's pid in the sync mark (recovering a child lock poisoned by a
/// panicked thread). The caller decides what a recording failure means; it is never
/// silently ignored.
fn set_mark_child(
    mark: &horizon_launcher::config_sync::RunMark,
    r: &backend::Running,
) -> Result<(), String> {
    let child = r.child.lock().unwrap_or_else(|e| e.into_inner());
    mark.set_child(child.id())
}

/// The lost-guard retry is throttled: due immediately once, then every couple of
/// seconds while the guard stays lost.
fn guard_retry_due(last: Option<Instant>, now: Instant) -> bool {
    !last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2))
}

/// Stops a just-spawned game and CONFIRMS it: Ok means signalled and reaped, never
/// assumed. Either failure is an error and the caller keeps the run tracked.
fn stop_confirmed(r: &backend::Running) -> Result<(), String> {
    let mut child = r.child.lock().unwrap_or_else(|e| e.into_inner());
    child
        .kill()
        .map_err(|e| format!("could not stop the game process: {e}"))?;
    child
        .wait()
        .map_err(|e| format!("could not confirm the game process exited: {e}"))?;
    Ok(())
}

fn main() {
    // The basic-summaries default needs to know what was here before anything (installer,
    // cleanup, settings, CLI) could create or change it. Read-only.
    let basic_snapshot = horizon_launcher::basic_stats::Snapshot::take();
    if let Err(error) = console::attach_for_cli() {
        eprintln!("Could not restore the launcher's terminal streams: {error}");
        std::process::exit(1);
    }
    // Windows setup: `setup --quiet` / `uninstall --quiet` run here without a window, and never
    // reach the CLI parser below (so neither the MCP tools nor the completions list them).
    #[cfg(windows)]
    if let Some(code) = horizon_launcher::installer::run_quiet() {
        std::process::exit(code);
    }
    perf::process_started();
    backend::exe_path();
    #[cfg(windows)]
    backend::remove_replaced_binaries();
    // An install made under the earlier goattech names moves to the new ones (Windows only).
    #[cfg(windows)]
    horizon_launcher::installer::adopt_on_start();
    backend::cleanup_launcher_updates();
    // What the launcher downloads goes through the player's proxy, if they set one: the parts
    // that build their own agents (`horizon-port-pack`) are told before anything starts.
    horizon_launcher::proxy::announce(horizon_launcher::backend::Settings::load().proxy);
    if let Some(code) = cli::run() {
        std::process::exit(code);
    }
    gpui_platform::application()
        .with_assets(blocks::Assets)
        .run(move |cx: &mut App| {
            cx.text_system()
                .add_fonts(vec![
                    Cow::Borrowed(horizon_theme::fonts::GEIST_MONO),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_REGULAR),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_MEDIUM),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_SEMIBOLD),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_BOLD),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_DISPLAY_BOLD),
                    Cow::Borrowed(horizon_theme::fonts::BRICOLAGE_DISPLAY_EXTRABOLD),
                    Cow::Borrowed(horizon_theme::fonts::PIXEL_MEDIUM),
                    Cow::Borrowed(horizon_theme::fonts::PIXEL_SEMIBOLD),
                    Cow::Borrowed(horizon_theme::fonts::PIXEL_BOLD),
                ])
                .expect("bundled fonts");
            cx.bind_keys(key_bindings());
            cx.on_action(|_: &Quit, cx| shut_down(cx));
            // The key press is being handled inside the window, so the window can only be
            // removed once that update has finished.
            cx.on_action(|_: &CloseWindow, cx| {
                cx.defer(|cx| {
                    for window in cx.windows() {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                    }
                })
            });
            cx.set_menus(menus());
            // The setup exe (and `horizon-launcher.exe uninstall`) opens its own window instead.
            #[cfg(windows)]
            if let Some(mode) = horizon_launcher::installer::window_mode() {
                setup_page::open(mode, cx);
                return;
            }
            // Only the window applies the basic-summaries default, once, from the snapshot
            // taken before anything wrote. The CLI, status, completions and MCP never do.
            horizon_launcher::basic_stats::init_for_gui(basic_snapshot);
            let (initial_w, initial_h) = cx
                .primary_display()
                .map(|d| {
                    let visible = d.visible_bounds();
                    theme::initial_window_size(
                        f32::from(visible.size.width),
                        f32::from(visible.size.height),
                    )
                })
                .unwrap_or((1180., 760.));
            let bounds = Bounds::centered(None, size(px(initial_w), px(initial_h)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.), px(600.))),
                    titlebar: Some(titlebar::options()),
                    #[cfg(target_os = "linux")]
                    window_decorations: Some(gpui::WindowDecorations::Client),
                    app_id: Some("goattech-launcher".into()),
                    // GPUI draws a window without focus at most every 33 ms to save energy. A
                    // benchmark's window often starts without it (KDE keeps focus from windows
                    // a background process opens), and it measures drawing, not that limit.
                    inactive_frame_interval: if perf::Bench::wanted() {
                        None
                    } else {
                        WindowOptions::default().inactive_frame_interval
                    },
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| Launcher::new(window, cx)),
            )
            .expect("window");
            cx.on_window_closed(|cx, _| shut_down(cx)).detach();
            cx.activate(true);
        });
}

/// Whether the click `event` began with the mouse-down that closed a menu at `closed_at`.
/// A keyboard click never did.
fn closed_by_press(closed_at: Option<Point<Pixels>>, event: &ClickEvent) -> bool {
    matches!(event, ClickEvent::Mouse(click) if closed_at == Some(click.down.position))
}

/// A press that travels is a scroll drag, not a click: the release doesn't count.
fn drag_not_click(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => {
            let dx: f32 = (click.up.position.x - click.down.position.x).into();
            let dy: f32 = (click.up.position.y - click.down.position.y).into();
            dx * dx + dy * dy > 64.
        }
        _ => false,
    }
}

/// Whether the opening overlay takes the pointer: while the wordmark is held (nothing beneath it
/// shows) a press only skips the opening, instead of also pressing the hidden control under it.
fn opening_blocks_pointer(reveal: f32) -> bool {
    reveal == 0.
}

/// An inline confirm that Escape can back out of: an `Option` key or a plain flag.
trait Disarm {
    /// Clears it. Whether it was armed.
    fn disarm(&mut self) -> bool;
}

impl<T> Disarm for Option<T> {
    fn disarm(&mut self) -> bool {
        self.take().is_some()
    }
}

impl Disarm for bool {
    fn disarm(&mut self) -> bool {
        std::mem::take(self)
    }
}

/// Clears every slot, none skipped. Whether any was armed.
fn disarm_all(slots: &mut [&mut dyn Disarm]) -> bool {
    let mut any = false;
    for s in slots.iter_mut() {
        any |= s.disarm();
    }
    any
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_mojang_download_offer_keeps_the_version_that_failed() {
        assert_eq!(
            super::prepare_fix_after(true, true, Some("v-a")),
            Some(super::PrepareFix::Mojang("v-a".into()))
        );
        assert_eq!(super::prepare_fix_after(true, false, Some("v-a")), None);
        assert_eq!(super::prepare_fix_after(false, true, Some("v-a")), None);
    }

    /// Prepare failed for A, then an instance pinned to the missing B was selected: B's notice
    /// and Reinstall, never A's Mojang retry.
    #[test]
    fn a_missing_pin_outranks_an_older_prepare_error() {
        let gone = |tag: &str| format!("{tag} is gone");
        let a_failed = || Some("A's files are incomplete".to_string());
        let a_fix = || Some(super::PrepareFix::Mojang("v-a".into()));
        assert_eq!(
            super::prepare_notice_choice(Some("v-b"), a_failed(), a_fix(), gone),
            Some((
                "v-b is gone".into(),
                Some(super::PrepareFix::Reinstall("v-b".into()))
            ))
        );
        assert_eq!(
            super::prepare_notice_choice(None, a_failed(), a_fix(), gone),
            Some(("A's files are incomplete".into(), a_fix()))
        );
        assert_eq!(super::prepare_notice_choice(None, None, None, gone), None);
    }

    #[test]
    fn opening_overlay_blocks_the_pointer_only_while_the_wordmark_is_opaque() {
        // Held: the wordmark covers everything, so a press must not reach the hidden controls.
        assert!(super::opening_blocks_pointer(0.));
        // Revealing: the launcher shows through and its controls take presses.
        assert!(!super::opening_blocks_pointer(0.01));
        assert!(!super::opening_blocks_pointer(0.5));
        assert!(!super::opening_blocks_pointer(1.));
    }

    #[test]
    fn disarm_all_reports_any_armed_slot_and_clears_all() {
        use super::{disarm_all, Disarm};
        // Each of the ten confirm shapes, armed one at a time, then all together.
        for armed in 0..10 {
            let mut o: [Option<String>; 8] = Default::default();
            let mut b = [false; 2];
            if armed < 8 {
                o[armed] = Some("x".into());
            } else {
                b[armed - 8] = true;
            }
            let [o0, o1, o2, o3, o4, o5, o6, o7] = &mut o;
            let [b0, b1] = &mut b;
            let mut slots: [&mut dyn Disarm; 10] = [o0, o1, o2, o3, o4, o5, o6, o7, b0, b1];
            assert!(disarm_all(&mut slots), "slot {armed} armed");
            assert!(!disarm_all(&mut slots), "slot {armed} cleared");
        }
        let mut o: [Option<u8>; 8] = [Some(1); 8];
        let mut b = [true; 2];
        let [o0, o1, o2, o3, o4, o5, o6, o7] = &mut o;
        let [b0, b1] = &mut b;
        let mut slots: [&mut dyn Disarm; 10] = [o0, o1, o2, o3, o4, o5, o6, o7, b0, b1];
        assert!(disarm_all(&mut slots));
        assert!(
            o.iter().all(Option::is_none) && b == [false; 2],
            "all armed at once are all cleared"
        );
    }

    #[test]
    fn disarm_all_with_nothing_armed_falls_through() {
        use super::{disarm_all, Disarm};
        let mut o: [Option<u8>; 2] = [None, None];
        let mut b = false;
        let [o0, o1] = &mut o;
        let mut slots: [&mut dyn Disarm; 3] = [o0, o1, &mut b];
        assert!(!disarm_all(&mut slots));
        assert!(!disarm_all(&mut []));
    }

    #[test]
    fn escape_disarms_only_an_armed_confirm() {
        let mut armed = Some("world".to_string());
        assert!(super::Disarm::disarm(&mut armed));
        assert!(armed.is_none());
        // Nothing armed: Escape falls through to the next handler.
        assert!(!super::Disarm::disarm(&mut armed));
    }

    #[test]
    fn control_slots_reclaim_past_the_pool_size() {
        use super::IdSlots;
        let mut s = IdSlots::new(384);
        // 2000 cumulative ids, 100 alive per render: every one gets a slot.
        for round in 0..20u32 {
            s.begin(|_| false);
            for i in 0..100u32 {
                let id = gpui::ElementId::Name(format!("c-{round}-{i}").into());
                assert!(
                    s.slot_for(id).is_some(),
                    "round {round} id {i} lost its slot"
                );
            }
        }
    }

    #[test]
    fn control_lookup_does_not_allocate_or_keep_stale_controls_alive() {
        let mut s = super::IdSlots::new(2);
        s.begin(|_| false);
        let id = gpui::ElementId::from("menu-row");
        assert_eq!(s.registered(&id), None);
        let slot = s.slot_for(id.clone());
        assert_eq!(s.registered(&id), slot);
        s.begin(|_| false);
        assert_eq!(s.registered(&id), slot);
        s.begin(|_| true);
        assert_eq!(
            s.registered(&id),
            None,
            "a retained slot is not a drawn control"
        );
        assert_eq!(s.free.len(), 1, "lookup never consumes a slot");
    }

    #[test]
    fn control_slots_are_stable_and_never_alias() {
        use super::IdSlots;
        let mut s = IdSlots::new(8);
        s.begin(|_| false);
        let a = s.slot_for(gpui::ElementId::Name("a".into()));
        let b = s.slot_for(gpui::ElementId::Name("b".into()));
        assert!(a.is_some() && b.is_some() && a != b);
        assert_eq!(
            s.slot_for(gpui::ElementId::Name("a".into())),
            None,
            "same id twice in a render"
        );
        s.begin(|_| false);
        assert_eq!(
            s.slot_for(gpui::ElementId::Name("a".into())),
            a,
            "stable across renders"
        );
        // Unseen for two renders frees the slot unless it holds focus.
        s.begin(|slot| Some(slot) == b);
        s.begin(|slot| Some(slot) == b);
        assert_eq!(
            s.slot_for(gpui::ElementId::Name("b".into())),
            b,
            "focused slot is kept"
        );
    }

    #[test]
    fn stage_drag_turns_only_from_a_stage_press() {
        use super::{StageDrag, Track};
        let mut d = StageDrag::default();
        // A held-button move with no stage press turns nothing and starts nothing.
        assert!(matches!(d.track((100., 100.), true), Track::Idle));
        assert!(matches!(d.track((400., 100.), true), Track::Idle));
        d.begin((100., 100.));
        assert!(
            matches!(d.track((120., 110.), true), Track::Turn(dx, dy) if dx == 20. && dy == 10.)
        );
    }

    #[test]
    fn stage_drag_release_click_tells_a_click_from_a_turn() {
        use super::{StageDrag, Track, CLICK_SLACK};
        // No press: nothing to release.
        let mut d = StageDrag::default();
        assert_eq!(d.release_click(), None);
        // Press and release without a move: a click.
        d.begin((100., 100.));
        assert_eq!(d.release_click(), Some(true));
        // A wiggle inside the slack still counts as a click.
        d.begin((100., 100.));
        assert!(matches!(d.track((101., 101.), true), Track::Turn(..)));
        assert_eq!(d.release_click(), Some(true));
        // A move past the slack is a turn, never a click.
        d.begin((100., 100.));
        assert!(matches!(
            d.track((100. + CLICK_SLACK + 1., 100.), true),
            Track::Turn(..)
        ));
        assert_eq!(d.release_click(), Some(false));
        // Small moves add up: two inside-slack wiggles past the slack together are a turn.
        d.begin((100., 100.));
        assert!(matches!(d.track((102., 100.), true), Track::Turn(..)));
        assert!(matches!(d.track((104., 100.), true), Track::Turn(..)));
        assert_eq!(d.release_click(), Some(false));
        // A fresh press resets the count.
        d.begin((200., 200.));
        assert_eq!(d.release_click(), Some(true));
    }

    #[test]
    fn stage_drag_release_anywhere_ends_it_without_stale_coords() {
        use super::{StageDrag, Track};
        let mut d = StageDrag::default();
        d.begin((680., 350.));
        // Drag off the stage; the release lands outside the stage but the root
        // reports it. A later held-button move must not turn from the stale point.
        assert!(matches!(d.track((1100., 350.), true), Track::Turn(..)));
        assert!(d.release());
        assert!(!d.release());
        assert!(matches!(d.track((690., 350.), true), Track::Idle));
        assert!(matches!(d.track((695., 350.), true), Track::Idle));
    }

    #[test]
    fn stage_keys_wave_and_turn_and_ignore_the_rest() {
        use crate::{stage_key, StageKey, STAGE_KEY_TURN};
        let k = |key| stage_key(key, false, false);
        assert_eq!(k("enter"), Some(StageKey::Wave));
        assert_eq!(k("space"), Some(StageKey::Wave));
        assert_eq!(k("left"), Some(StageKey::Turn(-STAGE_KEY_TURN)));
        assert_eq!(k("right"), Some(StageKey::Turn(STAGE_KEY_TURN)));
        for other in ["tab", "escape", "up", "down", "a", ""] {
            assert_eq!(k(other), None, "{other}");
        }
        // Auto-repeat: a held arrow keeps turning, a held Enter or Space waves once.
        assert_eq!(
            stage_key("right", true, false),
            Some(StageKey::Turn(STAGE_KEY_TURN))
        );
        assert_eq!(stage_key("enter", true, false), None);
        assert_eq!(stage_key("space", true, false), None);
        // A chord (Ctrl, Alt, Command or Fn) is a shortcut, not ours.
        for key in ["enter", "space", "left", "right"] {
            assert_eq!(stage_key(key, false, true), None, "{key}");
        }
    }

    /// The contract for a repaint gap `dt`: the arm blends between idle and wave with a
    /// smoothstep over `blend` seconds, whose steepest slope is 1.5/blend, so one frame moves
    /// it at most 1.5 * delta / blend * dt, plus what the idle sway itself moves. The stage's
    /// fastest blend is the click wave's 0.35 s blend-in. The bound comes from the poses'
    /// own arm range, not from watching steps. (A fixed 0.4 rad bound I first guessed failed
    /// in CI at 0.52 rad: it ignored that the blend is only 0.35 s.)
    #[test]
    fn stage_frames_keep_the_wave_arm_within_its_blend_slope() {
        use crate::player_model::Pose;
        let blend = 0.35f32;
        let mut delta = 0f32;
        let mut t = 0f32;
        while t < 14. {
            delta = delta.max((Pose::wave(t).arm_r - Pose::idle(t).arm_r).abs());
            t += 0.01;
        }
        let worst = |f: &dyn Fn(f32) -> f32, dt: f32| {
            let (mut w, mut t) = (0f32, 3f32);
            while t < 11. {
                w = w.max((f(t + dt) - f(t)).abs());
                t += dt;
            }
            w
        };
        let idle = |t: f32| Pose::idle(t).arm_r;
        let stage = |t: f32| Pose::stage(t).arm_r;
        let click = |t: f32| Pose::click_wave(t, t - 3.).map_or(Pose::stage(t).arm_r, |p| p.arm_r);
        for dt in [crate::STAGE_FRAME_MS as f32 / 1000., 0.08] {
            let bound = 1.5 * delta / blend * dt + worst(&idle, dt) + 1e-3;
            for (name, f) in [("stage", &stage as &dyn Fn(f32) -> f32), ("click", &click)] {
                let w = worst(f, dt);
                assert!(
                    w <= bound,
                    "{name} at {dt}s: {w} rad over the bound {bound}"
                );
            }
        }
        // A shorter gap moves the arm less per frame: that is what the timer buys.
        let fast = crate::STAGE_FRAME_MS as f32 / 1000.;
        assert!(worst(&click, fast) * 1.5 < worst(&click, 0.08));
    }

    #[test]
    fn a_turned_model_eases_back_to_face_the_camera_the_short_way() {
        use crate::{ease_back, STAGE_EASE_RATE};
        let tau = std::f32::consts::TAU;
        let run = |mut y: f32, mut p: f32, dt: f32, secs: f32| {
            let mut t = 0.;
            while t < secs {
                (y, p) = ease_back(y, p, dt);
                t += dt;
            }
            (y, p)
        };
        // Just short of a full turn eases forward to one whole turn, not back through 0.
        let (y, _) = ease_back(5.9, 0., 0.033);
        assert!(y > 5.9 && y < tau);
        // A small turn eases back to 0; a negative one forward to 0.
        let (y, _) = ease_back(0.5, 0., 0.033);
        assert!(y < 0.5 && y > 0.);
        let (y, _) = ease_back(-0.5, 0., 0.033);
        assert!(y > -0.5 && y < 0.);
        // It arrives exactly, pitch included (looking down or up).
        for (y0, p0) in [(0.5, 0.6), (-2.0, -0.15), (5.9, 0.9), (3.0, 0.)] {
            let (y, p) = run(y0, p0, 0.033, 8.);
            let target = (y0 / tau).round() * tau;
            assert_eq!((y, p), (target, 0.), "from {y0},{p0}");
        }
        // The path does not depend on the frame gap. Run whole steps, so the elapsed
        // time is exactly steps * dt, and compare with the closed form exp(-rate * t).
        let steps = |dt: f32, n: u32| {
            let mut y = 1.0f32;
            for _ in 0..n {
                (y, _) = ease_back(y, 0., dt);
            }
            y
        };
        for (dt, n) in [(0.033f32, 30u32), (0.08, 12)] {
            let want = (-STAGE_EASE_RATE * dt * n as f32).exp();
            assert!((steps(dt, n) - want).abs() < 1e-4, "dt {dt} x {n}");
        }
    }

    #[test]
    fn the_ease_waits_for_idle_and_yields_to_drag_and_reduce_motion() {
        use crate::{stage_ease, stage_touch, STAGE_EASE_DELAY, STAGE_EASE_MAX_DT};
        let (y, p) = (1.0f32, 0.4f32);
        // Just under the delay nothing moves; at it, the first step moves both.
        assert_eq!(stage_ease(y, p, false, false, 2.499, 0.033), (y, p));
        let (ey, ep) = stage_ease(y, p, false, false, STAGE_EASE_DELAY, 0.033);
        assert!(ey < y && ep < p);
        // A held drag and Reduce motion each stop it, however long the idle.
        assert_eq!(stage_ease(y, p, true, false, 60., 0.033), (y, p));
        assert_eq!(stage_ease(y, p, false, true, 60., 0.033), (y, p));
        // Holding restarts the idle clock every frame, so a long hold does not ease on release.
        let t0 = std::time::Instant::now();
        let later = t0 + std::time::Duration::from_secs(30);
        assert_eq!(stage_touch(true, t0, None, later), later);
        assert_eq!(stage_touch(false, t0, None, later), t0);
        // A key or drag turn is a touch at "now": zero idle, so no ease on that frame.
        assert_eq!(stage_ease(y, p, false, false, 0., 0.033), (y, p));
        // A long frame (a stall, or the first frame back on Play) steps as the capped gap.
        let capped = stage_ease(y, p, false, false, 10., STAGE_EASE_MAX_DT);
        assert_eq!(stage_ease(y, p, false, false, 10., 5.0), capped);
        assert_eq!(stage_ease(y, p, false, false, 10., -1.0), (y, p));
        // Gaps within the cap are frame-gap independent: 3 x 33 ms against one 99 ms step.
        let (a, _) = (0..3).fold((y, p), |(y, p), _| {
            stage_ease(y, p, false, false, 10., 0.033)
        });
        let (b, _) = stage_ease(y, p, false, false, 10., 0.099);
        assert!((a - b).abs() < 1e-4);
    }

    #[test]
    fn the_ease_wait_runs_from_the_release_not_the_next_frame() {
        use crate::{stage_ease, stage_touch, StageDrag, Track};
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let idle = |touched: Instant, now: Instant| now.duration_since(touched).as_secs_f32();
        let eases = |touched: Instant, now: Instant| {
            stage_ease(1., 0.4, false, false, idle(touched, now), 0.033) != (1., 0.4)
        };
        // Press at t0, a held frame at t0, a 30 s stall, release at 30 s, the next frame 33 ms
        // later: no ease until 2.5 s after the release.
        let mut d = StageDrag::default();
        d.begin_at((0., 0.), t0);
        let mut touched = stage_touch(d.last.is_some(), t0, d.touch.take(), t0);
        assert!(d.release_at(ms(30_000)));
        touched = stage_touch(d.last.is_some(), touched, d.touch.take(), ms(30_033));
        assert_eq!(touched, ms(30_000));
        assert!(!eases(touched, ms(30_033)));
        assert!(!eases(touched, ms(32_499)));
        assert!(eases(touched, ms(32_500)));
        // The same when the window reports the release as a hover move without the button.
        let mut d = StageDrag::default();
        d.begin_at((0., 0.), t0);
        let touched = stage_touch(true, t0, d.touch.take(), t0);
        assert!(matches!(
            d.track_at((1., 1.), false, ms(30_000)),
            Track::Ended
        ));
        let touched = stage_touch(false, touched, d.touch.take(), ms(30_033));
        assert_eq!(touched, ms(30_000));
        // A press and release between two frames on a long-idle model restarts the wait.
        let mut d = StageDrag::default();
        let old = t0;
        d.begin_at((0., 0.), ms(60_000));
        assert!(d.release_at(ms(60_010)));
        let touched = stage_touch(false, old, d.touch.take(), ms(60_033));
        assert_eq!(touched, ms(60_010));
        assert!(!eases(touched, ms(60_033)));
        // A release with no drag (a stray mouse-up) changes nothing.
        let mut d = StageDrag::default();
        assert!(!d.release_at(ms(70_000)));
        assert_eq!(stage_touch(false, old, d.touch.take(), ms(70_033)), old);
    }

    #[test]
    fn the_stage_timer_runs_on_play_only() {
        use crate::Page;
        for (page, _, _) in Page::ALL {
            assert_eq!(crate::stage_repaints(page), page == Page::Play);
        }
    }

    #[test]
    fn stage_drag_hover_without_button_clears_a_missed_release() {
        use super::{StageDrag, Track};
        let mut d = StageDrag::default();
        d.begin((680., 350.));
        assert!(matches!(d.track((700., 350.), true), Track::Turn(..)));
        // The release was never reported: the next hover ends the drag instead
        // of turning from stale coordinates.
        assert!(matches!(d.track((705., 350.), false), Track::Ended));
        assert!(matches!(d.track((710., 350.), false), Track::Idle));
    }

    #[test]
    fn a_menu_button_stays_closed_after_the_press_that_closed_its_menu() {
        use super::closed_by_press;
        use gpui::{point, px, ClickEvent, KeyboardClickEvent, MouseClickEvent, MouseDownEvent};
        let click = |x: f32| {
            ClickEvent::Mouse(MouseClickEvent {
                down: MouseDownEvent {
                    position: point(px(x), px(20.)),
                    ..MouseDownEvent::default()
                },
                ..MouseClickEvent::default()
            })
        };
        let closed_at = Some(point(px(10.), px(20.)));
        // The press on the button that closed the open menu: it stays closed.
        assert!(closed_by_press(closed_at, &click(10.)));
        // A later press, or one with no menu closed, toggles as before.
        assert!(!closed_by_press(closed_at, &click(11.)));
        assert!(!closed_by_press(None, &click(10.)));
        let keyboard = ClickEvent::Keyboard(KeyboardClickEvent::default());
        assert!(!closed_by_press(closed_at, &keyboard));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cmd_q_quits_and_cmd_w_closes_the_window() {
        use super::{key_bindings, CloseWindow, Quit};
        use gpui::{Keymap, Keystroke};
        let keymap = Keymap::new(key_bindings());
        let key = |s: &'static str| [Keystroke::parse(s).unwrap()];
        let (hit, _) = keymap.bindings_for_input(&key("cmd-q"), &[]);
        assert!(hit.iter().any(|b| b.action().partial_eq(&Quit)));
        let (hit, _) = keymap.bindings_for_input(&key("cmd-w"), &[]);
        assert!(hit.iter().any(|b| b.action().partial_eq(&CloseWindow)));
    }

    #[test]
    fn a_second_version_can_be_removed_while_another_deletes() {
        let installed = ["v0.2.97".to_string(), "v0.2.76".to_string()];
        let removing = ["v0.2.97".to_string()];
        assert!(super::removable(&installed, None, &removing, "v0.2.76"));
        assert!(!super::removable(&installed, None, &removing, "v0.2.97"));
        assert!(!super::removable(
            &installed,
            Some("v0.2.76"),
            &[],
            "v0.2.76"
        ));
        assert!(!super::removable(&installed, None, &[], "v0.2.85"));
    }

    #[test]
    fn the_selection_survives_a_removal_or_moves_to_the_newest_left() {
        let left = ["v0.2.49".to_string(), "v0.2.48".to_string()];
        let pick =
            |saved: Option<&str>| super::selection_after_removal(&left, saved.map(String::from));
        assert_eq!(pick(Some("v0.2.48")).as_deref(), Some("v0.2.48"));
        assert_eq!(pick(Some("v0.2.47")).as_deref(), Some("v0.2.49"));
        assert_eq!(pick(None).as_deref(), Some("v0.2.49"));
        assert_eq!(
            super::selection_after_removal(&[], Some("v0.2.47".into())),
            None
        );
    }

    /// An owner's Play works on a version not prepared yet: it prepares it (downloading
    /// Minecraft from Mojang when this computer has no install), then plays. Without an owner
    /// it stays off: signing in comes first.
    #[test]
    fn play_prepares_first_for_an_owner() {
        use super::{play_press, PlayPress};
        assert_eq!(play_press(true, Some(true), false), PlayPress::Play);
        assert_eq!(play_press(true, None, false), PlayPress::Play);
        assert_eq!(
            play_press(false, Some(true), false),
            PlayPress::PrepareThenPlay
        );
        assert_eq!(play_press(false, Some(false), false), PlayPress::Nothing);
        assert_eq!(play_press(false, None, false), PlayPress::Nothing);
        assert_eq!(play_press(false, Some(true), true), PlayPress::Nothing);
        assert_eq!(play_press(true, Some(true), true), PlayPress::Nothing);
    }

    /// A Play pressed before the version was prepared starts it after the preparation only when
    /// nothing else is up: a failed preparation, missing files, or a game that started meanwhile
    /// (a Java instance, a Join) each drop the queued Play.
    #[test]
    fn queued_play_starts_only_when_nothing_is_running() {
        use super::queued_play_starts;
        assert!(queued_play_starts(false, true, false));
        assert!(!queued_play_starts(true, true, false), "failed prepare");
        assert!(!queued_play_starts(false, false, false), "files missing");
        assert!(!queued_play_starts(false, true, true), "a game is up");
    }

    /// The instance cards' Play is as busy-gated as Home's: while a preparation or a game runs
    /// it does nothing, so it cannot queue a second preparation over the first or replace
    /// the queued Play (#18683). Source pin: the card passes `play_busy()`, never a literal.
    #[test]
    fn card_play_is_gated_on_busy_like_home() {
        use super::{card_play_press, play_press, PlayPress};
        // Busy: no press at all, so the handler selects nothing and queues nothing.
        for (prepared, owner) in [(true, Some(true)), (false, Some(true)), (false, None)] {
            assert_eq!(card_play_press(prepared, owner, true), None);
            // Idle: exactly Home's table.
            assert_eq!(
                card_play_press(prepared, owner, false),
                Some(play_press(prepared, owner, false))
            );
        }
        assert_eq!(
            card_play_press(false, Some(true), false),
            Some(PlayPress::PrepareThenPlay)
        );
        // Queued instance A, preparing; a Play on B is busy: no press, so A's queued identity
        // and the single preparer stay (the handler checks busy before select_instance).
        let mut queued = Some("A".to_string());
        let mut selected = "A".to_string();
        let mut preparers = 1;
        if let Some(press) = card_play_press(false, Some(true), true) {
            selected = "B".to_string();
            if press == PlayPress::PrepareThenPlay {
                queued = Some("B".to_string());
                preparers += 1;
            }
        }
        assert_eq!(
            (queued.as_deref(), selected.as_str(), preparers),
            (Some("A"), "A", 1)
        );
        let source = include_str!("instances_page.rs");
        let handler = source
            .find("card_play_press(ready, this.owner, this.play_busy())")
            .expect("the card's Play asks card_play_press with the busy state");
        let select = source[handler..].find("this.select_instance(&play)");
        assert!(select.is_some(), "the card selects after the busy check");
        assert!(
            !source.contains("play_press(ready, this.owner, false)"),
            "no card passes busy = false"
        );
        // The enclosing card's click selects too; the button's handler must stop it first.
        let stop = source[..handler].rfind("cx.stop_propagation();");
        let card_click = source[handler..].find("this.select_instance(&card)");
        assert!(
            stop.is_some_and(|at| handler - at < 400),
            "the button stops the card's click"
        );
        assert!(
            card_click.is_some(),
            "the card's own click still selects, after"
        );
    }

    /// A queued Play dropped because a game is up is said, not silent; a failed preparation
    /// already says why, and a start that happens is not a cancel.
    #[test]
    fn queued_play_cancel_is_said_only_for_a_game_up() {
        use super::queued_play_canceled;
        assert!(queued_play_canceled(false, true, true));
        assert!(!queued_play_canceled(false, true, false), "it starts");
        assert!(!queued_play_canceled(true, true, true), "failed says why");
        assert!(!queued_play_canceled(false, false, true), "files missing");
    }

    /// A server's Join (and every other shortcut) waits like Play: not while the version's
    /// first download and preparation run (#horizon-bugs, 0.2.23: a white window opened).
    #[test]
    fn shortcuts_start_only_when_play_would() {
        use super::starts_now;
        assert!(starts_now(true, false, false));
        assert!(
            !starts_now(false, true, false),
            "first-time setup under way"
        );
        assert!(!starts_now(true, true, false), "prepared again under way");
        assert!(!starts_now(false, false, false), "not prepared");
        assert!(!starts_now(true, false, true), "already running");
    }

    /// Home's status word is the selected instance's own: the instance actually started reads
    /// running/starting, any other selection keeps "launch" (upstream horizon #21074).
    #[test]
    fn home_status_word_belongs_to_the_instance_actually_started() {
        use super::home_status_active;
        // Running: the started instance reads it, another selection does not.
        assert!(home_status_active(Some("a"), None, Some("a")));
        assert!(!home_status_active(Some("b"), None, Some("a")));
        // Starting, Java path (the string is the instance's id): same scoping.
        assert!(home_status_active(Some("a"), Some(("a", None)), None));
        assert!(!home_status_active(Some("b"), Some(("a", None)), None));
        // Starting, Horizon path (a version tag): the recorded instance id decides.
        assert!(home_status_active(
            Some("a"),
            Some(("v13", Some("a"))),
            None
        ));
        assert!(!home_status_active(
            Some("b"),
            Some(("v13", Some("a"))),
            None
        ));
        // Two instances can share a version tag, and an instance id can equal one: the tag is
        // never compared.
        assert!(!home_status_active(
            Some("v13"),
            Some(("v13", Some("a"))),
            None
        ));
        assert!(home_status_active(
            Some("a"),
            Some(("v13", Some("a"))),
            None
        ));
        assert!(!home_status_active(Some("b"), Some(("v13", None)), None));
        // Nothing selected or nothing going: no status word.
        assert!(!home_status_active(None, None, Some("a")));
        assert!(!home_status_active(Some("a"), None, None));
    }

    #[test]
    fn removal_failures_stay_with_their_account_until_that_removal_succeeds() {
        use super::{account_removal_result, sign_in_change, SignInState};
        let mut errors = std::collections::HashMap::new();
        assert_eq!(
            account_removal_result(&mut errors, "one", Err("keychain locked".into())),
            None
        );
        assert_eq!(
            account_removal_result(&mut errors, "two", Err("save denied".into())),
            None
        );
        let mut shown = None;
        for _ in 0..3 {
            sign_in_change(
                &mut shown,
                SignInState::Done(Err("sign-in cancelled".into())),
            );
        }
        assert_eq!(
            errors.get("one").map(String::as_str),
            Some("keychain locked")
        );
        assert_eq!(errors.get("two").map(String::as_str), Some("save denied"));
        assert_eq!(
            account_removal_result(&mut errors, "one", Ok(false)),
            Some(false)
        );
        assert!(!errors.contains_key("one"));
        assert_eq!(errors.get("two").map(String::as_str), Some("save denied"));
        assert_eq!(
            account_removal_result(&mut errors, "two", Ok(true)),
            Some(true)
        );
        assert!(errors.is_empty());
        assert!(matches!(shown, Some(SignInState::Done(Err(_)))));
    }

    #[test]
    fn failed_game_name_save_keeps_the_name_and_its_error_across_sign_in_polls() {
        use super::{game_name_result, sign_in_change, SignInState};
        let mut name = Some("Player12345".to_string());
        let mut error = None;
        game_name_result(&mut name, &mut error, Err("name file is read-only".into()));
        let mut shown = None;
        for _ in 0..3 {
            sign_in_change(
                &mut shown,
                SignInState::Done(Err("sign-in cancelled".into())),
            );
        }
        assert_eq!(name.as_deref(), Some("Player12345"));
        assert_eq!(error.as_deref(), Some("name file is read-only"));
        game_name_result(&mut name, &mut error, Ok("Player54321".into()));
        assert_eq!(name.as_deref(), Some("Player54321"));
        assert!(error.is_none());
        assert!(matches!(shown, Some(SignInState::Done(Err(_)))));
    }

    #[test]
    fn a_completed_sign_in_is_handled_once_across_ui_polls() {
        use super::{sign_in_change, SignInState};
        let mut shown = None;
        let completed = SignInState::Done(Ok(horizon_launcher::account::Account {
            uuid: "11111111111111111111111111111111".into(),
            name: "TestAccount".into(),
            skin: None,
            cape: None,
        }));
        assert!(sign_in_change(&mut shown, SignInState::Starting).is_some());
        assert!(sign_in_change(&mut shown, SignInState::Starting).is_none());
        let mut account_reloads = 0;
        for _ in 0..100 {
            if matches!(
                sign_in_change(&mut shown, completed.clone()),
                Some(SignInState::Done(Ok(_)))
            ) {
                account_reloads += 1;
            }
        }
        assert_eq!(
            account_reloads, 1,
            "completed sign-in must not restart account checks every frame"
        );
        let failed = SignInState::Done(Err("Sign-in cancelled".into()));
        assert!(sign_in_change(&mut shown, failed.clone()).is_some());
        assert!(sign_in_change(&mut shown, failed).is_none());
    }

    #[test]
    fn the_app_menu_has_quit() {
        let menus = super::menus();
        assert_eq!(menus[0].name, "GoatTech Launcher");
        assert!(matches!(
            &menus[0].items[0],
            gpui::MenuItem::Action { name, .. } if name == "quit GoatTech Launcher"
        ));
    }

    #[test]
    fn the_lost_guard_retry_is_throttled() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        assert!(super::guard_retry_due(None, t0), "due immediately once");
        assert!(!super::guard_retry_due(
            Some(t0),
            t0 + Duration::from_millis(500)
        ));
        assert!(super::guard_retry_due(
            Some(t0),
            t0 + Duration::from_secs(3)
        ));
    }

    #[test]
    fn the_offline_name_is_read_from_its_key() {
        use super::player_name;
        assert_eq!(
            player_name("name:Player63010\n").as_deref(),
            Some("Player63010")
        );
        assert_eq!(player_name("name:Steve\r\n").as_deref(), Some("Steve"));
        assert_eq!(player_name("Player63010\n"), None);
        assert_eq!(player_name(""), None);
    }

    #[test]
    fn counts_get_thousands_separators() {
        let shown: Vec<String> = [0, 7, 999, 1000, 12_300, 1_234_500]
            .into_iter()
            .map(super::thousands)
            .collect();
        assert_eq!(shown, ["0", "7", "999", "1,000", "12,300", "1,234,500"]);
    }
}

#[cfg(test)]
mod switch_scale_tests {
    #[test]
    fn switch_endpoints_keep_equal_insets_inside_fixed_borders() {
        for (scale, want) in [
            (1., (56., 30., 22., 2., 26.)),
            (1.2, (67.2, 36., 26.4, 2.8, 31.2)),
        ] {
            let (width, height, knob, inset, travel) = super::switch_geometry(scale);
            for (got, expected) in [
                (width, want.0),
                (height, want.1),
                (knob, want.2),
                (inset, want.3),
                (travel, want.4),
            ] {
                assert!((got - expected).abs() < 0.00002);
            }
            assert!((height - 4. - knob - 2. * inset).abs() < 0.00002);
            assert!((width - 4. - (inset + travel + knob) - inset).abs() < 0.00002);
        }
    }
}
