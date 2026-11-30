//! Instances in the window (`horizon_launcher::instances`): the sidebar's list, by group, and the
//! dialog that makes one (empty, or a copy of the selected one) or changes its name, group and
//! icon.
use super::*;
use gpui::RenderImage;
use horizon_launcher::config_sync;
use horizon_launcher::instances::{self, Icon, Instance, Kind as InstanceKind};

/// The Instances page's card: width and banner strip height, logical pixels. Wide enough that
/// a card reads as the page's main content on a large screen, not a small tile.
const CARD_W: f32 = 360.;
/// A card's width at the window's UI scale (theme::ui_scale): 360 at and below 1028x780.
fn card_w() -> f32 {
    CARD_W * theme::ui_scale_current()
}
const CARD_BANNER_H: f32 = 84.;
use horizon_launcher::{other_launchers, sources};
use servers_page::Field;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Footer actions rendered by the instance dialog, in keyboard order.
fn instance_footer_controls(editing: bool, busy: bool) -> Vec<&'static str> {
    let mut order = Vec::new();
    if !editing && !busy {
        order.push("instance-import");
    }
    order.extend(["instance-cancel", "instance-save"]);
    order
}

/// Textures offered as icons, when the player's prepared files hold them: block faces and items
/// that read well at sidebar size.
const TEXTURES: [&str; 24] = [
    "grass_block_side",
    "oak_planks",
    "oak_log",
    "cobblestone",
    "bricks",
    "bookshelf",
    "crafting_table_front",
    "tnt_side",
    "sand",
    "snow",
    "ice",
    "obsidian",
    "netherrack",
    "end_stone",
    "glowstone",
    "diamond_ore",
    "diamond",
    "emerald",
    "apple",
    "ender_pearl",
    "iron_pickaxe",
    "diamond_sword",
    "bow",
    "book",
];

/// Colours offered as icons: Horizon's accent and a few that sit beside it in both themes.
const COLOURS: [&str; 8] = [
    "#5b3fd6", "#3f7fd6", "#2f9e8f", "#4f9e2f", "#c9a227", "#d9732f", "#c4405a", "#7d7591",
];

/// The dialog: a new instance (`editing` None) or one being changed. Its name and group are the
/// text fields `Field::InstanceName` and `Field::InstanceGroup`.
pub(super) struct InstanceDialog {
    editing: Option<String>,
    /// A new instance copies the selected one's worlds, options and packs.
    copy: bool,
    icon: Option<Icon>,
    /// A picture chosen since it opened (None in it: the instance's is removed on Save).
    pub(super) picture: Option<Option<instance_icons::Chosen>>,
    /// A banner chosen since it opened; same shape as `picture`.
    pub(super) banner: Option<Option<instance_icons::Chosen>>,
    pub(super) error: Option<String>,
    busy: bool,
    /// The synced-settings section (edit mode): the group the instance shares its
    /// options.txt settings with, a join waiting on the player's side choice (the group
    /// and the settings it differs on), the conflicts the instance is holding, the last
    /// sync's report lines, and whether a sync task runs (`config_sync`).
    pub(super) sync_group: Option<String>,
    pub(super) sync_join_diff: Option<(String, Vec<String>)>,
    pub(super) sync_conflicts: Vec<(String, config_sync::ConflictNote)>,
    pub(super) sync_keys: Option<std::collections::BTreeSet<String>>,
    pub(super) sync_key_union: Vec<String>,
    pub(super) sync_report: Vec<String>,
    pub(super) sync_busy: bool,
    /// Why the section's state is unavailable (a store that would not parse). While set
    /// the section shows only this - never a false "no group / no conflicts".
    pub(super) sync_error: Option<String>,
    /// The body's scroll: the footer stays pinned, the bar shows there is more.
    dialog_scroll: Scrollbar,
    sync_validation: Option<String>,
    /// Bumped as each sync request starts; a task's result applies only while no newer
    /// request has started (a late reload must not revert a finished leave).
    pub(super) sync_req: u64,
    /// Horizon, or the Java game it plays.
    pub(super) java: new_instance::JavaChoice,
}

impl InstanceDialog {
    fn validate_sync_join(&mut self, group: &str) -> bool {
        if group.trim().is_empty() {
            self.sync_validation = Some(tr("name a sync group to join.").into());
            return false;
        }
        self.sync_validation = None;
        true
    }
}

/// The instances and their icons as images, kept between frames.
#[derive(Default)]
pub(super) struct Instances {
    pub(super) client: client_install_page::ClientInstall,
    pub(super) list: Vec<Instance>,
    pub(super) dialog: Option<InstanceDialog>,
    /// Bumped every time the dialog opens: a sync task's result applies only while the
    /// dialog it was started from is still the open one - a close and a reopen, even of
    /// the same instance, is a new generation and drops the late answer.
    pub(super) dialog_seq: u64,
    picture_request: Arc<()>,
    banner_request: Arc<()>,
    /// The instance whose Delete is waiting for its confirmation, and why the last one failed.
    pub(super) confirm_delete: Option<String>,
    delete_error: Option<String>,
    /// Textures, pictures and marks as images, by name and size in device pixels.
    pub(super) icons: HashMap<(String, u32, bool), Option<Arc<RenderImage>>>,
    /// Mojang's versions, for a new Java instance.
    pub(super) versions: new_instance::VersionList,
    /// Other launchers' instances from the last Find here: each with why its mods can't come
    /// along when they can't (`other_launchers::mods_blocked`). None until Find runs.
    others: Option<Vec<(other_launchers::Found, Option<String>)>>,
    /// A scan or import for that section is running.
    others_busy: bool,
    /// Why the last import from another launcher failed.
    others_error: Option<String>,
}

impl Instances {
    /// Starting a newer picker or making a direct choice supersedes the old decode.
    pub(super) fn begin_picture_request(&mut self, banner: bool) -> Arc<()> {
        let slot = if banner {
            &mut self.banner_request
        } else {
            &mut self.picture_request
        };
        *slot = Arc::new(());
        slot.clone()
    }

    pub(super) fn picture_request_applies(
        &self,
        seq: u64,
        banner: bool,
        request: &Arc<()>,
    ) -> bool {
        let current = if banner {
            &self.banner_request
        } else {
            &self.picture_request
        };
        self.picture_applies(seq) && Arc::ptr_eq(current, request)
    }

    /// A late image decode must not change a reopened or saving dialog.
    pub(super) fn picture_applies(&self, seq: u64) -> bool {
        self.dialog_seq == seq
            && self
                .dialog
                .as_ref()
                .is_some_and(|d| !d.busy && !d.sync_busy)
    }
}

/// What a dialog join found (`Launcher::sync_join_click`).
enum SyncJoin {
    /// Joined: the report's lines and the section's fresh state (group, conflicts).
    Joined(Vec<String>, SyncState),
    /// The sides differ: the group and the settings needing the player's side choice.
    Differs(String, Vec<String>),
    Failed(String),
}

/// The section's fresh state: the instance's group (None: in none) and the conflicts it
/// is holding there.
type SyncState = Result<
    (
        Option<String>,
        Vec<(String, config_sync::ConflictNote)>,
        Option<std::collections::BTreeSet<String>>,
        Vec<String>,
    ),
    String,
>;

/// The sync section's snapshot for one frame (`Launcher::sync_section`).
struct SyncSection {
    group: Option<String>,
    join_diff: Option<(String, Vec<String>)>,
    conflicts: Vec<(String, config_sync::ConflictNote)>,
    keys: Option<std::collections::BTreeSet<String>>,
    key_union: Vec<String>,
    report: Vec<String>,
    busy: bool,
    error: Option<String>,
}

/// The sync section's state, read fresh and strictly: the instance's group and the
/// conflicts it is holding there. A store that will not parse is an error the section
/// shows, never a silent "no group / no conflicts" that a mutation would contradict.
fn sync_state(id: &str) -> SyncState {
    match instances::sync_membership_strict(id)? {
        Some(m) => {
            let data = backend::data_dir();
            let held = config_sync::conflicts(&data, &m.group, id)?;
            let home = instances::find(id)?.home;
            let union = config_sync::key_union(&data, &home, &m.group)?;
            Ok((
                Some(m.group.clone()),
                held.into_iter().collect(),
                m.keys,
                union.into_iter().collect(),
            ))
        }
        None => Ok((None, Vec::new(), None, Vec::new())),
    }
}

/// Whether a sync task's result still belongs to the open dialog: started for the same
/// instance, in the same dialog generation, and no newer sync request has started since.
fn sync_applies(instances: &Instances, id: &str, seq: u64, req: u64) -> bool {
    instances.dialog_seq == seq
        && instances
            .dialog
            .as_ref()
            .is_some_and(|d| d.editing.as_deref() == Some(id) && d.sync_req == req)
}

/// Joins the instance to the group and records the membership - the same pair of calls
/// the CLI's `instance sync --group` makes (the engine writes; then the guarded store).
fn sync_join(
    id: &str,
    home: &Path,
    group: &str,
    take: Option<config_sync::Side>,
) -> Result<Vec<String>, String> {
    let (membership, report) = config_sync::join(&backend::data_dir(), home, group, take)?;
    instances::edit_guarded(id, |m| m.sync = Some(membership))?;
    Ok(report.lines())
}

impl Launcher {
    pub(super) fn reload_instances(&mut self) {
        self.instances.list = instances::list();
        // A picture or banner may have come or gone with the change.
        self.instances
            .icons
            .retain(|(key, _, _), _| !key.starts_with("picture:") && !key.starts_with("banner:"));
    }

    /// The instance Play starts: the player's pick, else the first Java instance, else
    /// Horizon's own - the same order as `instances::picked`, borrowing the window's list.
    pub(super) fn selected_instance(&self) -> Option<&Instance> {
        instances::picked(&self.instances.list, self.settings.instance.as_deref())
    }

    /// The installed version `instance` plays: its own, else the launcher's.
    pub(super) fn version_of(&self, instance: &Instance) -> Option<&String> {
        match &instance.version {
            Some(own) => self.installed.iter().find(|t| *t == own),
            None => self.launcher_version(),
        }
    }

    /// Keeps the selected instance on `tag`, or lets it follow the launcher's version.
    pub(super) fn pin_version(&mut self, tag: Option<String>) {
        let Some(id) = self.selected_instance().map(|i| i.id.clone()) else {
            return;
        };
        match instances::edit(&id, |m| m.version = tag) {
            Ok(_) => self.reload_instances(),
            Err(e) => self.client_error = Some(e),
        }
    }

    pub(super) fn select_instance(&mut self, instance: &Instance) -> bool {
        // A native build's warning names the mods of the instance it was opened for.
        self.native_confirm = None;
        self.native_update = None;
        // Every pick is recorded, the game's own home included: None means "never picked",
        // so collapsing that pick to None would lose it (and mislead the first-pick ask).
        let previous = self.settings.instance.clone();
        self.settings.instance = Some(instance.id.clone());
        match self.settings.save() {
            Ok(()) => true,
            Err(e) => {
                self.settings.instance = previous;
                self.client_error = Some(e.to_string());
                false
            }
        }
    }

    /// A texture from the selected version's prepared files, its first frame, drawn as pixels.
    fn texture_image(&mut self, name: &str, size: f32) -> Option<Arc<RenderImage>> {
        let tag = self.selected().filter(|t| backend::is_prepared(t))?.clone();
        let scale = self.scale;
        self.instances
            .icons
            .entry((name.to_string(), (size * scale) as u32, false))
            .or_insert_with(|| {
                let path = Icon::Texture(name.into()).texture(&backend::resources(&tag))?;
                let png = image::open(path).ok()?.to_rgba8();
                let w = png.width() as usize;
                // An animated texture is its frames one under another: the first is square.
                let texels: Vec<[u8; 4]> = png.pixels().take(w * w).map(|p| p.0).collect();
                Some(art::bake(&texels, w, w, size / w as f32, scale))
            })
            .clone()
    }

    /// An instance's icon, `size` points square (`instance_icons.rs` says which).
    pub(super) fn instance_icon(&mut self, instance: &Instance, size: f32) -> AnyElement {
        let t = self.theme;
        if let Some(picture) = self.instance_picture(instance, size) {
            return instance_icons::centred(picture, size, self.scale).into_any_element();
        }
        let framed = |d: Div| {
            d.flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(size))
                .border_2()
                .border_color(t.outline)
        };
        match &instance.icon {
            Some(Icon::Colour(hex)) => {
                let rgb = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
                return framed(div().bg(gpui::rgb(rgb)))
                    .child(
                        blocks::pixel((size * 0.42).round(), FontWeight::BOLD)
                            .text_color(gpui::white())
                            .child(initial(&instance.name)),
                    )
                    .into_any_element();
            }
            Some(Icon::Texture(name)) => {
                if let Some(image) = self.texture_image(name, size - 8.) {
                    return framed(div().bg(t.well))
                        .child(gpui::img(image).size(px(size - 8.)))
                        .into_any_element();
                }
            }
            None => {
                if let Some(mark) = self.instance_mark(instance, size) {
                    return instance_icons::centred(mark, size, self.scale).into_any_element();
                }
            }
        }
        blocks::slot(None, &instance.name, size, &t).into_any_element()
    }

    /// The Instances page (concept): Rust and Java side by side, each instance a card - its
    /// icon, what it plays, when it was played, Open and its own Play. New instance opens the
    /// dialog the sidebar's `+` did. Card banner art joins with per-instance banners (#8).
    /// Finds the instances other launchers on this computer already have
    /// (`other_launchers::scan`: their usual folders, nothing written), with why each one's
    /// mods can't come along. On a background thread.
    fn scan_other_launchers(&mut self, cx: &mut Context<Self>) {
        if self.instances.others_busy {
            return;
        }
        self.instances.others_busy = true;
        self.instances.others_error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            match sources::Folders::current() {
                Some(folders) => other_launchers::scan(sources::Os::current(), &folders)
                    .into_iter()
                    .map(|f| {
                        let blocked = other_launchers::mods_blocked(&f);
                        (f, blocked)
                    })
                    .collect(),
                None => Vec::new(),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.instances.others = Some(found);
                this.instances.others_busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Imports one of them on a background thread: a copy under its name (never overwrites - a
    /// name already taken fails and says so), its loader when Horizon installs it, and its mods
    /// exactly as the row said when it was clicked: `blocked` is the scan's reason its mods
    /// can't come along, the same decision the button's label showed. The folder may have
    /// changed since the scan: `other_launchers::import` checks again then and fails visibly,
    /// never silently turning Import into Import without mods.
    fn import_other_launcher(
        &mut self,
        found: other_launchers::Found,
        blocked: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.instances.others_busy {
            return;
        }
        self.instances.others_busy = true;
        self.instances.others_error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let with_mods = blocked.is_none();
            let name = found.name.clone();
            let imported = other_launchers::import(&found, &name, None, with_mods)?;
            Ok::<_, String>((imported, found.game))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.instances.others_busy = false;
                match result {
                    Ok((instance, game)) => {
                        if let Some(found) = &mut this.instances.others {
                            found.retain(|(f, _)| f.game != game);
                        }
                        this.reload_instances();
                        this.select_instance(&instance);
                        this.go(Page::Play);
                    }
                    Err(e) => this.instances.others_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The "From other launchers" section (#7): Find scans once, on demand; each row says what
    /// the instance plays and imports a copy of it. Mods come along only when Horizon installs
    /// their loader - the row shows why not and offers "Import without mods" otherwise, and a
    /// version the launcher doesn't record leaves the row without an import to run.
    fn other_launchers_section(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let n = t.night;
        let busy = self.instances.others_busy;
        let mut rows: Vec<AnyElement> = Vec::new();
        match &self.instances.others {
            None => rows.push(
                shell::text(theme::night::CAPTION, shell::c(n.muted))
                    .child(
                        "find the instances other launchers on this computer already have."
                            .to_string(),
                    )
                    .into_any_element(),
            ),
            Some(found) if found.is_empty() => rows.push(
                shell::text(theme::night::CAPTION, shell::c(n.muted))
                    .child("no other launchers' instances found.".to_string())
                    .into_any_element(),
            ),
            Some(found) => {
                for (i, (f, blocked)) in found.iter().enumerate() {
                    let plays = match (&f.minecraft, &f.loader) {
                        (None, _) => {
                            "its launcher doesn't record its minecraft version".to_string()
                        }
                        (Some(v), Some(l)) => {
                            format!("minecraft {v} with {} {}", l.name, l.version)
                        }
                        (Some(v), None) => format!("minecraft {v}"),
                    };
                    let mut text_col = div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_col()
                        .gap(px(theme::chrome(2.)))
                        .child(
                            shell::text(theme::night::CAPTION, shell::c(n.ink))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} - {}", f.name, f.launcher)),
                        )
                        .child(shell::text(theme::night::CAPTION, shell::c(n.muted)).child(plays));
                    if let Some(why) = blocked {
                        text_col = text_col.child(
                            shell::text(theme::night::CAPTION, shell::c(n.muted))
                                .child(why.clone()),
                        );
                    }
                    let label = if blocked.is_some() {
                        "import without mods"
                    } else {
                        "import"
                    };
                    let mut b = button(format!("import-other-{i}"), label, Kind::Secondary, &t);
                    if !busy && f.minecraft.is_some() {
                        let f = f.clone();
                        let blocked = blocked.clone();
                        b = b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.import_other_launcher(f.clone(), blocked.clone(), cx);
                        }));
                    } else {
                        b = b.opacity(0.5);
                    }
                    rows.push(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::chrome(16.)))
                            .p(px(theme::chrome(12.)))
                            .border_2()
                            .border_color(t.outline)
                            .child(text_col)
                            .child(b.flex_none())
                            .into_any_element(),
                    );
                }
            }
        }
        let mut find = button("find-other-launchers", "search", Kind::Secondary, &t);
        if busy {
            find = find.opacity(0.5);
        } else {
            find = find.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.scan_other_launchers(cx);
            }));
        }
        let mut footer = div()
            .flex()
            .flex_col()
            .items_start()
            .w_full()
            .min_w_0()
            .gap(px(theme::chrome(12.)))
            .mt(px(theme::chrome(10.)))
            .child(find.flex_none());
        if let Some(e) = &self.instances.others_error {
            footer = footer.child(
                shell::text(theme::night::CAPTION, shell::c(n.muted))
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .child(e.clone()),
            );
        }
        div()
            .flex()
            .flex_col()
            .mt(px(theme::chrome(26.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(theme::chrome(4.)))
                    .child(
                        shell::text(theme::night::CAPTION, shell::c(n.muted))
                            .child(tr("from other launchers").to_string()),
                    )
                    .child(
                        shell::text(theme::night::CAPTION, shell::c(n.muted))
                            .font_family(theme::MONO)
                            .child(
                                "import a copy - the other launcher's instance stays as it is"
                                    .to_string(),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .mt(px(theme::chrome(10.)))
                    .children(rows),
            )
            .child(footer)
    }

    pub(super) fn instances_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let n = t.night;
        let (mut rust, mut java): (Vec<AnyElement>, Vec<AnyElement>) = (Vec::new(), Vec::new());
        for i in self.instances.list.clone() {
            if !matches!(i.kind, InstanceKind::Default | InstanceKind::Own) {
                continue;
            }
            let card = self.instance_card(&i, cx);
            if i.java.is_some() {
                java.push(card);
            } else {
                rust.push(card);
            }
        }
        // At the 960x600 minimum window the rust card's Play sat half below the fold;
        // short windows compact the sections' vertical chrome (shell::compact_v) so the
        // primary action is fully visible. 720 pt and up is unchanged.
        let vh = self.viewport_h;
        let section = |title: &str, note: Option<&'static str>, cards: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .mt(px(theme::chrome(shell::compact_v(vh, 14., 26.))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(theme::chrome(4.)))
                        .child(
                            shell::text(theme::night::UI, shell::c(n.ink))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr(title).to_string()),
                        )
                        .children(note.map(|s| {
                            shell::text(theme::night::CAPTION, shell::c(n.muted))
                                .font_family(theme::MONO)
                                .text_size(px(theme::chrome(13.)))
                                .line_height(px(theme::chrome(17.)))
                                .child(tr(s).to_string())
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(theme::chrome(16.)))
                        .mt(px(theme::chrome(shell::compact_v(vh, 6., 10.))))
                        .children(cards),
                )
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(page_header(
                        "instances",
                        "rust and java live side by side. each instance keeps its own version, runtime, mods, configs and saves.",
                        &t,
                    ))
                    .child(
                        button("new-instance", "new instance", Kind::Primary, &t).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.open_instance_dialog(None, cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(self.client_install_section(cx))
            .child(section(
                "java",
                Some(
                    "software is chosen inside each java instance - vanilla, fabric, quilt, forge or neoforge.",
                ),
                java,
            ))
            .child(section("rust", None, rust))
            .child(self.other_launchers_section(cx))
    }

    /// One instance's card on the Instances page.
    fn instance_card(&mut self, i: &Instance, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let n = t.night;
        let icon = self.instance_icon(i, 36.);
        let banner = self.instance_banner(i, card_w());
        let mut chips: Vec<Div> = Vec::new();
        match &i.java {
            Some(j) => {
                chips.push(shell::chip_tag("java", &t));
                chips.push(shell::chip_tag(
                    match &j.loader {
                        Some(l) => l.kind.name().to_string(),
                        None => tr("vanilla").to_string(),
                    },
                    &t,
                ));
                chips.push(shell::chip_tag(j.minecraft.clone(), &t));
            }
            None => {
                chips.push(shell::chip_tag("horizon engine", &t));
                if let Some(tag) = self.version_of(i) {
                    chips.push(shell::chip_tag(
                        horizon_launcher::nightly::label(tag)
                            .unwrap_or_else(|| tag.trim_start_matches('v').to_string()),
                        &t,
                    ));
                }
            }
        }
        let ready = i.java.is_some()
            || self
                .version_of(i)
                .map(String::as_str)
                .is_some_and(backend::is_prepared);
        let open = i.clone();
        let play = i.clone();
        let card = i.clone();
        let id = i.id.clone();
        crate::plate::plate(&n)
            .id(SharedString::from(format!("instance-card-{id}")))
            .flex()
            .flex_col()
            .w(px(card_w()))
            .overflow_hidden()
            .cursor_pointer()
            // A banner strip appears only when the instance has its own readable banner.png
            // (cover-cropped); without one the card is flat, no empty strip.
            .when_some(banner, |card, image| {
                card.child(
                    div()
                        .h(px(theme::chrome(CARD_BANNER_H)))
                        .overflow_hidden()
                        .child(
                            gpui::img(image)
                                .w(px(card_w()))
                                .h(px(theme::chrome(CARD_BANNER_H)))
                                .object_fit(gpui::ObjectFit::Cover),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(shell::compact_v(
                        self.viewport_h,
                        8.,
                        10.,
                    ))))
                    .pt(px(theme::chrome(shell::compact_v(
                        self.viewport_h,
                        12.,
                        16.,
                    ))))
                    .px(px(theme::chrome(16.)))
                    .pb(px(theme::chrome(shell::compact_v(
                        self.viewport_h,
                        12.,
                        16.,
                    ))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::chrome(10.)))
                                    .min_w_0()
                                    .child(div().relative().child(icon))
                                    .child(
                                        shell::text(theme::night::UI, shell::c(n.ink))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(i.name.clone()),
                                    ),
                            )
                            .child(
                                shell::spaced_action(
                                    SharedString::from(format!("card-open-{id}")),
                                    shell::Action::Quiet,
                                    &t,
                                )
                                .h(px(theme::chrome(30.)))
                                .child(shell::label(tr("open").to_string()))
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        this.select_instance(&open);
                                        this.go(Page::Play);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(theme::chrome(6.)))
                            .children(chips),
                    )
                    .child(
                        shell::text(theme::night::CAPTION, shell::c(n.muted))
                            .font_family(theme::MONO)
                            .text_size(px(theme::chrome(13.)))
                            .line_height(px(theme::chrome(17.)))
                            .child(played_line(i)),
                    )
                    .child(
                        shell::spaced_action(
                            SharedString::from(format!("card-play-{id}")),
                            shell::Action::Raised,
                            &t,
                        )
                        .w_full()
                        .child(div().relative().child(blocks::chrome_icon(
                            "play",
                            14.,
                            shell::c(n.ink),
                        )))
                        .child(shell::label(tr("play").to_string()))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                // The card's own click (below) would select this instance
                                // and open its page after this one: stopped, so a busy press
                                // changes nothing (idle, it did the same two things itself).
                                cx.stop_propagation();
                                // Busy (a preparation or a game): nothing changes, not the
                                // selection, a queued Play or the preparer.
                                if let Some(press) =
                                    card_play_press(ready, this.owner, this.play_busy())
                                {
                                    if this.select_instance(&play) {
                                        match press {
                                            PlayPress::Nothing => {}
                                            PlayPress::Play => this.play(),
                                            PlayPress::PrepareThenPlay => {
                                                this.play_when_prepared = this.selected().cloned();
                                                this.prepare(backend::MinecraftFrom::Install);
                                            }
                                        }
                                    }
                                    this.go(Page::Play);
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select_instance(&card);
                this.go(Page::Play);
                cx.notify();
            }))
            .into_any_element()
    }

    /// Opens the dialog for a new instance, or for changing `editing`.
    pub(super) fn open_instance_dialog(
        &mut self,
        editing: Option<Instance>,
        cx: &mut Context<Self>,
    ) {
        let (name, group) = editing
            .as_ref()
            .map(|i| (i.name.clone(), i.group.clone().unwrap_or_default()))
            .unwrap_or_default();
        let memory = editing
            .as_ref()
            .and_then(|i| instances::memory_mb(&i.id))
            .map_or(String::new(), |m| m.to_string());
        let java_home = editing
            .as_ref()
            .and_then(|i| i.java.as_ref())
            .and_then(|j| j.home.as_ref())
            .map_or(String::new(), |h| h.display().to_string());
        let jvm_args = editing
            .as_ref()
            .and_then(|i| i.java.as_ref())
            .map_or(String::new(), |j| j.jvm_args.clone());
        self.servers.text(Field::InstanceName).set(name);
        self.servers.text(Field::InstanceGroup).set(group);
        self.servers.text(Field::InstanceMemory).set(memory);
        self.servers.text(Field::InstanceJavaHome).set(java_home);
        self.servers.text(Field::InstanceJvmArgs).set(jvm_args);
        self.servers.focus_soon = Some(Field::InstanceName);
        self.instances.dialog = Some(InstanceDialog {
            icon: editing.as_ref().and_then(|i| i.icon.clone()),
            picture: None,
            banner: None,
            editing: editing.map(|i| i.id),
            copy: false,
            error: None,
            busy: false,
            sync_group: None,
            sync_join_diff: None,
            sync_conflicts: Vec::new(),
            sync_keys: None,
            sync_key_union: Vec::new(),
            sync_report: Vec::new(),
            sync_busy: false,
            sync_error: None,
            dialog_scroll: Scrollbar::default(),
            sync_validation: None,
            sync_req: 0,
            java: Default::default(),
        });
        self.instances.dialog_seq += 1;
        self.servers
            .text(Field::InstanceSyncGroup)
            .set(String::new());
        // The edit dialog's synced-settings section loads what the store actually holds.
        let editing_sync = self
            .instances
            .dialog
            .as_ref()
            .and_then(|d| d.editing.clone());
        if let Some(id) = editing_sync {
            self.sync_reload(id, cx);
        }
        self.servers.text(Field::InstanceVersion).set(String::new());
        // A fresh dialog opens on Vanilla: its versions load now, not after a tab click.
        if self
            .instances
            .dialog
            .as_ref()
            .is_some_and(|d| d.editing.is_none())
        {
            self.ensure_versions(cx);
        }
    }

    /// The dialog's instance and its game folder, for a sync action. None: no edit
    /// dialog, or the instance is gone - the click then does nothing.
    fn sync_target(&self) -> Option<(String, PathBuf)> {
        let id = self.instances.dialog.as_ref()?.editing.clone()?;
        let home = self
            .instances
            .list
            .iter()
            .find(|i| i.id == id)?
            .home
            .clone();
        Some((id, home))
    }

    /// Runs one sync change for the dialog's instance on a background thread, then reads
    /// the section's fresh state; the change's report lines (or its error) land in the
    /// dialog. Membership reads/writes go through the store's strict, locked path. The
    /// result applies only to the dialog that asked (`sync_applies`): a close, a reopen
    /// or a newer request drops the late answer instead of landing it in whatever dialog
    /// happens to be open.
    fn sync_run(
        &mut self,
        work: impl FnOnce(&str, &Path) -> Result<Vec<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((id, home)) = self.sync_target() else {
            return;
        };
        let seq = self.instances.dialog_seq;
        let Some(d) = self
            .instances
            .dialog
            .as_mut()
            .filter(|d| !d.busy && !d.sync_busy)
        else {
            return;
        };
        d.sync_req += 1;
        let req = d.sync_req;
        d.sync_busy = true;
        d.error = None;
        cx.notify();
        let task_id = id.clone();
        let task = cx.background_executor().spawn(async move {
            let lines = work(&task_id, &home);
            let state = sync_state(&task_id);
            (lines, state)
        });
        cx.spawn(async move |this, cx| {
            let (lines, state) = task.await;
            let _ = this.update(cx, |this, cx| {
                if sync_applies(&this.instances, &id, seq, req) {
                    if let Some(d) = &mut this.instances.dialog {
                        d.sync_busy = false;
                        match (lines, state) {
                            (Ok(lines), Ok((group, conflicts, keys, union))) => {
                                d.sync_report = lines;
                                d.sync_group = group;
                                d.sync_conflicts = conflicts;
                                d.sync_keys = keys;
                                d.sync_key_union = union;
                                d.sync_join_diff = None;
                                d.sync_error = None;
                            }
                            (Ok(lines), Err(e)) => {
                                d.sync_report = lines;
                                d.sync_error = Some(e);
                            }
                            // The change may still have committed: apply the fresh
                            // state and keep the error visible.
                            (Err(e), Ok((group, conflicts, keys, union))) => {
                                d.error = Some(e);
                                d.sync_group = group;
                                d.sync_conflicts = conflicts;
                                d.sync_keys = keys;
                                d.sync_key_union = union;
                            }
                            // A state that no longer reads is unavailable even when the
                            // change itself also failed: never leave stale group or
                            // conflict actions looking usable.
                            (Err(e), Err(se)) => {
                                d.error = Some(e);
                                d.sync_error = Some(se);
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Join from the dialog: a read-only preview first (`config_sync::join_diff`), so a
    /// join that would move values on either side asks whose win instead of guessing.
    /// The join itself re-checks everything under the group's lock, so a pass between
    /// the preview and it changes the answer the player gets, never what is written.
    /// The answer applies only to the dialog that asked (`sync_applies`).
    pub(super) fn sync_join_click(&mut self, cx: &mut Context<Self>) {
        let group = self
            .servers
            .value(Field::InstanceSyncGroup)
            .trim()
            .to_string();
        let Some(d) = self
            .instances
            .dialog
            .as_mut()
            .filter(|d| !d.busy && !d.sync_busy)
        else {
            return;
        };
        if !d.validate_sync_join(&group) {
            cx.notify();
            return;
        }
        let Some((id, home)) = self.sync_target() else {
            return;
        };
        let seq = self.instances.dialog_seq;
        let Some(d) = self.instances.dialog.as_mut() else {
            return;
        };
        d.sync_req += 1;
        let req = d.sync_req;
        d.sync_busy = true;
        d.error = None;
        cx.notify();
        let task_id = id.clone();
        let task = cx.background_executor().spawn(async move {
            match config_sync::join_diff(&backend::data_dir(), &home, &group) {
                Err(e) => SyncJoin::Failed(e),
                Ok(Some(keys)) if !keys.is_empty() => SyncJoin::Differs(group.clone(), keys),
                Ok(_) => match sync_join(&task_id, &home, &group, None) {
                    Ok(lines) => SyncJoin::Joined(lines, sync_state(&task_id)),
                    Err(e) => SyncJoin::Failed(e),
                },
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                if sync_applies(&this.instances, &id, seq, req) {
                    if let Some(d) = &mut this.instances.dialog {
                        d.sync_busy = false;
                        match outcome {
                            SyncJoin::Joined(lines, Ok((group, conflicts, keys, union))) => {
                                d.sync_report = lines;
                                d.sync_group = group;
                                d.sync_conflicts = conflicts;
                                d.sync_keys = keys;
                                d.sync_key_union = union;
                                d.sync_join_diff = None;
                                d.sync_error = None;
                            }
                            SyncJoin::Joined(lines, Err(e)) => {
                                d.sync_report = lines;
                                d.sync_error = Some(e);
                            }
                            SyncJoin::Differs(group, keys) => {
                                d.sync_join_diff = Some((group, keys));
                            }
                            SyncJoin::Failed(e) => d.error = Some(e),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The side choice a differing join waited on: theirs = the group's values land here,
    /// mine = this instance's become the group's; the losing side's file is backed up.
    pub(super) fn sync_take_click(&mut self, mine: bool, cx: &mut Context<Self>) {
        let Some((group, _)) = self
            .instances
            .dialog
            .as_ref()
            .and_then(|d| d.sync_join_diff.clone())
        else {
            return;
        };
        let side = if mine {
            config_sync::Side::Mine
        } else {
            config_sync::Side::Theirs
        };
        self.sync_run(move |id, home| sync_join(id, home, &group, Some(side)), cx);
    }

    /// Leave the group: only the membership goes; no file on either side is touched (the
    /// CLI's `instance sync --off`).
    pub(super) fn sync_leave_click(&mut self, cx: &mut Context<Self>) {
        self.sync_run(
            |id, _| {
                instances::edit_guarded(id, |m| m.sync = None)?;
                Ok(Vec::new())
            },
            cx,
        );
    }

    /// A manual pass from the dialog (the CLI's bare `instance sync`): both directions.
    pub(super) fn sync_now_click(&mut self, cx: &mut Context<Self>) {
        self.sync_run(
            |id, home| {
                let started = instances::sync_membership_strict(id)?
                    .ok_or_else(|| "this instance is in no sync group.".to_string())?;
                let mut membership = started.clone();
                let report = config_sync::sync(
                    &backend::data_dir(),
                    home,
                    id,
                    &mut membership,
                    config_sync::Pass::Manual,
                )?;
                instances::sync_persist(id, &started, membership)?;
                Ok(report.lines())
            },
            cx,
        );
    }

    /// Settles one held conflict: use_local keeps the instance's value (the group's file
    /// is written), otherwise the group's lands here (the instance's file is backed up).
    pub(super) fn sync_resolve_click(
        &mut self,
        key: String,
        use_local: bool,
        cx: &mut Context<Self>,
    ) {
        self.sync_run(
            move |id, home| {
                let started = instances::sync_membership_strict(id)?
                    .ok_or_else(|| "this instance is in no sync group.".to_string())?;
                let mut membership = started.clone();
                let done = config_sync::resolve(
                    &backend::data_dir(),
                    home,
                    id,
                    &mut membership,
                    &key,
                    use_local,
                )?;
                instances::sync_persist(id, &started, membership)?;
                Ok(done)
            },
            cx,
        );
    }

    /// Picks one setting in or out of the shared set (`config_sync::set_keys` on the
    /// background pass; checking the last unchecked setting means "everything" again).
    pub(super) fn sync_key_toggle_click(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        self.sync_run(
            move |id, home| {
                let mut membership = instances::sync_membership_strict(id)?
                    .ok_or_else(|| "this instance is in no sync group.".to_string())?;
                let data = backend::data_dir();
                let union = config_sync::key_union(&data, home, &membership.group)?;
                let mut set = membership.keys.clone().unwrap_or_else(|| union.clone());
                if on {
                    set.insert(key.clone());
                } else {
                    set.remove(&key);
                }
                let next = if set == union { None } else { Some(set) };
                let lines = match &next {
                    None => vec!["syncing every setting".to_string()],
                    Some(set) if set.is_empty() => {
                        vec![
                            "no settings sync right now; the instance stays in the group"
                                .to_string(),
                        ]
                    }
                    Some(set) => vec![format!(
                        "syncing only: {}",
                        set.iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )],
                };
                config_sync::set_keys(
                    &data,
                    home,
                    id,
                    &mut membership,
                    next,
                    |id, expected, updated| instances::sync_persist(id, expected, updated.clone()),
                )?;
                Ok(lines)
            },
            cx,
        );
    }

    /// Loads the edit dialog's sync section (membership + held conflicts) on a background
    /// thread; the section starts from what the store actually holds, and a store that
    /// will not parse shows as unavailable, never as a false empty state. Counts as a
    /// sync request: a later action's answer replaces it, never the other way round.
    pub(super) fn sync_reload(&mut self, id: String, cx: &mut Context<Self>) {
        let seq = self.instances.dialog_seq;
        let req = match self.instances.dialog.as_mut() {
            Some(d) => {
                d.sync_req += 1;
                d.sync_req
            }
            None => return,
        };
        let task_id = id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { sync_state(&task_id) });
        cx.spawn(async move |this, cx| {
            let state = task.await;
            let _ = this.update(cx, |this, cx| {
                if sync_applies(&this.instances, &id, seq, req) {
                    if let Some(d) = &mut this.instances.dialog {
                        match state {
                            Ok((group, conflicts, keys, union)) => {
                                d.sync_group = group;
                                d.sync_conflicts = conflicts;
                                d.sync_keys = keys;
                                d.sync_key_union = union;
                                d.sync_error = None;
                            }
                            Err(e) => d.sync_error = Some(e),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The edit dialog's synced-settings section (`horizon_launcher::config_sync`): join
    /// a group, the side choice a differing join needs, the conflicts the instance
    /// holds, a manual pass, leave. Syncing is always the player's pick, per instance.
    fn sync_section(&mut self, s: SyncSection, cx: &mut Context<Self>) -> AnyElement {
        let SyncSection {
            group,
            join_diff,
            conflicts,
            keys,
            key_union,
            report,
            busy,
            error,
        } = s;
        let t = self.theme;
        let n = t.night;
        if let Some(e) = error {
            return div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(10.)))
                .child(text(theme::CAPTION).text_color(t.danger).child(e))
                .into_any_element();
        }
        let mut section = div().flex().flex_col().gap(px(theme::chrome(10.)));
        match (group, join_diff) {
            (Some(group), _) => {
                let quoted = format!("\"{group}\"");
                section = section.child(text(theme::CAPTION).text_color(t.muted).child(trf(
                    "shares its options.txt settings (keybinds, video, controls) with {group}, both ways.",
                    &[("group", &quoted)],
                )));
                if !key_union.is_empty() {
                    let mut picker = div().flex().flex_col().gap(px(theme::chrome(6.)));
                    picker = picker.child(
                        text(theme::CAPTION)
                            .text_color(t.muted)
                            .child(tr("settings that sync").to_string()),
                    );
                    if keys.is_none() {
                        picker = picker.child(
                            text(theme::CAPTION)
                                .text_color(t.muted)
                                .child(tr("new settings sync too, as they appear.").to_string()),
                        );
                    }
                    for pick in &key_union {
                        let on = keys.as_ref().is_none_or(|set| set.contains(pick));
                        let pick_toggle = pick.clone();
                        picker = picker.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(theme::chrome(8.)))
                                .child(
                                    div()
                                        .id(format!("sync-key-{pick}"))
                                        .flex_none()
                                        .size(px(theme::chrome(18.)))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(if on { t.accent } else { t.muted })
                                        .bg(if on { t.accent } else { t.surface })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(on, |d| {
                                            d.child(blocks::chrome_icon("check", 12., t.on_accent))
                                        })
                                        .when(!busy, |d| {
                                            d.cursor_pointer().on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    this.sync_key_toggle_click(
                                                        pick_toggle.clone(),
                                                        !on,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        }),
                                )
                                .child(
                                    shell::text(theme::night::CAPTION, shell::c(n.ink))
                                        .child(pick.clone()),
                                ),
                        );
                    }
                    section = section.child(picker);
                }
                for (key, note) in conflicts {
                    let yours = note.local.show();
                    let groups = note.shared.show();
                    let (key_keep, key_take, key_label) = (key.clone(), key.clone(), key.clone());
                    let keep =
                        shell::spaced_action(format!("sync-keep-{key}"), shell::Action::Quiet, &t)
                            .child(shell::label(tr("keep mine").to_string()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.sync_resolve_click(key_keep.clone(), true, cx);
                            }));
                    let take =
                        shell::spaced_action(format!("sync-take-{key}"), shell::Action::Quiet, &t)
                            .child(shell::label(tr("use the group's").to_string()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.sync_resolve_click(key_take.clone(), false, cx);
                            }));
                    section = section.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::chrome(8.)))
                            .child(
                                shell::text(theme::night::CAPTION, shell::c(n.ink))
                                    .child(key_label),
                            )
                            .child(text(theme::CAPTION).text_color(t.muted).child(trf(
                                "yours {local}, the group's {shared}",
                                &[("local", &yours), ("shared", &groups)],
                            )))
                            .child(if busy { disabled(keep) } else { keep })
                            .child(if busy { disabled(take) } else { take }),
                    );
                }
                let now = shell::spaced_action("sync-now", shell::Action::Quiet, &t)
                    .child(shell::label(tr("sync now").to_string()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sync_now_click(cx)));
                let leave = shell::spaced_action("sync-leave", shell::Action::Quiet, &t)
                    .child(shell::label(tr("leave").to_string()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sync_leave_click(cx)));
                section = section.child(
                    div()
                        .flex()
                        .gap(px(theme::chrome(8.)))
                        .child(if busy { disabled(now) } else { now })
                        .child(if busy { disabled(leave) } else { leave }),
                );
                for line in report {
                    section = section.child(text(theme::CAPTION).text_color(t.muted).child(line));
                }
            }
            (None, Some((group, keys))) => {
                let quoted = format!("\"{group}\"");
                let list = keys.join(", ");
                section = section.child(text(theme::CAPTION).text_color(t.muted).child(trf(
                    "the group {group} and this instance differ on: {keys}. whose values win? the side that loses is backed up first.",
                    &[("group", &quoted), ("keys", &list)],
                )));
                let theirs = shell::spaced_action("sync-diff-theirs", shell::Action::Main, &t)
                    .child(shell::label(tr("use the group's").to_string()))
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.sync_take_click(false, cx)),
                    );
                let mine = shell::spaced_action("sync-diff-mine", shell::Action::Quiet, &t)
                    .child(shell::label(tr("keep mine").to_string()))
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.sync_take_click(true, cx)),
                    );
                let back = shell::spaced_action("sync-diff-back", shell::Action::Quiet, &t)
                    .child(shell::label(tr("back").to_string()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(d) = &mut this.instances.dialog {
                            d.sync_join_diff = None;
                        }
                        cx.notify();
                    }));
                section = section.child(
                    div()
                        .flex()
                        .gap(px(theme::chrome(8.)))
                        .child(if busy { disabled(theirs) } else { theirs })
                        .child(if busy { disabled(mine) } else { mine })
                        .child(if busy { disabled(back) } else { back }),
                );
            }
            (None, None) => {
                section = section.child(text(theme::CAPTION).text_color(t.muted).child(tr(
                    "keep its options.txt settings (keybinds, video, controls) the same across the instances of a group. a new group starts from this instance's settings.",
                )));
                let join = shell::spaced_action("sync-join", shell::Action::Main, &t)
                    .child(shell::label(tr("join").to_string()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.sync_join_click(cx)));
                section = section.child(
                    div()
                        .flex()
                        .gap(px(theme::chrome(8.)))
                        .items_center()
                        .child(self.field(Field::InstanceSyncGroup, tr("group name"), 200., cx))
                        .child(if busy { disabled(join) } else { join }),
                );
            }
        }
        if let Some(e) = self
            .instances
            .dialog
            .as_ref()
            .and_then(|d| d.sync_validation.clone())
        {
            section = section.child(text(theme::CAPTION).text_color(t.danger).child(e));
        }
        section.into_any_element()
    }

    /// Escape closes the dialog. Whether it did.
    pub(super) fn instance_escape(&mut self) -> bool {
        if self
            .instances
            .dialog
            .as_ref()
            .is_some_and(|d| !d.busy && !d.sync_busy)
        {
            self.instances.dialog = None;
            return true;
        }
        false
    }

    /// Creates or changes the instance as the dialog says. A copy can be gigabytes of worlds, so
    /// the work runs in the background.
    pub(super) fn save_instance(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_instance().map(|i| i.id.clone());
        let name = self.servers.value(Field::InstanceName).trim().to_string();
        let group = Some(self.servers.value(Field::InstanceGroup).to_string());
        let memory_raw = self.servers.value(Field::InstanceMemory).trim().to_string();
        let java_home_raw = self
            .servers
            .value(Field::InstanceJavaHome)
            .trim()
            .to_string();
        let jvm_args_raw = self
            .servers
            .value(Field::InstanceJvmArgs)
            .trim()
            .to_string();
        let Some(d) = self
            .instances
            .dialog
            .as_mut()
            .filter(|d| !d.busy && !d.sync_busy)
        else {
            return;
        };
        let icon = d.icon.clone();
        let picture = d
            .picture
            .as_ref()
            .map(|p| p.as_ref().map(|c| c.png.clone()));
        let banner = d.banner.as_ref().map(|b| b.as_ref().map(|c| c.png.clone()));
        let editing = d.editing.clone();
        let copy = selected.filter(|_| d.copy);
        // A new Java instance: what it plays, and its name when none is typed.
        let java = (editing.is_none() && d.java.kind != new_instance::NewKind::Horizon)
            .then(|| d.java.clone());
        let minecraft = java.as_ref().map(|j| {
            j.minecraft(match &self.instances.versions {
                new_instance::VersionList::Ready(v) => Some(v),
                _ => None,
            })
        });
        let Some(d) = self.instances.dialog.as_mut() else {
            return;
        };
        let (java, name) = match (java, minecraft) {
            (Some(_), Some(None)) => {
                d.error = Some(tr("mojang's version list isn't here yet.").into());
                return;
            }
            (Some(j), Some(Some(mc))) => {
                let name = if name.is_empty() {
                    j.default_name(&mc)
                } else {
                    name
                };
                (Some((j, mc)), name)
            }
            _ => (None, name),
        };
        // Memory is an edit-dialog row: empty keeps the default; otherwise a sane -Xmx range.
        let memory = if editing.is_some() && !memory_raw.is_empty() {
            match memory_raw.parse::<u32>() {
                Ok(m) if (512..=65536).contains(&m) => Some(m),
                _ => {
                    d.error = Some(format!(
                        "memory is 512 to 65536 mib, or empty for the default ({} mib).",
                        instances::DEFAULT_MEMORY_MB
                    ));
                    return;
                }
            }
        } else {
            None
        };
        // A Java home, when typed, must be a folder that is there; empty: the automatic pick.
        let java_home = if editing.is_some() && !java_home_raw.is_empty() {
            let path = std::path::PathBuf::from(&java_home_raw);
            if path.is_dir() {
                Some(Some(path))
            } else {
                d.error = Some(format!(
                    "{java_home_raw} is not an existing folder. choose a java folder that exists."
                ));
                return;
            }
        } else if editing.is_some() {
            Some(None)
        } else {
            None
        };
        // Arguments apply to the instance being changed; a new one starts without its own.
        let editing_needs_args = editing.is_some();
        d.busy = true;
        d.error = None;
        let task = cx.background_executor().spawn(async move {
            let id = match (editing, java) {
                (Some(id), _) => id,
                (None, Some((j, mc))) => new_instance::create_java(&j, &name, &mc)?.id,
                (None, None) => instances::create(&name, copy.as_deref())?.id,
            };
            let instance = instances::edit(&id, |m| {
                m.name = Some(name);
                m.group = group;
                m.icon = icon;
                if let Some(j) = &mut m.java {
                    j.memory_mb = memory;
                    if let Some(home) = &java_home {
                        j.home = home.clone();
                    }
                    if editing_needs_args {
                        j.jvm_args = jvm_args_raw;
                    }
                }
            })?;
            if let Some(png) = picture {
                instances::set_picture(
                    &instance.home,
                    png.as_deref(),
                    &horizon_launcher::desktop_seams::to_trash,
                )?;
            }
            if let Some(png) = banner {
                instances::set_banner(
                    &instance.home,
                    png.as_deref(),
                    &horizon_launcher::desktop_seams::to_trash,
                )?;
            }
            Ok(instance)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(instance) => {
                        this.instances.dialog = None;
                        let selected = this.select_instance(&instance);
                        this.reload_instances();
                        if !selected
                            || matches!(instance.kind, InstanceKind::Default | InstanceKind::Own)
                        {
                            this.go(Page::Play);
                        }
                    }
                    Err(e) => {
                        if let Some(d) = &mut this.instances.dialog {
                            d.busy = false;
                            d.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn instance_dialog(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let t = self.theme;
        self.servers.rendered_fields.clear();
        let d = self.instances.dialog.as_ref()?;
        let editing_id = d.editing.clone();
        let chosen = d
            .picture
            .as_ref()
            .map(|p| p.as_ref().map(|c| c.preview.clone()));
        let chosen_banner = d
            .banner
            .as_ref()
            .map(|b| b.as_ref().map(|c| c.preview.clone()));
        let (editing, copy, icon, error, busy, kind) = (
            d.editing.is_some(),
            d.copy,
            d.icon.clone(),
            d.error.clone(),
            d.busy,
            d.java.kind,
        );
        let (
            sync_group,
            sync_join_diff,
            sync_conflicts,
            sync_keys,
            sync_key_union,
            sync_report,
            sync_busy,
            sync_error,
        ) = (
            d.sync_group.clone(),
            d.sync_join_diff.clone(),
            d.sync_conflicts.clone(),
            d.sync_keys.clone(),
            d.sync_key_union.clone(),
            d.sync_report.clone(),
            d.sync_busy,
            d.sync_error.clone(),
        );
        let java = !editing && kind != new_instance::NewKind::Horizon;
        let editing_game = editing_id
            .as_ref()
            .and_then(|id| self.instances.list.iter().find(|i| &i.id == id))
            .and_then(|i| i.java.clone());
        let editing_java = editing_game.is_some();
        let n = t.night;
        let from = self
            .selected_instance()
            .map_or_else(|| "horizon".into(), |i| i.name.clone());
        let row = |label: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(8.)))
                .child(
                    shell::text(theme::night::CAPTION, shell::c(n.muted))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr(label).to_string()),
                )
                .child(control)
        };
        let mut body = div()
            .id("instance-body")
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(theme::chrome(20.)))
            .p(px(theme::chrome(28.)))
            .overflow_y_scroll()
            .child(
                shell::text(theme::night::TITLE, shell::c(n.ink)).child(
                    tr(if editing {
                        "edit instance"
                    } else {
                        "new instance"
                    })
                    .to_string(),
                ),
            );
        if !editing {
            body = body.child(self.kind_tabs(cx));
        }
        if java {
            body = body.child(self.java_choice_rows(cx));
        }
        body = body.child(row(
            "name",
            self.field(Field::InstanceName, tr("my instance"), 400., cx)
                .into_any_element(),
        ));
        if !editing && !java {
            let weak = cx.entity().downgrade();
            body = body.child(row(
                "start from",
                segments(
                    "instance-from",
                    &[(false, "empty"), (true, "a copy of the selected one")],
                    copy,
                    &t,
                    move |copy, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(d) = &mut this.instances.dialog {
                                d.copy = copy;
                            }
                            cx.notify();
                        });
                    },
                )
                .into_any_element(),
            ));
            body = body.child(text(theme::CAPTION).text_color(t.muted).child(if copy {
                trf(
                    "{from}'s worlds, options and packs are copied; {from} stays as it is.",
                    &[("from", &from)],
                )
            } else {
                tr("its own worlds and packs; your options and player name come along.").to_string()
            }));
        }
        body = body.child(row(
            "group",
            self.field(Field::InstanceGroup, tr("no group"), 400., cx)
                .into_any_element(),
        ));
        if editing {
            body = body.child(row(
                "synced settings",
                self.sync_section(
                    SyncSection {
                        group: sync_group,
                        join_diff: sync_join_diff,
                        conflicts: sync_conflicts,
                        keys: sync_keys,
                        key_union: sync_key_union,
                        report: sync_report,
                        busy: busy || sync_busy,
                        error: sync_error,
                    },
                    cx,
                ),
            ));
        }
        if editing_java {
            body = body.child(row(
                "memory (mib)",
                self.field(
                    Field::InstanceMemory,
                    instances::DEFAULT_MEMORY_MB.to_string(),
                    400.,
                    cx,
                )
                .into_any_element(),
            ));
            body = body.child(text(theme::CAPTION).text_color(t.muted).child(format!(
                "the most the game may use (-Xmx). empty uses the default ({} mib).",
                instances::DEFAULT_MEMORY_MB
            )));
            body = body.child(row(
                "java home",
                self.field(Field::InstanceJavaHome, "automatic pick", 400., cx)
                    .into_any_element(),
            ));
            body = body.child(
                text(theme::CAPTION).text_color(t.muted).child(
                    "the java that runs it. empty: the launcher picks one for its minecraft."
                        .to_string(),
                ),
            );
            body = body.child(row(
                "jvm arguments",
                self.field(Field::InstanceJvmArgs, "none", 400., cx)
                    .into_any_element(),
            ));
        }
        if let Some(game) = &editing_game {
            // What it plays, read-only here: changing them is a new instance, not an edit.
            body = body.child(row(
                "minecraft",
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .child(game.minecraft.clone())
                    .into_any_element(),
            ));
            body = body.child(row(
                "loader",
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .child(
                        game.loader
                            .as_ref()
                            .map_or("vanilla".to_string(), |l| l.kind.name().to_string()),
                    )
                    .into_any_element(),
            ));
            // Carried notes, read-only: where it came from wrote them, editing them here is not
            // part of the import-carry scope.
            let notes = editing_id
                .as_ref()
                .and_then(|id| self.instances.list.iter().find(|i| &i.id == id))
                .and_then(|i| i.notes.clone());
            if let Some(notes) = notes {
                body = body.child(row(
                    "notes",
                    text(theme::CAPTION)
                        .text_color(t.muted)
                        .child(notes)
                        .into_any_element(),
                ));
            }
        }
        let mut tiles: Vec<AnyElement> = Vec::new();
        let tile = |id: String, chosen: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .justify_center()
                .size(px(40.))
                .border_2()
                .border_color(if chosen { t.accent } else { t.rule })
                .cursor_pointer()
                .hover(move |s| s.border_color(t.outline))
        };
        let instance =
            editing_id.and_then(|id| self.instances.list.iter().find(|i| i.id == id).cloned());
        // The picture it will show: one just chosen, else its own unless that is being removed.
        let picture = match chosen {
            Some(chosen) => chosen,
            None => instance
                .as_ref()
                .and_then(|i| self.instance_picture(i, 28.)),
        };
        let pictured = picture.is_some();
        if let Some(image) = picture {
            tiles.push(
                tile("instance-icon-picture".into(), true)
                    .child(instance_icons::centred(image, 28., self.scale))
                    .into_any_element(),
            );
        }
        // Nothing chosen: the instance's mark (its loader's, Horizon's), when it has one.
        let mark = instance.as_ref().and_then(|i| self.instance_mark(i, 28.));
        tiles.push(
            tile("instance-icon-none".into(), icon.is_none() && !pictured)
                .overflow_hidden()
                .child(match mark {
                    Some(mark) => instance_icons::centred(mark, 28., self.scale).into_any_element(),
                    // No icon: an x glyph reads "none" at a size text never could in 28 px
                    // (the label it replaces had to be 8.5 px to fit).
                    None => blocks::icon("close", 14., t.muted).into_any_element(),
                })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.instances.begin_picture_request(false);
                    if let Some(d) = &mut this.instances.dialog {
                        d.icon = None;
                        d.picture = Some(None);
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );
        for name in TEXTURES {
            let Some(image) = self.texture_image(name, 28.) else {
                continue;
            };
            let chosen = !pictured && icon == Some(Icon::Texture(name.into()));
            tiles.push(
                tile(format!("instance-icon-{name}"), chosen)
                    .bg(t.well)
                    .child(gpui::img(image).size(px(28.)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.instances.begin_picture_request(false);
                        if let Some(d) = &mut this.instances.dialog {
                            d.icon = Some(Icon::Texture(name.into()));
                            d.picture = Some(None);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        for hex in COLOURS {
            let chosen = !pictured && icon == Some(Icon::Colour(hex.into()));
            let rgb = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
            tiles.push(
                tile(format!("instance-icon-{hex}"), chosen)
                    .child(div().size(px(28.)).bg(gpui::rgb(rgb)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.instances.begin_picture_request(false);
                        if let Some(d) = &mut this.instances.dialog {
                            d.icon = Some(Icon::Colour(hex.into()));
                            d.picture = Some(None);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let choose = shell::spaced_action("instance-picture", shell::Action::Quiet, &t)
            .child(shell::label(tr("choose image…").to_string()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.choose_instance_picture(cx);
            }));
        // Rows of eleven: a wrapping row is measured as one line, and the plate would end above
        // the buttons.
        let (mut tiles, mut rows) = (tiles.into_iter().peekable(), Vec::new());
        while tiles.peek().is_some() {
            rows.push(div().flex().gap(px(6.)).children(tiles.by_ref().take(11)));
        }
        body = body.child(row(
            "icon",
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(10.)))
                .children(rows)
                .child(div().flex().child(choose))
                .into_any_element(),
        ));
        // The banner it will show: one just chosen, else its own unless that is being removed.
        let banner_now = match &chosen_banner {
            Some(chosen) => chosen.clone(),
            None => instance
                .as_ref()
                .and_then(|i| self.instance_banner(i, 160.)),
        };
        let choose_banner = shell::spaced_action("instance-banner", shell::Action::Quiet, &t)
            .child(shell::label(tr("choose image…").to_string()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.choose_instance_banner(cx);
            }));
        let remove_banner = banner_now.is_some().then(|| {
            shell::spaced_action("instance-banner-remove", shell::Action::Quiet, &t)
                .child(shell::label(tr("remove").to_string()))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.instances.begin_picture_request(true);
                    if let Some(d) = &mut this.instances.dialog {
                        d.banner = Some(None);
                    }
                    cx.notify();
                }))
        });
        body = body.child(row(
            "banner",
            div()
                .flex()
                .items_center()
                .gap(px(theme::chrome(10.)))
                .child(
                    div()
                        .id("instance-banner-preview")
                        .w(px(160.))
                        .h(px(40.))
                        .overflow_hidden()
                        .bg(plate::alpha(n.card_hi, n.card_hi_alpha))
                        .when_some(banner_now, |strip, image| {
                            strip.child(
                                gpui::img(image)
                                    .w(px(160.))
                                    .h(px(40.))
                                    .object_fit(gpui::ObjectFit::Cover),
                            )
                        }),
                )
                .child(choose_banner)
                .children(remove_banner)
                .into_any_element(),
        ));
        if self.selected().is_none_or(|t| !backend::is_prepared(t)) {
            body = body.child(
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .child(tr("block and item icons come from your prepared game files: prepare a version to see them.")),
            );
        }
        if let Some(e) = error {
            body = body.child(text(theme::CAPTION).text_color(t.danger).child(e));
        }
        let cancel_key = self.key_handle("instance-cancel", cx);
        let cancel = shell::spaced_action("instance-cancel", shell::Action::Quiet, &t)
            .track_focus(&cancel_key)
            .child(shell::label(tr("cancel").to_string()));
        let label = match (editing, busy, copy) {
            (_, true, true) if !java => "copying…",
            (true, false, _) => "save",
            _ => "create",
        };
        let save_key = self.key_handle("instance-save", cx);
        let save = shell::spaced_action("instance-save", shell::Action::Main, &t)
            .track_focus(&save_key)
            .h(px(theme::chrome(theme::CONTROL + 6.)))
            .text_size(px(theme::step_px(theme::night::UI)))
            .child(shell::label(tr(label).to_string()));
        // A modpack becomes an instance by being imported, on the Mods page.
        let footer_controls = instance_footer_controls(editing, busy);
        let import_key = self.key_handle("instance-import", cx);
        let import = footer_controls.contains(&"instance-import").then(|| {
            shell::spaced_action("instance-import", shell::Action::Quiet, &t)
                .track_focus(&import_key)
                .child(shell::label(tr("import a modpack…").to_string()))
                .mr_auto()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.instances.dialog = None;
                    this.show_modpack(None);
                    cx.notify();
                }))
        });
        let foot = div()
            .relative()
            .flex()
            .flex_none()
            .justify_end()
            .gap(px(theme::chrome(8.)))
            .px(px(theme::chrome(28.)))
            .py(px(theme::chrome(16.)))
            .border_t_1()
            .border_color(plate::alpha(n.stroke, n.rule_alpha))
            .items_center()
            .children(import);
        let foot = if busy || sync_busy {
            foot.child(disabled(cancel)).child(disabled(save))
        } else {
            foot.child(cancel.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.instances.dialog = None;
                cx.notify();
            })))
            .child(save.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.save_instance(cx);
                cx.notify();
            })))
        };
        // Opaque, as the sign-in sheet: it sits over the page's content. Capped at the
        // window's height: the body scrolls with its bar, the footer stays pinned.
        let scroll = self.instances.dialog.as_ref()?.dialog_scroll.clone();
        let card = plate::cut(
            theme::night::PIXEL_CORNER,
            2,
            Some(plate::alpha(n.card, 0.98)),
            Some((plate::alpha(n.stroke, 2. * n.stroke_alpha), 1.)),
        )
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .max_w(px(theme::chrome(600.)))
        .max_h_full()
        .child(scroll.wrap(body, &t))
        .child(foot);
        let out = Some(
            div()
                .id("instance-dialog")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .px(px(theme::chrome(32.)))
                .py(px(theme::chrome(24.)))
                .bg(plate::alpha(n.page, 0.8))
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .occlude()
                .child(card),
        );
        // Rendered fields first, then the visible footer actions.
        let keys = [
            ("instance-import", import_key),
            ("instance-cancel", cancel_key),
            ("instance-save", save_key),
        ];
        let order: Vec<_> = keys
            .into_iter()
            .filter(|(id, _)| footer_controls.contains(id))
            .collect();
        self.modal_keys(&order, cx);
        out
    }

    /// The Play page's row for the selected instance: its folder, and changing, copying or
    /// exporting it.
    pub(super) fn instance_row(&mut self, n: usize, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let instance = self.selected_instance()?.clone();
        let (home, edit, name) = (
            instance.home.clone(),
            instance.clone(),
            instance.name.clone(),
        );
        // Under the name, wrapping: six actions don't fit beside it at the window's narrowest.
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .mt(px(6.))
            .ml(px(-14.))
            .child(
                button("instance-edit", "edit…", Kind::Ghost, &t).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.open_instance_dialog(Some(edit.clone()), cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                button("instance-copy", "copy…", Kind::Ghost, &t).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.open_instance_dialog(None, cx);
                        this.servers
                            .text(Field::InstanceName)
                            .set(format!("{name} copy"));
                        if let Some(d) = &mut this.instances.dialog {
                            d.copy = true;
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                button(
                    "instance-export",
                    if self.export.is_some() {
                        "close export"
                    } else {
                        "export…"
                    },
                    Kind::Ghost,
                    &t,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_export();
                    cx.notify();
                })),
            )
            .child(
                button(
                    "instance-launch",
                    if self.launch.is_some() {
                        "close launch"
                    } else {
                        "launch…"
                    },
                    Kind::Ghost,
                    &t,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_launch();
                    cx.notify();
                })),
            )
            .child(self.shortcut_button(&instance, cx))
            .child(
                button("instance-folder", "open folder", Kind::Ghost, &t).on_click(
                    move |_, _, cx| {
                        let _ = std::fs::create_dir_all(&home);
                        cx.open_with_system(&home);
                    },
                ),
            )
            .children(self.delete_button(&instance, cx));
        Some(index_row(
            n,
            tr("instance"),
            Some(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(10.))
                            .child(instance.name.clone())
                            .child(
                                text(theme::CAPTION)
                                    .text_color(t.muted)
                                    .child(played_line(&instance)),
                            ),
                    )
                    .children(self.shortcut_note(&instance.id))
                    .child(actions)
                    .children(self.delete_confirmation(&instance, cx))
                    .into_any_element(),
            ),
            None,
            &t,
        ))
    }
}

impl Launcher {
    /// Delete…, for every instance but Horizon's own (the game's home); not while a game runs.
    fn delete_button(&self, instance: &Instance, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if instance.kind == InstanceKind::Default {
            return None;
        }
        let t = self.theme;
        let delete = button("instance-delete", "delete…", Kind::Ghost, &t);
        if self.client.is_some() || self.starting_client.is_some() {
            return Some(disabled(delete));
        }
        let id = instance.id.clone();
        Some(
            delete.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.instances.confirm_delete = Some(id.clone());
                this.instances.delete_error = None;
                cx.notify();
            })),
        )
    }

    /// "Move it to the Trash?" under the actions, once Delete… is pressed.
    fn delete_confirmation(&self, instance: &Instance, cx: &mut Context<Self>) -> Option<Div> {
        if self.instances.confirm_delete.as_ref() != Some(&instance.id) {
            return None;
        }
        let t = self.theme;
        let id = instance.id.clone();
        let line = match &self.instances.delete_error {
            Some(e) => e.clone(),
            None => trf(
                "move {name} to the trash, with its worlds and settings? you can get it back from there.",
                &[("name", &instance.name)],
            ),
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .mt(px(8.))
                .child(text(theme::CAPTION).text_color(t.danger).child(line))
                .child(
                    button("instance-keep", "keep", Kind::Ghost, &t).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.instances.confirm_delete = None;
                            this.instances.delete_error = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("instance-trash", "move to trash", Kind::Secondary, &t).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.delete_instance(&id);
                            cx.notify();
                        }),
                    ),
                ),
        )
    }

    fn delete_instance(&mut self, id: &str) {
        if self.client.is_some() || self.starting_client.is_some() {
            return;
        }
        match instances::delete(id) {
            Ok(_) => {
                self.instances.confirm_delete = None;
                // Play starts Horizon again; the window's copy of the settings says so too.
                if self.settings.instance.as_deref() == Some(id) {
                    self.settings.instance = None;
                    let _ = self.settings.save();
                }
                self.reload_instances();
            }
            Err(e) => self.instances.delete_error = Some(e),
        }
    }
}

/// "3 h 05 min in total · last played today", or "Not played yet".
pub(super) fn played_line(instance: &Instance) -> String {
    match instance.last_played {
        Some(when) => trf(
            "{time} in total · last played {when}",
            &[
                ("time", &instances::play_time(instance.played)),
                ("when", &worlds_page::ago(when)),
            ],
        ),
        None => tr("not played yet").into(),
    }
}

/// The first letter or digit of a name, for an icon without a picture.
fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?')
        .to_lowercase()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(id: &str) -> InstanceDialog {
        InstanceDialog {
            editing: Some(id.to_string()),
            copy: false,
            icon: None,
            picture: None,
            banner: None,
            error: None,
            busy: false,
            sync_group: None,
            sync_join_diff: None,
            sync_conflicts: Vec::new(),
            sync_keys: None,
            sync_key_union: Vec::new(),
            sync_report: Vec::new(),
            sync_busy: false,
            sync_error: None,
            dialog_scroll: Scrollbar::default(),
            sync_validation: None,
            sync_req: 0,
            java: Default::default(),
        }
    }

    #[test]
    fn latest_image_request_wins_without_cancelling_the_other_image_kind() {
        let mut state = Instances {
            dialog_seq: 7,
            dialog: Some(dialog("first")),
            ..Instances::default()
        };
        let old_picture = state.begin_picture_request(false);
        let banner = state.begin_picture_request(true);
        assert!(state.picture_request_applies(7, false, &old_picture));
        let picture = state.begin_picture_request(false);
        assert!(!state.picture_request_applies(7, false, &old_picture));
        assert!(state.picture_request_applies(7, false, &picture));
        assert!(state.picture_request_applies(7, true, &banner));
        state.begin_picture_request(true);
        assert!(!state.picture_request_applies(7, true, &banner));
        assert!(state.picture_request_applies(7, false, &picture));
        state.dialog_seq = 8;
        assert!(!state.picture_request_applies(7, false, &picture));
    }

    #[test]
    fn direct_icon_or_banner_change_invalidates_a_pending_picker() {
        let mut state = Instances {
            dialog_seq: 7,
            dialog: Some(dialog("first")),
            ..Instances::default()
        };
        for banner in [false, true] {
            let old = state.begin_picture_request(banner);
            state.begin_picture_request(banner);
            assert!(!state.picture_request_applies(7, banner, &old));
        }
    }

    #[test]
    fn picture_completion_requires_the_original_open_idle_dialog() {
        let mut state = Instances {
            dialog_seq: 7,
            dialog: Some(dialog("first")),
            ..Instances::default()
        };
        assert!(state.picture_applies(7));
        assert!(!state.picture_applies(6));
        state.dialog.as_mut().unwrap().busy = true;
        assert!(!state.picture_applies(7));
        state.dialog.as_mut().unwrap().busy = false;
        state.dialog.as_mut().unwrap().sync_busy = true;
        assert!(!state.picture_applies(7));
        state.dialog = None;
        assert!(!state.picture_applies(7));
        for id in ["first", "second"] {
            state.dialog = Some(dialog(id));
            state.dialog_seq = 8;
            assert!(!state.picture_applies(7));
            assert!(state.picture_applies(8));
        }
    }

    #[test]
    fn instance_footer_keyboard_order_includes_import_only_when_rendered() {
        assert_eq!(
            instance_footer_controls(false, false),
            ["instance-import", "instance-cancel", "instance-save"]
        );
        for (editing, busy) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                instance_footer_controls(editing, busy),
                ["instance-cancel", "instance-save"]
            );
        }
    }

    #[test]
    fn blank_join_is_local_validation_and_retry_clears_it_without_a_request() {
        let mut d = dialog("a");
        assert!(!d.validate_sync_join("  "));
        assert!(d.sync_validation.is_some());
        assert!(d.error.is_none());
        assert!(d.sync_error.is_none());
        assert_eq!(d.sync_req, 0);
        assert!(!d.sync_busy);
        assert!(d.sync_group.is_none());
        assert!(d.validate_sync_join("controls"));
        assert!(d.sync_validation.is_none());
        assert_eq!(d.sync_req, 0);
        assert!(!d.sync_busy);
        assert!(d.sync_group.is_none());
    }

    #[test]
    fn a_sync_result_applies_only_to_the_dialog_that_asked() {
        let mut instances = Instances {
            dialog_seq: 1,
            dialog: Some(dialog("a")),
            ..Instances::default()
        };
        assert!(sync_applies(&instances, "a", 1, 0));
        // Closed while the task ran: the late answer is dropped.
        instances.dialog = None;
        assert!(!sync_applies(&instances, "a", 1, 0));
        // Reopened for the SAME instance: a new generation still drops it.
        instances.dialog_seq = 2;
        instances.dialog = Some(dialog("a"));
        assert!(!sync_applies(&instances, "a", 1, 0));
        assert!(sync_applies(&instances, "a", 2, 0));
        // Another instance's dialog: A's answer never lands in B's.
        instances.dialog = Some(dialog("b"));
        assert!(!sync_applies(&instances, "a", 2, 0));
        // A newer request started since: the late answer (a stale reload after a leave)
        // is dropped in the same open dialog too.
        instances.dialog = Some(dialog("a"));
        instances.dialog.as_mut().unwrap().sync_req = 1;
        assert!(!sync_applies(&instances, "a", 2, 0));
        assert!(sync_applies(&instances, "a", 2, 1));
    }
}
