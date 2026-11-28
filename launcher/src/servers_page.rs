//! The Servers page: create a server in one dialog, then start, stop and watch it, give friends its
//! address, manage who may join, change its settings, back it up and update it, all with buttons. Every
//! action runs `horizon-server` or calls the running server's control API (`horizon_launcher::servers`).
use super::line_edit::{self, Key, LineEdit};
use super::*;
use horizon_launcher::heads;
use horizon_launcher::servers::{
    self, Applied, Backup, Entry, Fix, NewServer, Problem, Status, World,
};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The servers this launcher started in this session, stopped when it closes unless they run as a
/// service (`stop_on_quit`).
static STARTED_HERE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// How often the open server's status and log are read, and the list's.
const POLL_OPEN: Duration = Duration::from_millis(1000);
const POLL_LIST: Duration = Duration::from_secs(3);

/// Lines of the server's log kept on the page.
const CONSOLE_KEEP: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Field {
    Name,
    Seed,
    Players,
    Command,
    AddPlayer,
    Motd,
    Port,
    Token,
    Email,
    /// The instance dialog's (`instances_page.rs`).
    InstanceName,
    InstanceGroup,
    /// Its Memory (MiB), only when editing (`instances_page.rs`).
    InstanceMemory,
    /// Its Java home and JVM arguments, only when editing a Java one (`instances_page.rs`).
    InstanceJavaHome,
    InstanceJvmArgs,
    /// The edit dialog's sync group to join (`instances_page.rs`).
    InstanceSyncGroup,
    /// Its search in Mojang's versions (`new_instance.rs`).
    InstanceVersion,
    /// Home's Mods tab's filter (`instance_mods.rs`).
    InstanceModsFilter,
    /// Home's Multiplayer section's (`multiplayer_page.rs`).
    ServerName,
    ServerAddress,
    /// Home's Console's search (`console_page.rs`).
    ConsoleSearch,
    /// The Launch panel's (`launch_page.rs`).
    PreLaunch,
    Wrapper,
    LaunchEnv,
    PostExit,
    /// Home's memory row (`launch_page.rs`).
    MemoryLimit,
    /// Settings' new offline name (`switch_page.rs`).
    OfflineName,
    DeleteServer,
}

impl Field {
    const ALL: [Field; 23] = [
        Field::Name,
        Field::Seed,
        Field::Players,
        Field::Command,
        Field::AddPlayer,
        Field::Motd,
        Field::Port,
        Field::Token,
        Field::Email,
        Field::InstanceName,
        Field::InstanceGroup,
        Field::InstanceVersion,
        Field::InstanceModsFilter,
        Field::ServerName,
        Field::ServerAddress,
        Field::ConsoleSearch,
        Field::PreLaunch,
        Field::Wrapper,
        Field::LaunchEnv,
        Field::PostExit,
        Field::MemoryLimit,
        Field::OfflineName,
        Field::DeleteServer,
    ];
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Tab {
    Overview,
    Players,
    Settings,
    Backups,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Overview, "overview"),
    (Tab::Players, "players"),
    (Tab::Settings, "settings"),
    (Tab::Backups, "backups"),
];

const MODES: [(&str, &str); 3] = [
    ("survival", "survival"),
    ("creative", "creative"),
    ("adventure", "Adventure"),
];

const DIFFICULTIES: [(&str, &str); 4] = [
    ("peaceful", "peaceful"),
    ("easy", "easy"),
    ("normal", "normal"),
    ("hard", "hard"),
];

/// What the background work reports.
pub(super) enum Event {
    Polled {
        dir: PathBuf,
        status: Box<Status>,
        logs: Option<(u64, Vec<String>)>,
    },
    Statuses(Vec<(PathBuf, Status)>),
    Line(String),
    Done(Result<String, Problem>),
    Created(Result<Entry, Problem>),
    Deleted {
        dir: PathBuf,
        result: Result<(), String>,
    },
    Details {
        dir: PathBuf,
        config: Option<Value>,
        backups: Vec<Backup>,
        service: bool,
    },
    Applied(Result<Applied, Problem>),
    Pvp(Option<bool>),
    UpdateCheck(Result<Value, Problem>),
    Failed(String),
}

/// The Create dialog's answers.
pub(super) struct Create {
    new_world: bool,
    copy: Option<PathBuf>,
    worlds: Vec<(String, PathBuf)>,
    mode: &'static str,
    difficulty: &'static str,
    max_players: u32,
    friends_only: bool,
    check_accounts: bool,
    eula: bool,
    /// Create was pressed without the EULA ticked.
    eula_missing: bool,
}

/// What the sidebar shows of the Servers page: its list once the page has read it, and whether
/// a server answers.
impl Servers {
    // Sidebar status, drawn once the sidebar's server row lands.
    #[allow(dead_code)]
    pub(super) fn sidebar_list(&self) -> Option<&[Entry]> {
        self.loaded.then_some(&self.list[..])
    }

    // Sidebar status, drawn once the sidebar's server row lands.
    #[allow(dead_code)]
    pub(super) fn is_up(&self, dir: &std::path::Path) -> bool {
        self.statuses.get(dir).is_some_and(|s| s.phase == "running")
    }
}

pub(super) struct Servers {
    list: Vec<Entry>,
    loaded: bool,
    pub(super) open: Option<PathBuf>,
    tab: Tab,
    statuses: HashMap<PathBuf, Status>,
    polling: bool,
    polled: Option<Instant>,
    log: VecDeque<String>,
    log_next: u64,
    log_dir: Option<PathBuf>,
    console_scroll: Scrollbar,
    create_scroll: Scrollbar,
    /// The action under way, and what it printed.
    busy: Option<String>,
    job_log: VecDeque<String>,
    problem: Option<Problem>,
    note: Option<String>,
    pub(super) create: Option<Create>,
    creating: bool,
    config: Option<Value>,
    /// Settings waiting for `config set`, and whether one runs.
    queued: Vec<(String, String)>,
    applying: bool,
    /// Settings saved while the server ran that wait for its next start.
    restart_needed: BTreeSet<String>,
    backups: Vec<Backup>,
    confirm_restore: Option<String>,
    confirm_delete: bool,
    service: Option<bool>,
    update: Option<Value>,
    /// `update --check` is under way.
    checking: bool,
    pvp: Option<bool>,
    texts: HashMap<Field, LineEdit>,
    focus: HashMap<Field, FocusHandle>,
    /// Dialog buttons' and boxes' stable focus handles, by name (unlike the text fields,
    /// which are keyed by `Field`).
    dialog_keys: HashMap<&'static str, FocusHandle>,
    /// The text fields the dialog being built has rendered so far, in render order:
    /// cleared at the start of each dialog's build (`create_dialog`, `instance_dialog`),
    /// pushed by `field`, read into the dialog's `ModalKeys` order.
    pub(super) rendered_fields: Vec<Field>,
    focused: Option<Field>,
    /// The field to put the keyboard in on the next frame.
    pub(super) focus_soon: Option<Field>,
    /// A suggested value shown selected: the first key typed replaces it.
    selected: Option<Field>,
    /// A field whose value was refused, and why: shown under it until it's edited.
    invalid: Option<(Field, &'static str)>,
    copied: Option<Instant>,
    /// Baked face images by (face pixels, size, scale). The sprite atlas keeps an image until
    /// every handle to it is dropped, so baking one per render grew it without bound; one
    /// image per distinct face and size is kept and reused.
    baked: HeadCache,
    /// Faces decoded from skin files (account skins and default skins), kept until the file changes.
    decoded: DecodedFaces,
    tx: Sender<Event>,
    rx: Receiver<Event>,
}

impl Servers {
    pub(super) fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            list: Vec::new(),
            loaded: false,
            open: None,
            tab: Tab::Overview,
            statuses: HashMap::new(),
            polling: false,
            polled: None,
            log: VecDeque::new(),
            log_next: 0,
            log_dir: None,
            console_scroll: Scrollbar::default(),
            create_scroll: Scrollbar::default(),
            busy: None,
            job_log: VecDeque::new(),
            problem: None,
            note: None,
            create: None,
            creating: false,
            config: None,
            queued: Vec::new(),
            applying: false,
            restart_needed: BTreeSet::new(),
            backups: Vec::new(),
            confirm_restore: None,
            confirm_delete: false,
            service: None,
            update: None,
            checking: false,
            pvp: None,
            texts: HashMap::new(),
            focus: HashMap::new(),
            dialog_keys: HashMap::new(),
            rendered_fields: Vec::new(),
            focused: None,
            focus_soon: None,
            selected: None,
            invalid: None,
            copied: None,
            baked: HeadCache::default(),
            decoded: DecodedFaces::default(),
            tx,
            rx,
        }
    }

    pub(super) fn text(&mut self, f: Field) -> &mut LineEdit {
        self.texts.entry(f).or_default()
    }

    pub(super) fn value(&self, f: Field) -> &str {
        self.texts.get(&f).map_or("", LineEdit::text)
    }

    /// Whether this field has the keyboard, as of this frame.
    pub(super) fn has_focus(&self, f: Field) -> bool {
        self.focused == Some(f)
    }

    /// Which field has the keyboard, read every frame.
    pub(super) fn note_focus(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(h) = self.focus_soon.take().and_then(|f| self.focus.get(&f)) {
            window.focus(h, cx);
        }
        self.focused = Field::ALL
            .into_iter()
            .find(|f| self.focus.get(f).is_some_and(|h| h.is_focused(window)));
        if self.focused.is_some() && self.focused != self.selected {
            self.selected = None;
        }
    }

    fn status(&self) -> Status {
        self.open
            .as_ref()
            .and_then(|d| self.statuses.get(d).cloned())
            .unwrap_or_else(Status::stopped)
    }

    /// A setting from server.toml (as `config --json` gave it).
    fn setting(&self, section: &str, key: &str) -> Option<&Value> {
        self.config
            .as_ref()
            .map(|c| &c[section][key])
            .filter(|v| !v.is_null())
    }

    /// A setting as shown: what was just asked for, else what server.toml holds.
    fn shown(&self, section: &str, key: &str) -> String {
        let full = format!("{section}.{key}");
        if let Some((_, v)) = self.queued.iter().rev().find(|(k, _)| *k == full) {
            return v.clone();
        }
        match self.setting(section, key) {
            Some(Value::String(s)) => s.clone(),
            None => String::new(),
            Some(v) => v.to_string(),
        }
    }
}

/// Stops the servers this launcher started, unless they run in the background as a service.
pub(super) fn stop_on_quit() {
    for dir in STARTED_HERE.lock().unwrap().drain(..) {
        if servers::service_installed(&dir) {
            continue;
        }
        if let Some(api) = servers::Api::open(&dir) {
            let _ = api.call("POST", "/api/v1/stop", None);
        }
    }
}

/// The player's own name, to let them in on a friends-only server: the Microsoft account that plays,
/// else the name the game made up for them (`horizon-player.txt`).
fn own_name(accounts: &Accounts) -> Option<String> {
    accounts
        .selected()
        .map(|a| a.name.clone())
        .or_else(crate::offline_name)
}

fn bytes(n: u64) -> String {
    match n {
        0..1_000_000 => format!("{} kb", n.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{:.1} mb", n as f64 / 1e6),
        _ => format!("{:.2} gb", n as f64 / 1e9),
    }
}

/// A backup's date and kind from its name (`2026-10-19_11-28-57-manual.zip`, UTC), for people.
fn backup_label(b: &Backup) -> (String, String) {
    let stem = b.name.trim_end_matches(".zip");
    let (when, kind) = match stem.get(..19) {
        Some(when) if stem.len() > 20 => match stem.get(20..) {
            Some(kind) => (when, kind),
            // A renamed backup whose twentieth byte splits a character keeps its whole name.
            None => return (stem.to_string(), String::new()),
        },
        _ => return (stem.to_string(), String::new()),
    };
    let (date, time) = when.split_once('_').unwrap_or((when, ""));
    let label = format!("{date} {} utc", time.replace('-', ":"));
    let kind = match kind {
        "auto" => "automatic".to_string(),
        "manual" => "made by hand".to_string(),
        "before-update" => "before an update".to_string(),
        // horizon-server writes the tag with dashes (before-v2026-10-19-10).
        k if k.starts_with("before-v")
            && k[8..].chars().all(|c| c.is_ascii_digit() || c == '-') =>
        {
            format!("before updating to {}", k[7..].replace('-', "."))
        }
        k if k.starts_with("before-") => format!("before updating to {}", &k[7..]),
        k => k.to_string(),
    };
    (label, kind)
}

fn uptime(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        3600..86_400 => format!("{} h {:02} min", secs / 3600, secs / 60 % 60),
        _ => format!("{} d {} h", secs / 86_400, secs / 3600 % 24),
    }
}

impl Launcher {
    // ----- Background work ------------------------------------------------------------------

    /// Runs `job` on a thread with the page busy; its lines and result arrive as events.
    fn server_job(
        &mut self,
        label: impl Into<String>,
        job: impl FnOnce(&dyn Fn(String)) -> Result<String, Problem> + Send + 'static,
    ) {
        if self.servers.busy.is_some() {
            return;
        }
        self.servers.busy = Some(label.into());
        self.servers.job_log.clear();
        self.servers.problem = None;
        self.servers.note = None;
        let tx = self.servers.tx.clone();
        std::thread::spawn(move || {
            let lines = tx.clone();
            let log = move |l: String| {
                let _ = lines.send(Event::Line(l));
            };
            let _ = tx.send(Event::Done(job(&log)));
        });
    }

    /// `horizon-server <args>` on the open server, as a job.
    fn server_command(&mut self, label: &str, args: Vec<String>) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        self.server_job(label.to_string(), move |log| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            servers::run_streamed(&dir, &args, log).map(|_| String::new())
        });
    }

    /// Reads the open server's settings, backups and service state again.
    fn load_details(&self) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        let tx = self.servers.tx.clone();
        std::thread::spawn(move || {
            let config = servers::config(&dir);
            let backups = servers::backups(&dir).unwrap_or_default();
            let service = servers::service_installed(&dir);
            let _ = tx.send(Event::Details {
                dir,
                config,
                backups,
                service,
            });
        });
    }

    pub(super) fn open_server(&mut self, dir: PathBuf) {
        if self.servers.open.as_ref() == Some(&dir) {
            return;
        }
        let s = &mut self.servers;
        s.open = Some(dir);
        s.tab = Tab::Overview;
        s.config = None;
        s.backups.clear();
        s.service = None;
        s.update = None;
        s.pvp = None;
        s.problem = None;
        s.note = None;
        s.confirm_restore = None;
        s.confirm_delete = false;
        s.texts.remove(&Field::DeleteServer);
        s.restart_needed.clear();
        s.texts.remove(&Field::Motd);
        s.texts.remove(&Field::Port);
        s.invalid = None;
        s.polled = None;
        self.load_details();
    }

    /// Called with the launcher's other work: what the background sent, and the next status poll.
    pub(super) fn servers_tick(&mut self) -> bool {
        let overview = self.page == Page::Servers
            && self.servers.open.is_some()
            && self.servers.tab == Tab::Overview;
        let mut changed = self.internet_tick(overview);
        while let Ok(event) = self.servers.rx.try_recv() {
            changed = true;
            self.servers_event(event);
        }
        if self.page != Page::Servers || self.servers.polling || !self.servers.loaded {
            return changed;
        }
        let every = if self.servers.open.is_some() {
            POLL_OPEN
        } else {
            POLL_LIST
        };
        if self.servers.polled.is_some_and(|at| at.elapsed() < every) {
            return changed;
        }
        self.servers.polled = Some(Instant::now());
        self.servers.polling = true;
        let tx = self.servers.tx.clone();
        match self.servers.open.clone() {
            Some(dir) => {
                let since = if self.servers.log_dir.as_ref() == Some(&dir) {
                    self.servers.log_next
                } else {
                    0
                };
                std::thread::spawn(move || {
                    let api = servers::Api::open(&dir);
                    let status = api
                        .as_ref()
                        .and_then(|a| a.status())
                        .unwrap_or_else(Status::stopped);
                    let logs = api.and_then(|a| a.logs(since));
                    let _ = tx.send(Event::Polled {
                        dir,
                        status: Box::new(status),
                        logs,
                    });
                });
            }
            None => {
                let dirs: Vec<PathBuf> = self.servers.list.iter().map(|e| e.dir.clone()).collect();
                std::thread::spawn(move || {
                    let all = dirs
                        .into_iter()
                        .map(|d| {
                            let s = servers::status(&d);
                            (d, s)
                        })
                        .collect();
                    let _ = tx.send(Event::Statuses(all));
                });
            }
        }
        changed
    }

    fn servers_event(&mut self, event: Event) {
        let s = &mut self.servers;
        match event {
            Event::Polled { dir, status, logs } => {
                s.polling = false;
                let was = s.statuses.get(&dir).map(|st| st.phase.clone());
                if was.as_deref() != Some("running") && status.phase == "running" {
                    // A fresh start took every saved setting.
                    s.restart_needed.clear();
                    s.pvp = None;
                }
                if let Some((next, lines)) = logs {
                    if s.log_dir.as_ref() != Some(&dir) {
                        s.log.clear();
                        s.log_dir = Some(dir.clone());
                    }
                    if !lines.is_empty() {
                        s.log.extend(lines);
                        while s.log.len() > CONSOLE_KEEP {
                            s.log.pop_front();
                        }
                        s.console_scroll.handle.scroll_to_bottom();
                    }
                    s.log_next = next;
                }
                let read_pvp = status.phase == "running" && s.pvp.is_none();
                s.statuses.insert(dir, *status);
                if read_pvp {
                    self.read_pvp();
                }
            }
            Event::Statuses(all) => {
                s.polling = false;
                s.statuses.extend(all);
            }
            Event::Line(line) => {
                s.job_log.push_back(line);
                while s.job_log.len() > 6 {
                    s.job_log.pop_front();
                }
            }
            Event::Done(result) => {
                s.busy = None;
                s.polled = None;
                match result {
                    Ok(note) if !note.is_empty() => s.note = Some(note),
                    Ok(_) => {}
                    Err(p) => s.problem = Some(p),
                }
                self.load_details();
            }
            Event::Created(result) => {
                s.creating = false;
                match result {
                    Ok(entry) => {
                        s.create = None;
                        s.list = servers::list();
                        self.open_server(entry.dir.clone());
                        self.servers.note = Some(format!(
                            "{} is ready. press start, then give your friends the address below.",
                            entry.name
                        ));
                    }
                    Err(p) => s.problem = Some(p),
                }
            }
            Event::Details {
                dir,
                config,
                backups,
                service,
            } => {
                if s.open.as_ref() == Some(&dir) {
                    s.config = config;
                    s.backups = backups;
                    s.service = Some(service);
                }
            }
            Event::Deleted { dir, result } => {
                s.busy = None;
                s.confirm_delete = false;
                s.list = servers::list();
                s.statuses.remove(&dir);
                STARTED_HERE
                    .lock()
                    .unwrap()
                    .retain(|started| started != &dir);
                if !s.list.iter().any(|entry| entry.dir == dir) {
                    s.open = None;
                    self.side_servers = s.list.clone();
                }
                match result {
                    Ok(()) => s.note = Some("server moved to the trash.".into()),
                    Err(e) => s.problem = Some(Problem::plain(e)),
                }
            }
            Event::Applied(result) => {
                s.applying = false;
                match result {
                    Ok(applied) if applied.running => s.restart_needed.extend(applied.restart),
                    Ok(_) => {}
                    Err(p) => s.problem = Some(p),
                }
                if s.queued.is_empty() {
                    self.load_details();
                } else {
                    self.apply_settings();
                }
            }
            Event::Pvp(on) => s.pvp = on,
            Event::UpdateCheck(result) => {
                s.checking = false;
                match result {
                    Ok(v) => s.update = Some(v),
                    Err(p) => s.problem = Some(p),
                }
            }
            Event::Failed(e) => s.problem = Some(Problem::plain(e)),
        }
    }

    /// The `pvp` game rule, asked of the running game (it's a rule of the world, not a setting).
    fn read_pvp(&self) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        let tx = self.servers.tx.clone();
        std::thread::spawn(move || {
            let on = servers::Api::open(&dir)
                .and_then(|a| a.command("gamerule pvp").ok())
                .and_then(|out| {
                    let text = out.join(" ");
                    let text = text.trim_end();
                    if text.ends_with("true") {
                        Some(true)
                    } else if text.ends_with("false") {
                        Some(false)
                    } else {
                        None
                    }
                });
            let _ = tx.send(Event::Pvp(on));
        });
    }

    /// Queues a setting for `horizon-server config set`; they go one batch at a time.
    fn set_setting(&mut self, key: &str, value: String) {
        self.servers.queued.retain(|(k, _)| k != key);
        self.servers.queued.push((key.to_string(), value));
        self.servers.note = None;
        if !self.servers.applying {
            self.apply_settings();
        }
    }

    fn apply_settings(&mut self) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        let batch = std::mem::take(&mut self.servers.queued);
        if batch.is_empty() {
            return;
        }
        self.servers.applying = true;
        // Shown as asked until the file is read back.
        if let Some(config) = &mut self.servers.config {
            for (key, value) in &batch {
                if let Some((section, field)) = key.split_once('.') {
                    let new = match &config[section][field] {
                        Value::Bool(_) => Value::Bool(value == "true"),
                        Value::Number(_) => value.parse::<i64>().map_or(Value::Null, Value::from),
                        _ => Value::String(value.clone()),
                    };
                    config[section][field] = new;
                }
            }
        }
        let tx = self.servers.tx.clone();
        std::thread::spawn(move || {
            let pairs: Vec<(&str, String)> =
                batch.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            let _ = tx.send(Event::Applied(servers::set_config(&dir, &pairs)));
        });
    }

    /// A command for the running game, through the control API; its answer shows in the console.
    fn api_command(&mut self, line: String) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        let tx = self.servers.tx.clone();
        self.servers.log.push_back(format!("> {line}"));
        self.servers.console_scroll.handle.scroll_to_bottom();
        std::thread::spawn(move || {
            let result = servers::Api::open(&dir)
                .ok_or_else(|| "the server isn't running.".to_string())
                .and_then(|a| a.command(&line));
            if let Err(e) = result {
                let _ = tx.send(Event::Failed(e));
            }
        });
    }

    fn start_server(&mut self) {
        let Some(dir) = self.servers.open.clone() else {
            return;
        };
        STARTED_HERE.lock().unwrap().push(dir.clone());
        self.servers.restart_needed.clear();
        self.server_job("starting", move |log| {
            log("a new world takes a minute the first time".into());
            servers::run_streamed(&dir, &["start"], log).map(|_| String::new())
        });
    }

    fn fix(&mut self, fix: Fix, cx: &mut Context<Self>) {
        self.servers.problem = None;
        match fix {
            Fix::UsePort(port) => {
                self.set_setting("server.port", port.to_string());
                self.servers.texts.remove(&Field::Port);
                self.servers.note = Some(format!(
                    "the server now uses port {port}. press start again."
                ));
            }
            Fix::Prepare => match self.selected().cloned() {
                Some(tag) if backend::is_prepared(&tag) => {
                    self.server_job("copying the game files", move |log| {
                        log(format!("copying the game files prepared for horizon {tag}"));
                        servers::set_up(&tag)
                            .map(|_| "the game files are ready. press start again.".to_string())
                            .map_err(Problem::plain)
                    });
                }
                _ => {
                    self.servers.create = None;
                    self.go(Page::Play);
                    if !self.preparing {
                        self.prepare(backend::MinecraftFrom::Install);
                    }
                }
            },
            Fix::AgreeEula => {
                if let Some(c) = &mut self.servers.create {
                    c.eula = true;
                    c.eula_missing = false;
                } else if let Some(dir) = &self.servers.open {
                    if let Err(e) = backend::agree_eula(dir) {
                        self.servers.problem = Some(Problem::plain(e));
                    }
                }
            }
            Fix::ShowLog => {
                self.servers.tab = Tab::Overview;
                if let Some(dir) = &self.servers.open {
                    cx.open_with_system(&dir.join("logs"));
                }
            }
        }
    }

    // ----- Creating -------------------------------------------------------------------------

    fn open_create(&mut self, cx: &mut Context<Self>) {
        self.focus_handle(Field::Name, cx);
        self.servers.focus_soon = Some(Field::Name);
        let worlds = servers::player_worlds();
        let name = if self.servers.list.is_empty() {
            "my server".to_string()
        } else {
            format!("server {}", self.servers.list.len() + 1)
        };
        self.servers.text(Field::Name).set(name);
        self.servers.selected = Some(Field::Name);
        self.servers.text(Field::Seed).set(String::new());
        self.servers
            .text(Field::Players)
            .set(own_name(&self.accounts).unwrap_or_default());
        self.servers.problem = None;
        self.servers.create_scroll = Scrollbar::default();
        self.servers.create = Some(Create {
            new_world: true,
            copy: worlds.first().map(|w| w.1.clone()),
            worlds,
            mode: "survival",
            difficulty: "normal",
            max_players: 10,
            friends_only: true,
            check_accounts: true,
            eula: false,
            eula_missing: false,
        });
    }

    fn create_server(&mut self) {
        if self.servers.creating {
            return;
        }
        let Some(c) = &mut self.servers.create else {
            return;
        };
        if !c.eula {
            c.eula_missing = true;
            return;
        }
        let Some(c) = self.servers.create.as_ref() else {
            return;
        };
        let world = match (&c.copy, c.new_world) {
            (Some(dir), false) => World::Copy(dir.clone()),
            _ => World::New {
                seed: self.servers.value(Field::Seed).to_string(),
            },
        };
        let players: Vec<String> = self
            .servers
            .value(Field::Players)
            .split([',', ' '])
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        let name = self.servers.value(Field::Name).trim().to_string();
        let spec = NewServer {
            name: if name.is_empty() {
                "my server".into()
            } else {
                name
            },
            world,
            game_mode: c.mode.into(),
            difficulty: c.difficulty.into(),
            max_players: c.max_players,
            friends_only: c.friends_only,
            check_accounts: c.check_accounts,
            players,
            eula: c.eula,
        };
        let tag = self.selected().cloned();
        let tx = self.servers.tx.clone();
        self.servers.creating = true;
        self.servers.problem = None;
        self.servers.job_log.clear();
        std::thread::spawn(move || {
            let lines = tx.clone();
            let log = move |l: String| {
                let _ = lines.send(Event::Line(l));
            };
            let _ = tx.send(Event::Created(servers::create(&spec, tag.as_deref(), &log)));
        });
    }

    // ----- Building blocks ------------------------------------------------------------------

    fn focus_handle(&mut self, f: Field, cx: &mut Context<Self>) -> FocusHandle {
        self.servers
            .focus
            .entry(f)
            .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
            .clone()
    }

    /// A dialog button's or box's stable focus handle, by name.
    pub(super) fn key_handle(&mut self, name: &'static str, cx: &mut Context<Self>) -> FocusHandle {
        self.servers
            .dialog_keys
            .entry(name)
            .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
            .clone()
    }

    /// The dialog being built takes the keyboard (`ModalKeys`): its rendered text fields
    /// in order, then these extra controls. Called at the end of a dialog's build.
    pub(super) fn modal_keys(
        &mut self,
        extra: &[(&'static str, FocusHandle)],
        cx: &mut Context<Self>,
    ) {
        let mut order: Vec<FocusHandle> = self
            .servers
            .rendered_fields
            .clone()
            .into_iter()
            .map(|f| self.focus_handle(f, cx))
            .collect();
        order.extend(extra.iter().map(|(_, h)| h.clone()));
        self.modal_keys = Some(crate::ModalKeys { order });
    }

    /// A one-line text field: typing, paste, Backspace, Enter to confirm, Escape, Tab to the next.
    pub(super) fn field(
        &mut self,
        f: Field,
        placeholder: impl Into<SharedString>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.field_with_scale(f, placeholder, width, false, cx)
    }

    pub(super) fn scaled_field(
        &mut self,
        f: Field,
        placeholder: impl Into<SharedString>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.field_with_scale(f, placeholder, width, true, cx)
    }

    fn field_with_scale(
        &mut self,
        f: Field,
        placeholder: impl Into<SharedString>,
        width: f32,
        scaled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        self.servers.rendered_fields.push(f);
        let handle = self.focus_handle(f, cx);
        let focused = self.servers.focused == Some(f);
        let selected = focused && self.servers.selected == Some(f);
        let invalid = self.servers.invalid.is_some_and(|(g, _)| g == f);
        let scale = theme::ui_scale_current();
        let budget = if scaled {
            if f == Field::Command {
                line_edit::scaled_budget(
                    width,
                    scale,
                    7.5 * theme::CAPTION.px / theme::UI.px,
                    Some(visible_chars(width, 1.)),
                )
            } else {
                line_edit::scaled_budget(width, scale, 7.5, None)
            }
        } else {
            visible_chars(width, scale)
        };
        self.servers.text(f).show(budget);
        let field = div()
            .id(SharedString::from(format!("field-{f:?}")))
            .track_focus(&handle)
            .flex()
            .items_center()
            .w(px(width))
            .h(px(theme::field()))
            .px(px(if scaled { theme::chrome(12.) } else { 12. }))
            .overflow_hidden()
            .rounded(px(theme::RADIUS))
            .border_1()
            .border_color(if invalid {
                t.danger
            } else if focused {
                t.accent
            } else {
                t.rule
            })
            .bg(t.surface)
            .text_size(px(theme::step_px(theme::UI)))
            .cursor_text()
            .child(if scaled {
                line_edit::scaled_content(
                    self.servers.text(f),
                    &t,
                    focused,
                    selected,
                    f == Field::Token,
                    placeholder.into(),
                )
            } else {
                line_edit::content(
                    self.servers.text(f),
                    &t,
                    focused,
                    selected,
                    f == Field::Token,
                    placeholder.into(),
                )
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                // A click puts the caret in: the suggestion is no longer selected.
                if matches!(ev, ClickEvent::Mouse(_)) {
                    this.servers.selected = None;
                }
                if let Some(h) = this.servers.focus.get(&f) {
                    window.focus(h, cx);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key != "enter" && this.servers.invalid.is_some_and(|(g, _)| g == f)
                {
                    this.servers.invalid = None;
                }
                // A suggestion is selected: what's typed or pasted replaces it.
                let selected = this.servers.selected.take() == Some(f);
                if selected {
                    this.servers.text(f).select_all();
                }
                match line_edit::handle(this.servers.text(f), ev, cx) {
                    Key::Enter if matches!(f, Field::InstanceName | Field::InstanceGroup) => {
                        this.save_instance(cx)
                    }
                    Key::Enter => this.field_enter(f),
                    Key::Escape => {
                        this.servers.confirm_delete = false;
                        if this.servers.create.is_some() && !this.servers.creating {
                            this.servers.create = None;
                        }
                        this.instance_escape();
                        window.blur(cx);
                    }
                    // Tab and the rest go on to the window: Tab moves the focus.
                    Key::Pass => return,
                    _ => {}
                }
                cx.stop_propagation();
                cx.notify();
            }));
        line_edit::mouse(field, cx, move |this| this.servers.text(f))
    }

    /// Escape closes the Create dialog. Whether it did.
    pub(super) fn servers_escape(&mut self) -> bool {
        if self.page == Page::Servers && self.servers.confirm_delete {
            self.servers.confirm_delete = false;
            return true;
        }
        if self.page != Page::Servers || self.servers.create.is_none() || self.servers.creating {
            return false;
        }
        self.servers.create = None;
        self.servers.problem = None;
        true
    }

    fn field_enter(&mut self, f: Field) {
        match f {
            Field::Name | Field::Seed | Field::Players => self.create_server(),
            Field::Command => {
                let line = self.servers.text(Field::Command).take();
                let line = line.trim().trim_start_matches('/').to_string();
                if !line.is_empty() {
                    self.api_command(line);
                }
            }
            Field::AddPlayer => self.add_player(),
            Field::Motd => {
                let motd = self.servers.value(Field::Motd).trim().to_string();
                if motd.is_empty() {
                    self.servers.problem =
                        Some(Problem::plain("type the line players see under the name."));
                } else {
                    self.set_setting("server.motd", motd);
                }
            }
            Field::Port => self.save_port(),
            Field::Token => self.save_token(),
            Field::Email => self.invite_friend(),
            Field::InstanceName
            | Field::InstanceGroup
            | Field::InstanceMemory
            | Field::InstanceJavaHome
            | Field::InstanceJvmArgs
            | Field::InstanceSyncGroup
            | Field::InstanceVersion
            | Field::InstanceModsFilter
            | Field::ConsoleSearch
            | Field::DeleteServer => {}
            Field::PreLaunch | Field::Wrapper | Field::LaunchEnv | Field::PostExit => {
                self.save_launch()
            }
            Field::MemoryLimit => self.memory_enter(),
            Field::OfflineName => self.offline_name_enter(),
            Field::ServerName | Field::ServerAddress => self.add_server(),
        }
    }

    fn save_port(&mut self) {
        match self.servers.value(Field::Port).trim().parse::<u16>() {
            Ok(port) if port >= 1024 => self.set_setting("server.port", port.to_string()),
            _ => {
                self.servers.invalid = Some((
                    Field::Port,
                    "use a number from 1024 to 65535 (25565 is minecraft's own).",
                ))
            }
        }
    }

    fn add_player(&mut self) {
        let name = self.servers.value(Field::AddPlayer).trim().to_string();
        let valid = (3..=16).contains(&name.len())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            self.servers.invalid = Some((
                Field::AddPlayer,
                "a minecraft name has 3 to 16 letters, digits or underscores.",
            ));
            return;
        }
        self.servers.text(Field::AddPlayer).set(String::new());
        self.server_command(
            &format!("letting {name} in"),
            vec!["whitelist".into(), "add".into(), name],
        );
    }

    /// A known account's active face, else the UUID's vanilla default skin.
    /// Server data keeps dashed UUIDs; accounts store them normalized, so
    /// compare parsed UUIDs, never raw strings.
    pub(super) fn head(&mut self, uuid: &str, size: f32) -> Div {
        let account_skin = self
            .accounts
            .accounts
            .iter()
            .find(|a| heads::same_uuid(&a.uuid, uuid))
            .and_then(|a| a.skin.as_ref())
            .and_then(|(url, _)| horizon_launcher::skins::texture_url(url));
        let actual = account_skin
            .and_then(|url| self.mods_image(&url, 64))
            .and_then(|p| {
                let stamp = file_stamp(&p);
                decoded_face(&mut self.servers.decoded, &p, stamp, || {
                    match horizon_launcher::browser::images::read_capped(&p, 1 << 20) {
                        None => Loaded::Retry,
                        Some(bytes) => Loaded::Done(heads::face(&bytes)),
                    }
                })
            });
        let face = actual.or_else(|| {
            let resources = servers::game_files(&servers::runtime_root(), "26.3");
            default_face_cached(&mut self.servers.decoded, &resources, uuid)
        });
        // One nearest-baked image at the window scale: per-texel divs at fractional sizes
        // rounded into dark vertical seams between columns (Luke's corner-head report).
        let mut d = div()
            .flex_none()
            .size(px(size))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(self.theme.plate);
        if let Some(pixels) = face {
            d = d.child(
                gpui::img(head_image(
                    &mut self.servers.baked,
                    &pixels,
                    size,
                    self.scale,
                ))
                .w(px(size))
                .h(px(size)),
            );
        }
        d
    }

    /// A row's small button.
    fn small(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        let b = scaled_button(id, label, Kind::Ghost, &self.theme)
            .h(px(theme::chrome(28.)))
            .px(px(theme::chrome(10.)))
            .text_size(px(theme::step_px(theme::CAPTION)));
        if enabled {
            b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                action(this);
                cx.notify();
            }))
        } else {
            disabled(b)
        }
    }

    // ----- The page -------------------------------------------------------------------------

    pub(super) fn servers_page(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        if !self.servers.loaded {
            self.servers.list = servers::list();
            self.servers.loaded = true;
            if self.servers.open.is_none() && self.servers.list.len() == 1 {
                let dir = self.servers.list[0].dir.clone();
                self.open_server(dir);
            }
        }
        if let Some(dir) = self.servers.open.clone() {
            if self.servers.list.iter().any(|e| e.dir == dir) {
                return self.server_dashboard(&dir, cx);
            }
            self.servers.open = None;
        }
        let header = scaled_page_header(
            "servers",
            "host a world for your friends on this computer. create one, press start, and give them the address.",
            &t,
        );
        let actions = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(
                scaled_button("server-create", "create a server", Kind::Primary, &t).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.open_create(cx);
                        cx.notify();
                    }),
                ),
            )
            .child({
                let b = scaled_button("server-add", "add a server folder…", Kind::Ghost, &t);
                if self.servers.creating {
                    disabled(b)
                } else {
                    b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_server_folder(cx);
                        cx.notify();
                    }))
                }
            });
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(32.)))
            .child(header)
            .child(actions);
        if let Some(p) = self
            .servers
            .problem
            .clone()
            .filter(|_| self.servers.create.is_none())
        {
            page = page.child(self.problem_notice(p, cx));
        }
        if self.servers.list.is_empty() {
            return page
                .child(scaled_centered(
                    tr("no server yet. create one: it takes a few seconds, and with the defaults (tick the eula, press create) you get a friends-only survival world."),
                    &t,
                ))
;
        }
        let mut list = div().flex().flex_col().border_t_1().border_color(t.rule);
        for (i, e) in self.servers.list.clone().into_iter().enumerate() {
            let status = self
                .servers
                .statuses
                .get(&e.dir)
                .cloned()
                .unwrap_or_else(Status::stopped);
            let detail = if status.running() {
                format!(
                    "{} · {}",
                    phase_label(&status),
                    trf(
                        "{online} of {max} players",
                        &[
                            ("online", &status.players.len().to_string()),
                            ("max", &status.max_players.unwrap_or(0).to_string()),
                        ]
                    )
                )
            } else {
                format!("{} · {}", phase_label(&status), short(&e.dir))
            };
            let dir = e.dir.clone();
            list = list.child(index_row(
                i + 1,
                e.name.clone(),
                Some(detail.into_any_element()),
                Some(
                    scaled_button(
                        SharedString::from(format!("server-open-{i}")),
                        "open",
                        Kind::Secondary,
                        &t,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_server(dir.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
                ),
                &t,
            ));
        }
        // GoatTech is ad-free: no ad banner under the server list.
        page.child(list)
    }

    fn add_server_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("add".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = paths.await {
                if let Some(dir) = paths.pop() {
                    let _ = this.update(cx, |this, cx| {
                        this.add_existing(dir);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// A folder with a server.toml joins the list; a vanilla server folder is set up first (its
    /// server.properties becomes server.toml; its world, lists and EULA stay).
    fn add_existing(&mut self, dir: PathBuf) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "server".into());
        let tag = self.selected().cloned();
        let tx = self.servers.tx.clone();
        self.servers.creating = true;
        self.servers.problem = None;
        std::thread::spawn(move || {
            let result = (|| {
                if servers::program().is_none() {
                    let tag =
                        tag.ok_or_else(|| Problem::plain("install a horizon version first."))?;
                    servers::set_up(&tag).map_err(Problem::plain)?;
                }
                if !dir.join("server.toml").is_file() {
                    servers::run(&dir, &["init", "--yes"])?;
                }
                let entry = Entry { name, dir };
                servers::add(entry.clone()).map_err(Problem::plain)?;
                Ok(entry)
            })();
            let _ = tx.send(Event::Created(result));
        });
    }

    fn problem_notice(&self, p: Problem, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut n = scaled_notice(p.message.clone(), &t).items_center();
        if let Some(fix) = p.fix {
            let label = match &fix {
                Fix::UsePort(port) => format!("use port {port}"),
                Fix::Prepare => "prepare the game files".into(),
                Fix::AgreeEula => "i agree to the eula".into(),
                Fix::ShowLog => "open the logs".into(),
            };
            n = n.child(
                scaled_button("problem-fix", label, Kind::Secondary, &t)
                    .bg(t.plate)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.fix(fix.clone(), cx);
                        cx.notify();
                    })),
            );
        }
        n.child(
            scaled_button("problem-dismiss", "dismiss", Kind::Ghost, &t).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.servers.problem = None;
                    cx.notify();
                },
            )),
        )
    }

    fn server_dashboard(&mut self, dir: &Path, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let status = self.servers.status();
        let name = self
            .servers
            .list
            .iter()
            .find(|e| e.dir == dir)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let running = status.running();
        let busy = self.servers.busy.clone();
        let mut top = div().flex().flex_col().gap(px(theme::chrome(10.)));
        if self.servers.list.len() > 1 || self.servers.create.is_none() {
            top = top.child(
                div().flex().child(
                    micro(tr("← all servers"))
                        .id("servers-back")
                        .text_color(t.muted)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(t.ink))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.servers.open = None;
                            this.servers.polled = None;
                            this.servers.problem = None;
                            this.servers.note = None;
                            cx.notify();
                        })),
                ),
            );
        }
        let dot = match status.phase.as_str() {
            "running" if status.crashes > 0 => t.accent,
            "running" => t.success,
            "stopped" => t.muted,
            _ => t.accent,
        };
        top = top
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(10.)))
                    .child(div().size(px(theme::chrome(8.))).rounded_full().bg(dot))
                    .child(micro(phase_label(&status)).text_color(t.muted))
                    .when_some(status.uptime.filter(|_| running), |d, up| {
                        d.child(micro(format!("· up {}", uptime(up))).text_color(t.muted))
                    }),
            )
            .child(text(theme::DISPLAY).text_color(t.ink).child(name));
        if status.crashes > 0 {
            top = top.child(text(theme::CAPTION).text_color(t.muted).child(format!(
                    "the game crashed {} time{} and was restarted by itself{}.",
                    status.crashes,
                    if status.crashes == 1 { "" } else { "s" },
                    status
                        .last_crash
                        .as_ref()
                        .map(|c| format!(" (last: {c})"))
                        .unwrap_or_default()
                )));
        }

        // The big buttons.
        let big = |b: Stateful<Div>| {
            b.min_w(px(theme::chrome(132.)))
                .h(px(theme::control_large()))
                .px(px(theme::chrome(28.)))
                .text_size(px(theme::step_px(theme::UI)))
        };
        let idle = busy.is_none();
        let start = big(scaled_button(
            "server-start",
            if running { "stop" } else { "start" },
            if running {
                Kind::Secondary
            } else {
                Kind::Primary
            },
            &t,
        ));
        let start = if !idle {
            disabled(start)
        } else if running {
            start.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.server_command("stopping", vec!["stop".into()]);
                cx.notify();
            }))
        } else {
            start.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.start_server();
                cx.notify();
            }))
        };
        let restart = big(scaled_button(
            "server-restart",
            "restart",
            Kind::Secondary,
            &t,
        ));
        let restart = if idle && running {
            restart.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.servers.restart_needed.clear();
                this.server_command("restarting", vec!["restart".into()]);
                cx.notify();
            }))
        } else {
            disabled(restart)
        };
        let panel = scaled_button("server-panel", "open the web panel", Kind::Ghost, &t);
        let panel = if running {
            let d = dir.to_path_buf();
            panel.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                match servers::Api::open(&d).map(|a| a.panel_link()) {
                    Some(Ok(url)) => cx.open_url(&url),
                    Some(Err(e)) => this.servers.problem = Some(Problem::plain(e)),
                    None => {}
                }
                cx.notify();
            }))
        } else {
            disabled(panel)
        };
        let folder = dir.to_path_buf();
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(start)
            .child(restart)
            .child(panel)
            .child(
                scaled_button("server-folder", "open the folder", Kind::Ghost, &t)
                    .on_click(move |_, _, cx| cx.open_with_system(&folder)),
            );

        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(24.)))
            .child(top)
            .child(buttons);
        if let Some(label) = &busy {
            let last = self.servers.job_log.back().cloned().unwrap_or_default();
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(8.)))
                    .child(scaled_progress_bar(None, &t))
                    .child(
                        text(theme::CAPTION)
                            .text_color(t.muted)
                            .truncate()
                            .child(format!("{label}… {last}")),
                    ),
            );
        }
        if let Some(p) = self.servers.problem.clone() {
            page = page.child(self.problem_notice(p, cx));
        }
        if let Some(n) = self.servers.note.clone() {
            page = page.child(
                plate(&t)
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(12.)))
                    .p(px(theme::chrome(16.)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(theme::chrome(6.)))
                            .rounded_full()
                            .bg(t.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(theme::step_px(theme::UI)))
                            .text_color(t.ink)
                            .child(n),
                    ),
            );
        }
        if running && !self.servers.restart_needed.is_empty() {
            let names: Vec<String> = self
                .servers
                .restart_needed
                .iter()
                .map(|k| tr(setting_name(k)).to_string())
                .collect();
            page = page.child(
                plate(&t)
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(12.)))
                    .p(px(theme::chrome(16.)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(theme::chrome(6.)))
                            .rounded_full()
                            .bg(t.accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(theme::step_px(theme::UI)))
                            .text_color(t.ink)
                            .child(trf(
                                "saved. restart to apply: {settings}.",
                                &[("settings", &names.join(", "))],
                            )),
                    )
                    .child({
                        let b = scaled_button("restart-apply", "restart now", Kind::Secondary, &t)
                            .bg(t.plate);
                        if idle {
                            b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.servers.restart_needed.clear();
                                this.server_command("restarting", vec!["restart".into()]);
                                cx.notify();
                            }))
                        } else {
                            disabled(b)
                        }
                    }),
            );
        }
        page = page.child(self.stats(&status));
        let this = cx.entity().downgrade();
        page = page.child(div().flex().child(segments(
            "server-tabs",
            &TABS,
            self.servers.tab,
            &t,
            move |tab, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.servers.tab = tab;
                    this.servers.confirm_restore = None;
                    cx.notify();
                });
            },
        )));
        let body = match self.servers.tab {
            Tab::Overview => self.overview_tab(&status, cx),
            Tab::Players => self.players_tab(dir, &status, cx),
            Tab::Settings => self.settings_tab(&status, cx),
            Tab::Backups => self.backups_tab(&status, cx),
        };
        page.child(body)
    }

    fn stats(&self, status: &Status) -> Div {
        let t = self.theme;
        let tile = |value: String, label: &'static str| {
            plate(&t)
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(theme::chrome(4.)))
                .p(px(theme::chrome(16.)))
                .child(text(theme::TITLE).text_color(t.ink).child(value))
                .child(micro(tr(label)).text_color(t.muted))
        };
        let dash = || "–".to_string();
        let on = status.running();
        div()
            .flex()
            .gap(px(theme::chrome(12.)))
            .child(tile(
                if on {
                    format!(
                        "{} / {}",
                        status.players.len(),
                        status.max_players.unwrap_or(0)
                    )
                } else {
                    dash()
                },
                "players online",
            ))
            .child(tile(
                status
                    .tps
                    .filter(|_| on)
                    .map_or_else(dash, |v| format!("{v:.1}")),
                "tps · 20 is full speed",
            ))
            .child(tile(
                status
                    .mspt
                    .filter(|_| on)
                    .map_or_else(dash, |v| format!("{v:.1} ms")),
                "mspt · tick time",
            ))
            .child(tile(
                status
                    .ram_bytes
                    .filter(|_| on)
                    .map_or_else(dash, |b| format!("{:.2} gb", b as f64 / 1e9)),
                "ram",
            ))
    }

    fn overview_tab(&mut self, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let port = self
            .servers
            .setting("server", "port")
            .and_then(Value::as_u64)
            .unwrap_or(25565);
        let lan = servers::lan_address();
        let address = match lan {
            Some(ip) if port == 25565 => ip.to_string(),
            Some(ip) => format!("{ip}:{port}"),
            None => format!("localhost:{port}"),
        };
        let copied = self
            .servers
            .copied
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        let copy_text = address.clone();
        let address_plate = plate(&t)
            .flex()
            .flex_col()
            .gap(px(theme::chrome(10.)))
            .p(px(theme::chrome(20.)))
            .child(micro(tr("address on this network")).text_color(t.muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(12.)))
                    .child(
                        text(theme::TITLE)
                            .font_family(theme::MONO)
                            .text_color(t.ink)
                            .child(address),
                    )
                    .child(
                        scaled_button(
                            "address-copy",
                            if copied { "copied" } else { "copy" },
                            Kind::Secondary,
                            &t,
                        )
                        .bg(t.plate)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            copy_to_clipboard(cx, gpui::ClipboardItem::new_string(
                                copy_text.clone(),
                            ));
                            this.servers.copied = Some(Instant::now());
                            cx.notify();
                        })),
                    ),
            )
            .child(text(theme::CAPTION).text_color(t.ink_soft).child(tr(
                "friends on the same wi-fi: multiplayer, add server, then paste this address.",
            )))
            .child(text(theme::CAPTION).text_color(t.muted).child(trf(
                "friends elsewhere can't reach it as it is: use tailscale (free, nothing to change on your router, only people you invite), or forward tcp port {port} on your router to this computer.",
                &[("port", &port.to_string())],
            )));
        let mut tab = div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(20.)))
            .child(address_plate);
        if !status.players.is_empty() {
            let mut row = div().flex().flex_wrap().gap(px(theme::chrome(16.)));
            for p in status.players.clone() {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::chrome(8.)))
                        .child(self.head(&p.uuid, 20.))
                        .child(text(theme::UI).text_color(t.ink).child(p.name.clone())),
                );
            }
            tab = tab.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .child(micro(tr("online now")).text_color(t.muted))
                    .child(row),
            );
        }
        tab.child(self.internet_panel(port as u16, cx))
            .child(self.server_console(status.running(), cx))
    }

    fn server_console(&mut self, running: bool, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let lines: Vec<Div> = self
            .servers
            .log
            .iter()
            .map(|l| {
                div()
                    .when(l.starts_with("> "), |d| d.text_color(t.accent))
                    .child(l.clone())
            })
            .collect();
        let empty = self.servers.log.is_empty();
        let log = div()
            .id("server-console")
            .h(px(theme::chrome(240.)))
            .px(px(theme::chrome(20.)))
            .py(px(theme::chrome(12.)))
            .overflow_y_scroll()
            .font_family(theme::MONO)
            .text_size(px(theme::step_px(theme::CAPTION)))
            .line_height(px(theme::chrome(19.)))
            .text_color(t.ink_soft)
            .when(empty, |d| {
                d.child(div().text_color(t.muted).child(if running {
                    tr("waiting for the server's log…")
                } else {
                    tr("the server's log shows here while it runs.")
                }))
            })
            .children(lines);
        let log = self.servers.console_scroll.wrap(log, &t);
        let input = if running {
            self.scaled_field(
                Field::Command,
                tr("type a command: say hello, time set day, gamemode creative alex…"),
                520.,
                cx,
            )
            .flex_1()
            .border_0()
            .bg(t.plate_soft)
            .font_family(theme::MONO)
            .text_size(px(theme::step_px(theme::CAPTION)))
            .into_any_element()
        } else {
            div()
                .px(px(theme::chrome(12.)))
                .h(px(theme::field()))
                .flex()
                .items_center()
                .text_size(px(theme::step_px(theme::CAPTION)))
                .text_color(t.muted)
                .child(tr("start the server to type commands"))
                .into_any_element()
        };
        plate(&t)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(theme::chrome(40.)))
                    .px(px(theme::chrome(20.)))
                    .border_b_1()
                    .border_color(t.rule)
                    .child(micro(tr("console")).text_color(t.muted)),
            )
            .child(log)
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(theme::chrome(8.)))
                    .py(px(theme::chrome(4.)))
                    .border_t_1()
                    .border_color(t.rule)
                    .child(
                        div()
                            .text_color(t.accent)
                            .ml(px(theme::chrome(12.)))
                            .child("›"),
                    )
                    .child(input),
            )
    }

    fn players_tab(&mut self, dir: &Path, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let running = status.running();
        let idle = self.servers.busy.is_none();
        let ops = servers::names(dir, "ops.json");
        let whitelist = servers::entries(dir, "whitelist.json");
        let banned = servers::names(dir, "banned-players.json");
        let is_op = |n: &str| ops.iter().any(|o| o.eq_ignore_ascii_case(n));
        let mut tab = div().flex().flex_col().gap(px(theme::chrome(28.)));

        // Online now.
        let mut online = div().flex().flex_col().border_t_1().border_color(t.rule);
        for (i, p) in status.players.clone().into_iter().enumerate() {
            let op = is_op(&p.name);
            let (n1, n2, n3) = (p.name.clone(), p.name.clone(), p.name.clone());
            let actions = div()
                .flex()
                .gap(px(theme::chrome(2.)))
                .child(self.small(
                    SharedString::from(format!("online-op-{i}")),
                    if op {
                        "remove operator"
                    } else {
                        "make operator"
                    },
                    idle,
                    cx,
                    move |this| {
                        let verb = if op { "deop" } else { "op" };
                        this.server_command("changing operators", vec![verb.into(), n1.clone()]);
                    },
                ))
                .child(self.small(
                    SharedString::from(format!("online-kick-{i}")),
                    "kick",
                    running,
                    cx,
                    move |this| this.api_command(format!("kick {n2}")),
                ))
                .child(self.small(
                    SharedString::from(format!("online-ban-{i}")),
                    "ban",
                    running,
                    cx,
                    move |this| this.api_command(format!("ban {n3}")),
                ));
            let ping = p
                .ping
                .map(|ms| trf("{ms} ms ping", &[("ms", &ms.to_string())]));
            let about = match (op, ping) {
                (true, Some(ping)) => Some(trf("operator · {ping}", &[("ping", &ping)])),
                (true, None) => Some(tr("operator").to_string()),
                (false, ping) => ping,
            };
            online = online.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(14.)))
                    .min_h(px(theme::row()))
                    .py(px(theme::chrome(8.)))
                    .border_b_1()
                    .border_color(t.rule)
                    .child(self.head(&p.uuid, 24.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(text(theme::UI).text_color(t.ink).child(p.name.clone()))
                            .children(
                                about.map(|a| text(theme::CAPTION).text_color(t.muted).child(a)),
                            ),
                    )
                    .child(actions),
            );
        }
        tab = tab.child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(10.)))
                .child(text(theme::HEADING).text_color(t.ink).child(trf(
                    "online now ({count})",
                    &[("count", &status.players.len().to_string())],
                )))
                .child(if status.players.is_empty() {
                    text(theme::UI)
                        .text_color(t.muted)
                        .child(if running {
                            tr("nobody is playing right now.")
                        } else {
                            tr("the server is stopped.")
                        })
                        .into_any_element()
                } else {
                    online.into_any_element()
                }),
        );

        // Who may join.
        let friends_only = self
            .servers
            .setting("server", "whitelist")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let toggle = scaled_switch("friends-only", friends_only, &t).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.set_setting("server.whitelist", (!friends_only).to_string());
                cx.notify();
            },
        ));
        let add = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(self.scaled_field(Field::AddPlayer, tr("a player's name"), 240., cx))
            .child({
                let b = scaled_button("player-add", "let in", Kind::Secondary, &t);
                if idle {
                    b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_player();
                        cx.notify();
                    }))
                } else {
                    disabled(b)
                }
            });
        let mut people: Vec<(String, String)> = whitelist.clone();
        for op in &ops {
            if !people.iter().any(|(n, _)| n.eq_ignore_ascii_case(op)) {
                people.push((op.clone(), String::new()));
            }
        }
        let mut allowed = div().flex().flex_col().border_t_1().border_color(t.rule);
        for (i, (name, uuid)) in people.into_iter().enumerate() {
            let op = is_op(&name);
            let listed = whitelist.iter().any(|(n, _)| n == &name);
            let (n1, n2) = (name.clone(), name.clone());
            let mut actions = div().flex().gap(px(theme::chrome(2.))).child(self.small(
                SharedString::from(format!("allowed-op-{i}")),
                if op {
                    "remove operator"
                } else {
                    "make operator"
                },
                idle,
                cx,
                move |this| {
                    let verb = if op { "deop" } else { "op" };
                    this.server_command("changing operators", vec![verb.into(), n1.clone()]);
                },
            ));
            if listed {
                actions = actions.child(self.small(
                    SharedString::from(format!("allowed-remove-{i}")),
                    "remove",
                    idle,
                    cx,
                    move |this| {
                        this.server_command(
                            "updating the list",
                            vec!["whitelist".into(), "remove".into(), n2.clone()],
                        );
                    },
                ));
            }
            let head = if uuid.is_empty() {
                div().size(px(24.)).flex_none()
            } else {
                self.head(&uuid, 24.)
            };
            let about = match (op, listed) {
                (true, true) => Some(tr("operator: can run every command")),
                (true, false) => Some(tr("operator (not on the list: can join anyway)")),
                _ => None,
            };
            allowed = allowed.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::chrome(14.)))
                    .min_h(px(theme::row()))
                    .py(px(theme::chrome(8.)))
                    .border_b_1()
                    .border_color(t.rule)
                    .child(head)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(text(theme::UI).text_color(t.ink).child(name.clone()))
                            .when_some(about, |d, a| {
                                d.child(text(theme::CAPTION).text_color(t.muted).child(a))
                            }),
                    )
                    .child(actions),
            );
        }
        tab = tab.child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(14.)))
                .child(
                    text(theme::HEADING)
                        .text_color(t.ink)
                        .child(tr("who may join")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::chrome(14.)))
                        .child(toggle)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(text(theme::UI).text_color(t.ink).child(tr("friends only")))
                                .child(text(theme::CAPTION).text_color(t.muted).child(
                                    if friends_only {
                                        tr("on: only the players below can join.")
                                    } else {
                                        tr("off: anyone who has the address can join.")
                                    },
                                )),
                        ),
                )
                .child(add)
                .children(self.servers.invalid.and_then(|(f, e)| {
                    (f == Field::AddPlayer)
                        .then(|| text(theme::CAPTION).text_color(t.danger).child(tr(e)))
                }))
                .child(allowed),
        );

        // Banned.
        if !banned.is_empty() {
            let mut list = div().flex().flex_col().border_t_1().border_color(t.rule);
            for (i, name) in banned.into_iter().enumerate() {
                let n = name.clone();
                list = list.child(index_row(
                    i + 1,
                    name,
                    None,
                    Some(
                        self.small(
                            SharedString::from(format!("unban-{i}")),
                            "unban",
                            running,
                            cx,
                            move |this| this.api_command(format!("pardon {n}")),
                        )
                        .into_any_element(),
                    ),
                    &t,
                ));
            }
            tab = tab.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .child(text(theme::HEADING).text_color(t.ink).child(tr("banned")))
                    .when(!running, |d| {
                        d.child(
                            text(theme::CAPTION)
                                .text_color(t.muted)
                                .child(tr("start the server to unban someone.")),
                        )
                    })
                    .child(list),
            );
        }
        tab
    }

    /// A row of the settings form: a name, one line on it, and its control.
    fn setting_row(&self, name: &str, about: String, control: AnyElement) -> Div {
        self.setting_row_checked(name, about, None, control)
    }

    /// A setting row whose text gives way to `error` when the value was refused.
    fn setting_row_checked(
        &self,
        name: &str,
        about: String,
        error: Option<&'static str>,
        control: AnyElement,
    ) -> Div {
        let t = self.theme;
        div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(16.)))
            .min_h(px(theme::row()))
            .py(px(theme::chrome(12.)))
            .border_b_1()
            .border_color(t.rule)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::chrome(2.)))
                    .child(text(theme::UI).text_color(t.ink).child(name.to_string()))
                    .child(match error {
                        Some(e) => text(theme::CAPTION).text_color(t.danger).child(tr(e)),
                        None => text(theme::CAPTION).text_color(t.muted).child(about),
                    }),
            )
            .child(control)
    }

    /// − value + for a number setting within `range`.
    fn stepper(
        &self,
        key: &'static str,
        range: std::ops::RangeInclusive<i64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (section, field) = key.split_once('.').unwrap_or_default();
        let value: i64 = self.servers.shown(section, field).parse().unwrap_or(0);
        let make = |id: &'static str, label: &'static str, to: i64, cx: &mut Context<Self>| {
            let b = scaled_button(
                SharedString::from(format!("{key}-{id}")),
                label,
                Kind::Secondary,
                &t,
            )
            .w(px(theme::chrome(36.)))
            .px(px(theme::chrome(0.)));
            if range.contains(&to) && to != value {
                b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_setting(key, to.to_string());
                    cx.notify();
                }))
            } else {
                disabled(b)
            }
        };
        div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(make("less", "−", value - 1, cx))
            .child(
                text(theme::UI)
                    .w(px(theme::chrome(44.)))
                    .flex()
                    .justify_center()
                    .text_color(t.ink)
                    .child(value.to_string()),
            )
            .child(make("more", "+", value + 1, cx))
            .into_any_element()
    }

    fn choice(
        &self,
        id: &'static str,
        key: &'static str,
        options: &[(&'static str, &'static str)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (section, field) = key.split_once('.').unwrap_or_default();
        let current = self.servers.shown(section, field);
        let current: &'static str = options
            .iter()
            .find(|(v, _)| *v == current)
            .map_or("", |(v, _)| v);
        let this = cx.entity().downgrade();
        segments(id, options, current, &self.theme, move |value, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.set_setting(key, value.to_string());
                cx.notify();
            });
        })
        .into_any_element()
    }

    fn settings_tab(&mut self, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let running = status.running();
        if self.servers.config.is_none() {
            return div().child(scaled_centered(
                if self.older_horizon() {
                    tr(
                        "this server's horizon is too old to show its settings here. update it on the backups tab, then they appear.",
                    )
                } else {
                    tr("reading the settings…")
                },
                &t,
            ));
        }
        if self.servers.focused != Some(Field::Motd)
            && !self.servers.texts.contains_key(&Field::Motd)
        {
            let motd = self.servers.shown("server", "motd");
            self.servers.text(Field::Motd).set(motd);
        }
        if self.servers.focused != Some(Field::Port)
            && !self.servers.texts.contains_key(&Field::Port)
        {
            let port = self.servers.shown("server", "port");
            self.servers.text(Field::Port).set(port);
        }
        let save = |id: &'static str, f: Field, cx: &mut Context<Self>| {
            scaled_button(id, "save", Kind::Secondary, &t).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.field_enter(f);
                    cx.notify();
                },
            ))
        };
        let motd = div()
            .flex()
            .gap(px(theme::chrome(8.)))
            .child(self.scaled_field(Field::Motd, tr("a minecraft server"), 260., cx))
            .child(save("motd-save", Field::Motd, cx))
            .into_any_element();
        let port = div()
            .flex()
            .gap(px(theme::chrome(8.)))
            .child(self.scaled_field(Field::Port, "25565", 100., cx))
            .child(save("port-save", Field::Port, cx))
            .into_any_element();
        let pvp = match (running, self.servers.pvp) {
            (true, Some(on)) => scaled_switch("pvp", on, &t)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.servers.pvp = Some(!on);
                    this.api_command(format!("gamerule pvp {}", !on));
                    cx.notify();
                }))
                .into_any_element(),
            _ => disabled(scaled_switch("pvp", true, &t)).into_any_element(),
        };
        let accounts = self
            .servers
            .setting("server", "online_mode")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let accounts_switch = scaled_switch("online-mode", accounts, &t)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_setting("server.online_mode", (!accounts).to_string());
                cx.notify();
            }))
            .into_any_element();
        let live = if running {
            tr("applies at once.")
        } else {
            tr("used from the next start.")
        };
        let later = if running {
            tr("saved now, used after a restart.")
        } else {
            tr("used from the next start.")
        };
        let form = div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.rule)
            .child(self.setting_row(
                "message in the server list",
                format!(
                    "{} {later}",
                    tr("what players see under the server's name (the motd).")
                ),
                motd,
            ))
            .child(self.setting_row(
                "game mode",
                format!("{} {live}", tr("for players who join for the first time.")),
                self.choice("set-mode", "world.game_mode", &MODES, cx),
            ))
            .child(self.setting_row(
                "difficulty",
                live.into(),
                self.choice("set-difficulty", "world.difficulty", &DIFFICULTIES, cx),
            ))
            .child(self.setting_row(
                "players can hurt each other (pvp)",
                if running {
                    tr("a rule of the world. applies at once.").into()
                } else {
                    tr("a rule of the world: start the server to change it.").into()
                },
                pvp,
            ))
            .child(self.setting_row(
                "most players at once",
                format!("{} {later}", tr("operators can always join.")),
                self.stepper("server.max_players", 1..=100, cx),
            ))
            .child(self.setting_row(
                "view distance",
                format!(
                    "{} {later}",
                    tr("how far players see, in chunks (2 to 32). lower is lighter.")
                ),
                self.stepper("server.view_distance", 2..=32, cx),
            ))
            .child(self.setting_row(
                "simulation distance",
                format!(
                    "{} {later}",
                    tr("how far from players crops grow and mobs move, in chunks.")
                ),
                self.stepper("server.simulation_distance", 2..=32, cx),
            ))
            .child(
                self.setting_row_checked(
                    "port",
                    format!(
                        "{} {later}",
                        tr("1024 to 65535. friends type it after the address unless it's 25565.")
                    ),
                    self.servers
                        .invalid
                        .and_then(|(f, e)| (f == Field::Port).then_some(e)),
                    port,
                ),
            )
            .child(self.setting_row(
                "check minecraft accounts",
                if accounts {
                    format!(
                        "{} {later}",
                        tr("on: players must own minecraft and sign in with microsoft.")
                    )
                } else {
                    format!(
                        "{} {later}",
                        tr("off: anyone can play under any name, so keep friends only on.")
                    )
                },
                accounts_switch,
            ))
            .child(self.background_row(cx))
            .child(self.delete_server_section(status, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(12.)))
            .child(text(theme::CAPTION).text_color(t.muted).child(tr(
                "changes save as you make them. those the game can't take while it runs wait for a restart, and the page says so.",
            )))
            .child(form)
    }

    fn delete_server_section(&mut self, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let name = self
            .servers
            .list
            .iter()
            .find(|entry| Some(&entry.dir) == self.servers.open.as_ref())
            .map(|entry| entry.name.clone())
            .unwrap_or_default();
        let ready = !status.running()
            && self.servers.busy.is_none()
            && !self.servers.applying
            && self.servers.queued.is_empty()
            && self.servers.service == Some(false);
        let hint = if status.running() {
            Some(tr("stop the server before deleting it."))
        } else if self.servers.service == Some(true) {
            Some(tr("turn off running in the background before deleting it."))
        } else if !ready {
            Some(tr("wait for the current operation to finish."))
        } else {
            None
        };
        let mut controls = div()
            .flex()
            .flex_col()
            .items_end()
            .flex_none()
            .w(px(theme::chrome(260.)))
            .gap(px(theme::chrome(12.)));
        if self.servers.confirm_delete {
            let matches = self.servers.value(Field::DeleteServer) == name && !name.is_empty();
            let field = self.scaled_field(Field::DeleteServer, tr("server name"), 225., cx);
            let confirm = scaled_button(
                "server-delete-confirm",
                "move to trash",
                Kind::Secondary,
                &t,
            )
            .text_color(t.danger);
            let confirm = if ready && matches {
                confirm.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(dir) = this.servers.open.clone() {
                        this.servers.busy = Some("moving server to trash".into());
                        let tx = this.servers.tx.clone();
                        std::thread::spawn(move || {
                            let result = servers::delete(&dir);
                            let _ = tx.send(Event::Deleted { dir, result });
                        });
                    }
                    cx.notify();
                }))
            } else {
                disabled(confirm)
            };
            let line = tr("type {name} to confirm.");
            let (before, after) = line.split_once("{name}").unwrap_or((line, ""));
            let confirm_text = format!("{before}{name}{after}");
            let lit = before.len()..before.len() + name.len();
            controls = controls
                .child(field)
                .child(text(theme::CAPTION).text_color(t.muted).child(
                    gpui::StyledText::new(confirm_text).with_highlights([(
                        lit,
                        gpui::HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    )]),
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(theme::chrome(8.)))
                        .child(
                            scaled_button("server-delete-cancel", "cancel", Kind::Ghost, &t)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.servers.confirm_delete = false;
                                    cx.notify();
                                })),
                        )
                        .child(confirm),
                );
        } else {
            let delete = scaled_button("server-delete", "delete server…", Kind::Secondary, &t)
                .text_color(t.danger);
            let delete = if ready {
                delete.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.servers.confirm_delete = true;
                    this.servers.text(Field::DeleteServer).set(String::new());
                    this.focus_handle(Field::DeleteServer, cx);
                    this.servers.focus_soon = Some(Field::DeleteServer);
                    cx.notify();
                }))
            } else {
                disabled(delete)
            };
            controls = controls.child(delete);
        }
        if let Some(hint) = hint {
            controls = controls.child(
                text(theme::CAPTION)
                    .text_color(t.muted)
                    .w(px(theme::chrome(260.)))
                    .text_align(gpui::TextAlign::Right)
                    .child(hint),
            );
        }
        self.setting_row(
            "delete server",
            tr("remove this server from horizon and move its worlds, settings and backups to the trash.").into(),
            controls.into_any_element(),
        )
        .items_start()
    }

    fn background_row(&mut self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let on = self.servers.service.unwrap_or(false);
        let idle = self.servers.busy.is_none() && self.servers.service.is_some();
        let toggle = scaled_switch("background", on, &t);
        let toggle = if idle {
            toggle.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.server_command(
                    if on {
                        "turning off running in the background"
                    } else {
                        "setting it to run in the background"
                    },
                    vec![
                        "service".into(),
                        if on { "uninstall" } else { "install" }.into(),
                    ],
                );
                cx.notify();
            }))
        } else {
            disabled(toggle)
        };
        self.setting_row(
            "run in the background and at login",
            if on {
                tr(
                    "on: starts when you log in to this computer, keeps running when the launcher closes, and comes back by itself if the computer restarts.",
                )
                .into()
            } else {
                tr("off: the server stops when you close the launcher.").into()
            },
            toggle.into_any_element(),
        )
    }

    fn updates_section(&mut self, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let idle = self.servers.busy.is_none();
        let check = self.servers.update.clone();
        let release = status
            .release
            .clone()
            .or_else(|| {
                check
                    .as_ref()
                    .and_then(|u| u["installed"].as_str().map(str::to_string))
            })
            .or_else(servers::runtime_release)
            .unwrap_or_else(|| "?".into());
        let available = status.update_available.clone().or_else(|| {
            check
                .as_ref()
                .filter(|u| u["available"] == true)
                .and_then(|u| u["newest"].as_str().map(str::to_string))
        });
        let about = match (&available, &check, &status.update_last) {
            (Some(tag), _, _) => trf(
                "update available: horizon {tag} (this server runs {release}). updating backs up the world first, and goes back by itself if the new version doesn't start.",
                &[("tag", tag), ("release", &release)],
            ),
            (None, Some(_), _) => trf("up to date: horizon {release}.", &[("release", &release)]),
            (None, None, Some((last, _))) => format!("horizon {release}. {last}"),
            (None, None, None) => format!("horizon {release}."),
        };
        let control = match available {
            Some(tag) => {
                let b = scaled_button("update-now", "update now", Kind::Primary, &t);
                if idle {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.servers.update = None;
                        if let Some(dir) = this.servers.open.clone() {
                            let done = format!(
                                "updated to horizon {tag}. the world was backed up first (backups)."
                            );
                            this.server_job(format!("updating to {tag}"), move |log| {
                                servers::run_streamed(&dir, &["update"], log).map(|_| done)
                            });
                        }
                        cx.notify();
                    }))
                } else {
                    disabled(b)
                }
            }
            None if self.servers.checking => disabled(scaled_button(
                "update-check",
                "checking…",
                Kind::Secondary,
                &t,
            )),
            None if !idle => disabled(scaled_button(
                "update-check",
                "check for updates",
                Kind::Secondary,
                &t,
            )),
            None => scaled_button("update-check", "check for updates", Kind::Secondary, &t)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(dir) = this.servers.open.clone() {
                        this.servers.checking = true;
                        let tx = this.servers.tx.clone();
                        std::thread::spawn(move || {
                            let result = servers::run(&dir, &["update", "--check", "--json"])
                                .and_then(|out| {
                                    serde_json::from_str(out.trim())
                                        .map_err(|e| Problem::plain(e.to_string()))
                                });
                            let _ = tx.send(Event::UpdateCheck(result));
                        });
                    }
                    cx.notify();
                })),
        };
        let mut rows = div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.rule)
            .child(self.setting_row("this server's horizon", about, control.into_any_element()));
        if self.servers.setting("updates", "keep").is_some() {
            rows = rows.child(self.setting_row(
                "older versions kept",
                tr("downloaded versions kept besides the one in use and the one an update can go back to.")
                    .into(),
                self.stepper("updates.keep", 0..=5, cx),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(theme::chrome(10.)))
            .child(text(theme::HEADING).text_color(t.ink).child(tr("updates")))
            .child(rows)
    }

    /// The server's details came back without its settings: its horizon-server predates
    /// `config` (and `backups --json`).
    fn older_horizon(&self) -> bool {
        self.servers.service.is_some() && self.servers.config.is_none()
    }

    fn backups_tab(&mut self, status: &Status, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let idle = self.servers.busy.is_none();
        let every = self.servers.shown("backups", "every");
        let auto = !every.is_empty() && every != "0";
        let keep = self.servers.shown("backups", "keep");
        let now = {
            let b = scaled_button("backup-now", "back up now", Kind::Primary, &t);
            if idle {
                b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.server_command("backing up", vec!["backup".into()]);
                    cx.notify();
                }))
            } else {
                disabled(b)
            }
        };
        let toggle = scaled_switch("auto-backup", auto, &t).on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.set_setting("backups.every", if auto { "0".into() } else { "6h".into() });
                cx.notify();
            },
        ));
        let mut list = div().flex().flex_col().border_t_1().border_color(t.rule);
        for (i, b) in self.servers.backups.clone().into_iter().enumerate() {
            let (when, kind) = backup_label(&b);
            let confirming = self.servers.confirm_restore.as_deref() == Some(b.name.as_str());
            let name = b.name.clone();
            let restored = format!(
                "the world is back as it was on {when}. the one it replaced is in the backups folder."
            );
            let restore = scaled_button(
                SharedString::from(format!("restore-{i}")),
                if confirming {
                    "replace the world"
                } else {
                    "restore"
                },
                if confirming {
                    Kind::Primary
                } else {
                    Kind::Ghost
                },
                &t,
            );
            let restore = if idle {
                restore.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.servers.confirm_restore.as_ref() == Some(&name) {
                        this.servers.confirm_restore = None;
                        if let Some(dir) = this.servers.open.clone() {
                            let (name, restored) = (name.clone(), restored.clone());
                            this.server_job("restoring", move |log| {
                                servers::run_streamed(&dir, &["restore", &name, "--yes"], log)
                                    .map(|_| restored)
                            });
                        }
                    } else {
                        this.servers.confirm_restore = Some(name.clone());
                    }
                    cx.notify();
                }))
            } else {
                disabled(restore)
            };
            let mut right = div().flex().items_center().gap(px(theme::chrome(8.)));
            if confirming {
                right = right.child(
                    scaled_button("restore-cancel", "cancel", Kind::Ghost, &t).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.servers.confirm_restore = None;
                            cx.notify();
                        }),
                    ),
                );
            }
            right = right.child(restore);
            let detail = if kind.is_empty() {
                bytes(b.bytes)
            } else {
                format!("{kind} · {}", bytes(b.bytes))
            };
            list = list.child(index_row(
                i + 1,
                when,
                Some(detail.into_any_element()),
                Some(right.into_any_element()),
                &t,
            ));
        }
        let mut tab = div().flex().flex_col().gap(px(theme::chrome(20.))).child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::chrome(16.)))
                .child(now)
                .child(
                    text(theme::CAPTION)
                        .text_color(t.muted)
                        .child(if status.running() {
                            tr("players stay online: the world is saved, then zipped.")
                        } else {
                            tr("zips the world and the server's settings into its backups folder.")
                        }),
                ),
        );
        if self.older_horizon() {
            return tab
                .child(text(theme::UI).text_color(t.muted).child(tr(
                    "this server's horizon is too old to list its backups here: they're in its backups folder. update it below.",
                )))
                .child(self.updates_section(status, cx));
        }
        tab = tab.child(
            div()
                .flex()
                .items_center()
                .gap(px(theme::chrome(14.)))
                .child(toggle)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            text(theme::UI)
                                .text_color(t.ink)
                                .child(tr("back up automatically")),
                        )
                        .child(text(theme::CAPTION).text_color(t.muted).child(if auto {
                            trf(
                                "on: every {every} while the server runs, keeping the last {keep}. backups you make yourself are never deleted.",
                                &[("every", &every), ("keep", &keep)],
                            )
                        } else {
                            tr("off: only the backups you make.").to_string()
                        })),
                ),
        );
        if self.servers.confirm_restore.is_some() {
            tab = tab.child(scaled_notice(
                tr(
                    "restoring replaces the world with this backup. the world as it is now isn't deleted: it's moved into the backups folder. a running server stops and starts again with the restored world.",
                )
                .into(),
                &t,
            ));
        }
        tab = if self.servers.backups.is_empty() {
            tab.child(
                text(theme::UI)
                    .text_color(t.muted)
                    .child(tr("no backup yet.")),
            )
        } else {
            tab.child(list)
        };
        tab.child(self.updates_section(status, cx))
    }

    // ----- The Create dialog ----------------------------------------------------------------

    pub(super) fn create_dialog(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let t = self.theme;
        self.servers.rendered_fields.clear();
        let c = self.servers.create.as_ref()?;
        let (new_world, copy, worlds) = (c.new_world, c.copy.clone(), c.worlds.clone());
        let (mode, difficulty, max_players) = (c.mode, c.difficulty, c.max_players);
        let (friends_only, eula, eula_missing) = (c.friends_only, c.eula, c.eula_missing);
        let creating = self.servers.creating;
        let row = |label: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(8.)))
                .child(micro(label).text_color(t.muted))
                .child(control)
        };
        let weak = cx.entity().downgrade();
        let pick = move |f: fn(&mut Create, &'static str)| {
            let weak = weak.clone();
            move |value: &'static str, _: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(c) = &mut this.servers.create {
                        f(c, value);
                    }
                    cx.notify();
                });
            }
        };
        let world_kind = segments(
            "create-world",
            &[("new", "new world"), ("copy", "copy one of my worlds")],
            if new_world { "new" } else { "copy" },
            &t,
            pick(|c, v| c.new_world = v == "new"),
        );
        let world_detail = if new_world {
            self.scaled_field(
                Field::Seed,
                tr("seed (optional: leave empty for a random world)"),
                400.,
                cx,
            )
            .into_any_element()
        } else if worlds.is_empty() {
            text(theme::CAPTION)
                .text_color(t.muted)
                .child("you have no single-player world yet: play one first, or choose new world.")
                .into_any_element()
        } else {
            let mut list = div().flex().flex_col().gap(px(theme::chrome(2.)));
            for (i, (name, path)) in worlds.into_iter().take(8).enumerate() {
                let chosen = copy.as_ref() == Some(&path);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("create-copy-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(theme::chrome(10.)))
                        .h(px(theme::chrome(32.)))
                        .px(px(theme::chrome(10.)))
                        .rounded(px(theme::RADIUS))
                        .cursor_pointer()
                        .when(chosen, |d| d.bg(t.plate_soft))
                        .hover(move |s| s.bg(t.plate_soft))
                        .child(
                            div()
                                .size(px(theme::chrome(12.)))
                                .rounded_full()
                                .border_1()
                                .border_color(if chosen { t.accent } else { t.muted })
                                .when(chosen, |d| d.bg(t.accent)),
                        )
                        .child(text(theme::UI).text_color(t.ink).child(name))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.servers.create {
                                c.copy = Some(path.clone());
                            }
                            cx.notify();
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(theme::chrome(6.)))
                .child(list)
                .child(
                    text(theme::CAPTION)
                        .text_color(t.muted)
                        .child("the server gets a copy: your single-player world stays as it is."),
                )
                .into_any_element()
        };
        let modes = segments("create-mode", &MODES, mode, &t, pick(|c, v| c.mode = v));
        let difficulties = segments(
            "create-difficulty",
            &DIFFICULTIES,
            difficulty,
            &t,
            pick(|c, v| c.difficulty = v),
        );
        let who = segments(
            "create-who",
            &[
                ("friends", "friends only"),
                ("anyone", "anyone with the address"),
            ],
            if friends_only { "friends" } else { "anyone" },
            &t,
            pick(|c, v| c.friends_only = v == "friends"),
        );
        let step = |id: &'static str, label: &'static str, delta: i32, cx: &mut Context<Self>| {
            scaled_button(id, label, Kind::Secondary, &t)
                .w(px(theme::chrome(36.)))
                .px(px(theme::chrome(0.)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut this.servers.create {
                        c.max_players = (c.max_players as i32 + delta).clamp(1, 100) as u32;
                    }
                    cx.notify();
                }))
        };
        let players = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(8.)))
            .child(step("create-fewer", "−", -1, cx))
            .child(
                text(theme::UI)
                    .w(px(theme::chrome(44.)))
                    .flex()
                    .justify_center()
                    .text_color(t.ink)
                    .child(max_players.to_string()),
            )
            .child(step("create-more", "+", 1, cx));
        let checkbox = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex_none()
                .size(px(theme::chrome(18.)))
                .rounded(px(4.))
                .border_1()
                .border_color(if on { t.accent } else { t.muted })
                .bg(if on { t.accent } else { t.surface })
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.on_accent)
                .text_size(px(theme::chrome(12.)))
                .cursor_pointer()
                .when(on, |d| d.child("✓"))
        };
        let eula_key = self.key_handle("create-eula", cx);
        let eula_line = div()
            .flex()
            .items_center()
            .gap(px(theme::chrome(10.)))
            .child(
                checkbox("create-eula", eula)
                    .track_focus(&eula_key)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(c) = &mut this.servers.create {
                            c.eula = !c.eula;
                            c.eula_missing = false;
                        }
                        cx.notify();
                    })),
            )
            .child(
                text(theme::UI)
                    .text_color(if eula_missing { t.danger } else { t.ink })
                    .child("i agree to the minecraft eula"),
            )
            .child(
                div()
                    .id("create-eula-read")
                    .text_size(px(theme::step_px(theme::UI)))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .child("read it")
                    .on_click(|_, _, cx| cx.open_url(servers::EULA_URL)),
            );
        let body = div()
            .id("create-body")
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(theme::chrome(20.)))
            .px(px(theme::chrome(28.)))
            .pt(px(theme::chrome(28.)))
            .pb(px(theme::chrome(20.)))
            .overflow_y_scroll()
            .child(micro("new server").text_color(t.muted))
            .child(
                text(theme::HEADING)
                    .text_color(t.ink)
                    .child("create a server"),
            )
            .child(text(theme::CAPTION).text_color(t.muted).child(
                "everything has a default: tick the eula and create makes a friends-only survival world. you can change all of it later.",
            ))
            .child(row(
                "name",
                self.scaled_field(Field::Name, "my server", 400., cx)
                    .into_any_element(),
            ))
            .child(row(
                "world",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .child(div().flex().child(world_kind))
                    .child(world_detail)
                    .into_any_element(),
            ))
            .child(row(
                "game mode",
                div().flex().child(modes).into_any_element(),
            ))
            .child(row(
                "difficulty",
                div().flex().child(difficulties).into_any_element(),
            ))
            .child(row("most players at once", players.into_any_element()))
            .child(row(
                "who can join",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::chrome(10.)))
                    .child(div().flex().child(who))
                    .when(friends_only, |d| {
                        d.child(self.scaled_field(
                            Field::Players,
                            tr("players allowed in, separated by commas (you first)"),
                            480.,
                            cx,
                        ))
                        .child(text(theme::CAPTION).text_color(t.muted).child(
                            "the first one becomes an operator. add more later on the players tab.",
                        ))
                    })
                    .into_any_element(),
            ))
            .child(eula_line);
        let mut foot = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(theme::chrome(12.)))
            .px(px(theme::chrome(28.)))
            .pt(px(theme::chrome(8.)))
            .pb(px(theme::chrome(28.)));
        if creating {
            let last = self.servers.job_log.back().cloned().unwrap_or_default();
            foot = foot.child(
                text(theme::CAPTION)
                    .flex_1()
                    .min_w_0()
                    .text_color(t.muted)
                    .truncate()
                    .child(format!("creating… {last}")),
            );
        } else if let Some(p) = &self.servers.problem {
            foot = foot.child(
                text(theme::CAPTION)
                    .flex_1()
                    .min_w_0()
                    .text_color(t.danger)
                    .child(p.message.clone()),
            );
            if let Some(fix @ Fix::Prepare) = p.fix.clone() {
                foot = foot.child(
                    scaled_button("create-fix", "prepare the game files", Kind::Secondary, &t)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.fix(fix.clone(), cx);
                            cx.notify();
                        })),
                );
            }
        } else if eula_missing {
            foot = foot.child(
                text(theme::CAPTION)
                    .flex_1()
                    .text_color(t.danger)
                    .child("tick the eula box to create the server."),
            );
        }
        let cancel_key = self.key_handle("create-cancel", cx);
        let create_key = self.key_handle("create-go", cx);
        let cancel =
            scaled_button("create-cancel", "cancel", Kind::Secondary, &t).track_focus(&cancel_key);
        let create =
            scaled_button("create-go", "create", Kind::Primary, &t).track_focus(&create_key);
        foot = if creating {
            foot.child(disabled(cancel)).child(disabled(create))
        } else {
            foot.child(cancel.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.servers.create = None;
                this.servers.problem = None;
                cx.notify();
            })))
            .child(create.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.create_server();
                cx.notify();
            })))
        };
        let card = plate(&t)
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(theme::chrome(640.)))
            .max_h_full()
            .bg(t.page)
            .border_1()
            .border_color(t.rule)
            .child(self.servers.create_scroll.wrap(body, &t))
            .child(foot);
        let out = Some(
            div()
                .id("create-dialog")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .px(px(theme::chrome(32.)))
                .py(px(theme::chrome(24.)))
                .bg(t.page.opacity(0.92))
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .occlude()
                .child(card),
        );
        // The dialog's keyboard set: its rendered fields, then EULA, Cancel, Create.
        self.modal_keys(
            &[
                ("create-eula", eula_key),
                ("create-cancel", cancel_key),
                ("create-go", create_key),
            ],
            cx,
        );
        out
    }
}

/// The state, in a few words.
fn phase_label(status: &Status) -> String {
    if let Some(busy) = &status.update_busy {
        return trf("updating: {step}", &[("step", busy)]);
    }
    match status.phase.as_str() {
        "running" if status.crashes > 0 => tr("running · restarted after a crash").into(),
        "running" if status.paused => tr("running · paused while nobody plays").into(),
        "running" => tr("running").into(),
        "starting" => tr("starting").into(),
        "restarting" => tr("restarting").into(),
        "stopping" => tr("stopping").into(),
        _ => tr("stopped").into(),
    }
}

/// A setting's name for people.
fn setting_name(key: &str) -> &str {
    match key {
        "server.motd" => "the message in the server list",
        "server.port" => "the port",
        "server.max_players" => "most players",
        "server.view_distance" => "view distance",
        "server.simulation_distance" => "simulation distance",
        "server.online_mode" => "account checks",
        other => other,
    }
}

/// A skin file's identity for the decoded-face cache: modified time (ns since the epoch) and
/// length. None when the file cannot be read.
pub(crate) type FileStamp = (u128, u64);

pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let ns = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((ns, meta.len()))
}

/// A decoded face (None when the file held no usable skin).
type Face = Option<Vec<[u8; 4]>>;

/// What reading a skin file gave. Only a file that was read decides a face (`Done`, which may be
/// None for bytes that are not a usable skin); a read that failed or was cut off may succeed on
/// the next render, so it is `Retry` and is never remembered.
enum Loaded {
    Done(Face),
    Retry,
}

/// One cached skin: the stamp it was decoded at, its face, and when it was last asked for.
type DecodedEntry = (FileStamp, Face, u64);

/// The most skin files whose decoded face is kept (one per account skin in use).
const DECODED_MAX: usize = 64;

/// Faces decoded from skin files by path, each with the file stamp it was decoded at and when
/// it was last asked for.
#[derive(Default)]
struct DecodedFaces {
    map: HashMap<PathBuf, DecodedEntry>,
    tick: u64,
}

/// The face in the skin file at `path`: read and decoded once, then served from memory until the
/// file's stamp changes (a refreshed skin has a new time or length). `head` runs for every
/// account chip every render, including the home stage's 33 ms frames, and used to read and
/// decode the PNG each time. A file that cannot be stat'ed, or whose read fails (`Retry`), has no
/// face for now and is not cached, so the next render tries again.
fn decoded_face(
    cache: &mut DecodedFaces,
    path: &Path,
    stamp: Option<FileStamp>,
    load: impl FnOnce() -> Loaded,
) -> Face {
    let Some(stamp) = stamp else {
        cache.map.remove(path);
        return None;
    };
    cache.tick += 1;
    let tick = cache.tick;
    if let Some((at, face, used)) = cache.map.get_mut(path) {
        if *at == stamp {
            *used = tick;
            return face.clone();
        }
    }
    if cache.map.len() >= DECODED_MAX && !cache.map.contains_key(path) {
        let oldest = cache
            .map
            .iter()
            .min_by_key(|(_, (_, _, used))| *used)
            .map(|(k, _)| k.clone());
        if let Some(k) = oldest {
            cache.map.remove(&k);
        }
    }
    let face = match load() {
        Loaded::Done(face) => face,
        Loaded::Retry => {
            cache.map.remove(path);
            return None;
        }
    };
    cache
        .map
        .insert(path.to_path_buf(), (stamp, face.clone(), tick));
    face
}

/// The face of the default skin for `uuid` from the prepared game files in `resources`, through
/// the same stamp-checked cache as account skins. Game files that are not prepared yet (or a
/// read that fails) give no face for now and are tried again on the next render, so the chip
/// fills in once they appear; a default skin that was read is kept until its file changes. An
/// invalid UUID has no default skin and costs no file access.
fn default_face_cached(cache: &mut DecodedFaces, resources: &Path, uuid: &str) -> Face {
    let path = heads::default_skin_path(resources, uuid)?;
    let stamp = file_stamp(&path);
    decoded_face(
        cache,
        &path,
        stamp,
        || match horizon_launcher::browser::images::read_capped(&path, 1 << 20) {
            None => Loaded::Retry,
            Some(bytes) => Loaded::Done(heads::face(&bytes)),
        },
    )
}

/// The most baked face images kept. Every face drawn this frame is looked up each frame, so
/// this is the working set: a list shows far fewer faces than this, and past it the
/// least recently drawn image is dropped one at a time (never the whole cache).
const HEAD_CACHE_MAX: usize = 512;

/// A baked face's identity: its exact pixels, size bits and scale bits.
type HeadKey = (Vec<[u8; 4]>, u32, u32);

/// Baked face images by exact face pixels, size and scale, each with when it was last drawn.
#[derive(Default)]
struct HeadCache {
    map: HashMap<HeadKey, (std::sync::Arc<gpui::RenderImage>, u64)>,
    tick: u64,
}

/// The baked image for a face at a size and window scale: the same `Arc` every time for the
/// same inputs, so the sprite atlas holds one copy instead of one per render. The key is the
/// full pixels, so two faces never share an image by a hash collision.
fn head_image(
    cache: &mut HeadCache,
    pixels: &[[u8; 4]],
    size: f32,
    scale: f32,
) -> std::sync::Arc<gpui::RenderImage> {
    cache.tick += 1;
    let tick = cache.tick;
    let key = (pixels.to_vec(), size.to_bits(), scale.to_bits());
    if let Some((image, used)) = cache.map.get_mut(&key) {
        *used = tick;
        return image.clone();
    }
    if cache.map.len() >= HEAD_CACHE_MAX {
        let oldest = cache
            .map
            .iter()
            .min_by_key(|(_, (_, used))| *used)
            .map(|(k, _)| k.clone());
        if let Some(k) = oldest {
            cache.map.remove(&k);
        }
    }
    let image = art::bake(pixels, 8, 8, size / 8., scale);
    cache.map.insert(key, (image.clone(), tick));
    image
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_skin_is_decoded_once_until_its_file_changes() {
        use std::path::Path;
        let mut cache = super::DecodedFaces::default();
        let path = Path::new("/skins/a.png");
        let face = vec![[1u8, 2, 3, 255]; 64];
        let loads = std::cell::Cell::new(0);
        let load = |f: Vec<[u8; 4]>| {
            let loads = &loads;
            move || {
                loads.set(loads.get() + 1);
                super::Loaded::Done(Some(f))
            }
        };
        let stamp = Some((100u128, 4096u64));
        for _ in 0..1000 {
            let got = super::decoded_face(&mut cache, path, stamp, load(face.clone()));
            assert_eq!(got.as_deref(), Some(&face[..]));
        }
        assert_eq!(loads.get(), 1, "decoded once for 1000 frames");
        // A new modified time or length is a new file: decode again, once.
        let other = vec![[9u8, 9, 9, 255]; 64];
        let got = super::decoded_face(&mut cache, path, Some((101, 4096)), load(other.clone()));
        assert_eq!(got.as_deref(), Some(&other[..]));
        super::decoded_face(&mut cache, path, Some((101, 4096)), load(other.clone()));
        assert_eq!(loads.get(), 2);
        super::decoded_face(&mut cache, path, Some((101, 4097)), load(other.clone()));
        assert_eq!(loads.get(), 3);
        // A file that cannot be stat'ed has no face, runs no load, and drops its entry.
        assert_eq!(
            super::decoded_face(&mut cache, path, None, load(face.clone())),
            None
        );
        assert_eq!(loads.get(), 3);
        assert!(cache.map.is_empty());
        // A file that decodes to nothing is remembered too (no re-decode every frame).
        for _ in 0..10 {
            assert_eq!(
                super::decoded_face(&mut cache, path, stamp, || {
                    loads.set(loads.get() + 1);
                    super::Loaded::Done(None)
                }),
                None
            );
        }
        assert_eq!(loads.get(), 4);
    }

    #[test]
    fn a_failed_read_is_retried_and_only_a_decoded_file_is_remembered() {
        use std::path::Path;
        let mut cache = super::DecodedFaces::default();
        let path = Path::new("/skins/b.png");
        let stamp = Some((7u128, 64u64));
        let face = vec![[4u8, 5, 6, 255]; 64];
        let loads = std::cell::Cell::new(0);
        // The read fails three renders running: no face, nothing remembered, tried each time.
        for n in 1..=3 {
            let got = super::decoded_face(&mut cache, path, stamp, || {
                loads.set(loads.get() + 1);
                super::Loaded::Retry
            });
            assert_eq!(got, None);
            assert_eq!(loads.get(), n, "a failed read is tried again");
            assert!(cache.map.is_empty());
        }
        // The next read works: the face shows, and is then served without another load.
        for _ in 0..5 {
            let got = super::decoded_face(&mut cache, path, stamp, || {
                loads.set(loads.get() + 1);
                super::Loaded::Done(Some(face.clone()))
            });
            assert_eq!(got.as_deref(), Some(&face[..]));
        }
        assert_eq!(loads.get(), 4);
        // A later failed read at a new stamp drops the old face rather than keeping it.
        let got = super::decoded_face(&mut cache, path, Some((8, 64)), || super::Loaded::Retry);
        assert_eq!(got, None);
        assert!(cache.map.is_empty());
    }

    #[test]
    fn a_default_face_appears_once_the_game_files_do_and_is_never_remembered_as_missing() {
        let uuid = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
        let resources = std::env::temp_dir().join(format!(
            "goattech-defface-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut cache = super::DecodedFaces::default();
        // Game files not prepared: no face, nothing remembered, so a later render can fill in.
        for _ in 0..3 {
            assert_eq!(
                super::default_face_cached(&mut cache, &resources, uuid),
                None
            );
            assert!(cache.map.is_empty(), "a missing file is not remembered");
        }
        // The game files appear: the very next render has the face (the head layer's pixels).
        let path = super::heads::default_skin_path(&resources, uuid).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut skin = image::RgbaImage::new(64, 64);
        for y in 0..8 {
            for x in 0..8 {
                skin.put_pixel(8 + x, 8 + y, image::Rgba([10, 20, 30, 255]));
            }
        }
        skin.save(&path).unwrap();
        let face = super::default_face_cached(&mut cache, &resources, uuid);
        assert_eq!(face, Some(vec![[10u8, 20, 30, 255]; 64]));
        assert_eq!(cache.map.len(), 1);
        // An invalid UUID has no default skin and adds nothing.
        assert_eq!(
            super::default_face_cached(&mut cache, &resources, "not a uuid"),
            None
        );
        assert_eq!(cache.map.len(), 1);
        // The files going away drops the face again rather than serving a stale one.
        std::fs::remove_dir_all(&resources).unwrap();
        assert_eq!(
            super::default_face_cached(&mut cache, &resources, uuid),
            None
        );
        assert!(cache.map.is_empty());
    }

    #[test]
    fn the_decoded_face_cache_is_bounded_and_drops_the_least_recently_used() {
        use std::path::PathBuf;
        let mut cache = super::DecodedFaces::default();
        let face = vec![[1u8, 2, 3, 255]; 64];
        let p = |n: usize| PathBuf::from(format!("/skins/{n}.png"));
        let stamp = Some((1u128, 1u64));
        for n in 0..super::DECODED_MAX {
            super::decoded_face(&mut cache, &p(n), stamp, || {
                super::Loaded::Done(Some(face.clone()))
            });
        }
        // Touch 0, add one: 1 is the oldest and goes, 0 stays.
        super::decoded_face(&mut cache, &p(0), stamp, || -> super::Loaded {
            panic!("0 is cached")
        });
        super::decoded_face(&mut cache, &p(1000), stamp, || {
            super::Loaded::Done(Some(face.clone()))
        });
        assert_eq!(cache.map.len(), super::DECODED_MAX);
        assert!(cache.map.contains_key(&p(0)) && !cache.map.contains_key(&p(1)));
    }

    #[test]
    fn a_face_is_baked_once_per_size_and_scale_not_once_per_render() {
        let face = vec![[10u8, 20, 30, 255]; 64];
        let mut cache = super::HeadCache::default();
        let first = super::head_image(&mut cache, &face, 32., 1.);
        for _ in 0..1000 {
            let again = super::head_image(&mut cache, &face, 32., 1.);
            assert!(std::sync::Arc::ptr_eq(&first, &again));
        }
        assert_eq!(cache.map.len(), 1);
        // A different size, scale or face is its own image.
        let other_scale = super::head_image(&mut cache, &face, 32., 2.);
        assert!(!std::sync::Arc::ptr_eq(&first, &other_scale));
        let other_size = super::head_image(&mut cache, &face, 24., 1.);
        assert!(!std::sync::Arc::ptr_eq(&first, &other_size));
        let mut other_face = face.clone();
        other_face[0] = [1, 2, 3, 255];
        let f2 = super::head_image(&mut cache, &other_face, 32., 1.);
        assert!(!std::sync::Arc::ptr_eq(&first, &f2));
        assert_eq!(cache.map.len(), 4);
        // The cached image has the size an uncached bake gives (the cache returns the bake
        // itself, so pixel content is art::bake's own, tested there).
        let direct = crate::art::bake(&face, 8, 8, 4., 1.);
        let (d, f) = (direct.size(0), first.size(0));
        assert_eq!((d.width.0, d.height.0), (f.width.0, f.height.0));
    }

    fn face_n(n: u32) -> Vec<[u8; 4]> {
        let mut f = vec![[10u8, 20, 30, 255]; 64];
        f[1] = [n as u8, (n >> 8) as u8, (n >> 16) as u8, 255];
        f
    }

    #[test]
    fn many_faces_drawn_every_frame_are_not_rebaked() {
        // 200 distinct faces, more than the old 128 limit, drawn for 3 frames: every frame after
        // the first gets the very same images back (no rebake, so no atlas growth).
        let mut cache = super::HeadCache::default();
        let frame = |cache: &mut super::HeadCache| -> Vec<_> {
            (0..200)
                .map(|n| super::head_image(cache, &face_n(n), 32., 1.))
                .collect()
        };
        let first = frame(&mut cache);
        for _ in 0..2 {
            let again = frame(&mut cache);
            assert!(first
                .iter()
                .zip(&again)
                .all(|(a, b)| std::sync::Arc::ptr_eq(a, b)));
        }
        assert_eq!(cache.map.len(), 200);
    }

    #[test]
    fn faces_that_differ_in_one_texel_never_share_an_image() {
        let mut cache = super::HeadCache::default();
        let a = face_n(0);
        let mut b = a.clone();
        b[63] = [9, 9, 9, 255];
        let ia = super::head_image(&mut cache, &a, 32., 1.);
        let ib = super::head_image(&mut cache, &b, 32., 1.);
        assert!(!std::sync::Arc::ptr_eq(&ia, &ib));
    }

    #[test]
    fn past_the_limit_the_least_recently_drawn_face_goes_first() {
        let mut cache = super::HeadCache::default();
        let kept = super::head_image(&mut cache, &face_n(0), 32., 1.);
        for n in 1..super::HEAD_CACHE_MAX as u32 {
            super::head_image(&mut cache, &face_n(n), 32., 1.);
        }
        assert_eq!(cache.map.len(), super::HEAD_CACHE_MAX);
        // Draw face 0 again (now the most recent), then add one more: face 1 is evicted, 0 stays.
        super::head_image(&mut cache, &face_n(0), 32., 1.);
        super::head_image(&mut cache, &face_n(100_000), 32., 1.);
        assert_eq!(cache.map.len(), super::HEAD_CACHE_MAX);
        let again = super::head_image(&mut cache, &face_n(0), 32., 1.);
        assert!(std::sync::Arc::ptr_eq(&kept, &again));
        assert!(!cache
            .map
            .contains_key(&(face_n(1), 32f32.to_bits(), 1f32.to_bits())));
        // Never grows past the limit however many faces come through.
        for n in 0..(super::HEAD_CACHE_MAX as u32 * 2) {
            super::head_image(&mut cache, &face_n(n + 200_000), 32., 1.);
            assert!(cache.map.len() <= super::HEAD_CACHE_MAX);
        }
    }

    use super::*;

    #[test]
    fn backups_read_for_people() {
        let b = |name: &str| Backup {
            name: name.into(),
            bytes: 1,
            modified: None,
        };
        assert_eq!(
            backup_label(&b("2026-10-19_11-28-57-manual.zip")),
            ("2026-10-19 11:28:57 utc".into(), "made by hand".into())
        );
        assert_eq!(
            backup_label(&b("2026-10-19_11-28-57-before-v2026.10.20.zip")).1,
            "before updating to v2026.10.20"
        );
        assert_eq!(
            backup_label(&b("2026-10-19_13-35-36-before-v2026-10-19-10.zip")).1,
            "before updating to v2026.10.19.10"
        );
        assert_eq!(
            backup_label(&b("2026-10-14_17-46-40-before-update.zip")).1,
            "before an update"
        );
        assert_eq!(
            backup_label(&b("2026-10-19_11-28-57-auto.zip")).1,
            "automatic"
        );
        assert_eq!(backup_label(&b("odd.zip")), ("odd".into(), String::new()));
        // A renamed backup can put a character across byte 20: no panic, the whole name shows.
        assert_eq!(
            backup_label(&b("1234567890123456789\u{e9}-test.zip")),
            ("1234567890123456789\u{e9}-test".into(), String::new())
        );
        // A kind that starts right after the timestamp still reads, odd characters and all.
        assert_eq!(
            backup_label(&b("2026-10-19_11-28-57-\u{e9}.zip")).1,
            "\u{e9}"
        );
        assert_eq!(bytes(5_292_542), "5.3 mb");
        assert_eq!(uptime(3725), "1 h 02 min");
    }
}

/// How many characters a fixed-width field shows: the 7.5 px-per-char heuristic scales with
/// the window's UI scale like the field's font does. A heuristic, not a full shaping fit; a
/// real caret fit is a separate later change.
fn visible_chars(width: f32, scale: f32) -> usize {
    ((width - 24.) / (7.5 * scale)) as usize
}

#[cfg(test)]
mod visible_chars_tests {
    use super::visible_chars;

    /// Regression: a fixed-width field's visible-character budget at scale 1.0 and 1.2.
    #[test]
    fn fixed_width_field_at_1_and_1_2() {
        assert_eq!(visible_chars(324., 1.0), 40); // (324 - 24) / 7.5 = 40.0
        assert_eq!(visible_chars(324., 1.2), 33); // (324 - 24) / 9.0 = 33.33
    }
}
