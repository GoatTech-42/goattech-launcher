//! Instances: separate game folders, each with its own worlds, options and packs.
//!
//! Nothing that exists moves. The game's home (`backend::game_home`) stays the default instance,
//! "Horizon", with its saves and options where they are. Imported modpacks (`ports/<pack>/home/`)
//! and registry modpacks (`horizon-packs/<id>/home/`) are instances too, played from their own
//! folders as before. New instances get `instances/<slug>/` in the game's home. What the player
//! chooses about an instance (its name, icon, group) is kept in `instances.json` in the
//! launcher's data folder, so renaming one never moves a folder.
use crate::backend;
use crate::browser::horizon::pack as registry_pack;
use crate::launch::Launch;
use crate::modpacks;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The default instance's id: the game's home itself.
pub const DEFAULT: &str = "horizon";
const FILE: &str = "instances.json";
/// Where new instances live, in the game's home.
const OWN: &str = "instances";
const NOT_A_REAL_DIR: &str = "instances/ must be a real directory. Look at the file or link named instances in the game folder and move or rename it if it is not needed, then try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The game's home: what every player had before instances.
    Default,
    /// Made in the launcher: `instances/<slug>/`.
    Own,
    /// An imported Java modpack (modpacks.rs).
    Port,
    /// A modpack from Horizon's registry.
    Pack,
}

/// What an instance shows in the sidebar: a block or item texture from the player's prepared
/// files (never shipped), or a colour.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    /// A texture name: `grass_block` (block/ is looked in first, then item/).
    Texture(String),
    /// `#rrggbb`.
    Colour(String),
}

impl Icon {
    /// `#3fa7d6` is a colour; a texture's name is lowercase letters, digits and `_`.
    pub fn parse(text: &str) -> Result<Icon, String> {
        let text = text.trim();
        if let Some(hex) = text.strip_prefix('#') {
            if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(Icon::Colour(format!("#{}", hex.to_ascii_lowercase())));
            }
        } else if !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Ok(Icon::Texture(text.into()));
        }
        Err(format!(
            "{text}: give a block or item name (grass_block) or a colour (#3fa7d6)"
        ))
    }

    /// The texture's file in prepared resources, if it is a texture they hold.
    pub fn texture(&self, resources: &Path) -> Option<PathBuf> {
        let Icon::Texture(name) = self else {
            return None;
        };
        let textures = resources.join("assets/minecraft/textures");
        ["block", "item"]
            .iter()
            .map(|kind| textures.join(kind).join(format!("{name}.png")))
            .find(|p| p.is_file())
    }
}

/// An instance's own picture, in its game folder: one the player chose, or its modpack's icon.
/// Drawn instead of [`Meta::icon`] while it is there.
pub const PICTURE: &str = "icon.png";
/// How many pixels a side a picture is kept at: twice the largest it is drawn.
pub const PICTURE_SIDE: u32 = 128;

/// Any image file's `bytes` as a picture: PNG, scaled down to fit [`PICTURE_SIDE`].
pub fn picture(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    crate::browser::images::fit_png(bytes, PICTURE_SIDE, 8192, 256 << 20).ok_or_else(|| {
        "That file isn't a picture the launcher can read (PNG, JPEG, GIF, WebP).".into()
    })
}

pub const BANNER: &str = "banner.png";
/// How many pixels wide a banner is kept at: twice the widest a card strip is drawn.
pub const BANNER_WIDTH: u32 = 512;

/// Any image file's `bytes` as a banner: PNG, scaled down to fit [`BANNER_WIDTH`]. The strip's
/// crop is the pages' business; the file keeps the picture's own shape.
pub fn banner(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    crate::browser::images::fit_png(bytes, BANNER_WIDTH, 8192, 256 << 20).ok_or_else(|| {
        "That file isn't a picture the launcher can read (PNG, JPEG, GIF, WebP).".into()
    })
}

/// Keeps `png` (made by [`banner`]) as the banner of the instance playing in `home`, or, with
/// None, gives its banner to `to_trash`. Same part-file write as [`set_picture`]: a half-written
/// banner never shows.
pub fn set_banner(
    home: &Path,
    png: Option<&[u8]>,
    to_trash: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let target = home.join(BANNER);
    let Some(png) = png else {
        return if target.is_file() {
            to_trash(&target)
        } else {
            Ok(())
        };
    };
    fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let part = home.join("banner.png.part");
    fs::write(&part, png).map_err(|e| format!("{}: {e}", part.display()))?;
    fs::rename(&part, &target).map_err(|e| format!("{}: {e}", target.display()))
}

/// Keeps `png` (made by [`picture`]) as the picture of the instance playing in `home`, or, with
/// None, gives its picture to `to_trash`.
pub fn set_picture(
    home: &Path,
    png: Option<&[u8]>,
    to_trash: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let target = home.join(PICTURE);
    let Some(png) = png else {
        return if target.is_file() {
            to_trash(&target)
        } else {
            Ok(())
        };
    };
    fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let part = home.join("icon.png.part");
    fs::write(&part, png).map_err(|e| format!("{}: {e}", part.display()))?;
    fs::rename(&part, &target).map_err(|e| format!("{}: {e}", target.display()))
}

/// Makes the icon at `url` (a modpack's, from the source it was installed from) the picture of the
/// instance playing in `home`, unless it has one already. Best effort: a pack without its icon
/// still plays.
pub fn adopt_icon(home: &Path, url: &str) {
    if home.join(PICTURE).exists() {
        return;
    }
    let image = crate::browser::images::fetch(&backend::data_dir(), url, PICTURE_SIDE);
    let png = image
        .ok()
        .and_then(|f| fs::read(f).ok())
        .and_then(|b| picture(b).ok());
    if let Some(png) = png {
        let _ = set_picture(home, Some(&png), &|_| Ok(()));
    }
}

/// The player's choices about one instance.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Free text the player keeps with it (an imported instance keeps the notes its old
    /// launcher held). None: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The Horizon version this instance plays, kept when newer ones are installed. None: the
    /// launcher's own version, which follows updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Seconds played in it, every run started by the launcher (the window or `play`) added up.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub played_secs: u64,
    /// When its last run ended, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<u64>,
    /// What runs around the game: a pre-launch command, a wrapper, variables (`launch`).
    #[serde(default, skip_serializing_if = "Launch::is_empty")]
    pub launch: Launch,
    /// Set for a Minecraft: Java Edition instance: it plays the real game, not Horizon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java: Option<JavaGame>,
    /// The sync group sharing this instance's options.txt settings, if the player joined one
    /// (`instance sync`). None: its settings stay its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<crate::config_sync::Sync>,
}

/// A Minecraft: Java Edition instance: the real game of one version, with the Java it runs on
/// (`crate::java` picks one when `home` is none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaGame {
    /// The Minecraft version, as Mojang names it (`1.21.4`).
    pub minecraft: String,
    /// A Java home to run it on instead of the automatic pick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
    /// The most memory the game may use, in MiB (`-Xmx`); none: [`DEFAULT_MEMORY_MB`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
    /// Extra JVM arguments, split on whitespace.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jvm_args: String,
    /// The mod loader it plays with, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<crate::loaders::Loader>,
    /// The game window's size, width then height; none: the game's own 854×480.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<(u32, u32)>,
}

impl Instance {
    /// Its variables for the game started as `program` and the commands around it
    /// ([`crate::launch::instance_vars`]).
    pub fn vars(&self, program: &std::ffi::OsStr) -> crate::launch::Vars {
        let java = self.java.as_ref().map(|_| program);
        crate::launch::instance_vars(&self.name, &self.id, &self.home, java)
    }
}

impl JavaGame {
    /// What the mod browser installs for: its Minecraft version and its loader.
    pub fn target(&self) -> crate::browser::java_instance::Target {
        crate::browser::java_instance::Target {
            minecraft: self.minecraft.clone(),
            loader: self.loader.as_ref().map(|l| l.kind.id().to_string()),
        }
    }
}

/// 4 GiB: enough for vanilla and most modpacks, as other launchers start with.
pub const DEFAULT_MEMORY_MB: u32 = 4096;

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// `instances.json`: each instance's choices, by id.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    instances: BTreeMap<String, Meta>,
}

/// Serializes writers of instances.json around each read-modify-write. An OS advisory
/// lock on unix (a dead holder's lock is released by the kernel); the token lock from
/// `config_sync` elsewhere. Every mutating path takes it, so two launchers can never
/// interleave a load-change-save and lose one side's edit.
struct StoreLock {
    #[cfg(unix)]
    _file: fs::File,
    #[cfg(not(unix))]
    _token: crate::config_sync::TokenLock,
}

#[cfg(unix)]
impl StoreLock {
    fn take(data: &Path) -> Result<StoreLock, String> {
        use std::os::unix::io::AsRawFd;
        fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
        let path = data.join("instances.json.lock");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        for _ in 0..20 {
            // SAFETY: flock on a valid open fd; no memory is touched.
            if (unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }) == 0 {
                return Ok(StoreLock { _file: file });
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err("another launcher is writing instances.json; nothing was written - try again in a moment".to_string())
    }
}

#[cfg(not(unix))]
impl StoreLock {
    fn take(data: &Path) -> Result<StoreLock, String> {
        fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
        Ok(StoreLock {
            _token: crate::config_sync::TokenLock::take(data.join("instances.json.lock"))?,
        })
    }
}

impl Store {
    fn load(data: &Path) -> Store {
        fs::read_to_string(data.join(FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// The load every WRITE path uses: a corrupt store is an error, never a silent reset
    /// to empty that the next save would make permanent.
    fn load_strict(data: &Path) -> Result<Store, String> {
        let path = data.join(FILE);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| format!("{}: unreadable: {e} - nothing was written", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Written out and flushed to a fresh temporary file, then renamed over the store: a
    /// crash mid-save never leaves a truncated instances.json.
    fn save(&self, data: &Path) -> Result<(), String> {
        use std::io::Write;
        fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
        let text = serde_json::to_string_pretty(self).unwrap();
        let path = data.join(FILE);
        let tmp = path.with_file_name(format!("{FILE}.tmp-{}", std::process::id()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        let written = f
            .write_all(text.as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("{}: {e}", tmp.display()));
        drop(f);
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            let mut error = format!("{}: {e}", path.display());
            if let Err(cleanup) = fs::remove_file(&tmp) {
                if cleanup.kind() != std::io::ErrorKind::NotFound {
                    error.push_str(&format!(
                        "; could not remove temporary store {}: {cleanup}",
                        tmp.display()
                    ));
                }
            }
            return Err(error);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    /// `horizon`, an own instance's folder name, `port:<pack>` or `pack:<id>`.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// The folder the pack's tools work in: the game's home for Default and Own instances.
    pub work: PathBuf,
    /// The game folder it plays in: saves, options.txt, packs.
    pub home: PathBuf,
    pub icon: Option<Icon>,
    pub group: Option<String>,
    /// The player's own text about it (`Meta::notes`), if any.
    pub notes: Option<String>,
    /// Its pinned Horizon version, if any (`Meta::version`).
    pub version: Option<String>,
    pub played: Duration,
    pub last_played: Option<SystemTime>,
    /// What runs around the game (`launch::wrap`).
    pub launch: Launch,
    /// The Minecraft: Java Edition it plays, for a Java instance.
    pub java: Option<JavaGame>,
}

impl Instance {
    /// Ok when it plays Horizon; for a Java instance, which starts its own game
    /// (`backend::java_game`), that Horizon's options don't apply to it.
    fn horizon(&self) -> Result<(), String> {
        match &self.java {
            None => Ok(()),
            Some(java) => Err(format!(
                "{} plays Minecraft {} (Java Edition), not Horizon: Play starts it, without a \
                 Horizon version.",
                self.name, java.minecraft
            )),
        }
    }

    /// The Horizon version it pins when that version isn't in `installed` (deleted while the
    /// window was open, or not installed yet). Such an instance never falls back to another
    /// version: opening its worlds in one could upgrade them.
    pub fn missing_pin(&self, installed: &[String]) -> Option<&str> {
        let pin = self.version.as_deref().filter(|_| self.java.is_none())?;
        (!installed.iter().any(|t| t == pin)).then_some(pin)
    }

    /// The installed version this instance plays: its pinned one, else `requested` (the
    /// command line's `--version`) or the launcher's (`backend::resolve_version`).
    pub fn resolve_version(&self, requested: Option<&str>) -> Result<String, String> {
        self.horizon()?;
        match (requested, &self.version) {
            (None, Some(pinned)) => backend::resolve_version(Some(pinned)).map_err(|_| {
                format!(
                    "{} plays {pinned}, which is not installed: install it, or horizon-launcher \
                     instance version \"{}\" latest",
                    self.name, self.name
                )
            }),
            _ => backend::resolve_version(requested),
        }
    }
}

/// The instances, by the default game home and the launcher's data folder: Horizon first, then
/// by group and name.
pub fn list() -> Vec<Instance> {
    list_in(&backend::game_home(), &backend::data_dir())
}

pub(crate) fn list_in(game_home: &Path, data: &Path) -> Vec<Instance> {
    let store = Store::load(data);
    let mut found = vec![(
        DEFAULT.to_string(),
        "Horizon".to_string(),
        Kind::Default,
        game_home.to_path_buf(),
        game_home.to_path_buf(),
    )];
    let mut own = Vec::new();
    let mut complete = false;
    if let Ok(entries) = fs::read_dir(game_home.join(OWN)) {
        complete = true;
        for entry in entries {
            match entry.and_then(|e| fs::metadata(e.path()).map(|m| (e, m))) {
                Ok((entry, meta)) if meta.is_dir() => {
                    if let Ok(name) = entry.file_name().into_string() {
                        own.push(name);
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => complete = false,
            }
        }
    }
    own.sort();
    // An own instance whose folder is gone (deleted outside the launcher) is forgotten, so a new
    // one of that name starts clean. Only when the folder of instances itself can be read.
    if complete {
        let stale = store
            .instances
            .keys()
            .filter(|id| *id != DEFAULT && !id.contains(':') && !own.contains(*id))
            .count();
        if stale > 0 {
            // A prune is a write like any other: same lock, same strict load, same atomic
            // save - a listing must never overwrite a concurrent sync/metadata write from
            // a stale snapshot.
            match StoreLock::take(data).and_then(|lock| {
                let mut store = Store::load_strict(data)?;
                let before = store.instances.len();
                store
                    .instances
                    .retain(|id, _| id == DEFAULT || id.contains(':') || own.contains(id));
                let result = if store.instances.len() != before {
                    store.save(data)
                } else {
                    Ok(())
                };
                drop(lock);
                result
            }) {
                Ok(()) => {}
                Err(e) => eprintln!("Horizon: instances.json is not saved: {e}"),
            }
        }
    }
    for slug in own {
        let dir = game_home.join(OWN).join(&slug);
        found.push((slug.clone(), slug, Kind::Own, dir.clone(), dir));
    }
    for p in modpacks::list_in(&game_home.join("ports")) {
        let home = modpacks::profile_home(&p.work);
        found.push((
            format!("port:{}", p.slug),
            p.title().into(),
            Kind::Port,
            p.work,
            home,
        ));
    }
    for p in registry_pack::list_in(&game_home.join("horizon-packs")) {
        let home = registry_pack::home(&p.work);
        found.push((format!("pack:{}", p.id), p.name, Kind::Pack, p.work, home));
    }
    let mut out: Vec<Instance> = found
        .into_iter()
        .map(|(id, name, kind, work, home)| {
            let meta = store.instances.get(&id).cloned().unwrap_or_default();
            Instance {
                name: meta.name.unwrap_or(name),
                icon: meta.icon,
                group: meta.group,
                notes: meta.notes,
                version: meta.version,
                played: Duration::from_secs(meta.played_secs),
                last_played: meta
                    .last_played
                    .map(|s| UNIX_EPOCH + Duration::from_secs(s)),
                launch: meta.launch,
                java: meta.java,
                id,
                kind,
                work,
                home,
            }
        })
        .collect();
    out[1..].sort_by_key(|i| (i.group.clone(), i.name.to_lowercase()));
    out
}

/// The instance an id, a name (any case) or a pack's folder name names.
pub fn find(query: &str) -> Result<Instance, String> {
    find_in(&list(), query)
}

pub(crate) fn find_in(all: &[Instance], query: &str) -> Result<Instance, String> {
    let q = query.trim();
    let bare = |id: &str| id.split_once(':').map_or(id, |(_, rest)| rest).to_string();
    all.iter()
        .find(|i| i.id == q)
        .or_else(|| all.iter().find(|i| i.name.eq_ignore_ascii_case(q)))
        .or_else(|| all.iter().find(|i| bare(&i.id) == q))
        .cloned()
        .ok_or_else(|| format!("No instance {q}: horizon-launcher instance list shows them"))
}

/// Moves an instance's folder to the Trash (where the player can get it back, worlds and all)
/// and forgets it: its choices, and the selection when Play started it. Horizon's own instance,
/// the game's home, stays.
pub fn delete(query: &str) -> Result<Instance, String> {
    let gone = delete_in(
        &backend::game_home(),
        &backend::data_dir(),
        query,
        &crate::desktop_seams::to_trash,
    )?;
    let mut settings = backend::Settings::load();
    if settings.instance.as_ref() == Some(&gone.id) {
        settings.instance = None;
        let _ = settings.save();
    }
    Ok(gone)
}

pub(crate) fn delete_in(
    game_home: &Path,
    data: &Path,
    query: &str,
    trash: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<Instance, String> {
    let instance = find_in(&list_in(game_home, data), query)?;
    if instance.kind == Kind::Default {
        return Err(format!(
            "{} is the game's own folder: it can't be deleted.",
            instance.name
        ));
    }
    let _lock = StoreLock::take(data)?;
    let mut store = Store::load_strict(data)?;
    trash(&instance.work)
        .map_err(|e| format!("{} could not go to the Trash: {e}", instance.name))?;
    if store.instances.remove(&instance.id).is_some() {
        store.save(data)?;
    }
    Ok(instance)
}

/// The instance Play starts: the one picked in the launcher, else the first Java instance,
/// else Horizon's own (the only one a fresh install has): a Minecraft launcher never starts
/// a player on the Rust game without their pick.
pub fn selected() -> Instance {
    let all = list();
    let saved = backend::Settings::load().instance;
    selected_in(&all, saved.as_deref())
}

/// Play with no real choice yet: nothing picked that still exists, no Java instance, and the
/// Rust game's own shows no sign the player ever used it (no play recorded, no version pinned,
/// none prepared). Then Play must ask for a first pick - a Minecraft launcher never starts a
/// different game silently - while a returning Horizon player keeps it as their fallback.
pub fn needs_first_pick(all: &[Instance], saved: Option<&str>, horizon_prepared: bool) -> bool {
    needs_first_pick_with(all, saved, || horizon_prepared)
}

/// `needs_first_pick` that asks whether Horizon was ever prepared only when the other answers
/// leave it undecided: that check reads the versions folder from disk, and the home page asks
/// on every repaint, nearly always with a saved pick that already settles the answer.
pub fn needs_first_pick_with(
    all: &[Instance],
    saved: Option<&str>,
    horizon_prepared: impl FnOnce() -> bool,
) -> bool {
    if saved.is_some_and(|id| all.iter().any(|i| i.id == id)) {
        return false;
    }
    if all.iter().any(|i| i.java.is_some()) {
        return false;
    }
    let used = all.first().is_some_and(|i| {
        i.id == DEFAULT
            && (i.played > Duration::ZERO || i.last_played.is_some() || i.version.is_some())
    });
    !(used || horizon_prepared())
}

/// The picked instance: the saved id when it still exists, then the first Java instance,
/// then the first at all (a fresh install's own Horizon one). The window borrows it.
pub fn picked<'a>(all: &'a [Instance], saved: Option<&str>) -> Option<&'a Instance> {
    saved
        .and_then(|id| all.iter().find(|i| i.id == id))
        .or_else(|| all.iter().find(|i| i.java.is_some()))
        .or(all.first())
}

/// `selected`'s fallback, testable: what [`picked`] borrows.
fn selected_in(all: &[Instance], saved: Option<&str>) -> Instance {
    picked(all, saved)
        .cloned()
        .unwrap_or_else(|| all[0].clone())
}

pub fn select(query: &str) -> Result<Instance, String> {
    let instance = find(query)?;
    let mut settings = backend::Settings::load();
    // Every pick is recorded, the game's own home ("horizon") included: None means "never
    // picked", so collapsing that pick to None would lose it (and mislead the first-pick ask).
    settings.instance = Some(instance.id.clone());
    settings.save().map_err(|e| e.to_string())?;
    Ok(instance)
}

/// What a copy of a game folder leaves out: other instances and packs, logs and crash reports,
/// caches, data collection's state, and sign-in sessions (a session never leaves its folder).
const NOT_COPIED: &[&str] = &[
    OWN,
    "ports",
    "horizon-packs",
    "logs",
    "crash-reports",
    "sessions",
    "telemetry",
    "mod-browser",
    ".horizon-cache",
    // Far terrain's copies of what servers sent, rebuilt as the instance plays.
    "server-terrain",
];

/// Files of the player, not of one instance, that a new instance starts with: the keys and video
/// settings, and the offline name (so the player stays the same player in its worlds).
const PLAYER_FILES: &[&str] = &["options.txt", "horizon-player.txt"];

/// Creates an instance named `name`: empty but for the player's options and offline name, or a
/// copy of `from`'s game folder (its worlds, options and packs). Nothing of `from` changes.
pub fn create(name: &str, from: Option<&str>) -> Result<Instance, String> {
    let from = from.map(find).transpose()?;
    create_in(
        &backend::game_home(),
        &backend::data_dir(),
        name,
        from.as_ref(),
        None,
    )
}

/// Creates a Minecraft: Java Edition instance named `name` playing `minecraft` (a version id
/// from Mojang's list), with an empty game folder: the real game keeps its own options.
pub fn create_java(name: &str, minecraft: &str) -> Result<Instance, String> {
    create_in(
        &backend::game_home(),
        &backend::data_dir(),
        name,
        None,
        Some(minecraft),
    )
}

/// Serialize final client publication against metadata edits and folder deletion. A stale
/// checked target is refused rather than installing against settings that were not checked.
pub(crate) fn with_checked_client_target<T>(
    game_home: &Path,
    data: &Path,
    checked: &Instance,
    publish: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _lock = StoreLock::take(data)?;
    let store = Store::load_strict(data)?;
    let current = store
        .instances
        .get(&checked.id)
        .ok_or("Client target was deleted or metadata is missing.")?;
    if current.java != checked.java
        || !checked.home.is_dir()
        || checked.home != game_home.join(OWN).join(&checked.id)
    {
        return Err(
            "Client target changed during compatibility checks. Nothing was installed; try again."
                .into(),
        );
    }
    publish()
}

/// A client instance is prepared before publication. Metadata stays behind the same lock
/// as other instance writers. A failed preparation never becomes a listed game folder.
pub(crate) fn create_client_in(
    game_home: &Path,
    data: &Path,
    name: &str,
    java: JavaGame,
    prepare: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Instance, String> {
    let _lock = StoreLock::take(data)?;
    let mut store = Store::load_strict(data)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("An instance needs a name.".into());
    }
    // Do not call list_in while holding StoreLock: its stale-entry prune can take the lock.
    let base = modpacks::slug(name);
    if store
        .instances
        .iter()
        .any(|(id, m)| m.name.as_deref().unwrap_or(id).eq_ignore_ascii_case(name))
    {
        return Err(format!("There is already an instance called {name}."));
    }
    let own = game_home.join(OWN);
    if fs::symlink_metadata(&own).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
        return Err(NOT_A_REAL_DIR.into());
    }
    fs::create_dir_all(&own).map_err(|e| e.to_string())?;
    let slug = (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|id| id != DEFAULT && !own.join(id).exists() && !store.instances.contains_key(id))
        .unwrap();
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let stage = game_home.join(format!(".client-stage-{token}"));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let target = own.join(&slug);
    let mut published = false;
    let result = (|| {
        prepare(&stage)?;
        // The selected target is reserved with create_dir, not a replacing rename.
        fs::create_dir(&target).map_err(|e| e.to_string())?;
        published = true;
        fs::rename(stage.join("mods"), target.join("mods")).map_err(|e| e.to_string())?;
        store.instances.insert(
            slug.clone(),
            Meta {
                name: Some(name.into()),
                java: Some(java),
                ..Default::default()
            },
        );
        store.save(data)
    })();
    let cleanup_stage = fs::remove_dir_all(&stage);
    if let Err(e) = result {
        let cleanup_target = if published {
            fs::remove_dir_all(&target)
        } else {
            Ok(())
        };
        return Err(match (cleanup_target, cleanup_stage) {
            (Ok(()), Ok(())) => e,
            (target, stage) => {
                format!("{e}; rollback incomplete: target {target:?}, stage {stage:?}")
            }
        });
    }
    if let Err(e) = cleanup_stage {
        return Err(format!(
            "Client instance saved, staging cleanup failed: {e}"
        ));
    }
    drop(_lock);
    find_in(&list_in(game_home, data), &slug)
}

pub(crate) fn create_in(
    game_home: &Path,
    data: &Path,
    name: &str,
    from: Option<&Instance>,
    minecraft: Option<&str>,
) -> Result<Instance, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("An instance needs a name.".into());
    }
    let all = list_in(game_home, data);
    if all.iter().any(|i| i.name.eq_ignore_ascii_case(name)) {
        return Err(format!("There is already an instance called {name}."));
    }
    if let Some(from) = from.filter(|f| matches!(f.kind, Kind::Port | Kind::Pack)) {
        return Err(format!(
            "{} plays its pack's mods: import the pack again for a second copy.",
            from.name
        ));
    }
    if fs::symlink_metadata(game_home.join(OWN))
        .is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir())
    {
        return Err(NOT_A_REAL_DIR.into());
    }
    let base = modpacks::slug(name);
    let slug = reserve_instance_dir(&game_home.join(OWN), &base)
        .map_err(|e| format!("Could not reserve an instance folder: {e}"))?;
    let dir = game_home.join(OWN).join(&slug);
    let made = match from {
        Some(from) => copy_home(&from.home, &dir),
        None if minecraft.is_some() => fs::create_dir_all(&dir),
        None => fs::create_dir_all(&dir).and_then(|()| {
            for f in PLAYER_FILES {
                let own = game_home.join(f);
                if own.is_file() {
                    fs::copy(own, dir.join(f))?;
                }
            }
            Ok(())
        }),
    };
    if let Err(e) = made {
        let error = format!(
            "Could not make {}: {e}. If this keeps happening, check free disk space and that the game folder can be written to.",
            dir.display()
        );
        return Err(cleanup_failed_creation(&dir, error));
    }
    // This call reserved the folder: when its choices cannot be stored, it goes
    // again, or the instance would be listed that the player was told did not get made.
    let stored = || -> Result<(), String> {
        let _lock = StoreLock::take(data)?;
        let mut store = Store::load_strict(data)?;
        let meta = store.instances.entry(slug.clone()).or_default();
        meta.name = (name != slug).then(|| name.to_string());
        meta.icon = from.and_then(|f| f.icon.clone());
        meta.group = from.and_then(|f| f.group.clone());
        meta.java = from.and_then(|f| f.java.clone()).or_else(|| {
            minecraft.map(|v| JavaGame {
                minecraft: v.to_string(),
                ..JavaGame::default()
            })
        });
        store.save(data)
    };
    if let Err(e) = stored() {
        return Err(cleanup_failed_creation(&dir, e));
    }
    find_in(&list_in(game_home, data), &slug)
}

/// Keep the creation error and identify leftovers when its owned-folder cleanup fails.
fn cleanup_failed_creation(dir: &Path, mut error: String) -> String {
    if let Err(cleanup) = fs::remove_dir_all(dir) {
        if cleanup.kind() != std::io::ErrorKind::NotFound {
            error.push_str(&format!(
                "; could not remove partial instance {}: {cleanup}",
                dir.display()
            ));
        }
    }
    error
}

/// Reserve before copying: another creator must never share this call's cleanup target.
fn reserve_instance_dir(own: &Path, base: &str) -> std::io::Result<String> {
    fs::create_dir_all(own)?;
    for n in 1.. {
        let slug = if n == 1 {
            base.to_string()
        } else {
            format!("{base}-{n}")
        };
        if slug == DEFAULT {
            continue;
        }
        match fs::create_dir(own.join(&slug)) {
            Ok(()) => return Ok(slug),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn copy_home(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if NOT_COPIED.iter().any(|n| name == *n) {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if linked_dir(&path, kind) || special_copy_entry(&path, kind)? {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&path, &to.join(&name))?;
        } else {
            fs::copy(&path, to.join(&name))?;
        }
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if linked_dir(&entry.path(), kind) || special_copy_entry(&entry.path(), kind)? {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A linked folder is left out of a clone: it could point outside the instance or loop back
/// into it, and one must never abort the whole copy. Linked files still copy through.
fn linked_dir(path: &Path, kind: fs::FileType) -> bool {
    kind.is_symlink() && path.is_dir()
}

/// A clone keeps ordinary symlink behavior for files, but must never open a device or wait on
/// a pipe.
fn special_copy_entry(path: &Path, kind: fs::FileType) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let kind = if kind.is_symlink() {
            fs::metadata(path)?.file_type()
        } else {
            kind
        };
        Ok(kind.is_fifo() || kind.is_socket() || kind.is_char_device() || kind.is_block_device())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, kind);
        Ok(false)
    }
}

/// A Java instance's `-Xmx` choice in MiB, if it set one (`JavaGame::memory_mb`);
/// None: [`DEFAULT_MEMORY_MB`] when the game starts. Horizon instances have no such choice.
pub fn memory_mb(query: &str) -> Option<u32> {
    let data = backend::data_dir();
    let all = list_in(&backend::game_home(), &data);
    let instance = find_in(&all, query).ok()?;
    Store::load(&data)
        .instances
        .get(&instance.id)?
        .java
        .as_ref()?
        .memory_mb
}

/// Changes what the player chose about an instance: its name, icon or group. No folder moves.
pub fn edit(query: &str, change: impl FnOnce(&mut Meta)) -> Result<Instance, String> {
    edit_in(&backend::game_home(), &backend::data_dir(), query, change)
}

pub(crate) fn edit_in(
    game_home: &Path,
    data: &Path,
    query: &str,
    change: impl FnOnce(&mut Meta),
) -> Result<Instance, String> {
    let all = list_in(game_home, data);
    let instance = find_in(&all, query)?;
    let _lock = StoreLock::take(data)?;
    let mut store = Store::load_strict(data)?;
    let meta = store.instances.entry(instance.id.clone()).or_default();
    change(meta);
    meta.name = meta.name.take().map(|n| n.trim().to_string());
    meta.group = meta
        .group
        .take()
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty());
    if let Some(name) = &meta.name {
        if name.is_empty() {
            return Err("An instance needs a name.".into());
        }
        // Only a new name is checked: an import can share a name, and changing anything
        // else about it must still work.
        let renamed = !name.eq_ignore_ascii_case(&instance.name);
        if renamed
            && all
                .iter()
                .any(|i| i.id != instance.id && i.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("There is already an instance called {name}."));
        }
    }
    store.save(data)?;
    find_in(&list_in(game_home, data), &instance.id)
}

/// Adds a finished run of the game to the instance's play time (by id: a renamed instance keeps
/// it).
pub fn record_play(id: &str, played: Duration) -> Result<(), String> {
    record_play_in(&backend::data_dir(), id, played, SystemTime::now())
}

fn record_play_in(
    data: &Path,
    id: &str,
    played: Duration,
    ended: SystemTime,
) -> Result<(), String> {
    let _lock = StoreLock::take(data)?;
    let mut store = Store::load_strict(data)?;
    let meta = store.instances.entry(id.to_string()).or_default();
    meta.played_secs = meta.played_secs.saturating_add(played.as_secs());
    meta.last_played = ended.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
    store.save(data)
}

/// "12 min", "3 h 05 min", "140 h": the play time as players read it.
pub fn play_time(played: Duration) -> String {
    let minutes = played.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => crate::i18n::tr("under a minute").into(),
        (0, m) => format!("{m} min"),
        (h, m) if h < 100 => format!("{h} h {m:02} min"),
        (h, _) => format!("{h} h"),
    }
}

/// Turns the game's command into this instance: its own game folder, and a pack's mods. The
/// player's answers that hold everywhere follow it in: data collection and No AI as the
/// launcher has them, and options.txt and the offline name when it has none yet.
pub fn apply(cmd: &mut Command, instance: &Instance) -> Result<(), String> {
    instance.horizon()?;
    match instance.kind {
        Kind::Default => return Ok(()),
        Kind::Own => {
            fs::create_dir_all(&instance.home)
                .map_err(|e| format!("{}: {e}", instance.home.display()))?;
            cmd.current_dir(&instance.home)
                .env("HORIZON_HOME", &instance.home);
        }
        Kind::Port | Kind::Pack => modpacks::apply_profile(cmd, &instance.work)?,
    }
    follow_player(&backend::game_home(), &instance.home);
    if instance.kind == Kind::Own {
        sync_once(instance, crate::config_sync::Pass::PreLaunch);
    }
    Ok(())
}

/// One options.txt sync pass for an instance in a sync group (`config_sync`): `PreLaunch`
/// before a game starts (pull only - the file on disk may be a crashed game's torn write),
/// `CleanExit` after one ends cleanly (both directions). Syncing never blocks or fails the
/// game: a problem prints and the group keeps its state for the next pass or
/// `instance sync --status`.
pub fn sync_once(instance: &Instance, pass: crate::config_sync::Pass) {
    let data = backend::data_dir();
    let started_from = match sync_membership_strict(&instance.id) {
        Ok(Some(membership)) => membership,
        Ok(None) => return,
        Err(e) => {
            eprintln!("sync: settings not synced: {e}");
            return;
        }
    };
    if !crate::config_sync::pending(&data, &instance.home, &started_from) {
        return;
    }
    let mut membership = started_from.clone();
    match crate::config_sync::sync(&data, &instance.home, &instance.id, &mut membership, pass) {
        Ok(report) => {
            for line in report.lines() {
                eprintln!("sync: {line}");
            }
            if let Err(e) = sync_persist(&instance.id, &started_from, membership) {
                eprintln!("sync: new baselines not saved: {e}");
            }
        }
        Err(e) => eprintln!("sync: settings not synced: {e}"),
    }
}

/// A guarded `Meta` mutation for sync state (`config_sync`): the same locked, strict,
/// atomic write path every mutator uses, here for the sync membership a pass or a join
/// records. Sync's baselines are the record every pass compares against; losing or
/// half-writing them misattributes changes.
pub fn edit_guarded(id: &str, change: impl FnOnce(&mut Meta)) -> Result<(), String> {
    let data = backend::data_dir();
    let _lock = StoreLock::take(&data)?;
    let mut store = Store::load_strict(&data)?;
    change(store.instances.entry(id.to_string()).or_default());
    store.save(&data)
}

/// Persists the membership a pass produced, but only over the membership the pass started
/// from: if another writer changed it mid-pass (a fresh join, an --off), this errors and
/// the pass's baselines are dropped instead of silently reverting the newer state.
pub fn sync_persist(
    id: &str,
    expected: &crate::config_sync::Sync,
    updated: crate::config_sync::Sync,
) -> Result<(), String> {
    let data = backend::data_dir();
    let _lock = StoreLock::take(&data)?;
    let mut store = Store::load_strict(&data)?;
    let current = store.instances.entry(id.to_string()).or_default();
    if current.sync.as_ref() != Some(expected) {
        return Err(
            "the sync membership changed while the pass ran; its result was NOT saved - the \
             next pass works from the newer membership"
                .to_string(),
        );
    }
    current.sync = Some(updated);
    store.save(&data)
}

/// The instance's sync-group membership, if it's in one (`instance sync`).
pub fn sync_membership(id: &str) -> Option<crate::config_sync::Sync> {
    meta(id).ok().flatten().and_then(|m| m.sync)
}

/// The membership read every sync DECISION uses: a corrupt instances.json is an error the
/// caller surfaces, never a silent "not in a group" that would skip or unprotect a sync.
pub fn sync_membership_strict(id: &str) -> Result<Option<crate::config_sync::Sync>, String> {
    let data = backend::data_dir();
    Ok(Store::load_strict(&data)?
        .instances
        .get(id)
        .and_then(|m| m.sync.clone()))
}

/// An instance's stored `Meta`, if it has one.
fn meta(id: &str) -> Result<Option<Meta>, String> {
    let data = backend::data_dir();
    Ok(Store::load(&data).instances.get(id).cloned())
}

fn follow_player(game_home: &Path, home: &Path) {
    for f in PLAYER_FILES {
        if !home.join(f).exists() && game_home.join(f).is_file() {
            let _ = fs::copy(game_home.join(f), home.join(f));
        }
    }
    let consent = horizon_telemetry::consent::Consent::path(game_home);
    if consent.is_file() {
        let to = horizon_telemetry::consent::Consent::path(home);
        let _ = fs::create_dir_all(to.parent().unwrap());
        let _ = fs::copy(consent, to);
    }
    let no_ai = horizon_core::no_ai::is_on(game_home);
    if horizon_core::no_ai::is_on(home) != no_ai {
        let _ = horizon_core::no_ai::set(home, no_ai);
    }
}

/// A fresh made-up name everywhere the game keeps one: `horizon-player.txt` is per game
/// folder (`PLAYER_FILES`), so the same new name goes to the default home and every
/// instance's — the player stays one player in its worlds. The file's `name:` line and the
/// `Player` + five digits scheme are horizon-client's (`offline_name.rs`).
pub fn new_player_name() -> Result<String, String> {
    new_player_name_in(&backend::game_home(), &backend::data_dir())
}

fn new_player_name_in(game_home: &Path, data: &Path) -> Result<String, String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let name = format!(
        "Player{:05}",
        (nanos ^ u64::from(std::process::id()).rotate_left(32)) % 100_000
    );
    for instance in list_in(game_home, data) {
        if instance.home.is_dir() {
            fs::write(
                instance.home.join("horizon-player.txt"),
                format!("name:{name}\n"),
            )
            .map_err(|e| format!("{}: {e}", instance.home.display()))?;
        }
    }
    Ok(name)
}

#[cfg(test)]
#[path = "instances/tests.rs"]
mod tests;
