//! Instances other launchers keep, found without changing anything there, and copied into new
//! Minecraft: Java Edition instances. Built from the formats' public descriptions only:
//!
//! - Prism Launcher and MultiMC (the same instance format: an instance folder copied from one
//!   works in the other): `instances/<id>/` holds `instance.cfg` (INI, its `name`),
//!   `mmc-pack.json` (`components`, each a `uid` and a `version`: `net.minecraft` is the game,
//!   the others its loader) and the game folder, `minecraft/` or `.minecraft/`.
//!   <https://prismlauncher.org/wiki/getting-started/migrating-multimc/>,
//!   <https://prismlauncher.org/wiki/getting-started/data-location/>,
//!   <https://prismlauncher.org/wiki/overview/troubleshooting/>
//! - The official launcher: `launcher_profiles.json`'s `profiles`, each a `name`, a `type`
//!   (`custom`, `latest-release`, `latest-snapshot`), the version it plays (`lastVersionId`, an
//!   id of `versions/<id>/<id>.json`) and its game folder (`gameDir`, else the launcher's own).
//!   <https://minecraft.wiki/w/Launcher_profiles.json>
//! - The CurseForge app: its modding folder (`~/curseforge/minecraft` on Windows,
//!   `~/Documents/curseforge/minecraft` on macOS and Linux) keeps each modpack in
//!   `Instances/<name>/`, the game folder itself beside the app's `minecraftinstance.json` and
//!   `.curseclient`.
//!   <https://support.curseforge.com/support/solutions/articles/9000218572-minecraft-getting-started>,
//!   <https://support.curseforge.com/support/solutions/articles/9000238895-how-to-move-your-minecraft-modding-folder>,
//!   <https://help.akliz.net/docs/make-a-curseforge-launcher-modpack-and-server-pack>
//! - The Modrinth App: its folder (`ModrinthApp`, `com.modrinth.theseus` before 0.8.0) keeps each
//!   instance's game folder in `profiles/<name>/`.
//!   <https://support.modrinth.com/en/articles/8797641-modrinth-app-storage-folder-location>,
//!   <https://github.com/modrinth/code/issues/5825>
//! - ATLauncher: no public page describes the files of an instance, so this follows what real
//!   instances show. Four `instance.json` files that players committed to public repositories
//!   (`Benbentwo-Games/CLIENT-CustomModPack`, `Zencal/cobbleverse-neoforge-zen`,
//!   `Shadowdragon019/The-Break-Engineer-Modpack`, `Phremic/Gobbomon-Forge`) sit at the root of
//!   an instance folder, beside its `config/`, `saves/` and other game files, so that folder is
//!   the game folder. They agree on `id` (the Minecraft version), `launcher.name` and
//!   `launcher.loaderVersion` (a `type` of `Forge` or `NeoForge` and a `version`). Fabric and
//!   Quilt never appear in them: those two names come from the loader types the ATLauncher wiki
//!   lists for packs (<https://wiki.atlauncher.com/pack-admin/xml/loaders/>), and an instance
//!   whose type is none of the four copies without a loader. A user's guide shows the instances
//!   in a folder named `instances` (<https://github.com/Griefed/ServerPackCreator>, README).
//!   Every other field is ignored.
//!
//! Neither the CurseForge app nor the Modrinth App describes where it records an instance's
//! Minecraft version, so the player names it when copying one.
use crate::instances::{self, Instance};
use crate::loaders;
use crate::sources::{self, Folders, Os};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const OFFICIAL: &str = "the official launcher";

/// A mod loader and its version, as the other launcher names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loader {
    /// `fabric`, `quilt`, `neoforge` or `forge`.
    pub name: &'static str,
    pub version: String,
}

/// An instance found in another launcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub launcher: &'static str,
    pub name: String,
    /// The Minecraft version: an id (`1.21.1`), `latest` or `latest-snapshot`; none when the
    /// launcher keeps it where Horizon doesn't read.
    pub minecraft: Option<String>,
    pub loader: Option<Loader>,
    /// The player's own notes about it, when the launcher keeps them (Prism/MultiMC's
    /// instance.cfg `notes`).
    pub notes: Option<String>,
    /// Its game folder: saves, mods, packs, options.
    pub game: PathBuf,
    /// Its icon file, when the launcher keeps one for the instance (Prism/MultiMC):
    /// [`copy_game`] puts it at the new home's `icon.png`, which its card then shows.
    pub icon: Option<PathBuf>,
    /// The game folder is the launcher's own (the official launcher's default): only what an
    /// instance holds is copied, not the launcher's versions, libraries and assets.
    pub shared: bool,
}

/// What a game folder shared with a launcher gives a new instance.
const SHARED: [&str; 9] = [
    "saves",
    "mods",
    "config",
    "resourcepacks",
    "shaderpacks",
    "screenshots",
    "options.txt",
    "servers.dat",
    "optionsshaders.txt",
];
/// What is never copied from an instance's own game folder: logs, the CurseForge app's own
/// files, and the BlueMap web maps the game asks for tiles around the player
/// (`horizon_client_render::bluemap::SERVERS_FILE`): only the player names those, never a pack
/// the other launcher installed.
const SKIPPED: [&str; 10] = [
    "logs",
    "crash-reports",
    // Launcher identities and sessions are not part of an imported game instance.
    "accounts.json",
    "launcher_accounts.json",
    "launcher_profiles.json",
    "session.json",
    "minecraftinstance.json",
    ".curseclient",
    "horizon-bluemap.txt",
    // Far terrain's copies of what servers sent, and of their web maps.
    "server-terrain",
];
const CURSEFORGE: &str = "the CurseForge app";
const MODRINTH_APP: &str = "the Modrinth App";
const ATLAUNCHER: &str = "ATLauncher";

fn loader_of_uid(uid: &str) -> Option<&'static str> {
    match uid {
        "net.fabricmc.fabric-loader" => Some("fabric"),
        "org.quiltmc.quilt-loader" => Some("quilt"),
        "net.neoforged" => Some("neoforge"),
        "net.minecraftforge" => Some("forge"),
        _ => None,
    }
}

/// The text of another launcher's settings or metadata file (INI or JSON, kilobytes in
/// practice), capped like every read of a file its folder owns (untrusted.rs): past the
/// settings cap it is unreadable, so the scan reads the folder as holding no importable
/// instance there, never read whole. An import only ever reads another launcher's folder.
fn read_meta(path: &Path) -> Option<String> {
    crate::untrusted::read_string_capped(path, crate::untrusted::MAX_SETTINGS).ok()
}

/// `key=value` of an INI file's lines, outside any section or in `[General]`.
fn ini_value(text: &str, key: &str) -> Option<String> {
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s;
            continue;
        }
        if !matches!(section, "" | "General") {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// One Prism or MultiMC instance folder.
pub fn prism_instance(dir: &Path, launcher: &'static str) -> Option<Found> {
    let pack: Value = serde_json::from_str(&read_meta(&dir.join("mmc-pack.json"))?).ok()?;
    let components = pack["components"].as_array()?;
    let version = |uid: &str| {
        components
            .iter()
            .find(|c| c["uid"] == uid)
            .and_then(|c| c["version"].as_str())
            .map(String::from)
    };
    let minecraft = version("net.minecraft")?;
    let loader = components.iter().find_map(|c| {
        Some(Loader {
            name: loader_of_uid(c["uid"].as_str()?)?,
            version: c["version"].as_str()?.to_string(),
        })
    });
    let game = ["minecraft", ".minecraft"]
        .into_iter()
        .map(|g| dir.join(g))
        .find(|g| g.is_dir())
        .unwrap_or_else(|| dir.join("minecraft"));
    let cfg = read_meta(&dir.join("instance.cfg"));
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let name = cfg
        .as_deref()
        .and_then(|t| ini_value(t, "name"))
        .filter(|n| !n.is_empty())
        .unwrap_or(folder);
    Some(Found {
        launcher,
        name,
        minecraft: Some(minecraft),
        loader,
        notes: cfg
            .as_deref()
            .and_then(|t| ini_value(t, "notes"))
            .map(|n| qt_unescape(&n)),
        icon: prism_icon(dir, cfg.as_deref()),
        game,
        shared: false,
    })
}

/// Qt's INI writer (Prism/MultiMC's instance.cfg) escapes a backslash as `\\` and a newline
/// as `\n`; anything else stays as written. Unescaped in ONE pass, left to right: two global
/// replaces are not order-safe - stored `C:\\new` (a real Windows path in notes) would lose
/// the second backslash and its `n` to a phantom newline (review 15:09).
fn qt_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            // Not one of Qt's two escapes: kept literally.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A Prism/MultiMC instance's icon file: its own `icon.png`, else the `iconKey` of its
/// instance.cfg looked up in the launcher's shared `icons/` folder (beside `instances/`),
/// else none (its card falls back to its mark, like any instance without a picture).
fn prism_icon(dir: &Path, cfg: Option<&str>) -> Option<PathBuf> {
    let own = dir.join("icon.png");
    if own.is_file() {
        return Some(own);
    }
    let key = cfg.and_then(|t| ini_value(t, "iconKey"))?;
    // iconKeys are plain names ("steelfeathers"). A path-like one (`../`, an absolute
    // Windows key) would escape `icons/`, and an import only ever reads inside the folder
    // it was given - reject it rather than follow it.
    if key.is_empty()
        || key.contains("..")
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '+' | '.' | '-'))
    {
        return None;
    }
    let instances = dir.parent()?;
    let root = if instances.file_name()? == "instances" {
        instances.parent()?
    } else {
        instances
    };
    ["png", "jpg", "jpeg"]
        .iter()
        .map(|ext| root.join("icons").join(format!("{key}.{ext}")))
        .find(|i| i.is_file())
}

/// Every instance in a Prism or MultiMC folder (its root, or its `instances/` itself).
pub fn prism_instances(root: &Path, launcher: &'static str) -> Vec<Found> {
    let instances = if root.join("instances").is_dir() {
        root.join("instances")
    } else {
        root.to_path_buf()
    };
    let mut found: Vec<Found> = fs::read_dir(&instances)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| prism_instance(&e.path(), launcher))
        .collect();
    found.sort_by_key(|f| f.name.to_lowercase());
    found
}

/// The game version and loader a version id of the official launcher plays: a loader's
/// profile names the game's version in `inheritsFrom`, and the loader in its id
/// (`fabric-loader-0.16.9-1.21.1`, `quilt-loader-0.27.1-1.21.1`, `neoforge-21.1.77`,
/// `1.20.1-forge-47.3.0`).
fn official_version(root: &Path, id: &str) -> (String, Option<Loader>) {
    let file = root.join("versions").join(id).join(format!("{id}.json"));
    let parent = read_meta(&file)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["inheritsFrom"].as_str().map(String::from));
    let Some(minecraft) = parent else {
        return (id.to_string(), None);
    };
    let after = |prefix: &str| {
        id.strip_prefix(prefix)
            .map(|rest| rest.strip_suffix(&format!("-{minecraft}")).unwrap_or(rest))
            .map(String::from)
    };
    let loader = after("fabric-loader-")
        .map(|v| ("fabric", v))
        .or_else(|| after("quilt-loader-").map(|v| ("quilt", v)))
        .or_else(|| after("neoforge-").map(|v| ("neoforge", v)))
        .or_else(|| {
            id.split_once("-forge-")
                .map(|(_, v)| ("forge", v.to_string()))
        })
        .map(|(name, version)| Loader { name, version });
    (minecraft, loader)
}

/// The official launcher's profiles in its folder `root`.
pub fn official_profiles(root: &Path) -> Vec<Found> {
    let Some(text) = read_meta(&root.join("launcher_profiles.json")) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut found: Vec<Found> = json["profiles"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, p)| {
            let kind = p["type"].as_str().unwrap_or("custom");
            let id = p["lastVersionId"].as_str().unwrap_or_default();
            let (minecraft, loader): (String, _) = match kind {
                "latest-release" => ("latest".to_string(), None),
                "latest-snapshot" => ("latest-snapshot".to_string(), None),
                _ if id.is_empty() => return None,
                _ => official_version(root, id),
            };
            let name = p["name"].as_str().unwrap_or_default().trim();
            let name = match (name, kind) {
                ("", "latest-release") => "Latest release".to_string(),
                ("", "latest-snapshot") => "Latest snapshot".to_string(),
                ("", _) => id.to_string(),
                (n, _) => n.to_string(),
            };
            let game = p["gameDir"]
                .as_str()
                .filter(|d| !d.is_empty())
                .map(PathBuf::from);
            Some(Found {
                launcher: OFFICIAL,
                name,
                minecraft: Some(minecraft),
                loader,
                notes: None,
                icon: None,
                shared: game.as_ref().is_none_or(|g| g == root),
                game: game.unwrap_or_else(|| root.to_path_buf()),
            })
        })
        .collect();
    found.sort_by_key(|f| f.name.to_lowercase());
    found
}

/// The game folders in `dir` (each folder in it that holds one), as `launcher`'s instances.
fn game_folders(dir: &Path, launcher: &'static str) -> Vec<Found> {
    let mut found: Vec<Found> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            ["saves", "mods", "options.txt", "resourcepacks", "config"]
                .iter()
                .any(|f| p.join(f).exists())
        })
        .filter_map(|game| {
            let mut found = Found {
                launcher,
                name: game.file_name()?.to_string_lossy().into_owned(),
                minecraft: None,
                loader: None,
                notes: None,
                icon: None,
                game,
                shared: false,
            };
            if launcher == CURSEFORGE {
                read_curseforge_json(&mut found);
            }
            Some(found)
        })
        .collect();
    found.sort_by_key(|f| f.name.to_lowercase());
    found
}

/// The CurseForge app's own record beside the game folder: the Minecraft version and the mod
/// loader (`"baseModLoader": {"name": "forge-47.2.0"}`), when it says them.
fn read_curseforge_json(found: &mut Found) {
    let Some(text) = read_meta(&found.game.join("minecraftinstance.json")) else {
        return;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    if let Some(v) = json["gameVersion"].as_str().filter(|s| !s.is_empty()) {
        found.minecraft = Some(v.to_string());
    }
    if let Some((kind, version)) = json["baseModLoader"]["name"]
        .as_str()
        .and_then(|n| n.split_once('-'))
    {
        if let Some(kind) = ["fabric", "quilt", "forge", "neoforge"]
            .into_iter()
            .find(|k| *k == kind)
        {
            found.loader = Some(Loader {
                name: kind,
                version: version.to_string(),
            });
        }
    }
}

/// The CurseForge app's instances: in its modding folder's `Instances/`.
pub fn curseforge_instances(root: &Path) -> Vec<Found> {
    game_folders(&root.join("Instances"), CURSEFORGE)
}

/// The Modrinth App's instances: in its folder's `profiles/`.
pub fn modrinth_app_profiles(root: &Path) -> Vec<Found> {
    game_folders(&root.join("profiles"), MODRINTH_APP)
}

/// The loader of an ATLauncher instance: its `launcher.loaderVersion` holds a `type` and a
/// `version`. Forge and NeoForge are what real instances show; Fabric and Quilt are the names the
/// wiki lists. Anything else is no loader.
fn atlauncher_loader(launcher: &Value) -> Option<Loader> {
    let entry = launcher.get("loaderVersion")?;
    let kind = entry.get("type")?.as_str()?.trim();
    let version = entry.get("version")?.as_str()?.trim();
    let name = ["fabric", "quilt", "neoforge", "forge"]
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(kind))?;
    (!version.is_empty()).then(|| Loader {
        name,
        version: version.to_string(),
    })
}

/// An ATLauncher instance: the folder holding an `instance.json` that has an `id` (the Minecraft
/// version) and a `launcher` object. The folder is the game folder.
pub fn atlauncher_instance(dir: &Path) -> Option<Found> {
    let text = read_meta(&dir.join("instance.json"))?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let minecraft = json.get("id")?.as_str()?.trim();
    let launcher = json.get("launcher").filter(|l| l.is_object())?;
    if minecraft.is_empty() {
        return None;
    }
    let name = launcher
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(Found {
        launcher: ATLAUNCHER,
        name,
        minecraft: Some(minecraft.to_string()),
        loader: atlauncher_loader(launcher),
        notes: None,
        icon: None,
        game: dir.to_path_buf(),
        shared: false,
    })
}

/// The ATLauncher instances under `root`: in its `instances` folder (any capitalisation) when it
/// has one, else directly in `root`.
pub fn atlauncher_instances(root: &Path) -> Vec<Found> {
    let children = |dir: &Path| -> Vec<PathBuf> {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    let dir = children(root)
        .into_iter()
        .find(|p| {
            p.is_dir()
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("instances"))
        })
        .unwrap_or_else(|| root.to_path_buf());
    let mut found: Vec<Found> = children(&dir)
        .iter()
        .filter_map(|p| atlauncher_instance(p))
        .collect();
    found.sort_by_key(|f| f.name.to_lowercase());
    found
}

/// What one folder holds: an official launcher's profiles, a Prism or MultiMC root (or its
/// `instances/`), the CurseForge app's modding folder, the Modrinth App's folder, or a single
/// instance folder.
pub fn in_folder(dir: &Path, launcher: Option<&'static str>) -> Vec<Found> {
    if dir.join("launcher_profiles.json").is_file() {
        return official_profiles(dir);
    }
    if dir.join("minecraftinstance.json").is_file() {
        let parent = dir.parent().unwrap_or(dir);
        let name = dir.file_name();
        return game_folders(parent, CURSEFORGE)
            .into_iter()
            .filter(|f| f.game.file_name() == name)
            .collect();
    }
    if dir.join("instance.json").is_file() {
        return atlauncher_instance(dir).into_iter().collect();
    }
    let atlauncher = atlauncher_instances(dir);
    if !atlauncher.is_empty() {
        return atlauncher;
    }
    if dir.join("Instances").is_dir() {
        return curseforge_instances(dir);
    }
    if dir.join("profiles").is_dir() {
        return modrinth_app_profiles(dir);
    }
    let named = |names: &[&str]| {
        dir.ancestors()
            .filter_map(Path::file_name)
            .any(|n| names.iter().any(|m| n == *m))
    };
    let launcher = launcher.unwrap_or(if named(&["multimc", "MultiMC"]) {
        "MultiMC"
    } else if named(&["PrismLauncher"]) {
        "Prism Launcher"
    } else {
        "Prism Launcher or MultiMC"
    });
    match prism_instance(dir, launcher) {
        Some(one) => vec![one],
        None => prism_instances(dir, launcher),
    }
}

/// Every instance the launchers on this computer keep in their default folders.
pub fn scan(os: Os, folders: &Folders) -> Vec<Found> {
    let mut found = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for (launcher, dir) in sources::known_folders(os, folders) {
        if seen.contains(&dir) || !dir.is_dir() {
            continue;
        }
        seen.push(dir.clone());
        match launcher {
            OFFICIAL => found.extend(official_profiles(&dir)),
            "Prism Launcher" | "MultiMC" => found.extend(prism_instances(&dir, launcher)),
            "Modrinth App" => found.extend(modrinth_app_profiles(&dir)),
            ATLAUNCHER => found.extend(atlauncher_instances(&dir)),
            _ => {}
        }
    }
    found.extend(
        curseforge_folders(os, folders)
            .iter()
            .flat_map(|dir| curseforge_instances(dir)),
    );
    found
}

/// The CurseForge app's default modding folder on `os`.
pub fn curseforge_folders(os: Os, folders: &Folders) -> Vec<PathBuf> {
    match os {
        Os::Windows => vec![folders.home.join("curseforge/minecraft")],
        Os::MacOs | Os::Linux => vec![folders.home.join("Documents/curseforge/minecraft")],
    }
}

/// Copies `found`'s game folder into `to`: all of it from an instance's own folder but its
/// logs, and only what an instance holds from a folder shared with the launcher. Nothing in
/// the other launcher's folder changes. Links are not followed: one pointing outside the
/// folder would copy somewhere the import was never asked to look.
pub fn copy_game(found: &Found, to: &Path) -> std::io::Result<()> {
    copy_game_skipping(found, to, false)
}

/// `copy_game`, optionally leaving `mods/` behind (a copy whose mods could never load).
pub fn copy_game_skipping(found: &Found, to: &Path, skip_mods: bool) -> std::io::Result<()> {
    let source = fs::symlink_metadata(&found.game)?;
    if source.file_type().is_symlink() || !source.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the source game folder is not a real directory",
        ));
    }
    reject_copy_overlap(&found.game, to)?;
    fs::create_dir_all(to)?;
    let entries = fs::read_dir(&found.game)?;
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if skip_mods && name == "mods" {
            continue;
        }
        let wanted = if found.shared {
            SHARED.contains(&name.as_ref())
        } else {
            !SKIPPED.contains(&name.as_ref())
                && ![
                    "accounts.json",
                    "launcher_accounts.json",
                    "launcher_profiles.json",
                    "session.json",
                    "msa_token.json",
                ]
                .iter()
                .any(|identity| name.eq_ignore_ascii_case(identity))
        };
        if !wanted {
            continue;
        }
        if kind.is_dir() {
            copy_dir_no_links(&entry.path(), &to.join(&file_name))?;
        } else {
            fs::copy(entry.path(), to.join(&file_name))?;
        }
    }
    // The instance's icon from its launcher's folder; a link is never followed (the same
    // reason the game folder's links stay behind). It is cosmetic: a missing or unreadable
    // one skips quietly, it never fails the import.
    if let Some(icon) = &found.icon {
        let carried = icon
            .symlink_metadata()
            .map(|meta| meta.is_file() && !meta.file_type().is_symlink())
            .unwrap_or(false);
        if carried {
            let _ = fs::copy(icon, to.join(crate::instances::PICTURE));
        }
    }
    Ok(())
}

/// Resolve the existing ancestor before checking a not-yet-created destination.
fn copy_destination(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut ancestor = absolute.as_path();
    let mut missing = Vec::new();
    while !ancestor.try_exists()? {
        missing.push(
            ancestor
                .file_name()
                .ok_or_else(|| std::io::Error::other("invalid copy destination"))?
                .to_os_string(),
        );
        ancestor = ancestor
            .parent()
            .ok_or_else(|| std::io::Error::other("invalid copy destination"))?;
    }
    let mut resolved = fs::canonicalize(ancestor)?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn reject_copy_overlap(from: &Path, to: &Path) -> std::io::Result<()> {
    let source = fs::canonicalize(from)?;
    let target = copy_destination(to)?;
    if source.starts_with(&target) || target.starts_with(&source) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "source and destination folders overlap",
        ));
    }
    Ok(())
}

/// A recursive copy that leaves linked files and folders out: an import must only ever read
/// inside the folder it was given.
fn copy_dir_no_links(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir_no_links(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// The loader `found` runs, when this launcher installs it: at the same version. A Forge or
/// NeoForge whose Minecraft predates the installer driver's 1.13 layout stays blocked
/// (`forge_install::supports`), as Play could never start it.
pub fn loader(found: &Found) -> Option<loaders::Loader> {
    let l = found.loader.as_ref()?;
    let kind = loaders::Kind::parse(l.name).ok()?;
    if !kind.installable() {
        return None;
    }
    if kind.maven().is_some()
        && found
            .minecraft
            .as_deref()
            .is_some_and(|m| !crate::forge_install::supports(m))
    {
        return None;
    }
    Some(loaders::Loader {
        kind,
        version: l.version.clone(),
    })
}

/// The mod jars a copy of `found` would carry: the `.jar` files in its mods folder (links are
/// never followed).
fn mod_jars(found: &Found) -> usize {
    fs::read_dir(found.game.join("mods"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| e.path().extension().is_some_and(|x| x == "jar"))
        .count()
}

/// Why `found`'s mods would never load in a copy, when they would not: the loader they need is
/// one this launcher doesn't install, or a Forge/NeoForge whose Minecraft predates the
/// installer driver's 1.13 layout, or none is recorded at all. Vanilla Minecraft ignores
/// everything in `mods/`, so copying the jars without saying so would look like the mods came
/// along when they did not.
pub fn mods_blocked(found: &Found) -> Option<String> {
    let jars = mod_jars(found);
    if jars == 0 {
        return None;
    }
    let Some(l) = found.loader.as_ref() else {
        return Some(format!(
            "{} comes with {jars} mod(s), but {} records no mod loader for it: plain Minecraft doesn't load mods, and which loader they need is unknown.",
            found.name, found.launcher
        ));
    };
    match crate::loaders::Kind::parse(l.name) {
        Ok(k) if k.installable() => {
            if k.maven().is_some()
                && found
                    .minecraft
                    .as_deref()
                    .is_some_and(|m| !crate::forge_install::supports(m))
            {
                Some(format!(
                    "{}'s {jars} mod(s) need {} {}, but {} before 1.13 predates the install layout this launcher drives: without {} they never load.",
                    found.name, l.name, l.version, k.name(), l.name
                ))
            } else {
                None
            }
        }
        _ => Some(format!(
            "{}'s {jars} mod(s) need {} {}, which this launcher doesn't install: without {} they never load.",
            found.name, l.name, l.version, l.name
        )),
    }
}

/// A new Java instance named `name` playing what `found` plays (or `minecraft`, the version the
/// player names), with its loader when Horizon installs it ([`loader`]) and a copy of its game
/// folder. `with_mods` copies its mods too: refused when they could never load
/// ([`mods_blocked`]), so a copy is never silent about losing them - pass `false` to copy
/// everything but the mods instead.
pub fn import(
    found: &Found,
    name: &str,
    minecraft: Option<&str>,
    with_mods: bool,
) -> Result<Instance, String> {
    import_in(
        found,
        name,
        minecraft,
        with_mods,
        &ImportStore {
            game_home: &crate::backend::game_home(),
            data: &crate::backend::data_dir(),
            versions: &crate::minecraft_versions::load,
            rollback: &|id| instances::delete(id).map(|_| ()),
            copy: &copy_game_skipping,
        },
    )
}

// Keep the production delete wrapper (including saved selection cleanup) on rollback.
struct ImportStore<'a> {
    game_home: &'a Path,
    data: &'a Path,
    versions: &'a dyn Fn() -> Result<crate::minecraft_versions::Versions, String>,
    rollback: &'a dyn Fn(&str) -> Result<(), String>,
    copy: &'a dyn Fn(&Found, &Path, bool) -> std::io::Result<()>,
}
fn import_in(
    found: &Found,
    name: &str,
    minecraft: Option<&str>,
    with_mods: bool,
    store: &ImportStore<'_>,
) -> Result<Instance, String> {
    let ImportStore {
        game_home,
        data,
        versions,
        rollback,
        copy,
    } = store;
    let Some(minecraft) = minecraft.or(found.minecraft.as_deref()) else {
        return Err(format!(
            "{} doesn't say which Minecraft version {} plays here: name it with --minecraft.",
            found.launcher, found.name
        ));
    };
    if with_mods {
        if let Some(why) = mods_blocked(found) {
            return Err(format!(
                "{why} Copy everything but the mods with --no-mods."
            ));
        }
    }
    // Refuse before reserving a new instance inside the original game folder.
    let source = fs::canonicalize(&found.game)
        .map_err(|e| format!("Could not copy {}: {e}", found.game.display()))?;
    let destination = copy_destination(game_home).map_err(|e| e.to_string())?;
    if destination.starts_with(&source) {
        return Err("source and destination folders overlap".into());
    }
    let versions = versions()?;
    let version = versions.find(minecraft)?.id.clone();
    let instance = instances::create_in(game_home, data, name, None, Some(&version))?;
    if let Err(e) = copy(found, &instance.home, !with_mods) {
        let mut error = format!("Could not copy {}: {e}", found.game.display());
        if let Err(cleanup) = rollback(&instance.id) {
            error.push_str(&format!(
                "; could not remove partial instance {}: {cleanup}",
                instance.id
            ));
        }
        return Err(error);
    }
    let loader = loader(found).map(|mut l| {
        // Name the build the way its Maven artifact does, so the installer download resolves
        // (`loaders::maven_version`).
        l.version = crate::loaders::maven_version(l.kind, minecraft, &l.version);
        l
    });
    let notes = found.notes.clone();
    if loader.is_some() || notes.is_some() {
        // edit returns the instance as written, so the caller (and --json) never sees the
        // pre-edit snapshot.
        let edited = instances::edit_in(game_home, data, &instance.id, |m| {
            if let Some(l) = loader {
                m.java.get_or_insert_with(Default::default).loader = Some(l);
            }
            m.notes = notes;
        });
        return edited.map_err(|mut error| {
            if let Err(cleanup) = rollback(&instance.id) {
                error.push_str(&format!(
                    "; could not remove partial instance {}: {cleanup}",
                    instance.id
                ));
            }
            error
        });
    }
    Ok(instance)
}

#[cfg(test)]
mod tests;
