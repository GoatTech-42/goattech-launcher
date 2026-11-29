//! A file dropped on the window (or given to `instance import`): what it is, and an instance
//! made from a shared one.
//!
//! - A `.mrpack` that needs no mod loader (only `minecraft` in its dependencies), such as
//!   [`crate::export`] writes, or a `.zip` laid out as a game folder: a new instance. Its
//!   `overrides/` (and `client-overrides/`) go into the instance's folder; each of its `files`
//!   is downloaded from Modrinth and checked against its SHA-512 (`browser::download`).
//! - A `.mrpack` for a mod loader, or a CurseForge modpack zip (`manifest.json`): a Java
//!   modpack, for the Modpacks import (`modpacks::import`).
//! - A zip with `pack.mcmeta`: a data pack (`data/`) or a resource pack; with `shaders/`, or a
//!   `.hshader`: a shader pack.
//!
//! Only what an instance holds is taken from a shared zip ([`crate::export::FILES`],
//! [`crate::export::FOLDERS`], `saves/`), and every path is checked to stay inside its folder.
use crate::browser::{download, FileRef};
use crate::export::{FILES, FOLDERS};
use crate::instances::{self, Instance};
use crate::packs;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const INDEX: &str = "modrinth.index.json";
/// The `.mrpack` folders copied into the game folder; `server-overrides/` is a server's.
const OVERRIDES: [&str; 2] = ["overrides/", "client-overrides/"];

/// The most a shared instance or a `.mrpack` may unpack to, in bytes: far past any real pack,
/// so an archive that claims small files but keeps producing them is refused instead of
/// filling the disk.
/// The most an import may unpack from its archive: 8 GiB. This bounds what the archive itself
/// unpacks to; the files an index lists are downloaded before the archive's own files land,
/// each bounded on its own, so it is not a promise about an import's total size. Downloads run
/// before the archive's files are unpacked, so an archive the budget later refuses has already
/// cost its downloads; checking the budget first would mean inflating every entry twice.
pub const MAX_IMPORT: u64 = 8 << 30;

/// What a dropped file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// A shared instance: a new instance is made from it.
    Instance,
    /// A Java modpack, for the Modpacks import (CurseForge zips; explicit port flow).
    Modpack,
    /// A .mrpack with a mod loader: becomes a Java instance of its own (Fabric or Quilt);
    /// Forge and NeoForge packs are refused with the reason.
    JavaModpack,
    /// A resource or shader pack, for the selected instance.
    Pack(packs::Kind),
    /// A data pack: it goes into a world.
    DataPack,
}

fn open(file: &Path) -> Result<zip::ZipArchive<fs::File>, String> {
    fs::File::open(file)
        .ok()
        .and_then(|f| zip::ZipArchive::new(f).ok())
        .ok_or_else(|| format!("{} is not a zip file that can be read.", name_of(file)))
}

fn name_of(file: &Path) -> String {
    file.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_index(zip: &mut zip::ZipArchive<fs::File>) -> Result<serde_json::Value, String> {
    let mut text = Vec::new();
    zip.by_name(INDEX)
        .map_err(|_| format!("It has no {INDEX}: not a .mrpack."))?
        .take(16 << 20)
        .read_to_end(&mut text)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&text).map_err(|e| format!("{INDEX}: {e}"))
}

/// What `file` is, from its name and what is inside.
pub fn what(file: &Path) -> Result<Dropped, String> {
    let name = name_of(file);
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        Some("hshader") => return Ok(Dropped::Pack(packs::Kind::Shader)),
        Some("mrpack") => {
            let index = read_index(&mut open(file)?)?;
            let loaders = index["dependencies"]
                .as_object()
                .is_some_and(|d| d.keys().any(|k| k != "minecraft"));
            return Ok(match loaders {
                true => Dropped::JavaModpack,
                false => Dropped::Instance,
            });
        }
        Some("zip") => {}
        _ => {
            return Err(format!(
                "{name} can't be imported: drop a .mrpack, a .zip or a .hshader."
            ));
        }
    }
    let zip = open(file)?;
    let has = |n: &str| zip.index_for_name(n).is_some();
    let names: Vec<_> = zip
        .file_names()
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let under = |p: &str| names.iter().any(|n| n.starts_with(p));
    if has("manifest.json") && !has("pack.mcmeta") {
        return Ok(Dropped::Modpack);
    }
    if has("pack.mcmeta") {
        return Ok(match under("data/") {
            true => Dropped::DataPack,
            false => Dropped::Pack(packs::Kind::Resource),
        });
    }
    if under("shaders/") {
        return Ok(Dropped::Pack(packs::Kind::Shader));
    }
    if FILES.iter().any(|f| has(f))
        || under("saves/")
        || FOLDERS.iter().any(|f| under(&format!("{f}/")))
    {
        return Ok(Dropped::Instance);
    }
    Err(format!(
        "{name} is neither a pack nor a shared instance: nothing in it that GoatTech reads."
    ))
}

/// Where an archive entry goes in the instance's folder, when it is one an instance holds and
/// stays inside it.
fn target(home: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if relative.ends_with('/') || !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let top = relative.split('/').next()?;
    let kept = FILES.contains(&relative)
        || (relative.contains('/') && (FOLDERS.contains(&top) || top == "saves"));
    kept.then(|| home.join(path))
}

/// Makes a new instance from a shared one: `file` is a `.mrpack` without mod loaders or a game
/// folder `.zip`. Named after the pack (or the file), with "(2)" when the name is taken.
pub fn import_instance(file: &Path, progress: &dyn Fn(&str, f32)) -> Result<Instance, String> {
    import_into(file, progress, &|name| instances::create(name, None))
}

/// [`import_instance`] with the instance made by `create`.
pub fn import_into(
    file: &Path,
    progress: &dyn Fn(&str, f32),
    create: &dyn Fn(&str) -> Result<Instance, String>,
) -> Result<Instance, String> {
    if what(file)? != Dropped::Instance {
        return Err(format!("{} is not a shared instance.", name_of(file)));
    }
    let mut zip = open(file)?;
    let mrpack = zip.index_for_name(INDEX).is_some();
    let index = match mrpack {
        true => Some(read_index(&mut zip)?),
        false => None,
    };
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Imported".into());
    let base = index
        .as_ref()
        .and_then(|i| i["name"].as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or(stem);
    let instance = create_named(&base, create)?;
    let home = instance.home.clone();
    let filled = fill(&mut zip, index.as_ref(), &home, progress, MAX_IMPORT);
    if let Err(e) = filled {
        return Err(cleanup_failed_import(&home, e));
    }
    Ok(instance)
}

/// Keep the extraction error, and identify partial files when cleanup fails too.
fn cleanup_failed_import(home: &Path, mut error: String) -> String {
    if let Err(cleanup) = fs::remove_dir_all(home) {
        error.push_str(&format!(
            "; could not remove partial import {}: {cleanup}",
            home.display()
        ));
    }
    error
}

/// Try the usual collision suffixes, retaining the cause when no creation succeeds.
fn create_named<T>(
    base: &str,
    mut create: impl FnMut(&str) -> Result<T, String>,
) -> Result<T, String> {
    let mut last_error = String::new();
    for n in 1..20 {
        let name = match n {
            1 => base.to_string(),
            n => format!("{base} ({n})"),
        };
        match create(&name) {
            Ok(instance) => return Ok(instance),
            Err(error) => last_error = error,
        }
    }
    Err(format!(
        "Could not make an instance called {base}: {last_error}"
    ))
}

/// Where an archive entry goes in a Java Edition instance's folder: the folders and files a
/// copy from another launcher keeps (`other_launchers::SHARED`), and nothing else, each
/// checked to stay inside the folder exactly as [`target`] does.
fn java_target(home: &Path, relative: &str) -> Option<PathBuf> {
    const FILES: [&str; 3] = ["options.txt", "servers.dat", "optionsshaders.txt"];
    const FOLDERS: [&str; 6] = [
        "saves",
        "mods",
        "config",
        "resourcepacks",
        "shaderpacks",
        "screenshots",
    ];
    let path = Path::new(relative);
    if relative.ends_with('/') || !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let top = relative.split('/').next()?;
    let kept = FILES.contains(&relative) || (relative.contains('/') && FOLDERS.contains(&top));
    kept.then(|| home.join(path))
}

/// A loader a `.mrpack` asks for, as its `dependencies` name it.
fn pack_loader(
    deps: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<(String, String)>, String> {
    let declared: Vec<_> = ["fabric-loader", "quilt-loader", "forge", "neoforge"]
        .into_iter()
        .filter(|key| deps.contains_key(*key))
        .collect();
    if declared.len() > 1 {
        return Err("This .mrpack declares more than one mod loader; no loader was chosen.".into());
    }
    for key in declared {
        if !deps[key].as_str().is_some_and(|v| !v.trim().is_empty()) {
            return Err(format!("Its {INDEX} has no valid version for {key}."));
        }
    }
    for (key, kind) in [("fabric-loader", "fabric"), ("quilt-loader", "quilt")] {
        if let Some(version) = deps.get(key).and_then(|v| v.as_str()) {
            return Ok(Some((kind.to_string(), version.to_string())));
        }
    }
    for key in ["forge", "neoforge"] {
        if let Some(version) = deps.get(key).and_then(|v| v.as_str()) {
            return Err(format!(
                "This .mrpack needs {key} {version}: importing Forge or NeoForge .mrpack \
                 files is not supported. A new Java instance can install {key} itself."
            ));
        }
    }
    Ok(None)
}

/// A `.mrpack` with a mod loader becomes a Minecraft: Java Edition instance of its own: its
/// mods, resource packs, settings and saves copied and downloaded as they are, nothing
/// ported. The loader (Fabric or Quilt) is set on the instance and installed on the first
/// Play, as for any Modded instance. The pack's Minecraft version must be one Mojang lists:
/// it is never guessed. The new instance never overwrites one that exists (a "(2)" name is
/// taken instead), and a failed import removes the half-made instance's folder.
///
/// `resolve` names the Minecraft version id a pack version means, `choose` checks the
/// loader against its service and `create` makes the Java instance with its loader; the
/// first two reach the network in the launcher and all three are faked in tests.
pub fn import_java_instance_with(
    file: &Path,
    progress: &dyn Fn(&str, f32),
    resolve: &dyn Fn(&str) -> Result<String, String>,
    choose: &dyn Fn(&str, &str, &str) -> Result<crate::loaders::Loader, String>,
    create: &dyn Fn(&str, &str, crate::loaders::Loader) -> Result<Instance, String>,
) -> Result<Instance, String> {
    let mut zip = open(file)?;
    let index = read_index(&mut zip)?;
    let deps = index["dependencies"]
        .as_object()
        .ok_or_else(|| format!("Its {INDEX} has no dependencies."))?;
    let minecraft = deps
        .get("minecraft")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("Its {INDEX} names no Minecraft version."))?;
    let loader = pack_loader(deps)?.ok_or_else(|| {
        format!(
            "{} has no mod loader: import it as a shared instance instead.",
            name_of(file)
        )
    })?;
    let version = resolve(minecraft)?;
    let loader = choose(&loader.0, &version, &loader.1)?;
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Imported".into());
    let base = index["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or(stem);
    let instance = create_named(&base, |name| create(name, &version, loader.clone()))?;
    let home = instance.home.clone();
    if let Err(e) = fill_with(
        &mut zip,
        Some(&index),
        &home,
        progress,
        &java_target,
        &download_fetch,
        MAX_IMPORT,
    ) {
        return Err(cleanup_failed_import(&home, e));
    }
    Ok(instance)
}

/// [`import_java_instance_with`] against Mojang's and the loader's own services.
pub fn import_java_instance(file: &Path, progress: &dyn Fn(&str, f32)) -> Result<Instance, String> {
    import_java_instance_with(
        file,
        progress,
        &|minecraft| {
            Ok(crate::minecraft_versions::load()?
                .find(minecraft)?
                .id
                .clone())
        },
        &|kind, minecraft, version| crate::loaders::choose(kind, minecraft, Some(version)),
        &|name, version, loader| {
            let made = instances::create_java(name, version)?;
            let loader = Some(loader);
            let saved = instances::edit(&made.id, move |m| {
                m.java.get_or_insert_with(Default::default).loader = loader.clone()
            });
            finish_created_instance(&made, saved, &|id| instances::delete(id).map(|_| ()))
        },
    )
}

/// A loader-save failure must not leave a newly published instance looking ready.
fn finish_created_instance(
    made: &Instance,
    result: Result<Instance, String>,
    rollback: &dyn Fn(&str) -> Result<(), String>,
) -> Result<Instance, String> {
    result.map_err(|mut error| {
        if let Err(cleanup) = rollback(&made.id) {
            error.push_str(&format!(
                "; could not remove partial instance {}: {cleanup}",
                made.id
            ));
        }
        error
    })
}

fn fill(
    zip: &mut zip::ZipArchive<fs::File>,
    index: Option<&serde_json::Value>,
    home: &Path,
    progress: &dyn Fn(&str, f32),
    limit: u64,
) -> Result<(), String> {
    fill_with(zip, index, home, progress, &target, &download_fetch, limit)
}

/// `download::fetch` in the shape `fill_with` takes it, so a test can stand in for the network.
fn download_fetch(file: &FileRef, folder: &Path, progress: &dyn Fn(f32)) -> Result<(), String> {
    download::fetch(file, folder, progress).map(|_| ())
}

/// Fetches one file of a pack's index to a path, reporting its progress (0 to 1) as it goes.
type Download<'a> = &'a dyn Fn(&FileRef, &Path, &dyn Fn(f32)) -> Result<(), String>;

/// `fill` with the rule for where an entry may land: Horizon instances take their own files,
/// Java instances theirs ([`java_target`]).
/// `limit` bounds the bytes unpacked from the archive in total, and only those: an entry's
/// declared size is the archive's own word, so the budget is enforced on what actually comes
/// out, before it lands — a copy stops at the remaining budget and one detection byte, never
/// written, decides the refusal. Files an index lists for download are fetched first, before
/// any archive entry lands: they don't come from the archive, each is bounded on its own with
/// no total promised here, and landing first means an override the archive carries always wins
/// a shared path.
fn fill_with(
    zip: &mut zip::ZipArchive<fs::File>,
    index: Option<&serde_json::Value>,
    home: &Path,
    progress: &dyn Fn(&str, f32),
    target: &dyn Fn(&Path, &str) -> Option<PathBuf>,
    fetch: Download,
    limit: u64,
) -> Result<(), String> {
    // Downloads land before the archive's own files: where an index file and an override
    // name the same place, the override is the pack author's final word. The Modrinth app
    // (app-lib install_mrpack.rs at c530671b) downloads first, then applies override layers.
    let files = index
        .and_then(|i| i["files"].as_array())
        .cloned()
        .unwrap_or_default();
    for f in files {
        if f["env"]["client"] == "unsupported" {
            continue;
        }
        let relative = f["path"].as_str().unwrap_or_default();
        let to = target(home, relative)
            .ok_or_else(|| format!("{relative} isn't a place an instance keeps files."))?;
        // The index lists alternates for one hash-checked file: try each in turn until one
        // saves, the order fetch_mirrors uses in the Modrinth app (app-lib util/fetch.rs at
        // c530671b, called from install_mrpack.rs). Blank and non-string entries are skipped.
        // A miss, whatever its reason (a refused host, a failed transfer, a size or hash
        // mismatch), moves to the next URL under the same checks: a refused host is never
        // contacted, its error is only collected, and a failed attempt removes its own
        // partial file (see browser::download). Each attempt counts its own bytes from 0, so
        // the fraction a progress callback reports can go back between attempts; no callback
        // fires at 0, and a refused host or a failed request fires none.
        let urls: Vec<&str> = f["downloads"]
            .as_array()
            .map(|urls| {
                urls.iter()
                    .filter_map(|u| u.as_str())
                    .filter(|u| !u.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if urls.is_empty() {
            return Err(format!("{relative} lists no download URLs."));
        }
        let name = to.file_name().unwrap().to_string_lossy().into_owned();
        let folder = to.parent().expect("inside home");
        let mut misses = Vec::new();
        let mut saved = false;
        for url in urls {
            let file = FileRef {
                url: url.to_string(),
                name: name.clone(),
                size: f["fileSize"].as_u64().unwrap_or(0),
                sha512: f["hashes"]["sha512"].as_str().map(str::to_ascii_lowercase),
                sha256: None,
                sha1: f["hashes"]["sha1"].as_str().map(str::to_ascii_lowercase),
                primary: true,
            };
            match fetch(&file, folder, &|p| progress(&file.name, p)) {
                Ok(()) => {
                    saved = true;
                    break;
                }
                Err(e) => misses.push(format!("{url}: {e}")),
            }
        }
        if !saved {
            return Err(format!(
                "{relative} could not be downloaded from any of its mirrors: {}",
                misses.join("; ")
            ));
        }
    }
    let mut unpacked: u64 = 0;
    let count = zip.len();
    // Client settings overlay generic settings even when ZIP entries are reversed.
    // A plain game-folder ZIP still has a single pass with no stripped prefix.
    let layers: &[&str] = if index.is_some() { &OVERRIDES } else { &[""] };
    for (layer, prefix) in layers.iter().enumerate() {
        for i in 0..count {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            let Some(relative) = name.strip_prefix(prefix) else {
                continue;
            };
            let Some(to) = target(home, relative) else {
                continue;
            };
            fs::create_dir_all(to.parent().expect("inside home")).map_err(|e| e.to_string())?;
            let mut out = fs::File::create(&to).map_err(|e| format!("{}: {e}", to.display()))?;
            // The budget is enforced before bytes land, not counted after: the copy gets at most
            // the remaining budget, then one detection byte, never written, tells whether the
            // entry held more. What lands can never pass `limit`.
            let remaining = limit - unpacked;
            let wrote = std::io::copy(&mut (&mut entry).take(remaining), &mut out)
                .map_err(|e| format!("{}: {e}", to.display()))?;
            unpacked += wrote;
            let mut detection = [0u8; 1];
            if entry
                .read(&mut detection)
                .map_err(|e| format!("{}: {e}", to.display()))?
                > 0
            {
                return Err(format!(
                    "{relative} unpacks past the {} an import may hold: refusing the archive.",
                    describe(limit)
                ));
            }
            progress(
                &format!("Copying {relative}"),
                (layer * count + i + 1) as f32 / (layers.len() * count) as f32,
            );
        }
    }
    progress("Copied archive files", 1.0);
    Ok(())
}

/// How the refusal names `limit`: the production cap by name, a smaller one in bytes.
fn describe(limit: u64) -> String {
    if limit == MAX_IMPORT {
        "8 GiB".to_string()
    } else {
        format!("{limit} bytes")
    }
}

#[cfg(test)]
#[path = "import/tests.rs"]
mod tests;
