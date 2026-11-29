//! A download from a mock of Mojang's servers serving small fake files (never Mojang's).
use super::*;
use crate::sources::{resolve, sha1_hex, stream_to, Resolved};
use std::collections::HashMap;
use std::fs;
use std::io::Read;

const CLIENT: &[u8] = b"fake client jar";
const COMMON: &[u8] = b"a library every system uses";
const LINUX: &[u8] = b"a linux native";
const SOUND: &[u8] = b"a fake ogg";
const LANG: &[u8] = b"{}";
const LOGGING: &[u8] = b"<Configuration/>";
/// Never cancelled.
static GO: AtomicBool = AtomicBool::new(false);

/// The fake version file, asset index and files, by URL.
fn mojang() -> (Pins, HashMap<String, Vec<u8>>) {
    let artifact = |name: &str, data: &[u8]| {
        serde_json::json!({
            "path": format!("org/fake/{name}/1/{name}-1.jar"),
            "sha1": sha1_hex(data),
            "url": format!("https://libraries.minecraft.net/org/fake/{name}/1/{name}-1.jar"),
        })
    };
    let index = serde_json::json!({"objects": {
        "minecraft/sounds/a.ogg": {"hash": sha1_hex(SOUND), "size": SOUND.len()},
        "minecraft/sounds/same.ogg": {"hash": sha1_hex(SOUND), "size": SOUND.len()},
        "minecraft/lang/fr_fr.json": {"hash": sha1_hex(LANG), "size": LANG.len()},
    }})
    .to_string();
    let manifest = serde_json::json!({
        "id": "26.3",
        "assetIndex": {"id": "34", "sha1": sha1_hex(index.as_bytes()),
                       "url": "https://piston-meta.mojang.com/v1/packages/i/34.json"},
        "downloads": {"client": {"sha1": sha1_hex(CLIENT), "size": CLIENT.len(), "url": "https://piston-data.mojang.com/client.jar"}},
        "libraries": [
            {"name": "org.fake:common:1", "downloads": {"artifact": artifact("common", COMMON)}},
            {"name": "org.fake:linux:1", "downloads": {"artifact": artifact("linux", LINUX)},
             "rules": [{"action": "allow", "os": {"name": "linux"}}]},
            {"name": "org.fake:not-osx:1", "downloads": {"artifact": artifact("not-osx", COMMON)},
             "rules": [{"action": "allow"}, {"action": "disallow", "os": {"name": "osx"}}]},
            {"name": "org.fake:windows:1", "downloads": {"artifact": artifact("windows", b"w")},
             "rules": [{"action": "allow", "os": {"name": "windows"}}]},
        ],
    })
    .to_string();
    let pins = Pins::read(&serde_json::json!({"minecraft": {
        "version": "26.3",
        "client_sha1": sha1_hex(CLIENT),
        "manifest_sha1": sha1_hex(manifest.as_bytes()),
    }}))
    .unwrap();
    let object = |data: &[u8]| {
        let hash = sha1_hex(data);
        format!("{OBJECTS}/{}/{hash}", &hash[..2])
    };
    let lib =
        |name: &str| format!("https://libraries.minecraft.net/org/fake/{name}/1/{name}-1.jar");
    let files = HashMap::from([
        (
            format!(
                "https://piston-meta.mojang.com/v1/packages/{}/26.3.json",
                sha1_hex(manifest.as_bytes())
            ),
            manifest.into_bytes(),
        ),
        (
            "https://piston-data.mojang.com/client.jar".into(),
            CLIENT.to_vec(),
        ),
        (lib("common"), COMMON.to_vec()),
        (lib("linux"), LINUX.to_vec()),
        (lib("not-osx"), COMMON.to_vec()),
        (lib("windows"), b"w".to_vec()),
        (
            "https://piston-meta.mojang.com/v1/packages/i/34.json".into(),
            index.into_bytes(),
        ),
        (object(SOUND), SOUND.to_vec()),
        (object(LANG), LANG.to_vec()),
    ]);
    (pins, files)
}

struct Server {
    files: HashMap<String, Vec<u8>>,
    asked: Mutex<Vec<String>>,
}

impl Server {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.asked.lock().unwrap().push(url.to_string());
        self.files
            .get(url)
            .cloned()
            .ok_or_else(|| format!("{url} answered 404"))
    }

    fn fetch_to(&self, url: &str, path: &Path) -> Result<u64, String> {
        self.asked.lock().unwrap().push(url.to_string());
        let body = self
            .files
            .get(url)
            .ok_or_else(|| format!("{url} answered 404"))?;
        stream_to(body.as_slice(), path)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-mojang-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn an_owner_gets_the_official_layout_with_this_systems_libraries() {
    let (pins, files) = mojang();
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("layout");
    let logged = Mutex::new(Vec::new());
    download(
        &pins,
        &dir,
        "linux",
        3,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|line| logged.lock().unwrap().push(line),
    )
    .unwrap();
    assert_eq!(
        fs::read(dir.join("versions/26.3/26.3.jar")).unwrap(),
        CLIENT
    );
    let libraries = dir.join("libraries/org/fake");
    assert_eq!(
        fs::read(libraries.join("common/1/common-1.jar")).unwrap(),
        COMMON
    );
    assert_eq!(
        fs::read(libraries.join("linux/1/linux-1.jar")).unwrap(),
        LINUX
    );
    assert!(libraries.join("not-osx/1/not-osx-1.jar").is_file());
    assert!(!libraries.join("windows").exists());
    let hash = sha1_hex(SOUND);
    assert_eq!(
        fs::read(dir.join("assets/objects").join(&hash[..2]).join(&hash)).unwrap(),
        SOUND
    );
    assert!(dir.join("assets/indexes/34.json").is_file());
    let asked = server.asked();
    // The sound two names share is fetched once; nothing is fetched twice.
    assert_eq!(asked.len(), 8, "{asked:#?}");
    assert!(!asked.iter().any(|u| u.contains("windows")));
    assert_eq!(
        logged.lock().unwrap()[1],
        "Downloading Minecraft 26.3 from Mojang: the game and 3 libraries"
    );

    // Found like any launcher's folder, as it is; a second download fetches nothing.
    let found = resolve(
        &dir,
        &pins,
        &[],
        &scratch("unused"),
        // Its libraries are checked by this system's rules: the download above is Linux's.
        cfg!(target_os = "linux").then_some(dir.join("imported").as_path()),
        &|url| server.fetch(url),
        &|_| {},
    );
    assert_eq!(found, Ok(Resolved::Folder(dir.clone())));
    download(
        &pins,
        &dir,
        "linux",
        3,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap();
    assert_eq!(server.asked(), Vec::<String>::new());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn macos_skips_what_its_rules_disallow() {
    let (pins, files) = mojang();
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("osx");
    download(
        &pins,
        &dir,
        "osx",
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap();
    let libraries = dir.join("libraries/org/fake");
    assert!(libraries.join("common/1/common-1.jar").is_file());
    assert!(!libraries.join("linux").exists());
    assert!(!libraries.join("not-osx").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_is_not_the_pinned_one_stops_the_download() {
    let (pins, mut files) = mojang();
    files.insert(
        "https://piston-data.mojang.com/client.jar".into(),
        b"fake client JAR".to_vec(),
    );
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("bad-jar");
    let error = download(
        &pins,
        &dir,
        "linux",
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap_err();
    assert!(
        error.starts_with("https://piston-data.mojang.com/client.jar is not the one Horizon pins"),
        "{error}"
    );
    assert!(!dir.join("versions/26.3/26.3.jar").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_sounds_are_a_line_in_the_log_not_an_error() {
    let (pins, mut files) = mojang();
    let hash = sha1_hex(SOUND);
    files.remove(&format!("{OBJECTS}/{}/{hash}", &hash[..2]));
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("no-sound");
    let logged = Mutex::new(Vec::new());
    download(
        &pins,
        &dir,
        "linux",
        1,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|line| logged.lock().unwrap().push(line),
    )
    .unwrap();
    assert!(dir.join("versions/26.3/26.3.jar").is_file());
    let last = logged.lock().unwrap().last().cloned().unwrap();
    assert!(
        last.starts_with("The sounds could not all be downloaded:")
            && last.ends_with("answered 404"),
        "{last}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn version_file_paths_stay_in_the_folder() {
    assert!(relative("org/fake/a.jar").is_ok());
    for bad in ["../a.jar", "/etc/a", "a/../../b", "a\\b"] {
        assert!(relative(bad).is_err(), "{bad}");
    }
}

#[test]
fn links_stay_inside_the_runtime() {
    let at = |p: &str| PathBuf::from(p);
    assert!(link_stays_inside(
        &at("legal/java.compiler/LICENSE"),
        "../java.base/LICENSE"
    ));
    assert!(link_stays_inside(&at("lib/a"), "b"));
    assert!(!link_stays_inside(&at("lib/a"), "../../b"));
    assert!(!link_stays_inside(&at("a"), "/etc/passwd"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn java_runtime_lays_out_mojangs_runtime_with_its_executables_and_links() {
    const JAVAC: &[u8] = b"#!/bin/sh\necho javac 25.0.1\n";
    const JAVA: &[u8] = b"#!/bin/sh\necho java 25.0.1\n";
    const LICENSE: &[u8] = b"a fake license";
    let manifest = serde_json::json!({"files": {
        "bin": {"type": "directory"},
        "bin/java": {"type": "file", "executable": true, "downloads": {"raw":
            {"sha1": sha1_hex(JAVA), "size": JAVA.len(), "url": "https://piston-data.mojang.com/java"}}},
        "bin/javac": {"type": "file", "executable": true, "downloads": {"raw":
            {"sha1": sha1_hex(JAVAC), "size": JAVAC.len(), "url": "https://piston-data.mojang.com/javac"}}},
        "legal/java.base/LICENSE": {"type": "file", "executable": false, "downloads": {"raw":
            {"sha1": sha1_hex(LICENSE), "size": LICENSE.len(), "url": "https://piston-data.mojang.com/license"}}},
        "legal/java.compiler/LICENSE": {"type": "link", "target": "../java.base/LICENSE"},
    }})
    .to_string();
    let index = serde_json::json!({"linux": {"java-runtime-epsilon": [{
        "manifest": {"sha1": sha1_hex(manifest.as_bytes()), "url": "https://piston-meta.mojang.com/m.json"},
        "version": {"name": "25.0.1"},
    }]}})
    .to_string();
    let server = Server {
        files: HashMap::from([
            (JAVA_RUNTIMES.to_string(), index.into_bytes()),
            (
                "https://piston-meta.mojang.com/m.json".into(),
                manifest.into_bytes(),
            ),
            ("https://piston-data.mojang.com/java".into(), JAVA.to_vec()),
            (
                "https://piston-data.mojang.com/javac".into(),
                JAVAC.to_vec(),
            ),
            (
                "https://piston-data.mojang.com/license".into(),
                LICENSE.to_vec(),
            ),
        ]),
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("java");
    let home = java_runtime(
        "java-runtime-epsilon",
        &dir,
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap();
    assert_eq!(
        home,
        dir.join("java-runtime-epsilon/linux/java-runtime-epsilon")
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(home.join("bin/javac"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
    assert_eq!(
        fs::read(home.join("legal/java.compiler/LICENSE")).unwrap(),
        LICENSE
    );
    // horizon-prepare finds it where the official launcher would have put it.
    assert_eq!(horizon_prepare::java::minecraft_runtimes(&dir), [home]);
    // A second call keeps the files: only the index and manifest are asked again.
    server.asked();
    java_runtime(
        "java-runtime-epsilon",
        &dir,
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap();
    assert_eq!(server.asked().len(), 2);
    assert!(java_runtime(
        "java-runtime-zeta",
        &dir,
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {}
    )
    .is_err());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_of_another_size_than_mojang_lists_is_refused() {
    let (pins, mut files) = mojang();
    // A cut-off body: its size says so before its sha1.
    files.insert(
        "https://piston-data.mojang.com/client.jar".into(),
        CLIENT[..4].to_vec(),
    );
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("size");
    let error = download(
        &pins,
        &dir,
        "linux",
        2,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|_| {},
    )
    .unwrap_err();
    assert!(
        error.ends_with(&format!(
            "is 4 bytes, not the {} Mojang lists",
            CLIENT.len()
        )),
        "{error}"
    );
    assert!(!dir.join("versions/26.3/26.3.jar").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cancelled_download_goes_on_where_it_stopped() {
    let (pins, files) = mojang();
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("cancel");
    let cancel = AtomicBool::new(false);
    // Cancelled once the client jar has arrived: one job, so nothing after it starts.
    let fetch = |url: &str| {
        let body = server.fetch(url);
        if url.ends_with("client.jar") {
            cancel.store(true, Relaxed);
        }
        body
    };
    let fetch_to = |url: &str, path: &Path| -> Result<u64, String> {
        let wrote = server.fetch_to(url, path)?;
        if url.ends_with("client.jar") {
            cancel.store(true, Relaxed);
        }
        Ok(wrote)
    };
    let error = download(&pins, &dir, "linux", 1, &fetch, &fetch_to, &cancel, &|_| {}).unwrap_err();
    assert_eq!(error, CANCELLED);
    assert_eq!(
        fs::read(dir.join("versions/26.3/26.3.jar")).unwrap(),
        CLIENT
    );
    assert!(!dir.join("libraries").exists());
    // Again: the version file and the jar are kept, only the rest is fetched.
    cancel.store(false, Relaxed);
    server.asked();
    download(
        &pins,
        &dir,
        "linux",
        1,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &cancel,
        &|_| {},
    )
    .unwrap();
    let asked = server.asked();
    assert!(
        !asked
            .iter()
            .any(|u| u.ends_with("client.jar") || u.ends_with("26.3.json")),
        "{asked:#?}"
    );
    assert_eq!(asked.len(), 6, "{asked:#?}");
    fs::remove_dir_all(&dir).unwrap();
}

/// A version Horizon doesn't pin, as Mojang's list names it (its version file's sha1): the
/// client's sha1 comes from that checked file, and an old version's natives for this system
/// (a classifier of their library, `${arch}` filled in) come with the libraries.
#[test]
fn any_listed_version_comes_with_its_natives() {
    let native = |name: &str, data: &[u8]| {
        serde_json::json!({
            "path": format!("org/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-{name}.jar"),
            "sha1": sha1_hex(data),
            "url": format!("https://libraries.minecraft.net/lwjgl-platform-{name}.jar"),
        })
    };
    let index = serde_json::json!({"objects": {}}).to_string();
    let manifest = serde_json::json!({
        "id": "1.12.2",
        "assetIndex": {"id": "1.12", "sha1": sha1_hex(index.as_bytes()),
                       "url": "https://piston-meta.mojang.com/v1/packages/i/1.12.json"},
        "downloads": {"client": {"sha1": sha1_hex(CLIENT), "size": CLIENT.len(), "url": "https://piston-data.mojang.com/old.jar"}},
        "logging": {"client": {"argument": "-Dlog4j.configurationFile=${path}", "file": {
            "id": "client-1.12.xml", "sha1": sha1_hex(LOGGING), "size": LOGGING.len(),
            "url": "https://piston-data.mojang.com/client-1.12.xml"}}},
        "libraries": [{
            "name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.4",
            "natives": {"osx": "natives-osx", "windows": "natives-windows-${arch}"},
            "downloads": {"classifiers": {
                "natives-osx": native("natives-osx", b"osx natives"),
                "natives-windows-64": native("natives-windows-64", b"win64 natives"),
                "natives-windows-32": native("natives-windows-32", b"win32 natives"),
            }},
        }],
    })
    .to_string();
    let sha1 = sha1_hex(manifest.as_bytes());
    let lib = |name: &str| format!("https://libraries.minecraft.net/lwjgl-platform-{name}.jar");
    let server = Server {
        files: HashMap::from([
            (
                format!("https://piston-meta.mojang.com/v1/packages/{sha1}/1.12.2.json"),
                manifest.into_bytes(),
            ),
            (
                "https://piston-data.mojang.com/old.jar".into(),
                CLIENT.to_vec(),
            ),
            (
                "https://piston-data.mojang.com/client-1.12.xml".into(),
                LOGGING.to_vec(),
            ),
            (lib("natives-osx"), b"osx natives".to_vec()),
            (lib("natives-windows-64"), b"win64 natives".to_vec()),
            (lib("natives-windows-32"), b"win32 natives".to_vec()),
            (
                "https://piston-meta.mojang.com/v1/packages/i/1.12.json".into(),
                index.into_bytes(),
            ),
        ]),
        asked: Mutex::new(Vec::new()),
    };
    let pins = Pins::for_version("1.12.2", &sha1);
    let platform = |os: &str| {
        let dir = scratch(&format!("any-{os}"));
        download(
            &pins,
            &dir,
            os,
            2,
            &|url| server.fetch(url),
            &|u, p| server.fetch_to(u, p),
            &GO,
            &|_| {},
        )
        .unwrap();
        dir
    };
    let mac = platform("osx");
    assert_eq!(
        fs::read(mac.join("versions/1.12.2/1.12.2.jar")).unwrap(),
        CLIENT
    );
    let natives = |dir: &Path, name: &str| {
        dir.join(format!(
            "libraries/org/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-{name}.jar"
        ))
    };
    assert!(natives(&mac, "natives-osx").is_file());
    assert_eq!(
        fs::read(mac.join("assets/log_configs/client-1.12.xml")).unwrap(),
        LOGGING
    );
    assert!(!natives(&mac, "natives-windows-64").exists());
    let windows = platform("windows");
    assert!(natives(&windows, "natives-windows-64").is_file());
    assert!(!natives(&windows, "natives-windows-32").exists());
    // Linux has no natives in this library: nothing to fetch for it, and no error.
    let linux = platform("linux");
    assert!(!linux.join("libraries").exists());
    assert!(linux.join("assets/log_configs/client-1.12.xml").is_file());
    for dir in [mac, windows, linux] {
        fs::remove_dir_all(dir).unwrap();
    }

    // A client that isn't the one its checked version file names is refused.
    let wrong = Server {
        files: server
            .files
            .clone()
            .into_iter()
            .map(|(url, body)| match url.ends_with("old.jar") {
                true => (url, b"another jar".to_vec()),
                false => (url, body),
            })
            .collect(),
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("any-wrong");
    let refused = download(
        &pins,
        &dir,
        "osx",
        1,
        &|url| wrong.fetch(url),
        &|u, p| wrong.fetch_to(u, p),
        &GO,
        &|_| {},
    );
    assert!(refused.unwrap_err().contains("old.jar"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_download_goes_on_past_an_asset_that_keeps_failing() {
    let (pins, mut files) = mojang();
    // The sound is gone from the server; the language still comes.
    let hash = sha1_hex(SOUND);
    files.remove(&format!("{OBJECTS}/{}/{hash}", &hash[..2]));
    let server = Server {
        files,
        asked: Mutex::new(Vec::new()),
    };
    let dir = scratch("tolerant");
    let logged = Mutex::new(Vec::new());
    download(
        &pins,
        &dir,
        "linux",
        1,
        &|url| server.fetch(url),
        &|u, p| server.fetch_to(u, p),
        &GO,
        &|line| logged.lock().unwrap().push(line),
    )
    .unwrap();
    let lang = sha1_hex(LANG);
    assert!(dir
        .join("assets/objects")
        .join(&lang[..2])
        .join(&lang)
        .is_file());
    let sound = server.asked().iter().filter(|u| u.ends_with(&hash)).count();
    assert_eq!(sound, 3, "tried three times");
    let last = logged.lock().unwrap().last().cloned().unwrap();
    assert!(last.contains("1 of 2 files failed"), "{last}");
    fs::remove_dir_all(&dir).unwrap();
}

/// A file at the network body cap streams: never through the in-memory fetch, verified on
/// disk, renamed into place.
#[test]
fn a_big_file_streams_to_disk_and_is_checked_there() {
    let big: Vec<u8> = (0..MAX_BODY).map(|i| (i % 251) as u8).collect();
    let dir = scratch("big");
    let file = File {
        url: "https://example.test/big".into(),
        sha1: sha1_hex(&big),
        size: Some(MAX_BODY),
        path: dir.join("big.bin"),
    };
    let memory_calls = AtomicUsize::new(0);
    let fetch = |_: &str| -> Result<Vec<u8>, String> {
        memory_calls.fetch_add(1, Relaxed);
        Ok(Vec::new())
    };
    let fetch_to = |_: &str, path: &Path| stream_to(big.as_slice(), path);
    fetch_all(
        std::slice::from_ref(&file),
        1,
        &fetch,
        &fetch_to,
        &GO,
        &|_| {},
    )
    .unwrap();
    assert_eq!(fs::read(dir.join("big.bin")).unwrap(), big);
    assert_eq!(memory_calls.load(Relaxed), 0, "streamed, never in memory");
    fs::remove_dir_all(&dir).unwrap();
}

/// A streamed file whose byte count is not the listed size, or whose sha1 is not the pinned
/// one, fails closed: an error, and nothing under the final name.
#[test]
fn a_streamed_file_with_a_lying_size_or_sha1_fails_closed() {
    let big: Vec<u8> = (0..MAX_BODY).map(|i| (i % 251) as u8).collect();
    for (size, sha1, what) in [
        (Some(MAX_BODY + 1), sha1_hex(&big), "a size lie"),
        (Some(MAX_BODY), sha1_hex(b"other"), "a sha1 lie"),
    ] {
        let dir = scratch("lie");
        let file = File {
            url: "https://example.test/big".into(),
            sha1,
            size,
            path: dir.join("big.bin"),
        };
        let fetch_to = |_: &str, path: &Path| stream_to(big.as_slice(), path);
        let fetch = |_: &str| -> Result<Vec<u8>, String> { Ok(Vec::new()) };
        let error = fetch_all(
            std::slice::from_ref(&file),
            1,
            &fetch,
            &fetch_to,
            &GO,
            &|_| {},
        )
        .unwrap_err();
        assert!(
            !dir.join("big.bin").exists(),
            "{what}: nothing under the final name"
        );
        assert!(
            error.contains("bytes") || error.contains("not the one Horizon pins"),
            "{what}: {error}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// No listed size: streamed, never in memory.
#[test]
fn a_file_with_no_listed_size_streams() {
    let dir = scratch("nosize");
    let file = File {
        url: "https://example.test/tiny".into(),
        sha1: sha1_hex(b"tiny"),
        size: None,
        path: dir.join("tiny.bin"),
    };
    let memory_calls = AtomicUsize::new(0);
    let fetch = |_: &str| -> Result<Vec<u8>, String> {
        memory_calls.fetch_add(1, Relaxed);
        Ok(Vec::new())
    };
    let fetch_to = |_: &str, path: &Path| stream_to(&b"tiny"[..], path);
    fetch_all(
        std::slice::from_ref(&file),
        1,
        &fetch,
        &fetch_to,
        &GO,
        &|_| {},
    )
    .unwrap();
    assert_eq!(fs::read(dir.join("tiny.bin")).unwrap(), b"tiny");
    assert_eq!(
        memory_calls.load(Relaxed),
        0,
        "no listed size: streamed, never in memory"
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// A reader that yields some bytes and then fails: what streamed stays a partial and never
/// takes the final name.
#[test]
fn a_stream_failing_after_some_bytes_leaves_nothing_under_the_final_name() {
    /// Yields `left` bytes, then the read fails.
    struct CutAfter(u64);

    impl Read for CutAfter {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "closed",
                ));
            }
            let n = (self.0 as usize).min(buf.len());
            buf[..n].fill(1);
            self.0 -= n as u64;
            Ok(n)
        }
    }

    let dir = scratch("cut-after");
    let file = File {
        url: "https://example.test/big".into(),
        sha1: sha1_hex(b"whatever"),
        size: Some(MAX_BODY),
        path: dir.join("big.bin"),
    };
    let fetch = |_: &str| -> Result<Vec<u8>, String> { Ok(Vec::new()) };
    let fetch_to = |_: &str, path: &Path| stream_to(CutAfter(1000), path);
    let error = fetch_all(
        std::slice::from_ref(&file),
        1,
        &fetch,
        &fetch_to,
        &GO,
        &|_| {},
    )
    .unwrap_err();
    assert!(error.contains("interrupted"), "{error}");
    assert!(
        !dir.join("big.bin").exists(),
        "the partial never took the final name"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A stream cut mid-way: an error, and the partial never takes the final name.
#[test]
fn a_stream_cut_mid_way_leaves_nothing_under_the_final_name() {
    let dir = scratch("cut");
    let file = File {
        url: "https://example.test/big".into(),
        sha1: sha1_hex(b"whatever"),
        size: Some(MAX_BODY),
        path: dir.join("big.bin"),
    };
    let fetch = |_: &str| -> Result<Vec<u8>, String> { Ok(Vec::new()) };
    let fetch_to =
        |_: &str, _: &Path| -> Result<u64, String> { Err("Download interrupted: closed".into()) };
    let error = fetch_all(
        std::slice::from_ref(&file),
        1,
        &fetch,
        &fetch_to,
        &GO,
        &|_| {},
    )
    .unwrap_err();
    assert!(error.contains("interrupted"), "{error}");
    assert!(
        !dir.join("big.bin").exists(),
        "the partial never took the final name"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The download path's JSON read is capped like the launch path's.
#[test]
fn a_json_read_past_the_version_file_cap_is_refused_by_name() {
    use crate::untrusted::MAX_VERSION_FILE;
    let dir = scratch("read-json-cap");
    fs::create_dir_all(&dir).unwrap();
    let pad = |len: u64| {
        let mut bytes = b"{}".to_vec();
        bytes.resize(len as usize, b' ');
        bytes
    };
    let at = dir.join("at.json");
    fs::write(&at, pad(MAX_VERSION_FILE)).unwrap();
    assert!(read_json(&at).is_ok());
    let past = dir.join("past.json");
    fs::write(&past, pad(MAX_VERSION_FILE + 1)).unwrap();
    let e = read_json(&past).unwrap_err();
    assert!(e.starts_with(&past.display().to_string()), "{e}");
    assert!(e.contains("version file cap"), "{e}");
    let _ = fs::remove_dir_all(&dir);
}
