use super::*;
use std::collections::BTreeMap;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-export-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn put(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A gzipped level.dat whose player has a UUID.
fn level_dat() -> Vec<u8> {
    let mut player = BTreeMap::new();
    player.insert("UUID".into(), Tag::IntArray(vec![1, 2, 3, 4]));
    player.insert("XpLevel".into(), Tag::Int(7));
    let mut data = BTreeMap::new();
    data.insert("LevelName".into(), Tag::String("Base".into()));
    data.insert("Player".into(), Tag::Compound(player));
    let mut root = BTreeMap::new();
    root.insert("Data".into(), Tag::Compound(data));
    let raw = nbt::write_named(
        &nbt::NamedTag {
            name: "".into(),
            tag: Tag::Compound(root),
        },
        Limits::default(),
    )
    .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).unwrap();
    gz.finish().unwrap()
}

/// servers.dat with `entries` as its list.
fn servers_dat(entries: &[Tag]) -> Vec<u8> {
    nbt::write_named(
        &nbt::NamedTag {
            name: "".into(),
            tag: Tag::compound([("servers", Tag::List(entries.to_vec()))]),
        },
        Limits::default(),
    )
    .unwrap()
}

/// A server the player added to the list.
fn shown_server() -> Tag {
    Tag::compound([
        ("name", Tag::String("Friends".into())),
        ("ip", Tag::String("friends.example.net".into())),
        ("acceptTextures", Tag::Byte(1)),
        ("hidden", Tag::Byte(0)),
    ])
}

/// A server joined through Direct Connection: the game keeps it hidden.
fn joined_server() -> Tag {
    Tag::compound([
        ("name", Tag::String("Minecraft Server".into())),
        ("ip", Tag::String("secret.example.net".into())),
        ("hidden", Tag::Byte(1)),
    ])
}

/// A hidden entry whose flag another tool wrote as a double, which the game reads as hidden.
fn joined_double_server() -> Tag {
    Tag::compound([
        ("ip", Tag::String("double.example.net".into())),
        ("hidden", Tag::Double(1.0f64.to_bits())),
    ])
}

fn sha512(bytes: &[u8]) -> String {
    sha2::Sha512::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A game folder with settings, packs, a mod, two worlds, and what never goes out.
fn home(name: &str) -> PathBuf {
    let home = scratch(name);
    put(
        &home.join("options.txt"),
        // The game also ends a line at a lone CR.
        b"lang:fr_ch\r\nlastServer:play.example.net:25570\r\nfov:0.5\rlastServer:typed.example.net\rgamma:1\n",
    );
    put(&home.join("horizon-graphics.txt"), b"preset:high\n");
    put(
        &home.join("servers.dat"),
        &servers_dat(&[shown_server(), joined_server(), joined_double_server()]),
    );
    put(&home.join("resourcepacks/Glass.zip"), b"glass pack");
    put(&home.join("resourcepacks/Own.zip"), b"own pack");
    put(
        &home.join("horizon-mods/coords/horizon-mod.toml"),
        b"id = \"coords\"\n",
    );
    put(&home.join("saves/Base/level.dat"), &level_dat());
    put(&home.join("saves/Base/region/r.0.0.mca"), b"region");
    put(&home.join("saves/Base/playerdata/0001.dat"), b"me");
    put(&home.join("saves/Base/stats/0001.json"), b"{}");
    put(&home.join("saves/Base/session.lock"), b"");
    put(&home.join("saves/Other/level.dat"), &level_dat());
    for private in [
        "logs/latest.log",
        "screenshots/a.png",
        "backups/b.zip",
        "mod-browser/checks-1/x/check.json",
        "horizon-player.txt",
        "session.json",
        "usercache.json",
        "resourcepacks/.DS_Store",
    ] {
        put(&home.join(private), b"private");
    }
    let entry = serde_json::json!({ "entries": [{
        "source": "modrinth", "project": "P1", "slug": "glass", "title": "Glass",
        "kind": "resource-pack", "version": "V1", "number": "1.0",
        "file": "resourcepacks/Glass.zip",
        "checksum": format!("SHA-512:{}", sha512(b"glass pack")),
        "page": "https://modrinth.com/resourcepack/glass",
    }]});
    put(
        &home.join("mod-browser.json"),
        &serde_json::to_vec(&entry).unwrap(),
    );
    home
}

fn names(zip: &Path) -> Vec<String> {
    let zip = zip::ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
    let mut names: Vec<String> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    names.sort();
    names
}

fn read(zip: &Path, name: &str) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
    let mut out = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut out).unwrap();
    out
}

fn served(e: &Entry) -> Option<FileRef> {
    (e.version == "V1").then(|| FileRef {
        url: "https://cdn.modrinth.com/data/P1/versions/V1/Glass.zip".into(),
        name: "Glass.zip".into(),
        size: 10,
        sha512: Some(sha512(b"glass pack")),
        sha256: None,
        sha1: Some("ab".repeat(20)),
        primary: true,
    })
}

#[test]
fn a_zip_has_the_instance_and_the_picked_world_without_the_stripped_private_files() {
    let home = home("zip");
    let out = home.join("out/Hardcore.zip");
    let done = export(&home, "Hardcore", Format::Zip, &["Base".into()], &[], &out).unwrap();
    assert_eq!((done.copied, done.linked), (8, 0));
    // Settings, packs, the mod and the picked world, without its per-player files; no logs,
    // screenshots, backups, caches, account files or the other world.
    assert_eq!(
        names(&out),
        [
            "horizon-graphics.txt",
            "horizon-mods/coords/horizon-mod.toml",
            "options.txt",
            "resourcepacks/Glass.zip",
            "resourcepacks/Own.zip",
            "saves/Base/level.dat",
            "saves/Base/region/r.0.0.mca",
            "servers.dat",
        ]
    );
    // The world's level.dat keeps the player, without the UUID.
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&read(&out, "saves/Base/level.dat")[..])
        .read_to_end(&mut raw)
        .unwrap();
    let (root, _) = nbt::read_named(&raw, Limits::default()).unwrap();
    let Some(Tag::Compound(data)) = root.tag.get("Data") else {
        panic!("no Data")
    };
    let Some(Tag::Compound(player)) = data.get(&"Player".into()) else {
        panic!("no Player")
    };
    assert!(player.get(&"UUID".into()).is_none());
    assert_eq!(player.get(&"XpLevel".into()), Some(&Tag::Int(7)));
    // The options go without the servers typed in Direct Connection, every other byte kept; the
    // server list without the hidden entries those joins left, the shown one whole.
    assert_eq!(
        read(&out, "options.txt"),
        b"lang:fr_ch\r\nfov:0.5\rgamma:1\n"
    );
    assert_eq!(read(&out, "servers.dat"), servers_dat(&[shown_server()]));
    assert!(!out.with_extension("part").exists());

    assert!(export(&home, "Hardcore", Format::Zip, &["../x".into()], &[], &out).is_err());
    let empty = scratch("empty");
    let refused = export(&empty, "New", Format::Zip, &[], &[], &empty.join("New.zip"));
    assert_eq!(
        refused.unwrap_err(),
        "New has nothing to share yet: no settings, packs, mods or worlds."
    );
    assert!(!empty.join("New.zip").exists());
    fs::remove_dir_all(&empty).unwrap();
    fs::remove_dir_all(&home).unwrap();
}

/// A gzipped 26.3 level.dat: the single player is named by `Data.singleplayer_uuid`.
fn level_dat_26_3() -> Vec<u8> {
    let raw = nbt::write_named(
        &nbt::NamedTag {
            name: "".into(),
            tag: Tag::compound([(
                "Data",
                Tag::compound([
                    ("LevelName", Tag::String("Base".into())),
                    ("singleplayer_uuid", Tag::IntArray(vec![1, 2, 3, 4])),
                ]),
            )]),
        },
        Limits::default(),
    )
    .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw).unwrap();
    gz.finish().unwrap()
}

#[test]
fn a_26_3_world_goes_without_its_players_folder_and_the_singleplayer_uuid() {
    let home = scratch("26-3");
    put(&home.join("saves/New/level.dat"), &level_dat_26_3());
    put(&home.join("saves/New/level.dat_old"), &level_dat_26_3());
    put(&home.join("saves/New/region/r.0.0.mca"), b"region");
    put(&home.join("saves/New/players/data/0001.dat"), b"me");
    put(&home.join("saves/New/players/stats/0001.json"), b"{}");
    put(
        &home.join("saves/New/players/advancements/0001.json"),
        b"{}",
    );
    let out = home.join("out/New.zip");
    export(&home, "New", Format::Zip, &["New".into()], &[], &out).unwrap();
    assert_eq!(
        names(&out),
        [
            "saves/New/level.dat",
            "saves/New/level.dat_old",
            "saves/New/region/r.0.0.mca",
        ]
    );
    for level in ["saves/New/level.dat", "saves/New/level.dat_old"] {
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&read(&out, level)[..])
            .read_to_end(&mut raw)
            .unwrap();
        let (root, _) = nbt::read_named(&raw, Limits::default()).unwrap();
        let Some(Tag::Compound(data)) = root.tag.get("Data") else {
            panic!("no Data")
        };
        assert!(data.get(&"singleplayer_uuid".into()).is_none(), "{level}");
        assert_eq!(
            data.get(&"LevelName".into()),
            Some(&Tag::String("Base".into()))
        );
    }
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_mrpack_lists_what_modrinth_serves_and_carries_the_rest() {
    let home = home("mrpack");
    let linked = linkable(&home, &served);
    assert_eq!(linked.len(), 1);
    let out = free_path(&home, "Hard: core", Format::Mrpack);
    assert_eq!(out.file_name().unwrap(), "Hard- core.mrpack");
    let done = export(&home, "Hardcore", Format::Mrpack, &[], &linked, &out).unwrap();
    assert_eq!((done.copied, done.linked), (5, 1));
    assert_eq!(
        names(&out),
        [
            "modrinth.index.json",
            "overrides/horizon-graphics.txt",
            "overrides/horizon-mods/coords/horizon-mod.toml",
            "overrides/options.txt",
            "overrides/resourcepacks/Own.zip",
            "overrides/servers.dat",
        ]
    );
    let index: serde_json::Value =
        serde_json::from_slice(&read(&out, "modrinth.index.json")).unwrap();
    assert_eq!(index["formatVersion"], 1);
    assert_eq!(index["game"], "minecraft");
    assert_eq!(index["dependencies"]["minecraft"], GAME);
    let file = &index["files"][0];
    assert_eq!(file["path"], "resourcepacks/Glass.zip");
    assert_eq!(
        file["downloads"][0],
        "https://cdn.modrinth.com/data/P1/versions/V1/Glass.zip"
    );
    assert_eq!(file["hashes"]["sha512"], sha512(b"glass pack"));
    assert_eq!(
        free_path(&home, "Hard: core", Format::Mrpack)
            .file_name()
            .unwrap(),
        "Hard- core (2).mrpack"
    );

    // A pack changed since its install is carried, not linked.
    put(&home.join("resourcepacks/Glass.zip"), b"edited");
    assert!(linkable(&home, &served).is_empty());
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_export_that_cannot_be_written_says_so_and_leaves_no_half_file_and_the_old_one() {
    let home = home("write-fails");
    let out = home.join("out/Hardcore.zip");
    // A first export is there already: a failed one must not touch it.
    let first = export(&home, "Hardcore", Format::Zip, &[], &[], &out).unwrap();
    assert_eq!(first.path, out);
    let before = fs::read(&out).unwrap();

    // The output cannot be started: a folder is where the part file goes.
    fs::create_dir(out.with_extension("part")).unwrap();
    let e = export(&home, "Hardcore", Format::Zip, &[], &[], &out).unwrap_err();
    assert!(e.starts_with("Could not export Hardcore:"), "{e}");
    assert_eq!(fs::read(&out).unwrap(), before);
    fs::remove_dir(out.with_extension("part")).unwrap();

    // The output is where a folder is: the finished file cannot take its place, and the part
    // file is not left behind.
    let blocked = home.join("out/Folder.zip");
    fs::create_dir_all(blocked.join("inside")).unwrap();
    let e = export(&home, "Hardcore", Format::Zip, &[], &[], &blocked).unwrap_err();
    assert!(e.starts_with("Could not export Hardcore:"), "{e}");
    assert!(blocked.is_dir() && !blocked.with_extension("part").exists());
    assert_eq!(fs::read(&out).unwrap(), before);
    assert_eq!(fs::read_dir(home.join("out")).unwrap().count(), 2);
}

/// A file that is listed but cannot be read stops the export, with its name.
#[cfg(unix)]
#[test]
fn an_unreadable_file_stops_the_export_naming_it_and_leaves_nothing() {
    let home = home("unreadable");
    let out = home.join("out/Hardcore.zip");
    std::os::unix::fs::symlink(home.join("nowhere"), home.join("resourcepacks/Dead.zip")).unwrap();
    let e = export(&home, "Hardcore", Format::Zip, &[], &[], &out).unwrap_err();
    assert!(e.starts_with("Could not export Hardcore:"), "{e}");
    assert!(e.contains("Dead.zip"), "{e}");
    assert!(!out.exists() && !out.with_extension("part").exists());
}

/// options.txt past the read cap, and a level.dat past its own: the export stops naming the
/// file, and never ships either one unscrubbed.
#[test]
fn a_file_the_export_scrubs_is_read_capped_and_one_byte_past_stops_the_export() {
    let dir = scratch("scrub-cap");
    let options = dir.join("options.txt");
    let cap = crate::untrusted::MAX_SETTINGS as usize;
    let mut text = b"fov:0.5\nlastServer:typed.example.net\n".to_vec();
    text.resize(cap, b'#');
    put(&options, &text);
    let scrubbed = shareable_options(&options).unwrap();
    assert!(!String::from_utf8_lossy(&scrubbed).contains("lastServer"));
    text.push(b'#');
    put(&options, &text);
    let e = shareable_options(&options).unwrap_err();
    assert!(
        e.contains("options.txt") && e.contains("too big to export"),
        "{e}"
    );

    // A level.dat that is not gzip goes as it is, up to the cap: the read, not the decode, is capped.
    let level = dir.join("level.dat");
    let mut bytes = vec![7u8; MAX_LEVEL_DAT as usize];
    put(&level, &bytes);
    assert_eq!(
        shareable_level(&level).unwrap().len(),
        MAX_LEVEL_DAT as usize
    );
    bytes.push(7);
    put(&level, &bytes);
    let e = shareable_level(&level).unwrap_err();
    assert!(
        e.contains("level.dat") && e.contains("too big to export"),
        "{e}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_instance_with_an_options_file_past_the_cap_is_not_exported() {
    let home = home("big-options");
    let out = home.join("out/Big.zip");
    let mut text = fs::read(home.join("options.txt")).unwrap();
    text.resize(crate::untrusted::MAX_SETTINGS as usize + 1, b'#');
    put(&home.join("options.txt"), &text);
    let e = export(&home, "Big", Format::Zip, &[], &[], &out).unwrap_err();
    assert!(e.starts_with("Could not export Big:"), "{e}");
    assert!(e.contains("options.txt"), "{e}");
    assert!(!out.exists() && !out.with_extension("part").exists());
}

/// A linked folder is left out of the walk, however it is linked: one pointing outside the
/// instance, one looping back into it and the walked folder itself being a link. Linked files go in.
#[cfg(unix)]
#[test]
fn a_linked_folder_is_left_out_of_the_walk_and_a_linked_file_goes_in() {
    use std::os::unix::fs::symlink;
    let root = scratch("walk-links");
    let home = root.join("home");
    put(&home.join("mods/a.jar"), b"a");
    put(&root.join("outside/secret.txt"), b"s");
    put(&root.join("outside/b.jar"), b"b");
    symlink(root.join("outside"), home.join("mods/elsewhere")).unwrap();
    symlink(home.join("mods"), home.join("mods/loop")).unwrap();
    symlink(root.join("outside/b.jar"), home.join("mods/b.jar")).unwrap();
    let names = |dir: &Path| {
        let mut out = Vec::new();
        walk(&home, dir, &[], &mut out);
        out.into_iter().map(|(n, _)| n).collect::<Vec<_>>()
    };
    assert_eq!(names(&home.join("mods")), ["mods/a.jar", "mods/b.jar"]);
    symlink(root.join("outside"), home.join("config")).unwrap();
    assert!(
        names(&home.join("config")).is_empty(),
        "a linked folder is not walked"
    );
    let _ = fs::remove_dir_all(root);
}

/// A world whose folder is a link is refused with its name, not exported as an empty world.
#[cfg(unix)]
#[test]
fn a_world_that_is_a_link_is_refused() {
    use std::os::unix::fs::symlink;
    let root = scratch("world-link");
    let home = root.join("home");
    put(&root.join("elsewhere/level.dat"), b"x");
    put(&home.join("saves/Real/level.dat"), b"x");
    symlink(root.join("elsewhere"), home.join("saves/Linked")).unwrap();
    assert!(world_dir(&home, "Pack", "Real").is_ok());
    let e = world_dir(&home, "Pack", "Linked").unwrap_err();
    assert!(e.contains("Linked") && e.contains("link"), "{e}");
    assert_eq!(
        world_dir(&home, "Pack", "Missing").unwrap_err(),
        "Pack has no world Missing."
    );
    let _ = fs::remove_dir_all(root);
}
