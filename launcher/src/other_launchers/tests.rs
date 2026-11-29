use super::*;
use serde_json::json;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("horizon-other-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn prism_and_multimc_instances() {
    let root = scratch("prism");
    let fabric = root.join("instances/Fabric 1.21.1");
    write(
        &fabric.join("instance.cfg"),
        "[General]\nInstanceType=OneSix\nname=My Fabric\niconKey=default\n",
    );
    let pack = json!({"formatVersion": 1, "components": [
        {"uid": "org.lwjgl3", "version": "3.3.3", "dependencyOnly": true},
        {"uid": "net.minecraft", "version": "1.21.1", "important": true},
        {"uid": "net.fabricmc.intermediary", "version": "1.21.1"},
        {"uid": "net.fabricmc.fabric-loader", "version": "0.16.9"}
    ]});
    write(&fabric.join("mmc-pack.json"), &pack.to_string());
    write(&fabric.join("minecraft/mods/sodium.jar"), "jar");
    // MultiMC's game folder, and no instance.cfg: the folder's name.
    let old = root.join("instances/old");
    write(
        &old.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.12.2"},
            {"uid": "net.minecraftforge", "version": "14.23.5.2860"}]})
        .to_string(),
    );
    fs::create_dir_all(old.join(".minecraft")).unwrap();
    // Not an instance.
    fs::create_dir_all(root.join("instances/_MMC_TEMP")).unwrap();

    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(
        found,
        [
            Found {
                launcher: "Prism Launcher",
                name: "My Fabric".into(),
                minecraft: Some("1.21.1".into()),
                loader: Some(Loader {
                    name: "fabric",
                    version: "0.16.9".into()
                }),
                notes: None,
                icon: None,
                game: fabric.join("minecraft"),
                shared: false,
            },
            Found {
                launcher: "Prism Launcher",
                name: "old".into(),
                minecraft: Some("1.12.2".into()),
                loader: Some(Loader {
                    name: "forge",
                    version: "14.23.5.2860".into()
                }),
                notes: None,
                icon: None,
                game: old.join(".minecraft"),
                shared: false,
            },
        ]
    );
    assert_eq!(in_folder(&fabric, None)[0].name, "My Fabric");
    // Fabric comes along at the same version; the 1.12.2 Forge predates the installer
    // driver's 1.13 layout, so its block stays (`forge_install::supports`).
    assert_eq!(
        loader(&found[0]),
        Some(crate::loaders::Loader {
            kind: crate::loaders::Kind::Fabric,
            version: "0.16.9".into()
        })
    );
    assert_eq!(loader(&found[1]), None);
    assert_eq!(in_folder(&root.join("instances"), Some("MultiMC")).len(), 2);
    let named = root.join("MultiMC/instances/old");
    fs::create_dir_all(named.parent().unwrap()).unwrap();
    fs::rename(&old, &named).unwrap();
    assert_eq!(in_folder(&named, None)[0].launcher, "MultiMC");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn official_launcher_profiles() {
    let root = scratch("official");
    let custom = root.join("custom");
    let profiles = json!({"profiles": {
        "a": {"type": "latest-release", "lastVersionId": "latest-release", "name": ""},
        "b": {"type": "custom", "name": "Fabric", "lastVersionId": "fabric-loader-0.16.9-1.21.1",
              "gameDir": custom.to_string_lossy()},
        "c": {"type": "custom", "name": "Old Forge", "lastVersionId": "1.20.1-forge-47.3.0"},
        "d": {"type": "custom", "name": "", "lastVersionId": "1.21.4"},
        "e": {"type": "custom", "name": "Broken"}
    }});
    write(&root.join("launcher_profiles.json"), &profiles.to_string());
    let profile = |id: &str, parent: &str| {
        let file = root.join(format!("versions/{id}/{id}.json"));
        write(
            &file,
            &json!({"id": id, "inheritsFrom": parent}).to_string(),
        );
    };
    profile("fabric-loader-0.16.9-1.21.1", "1.21.1");
    profile("1.20.1-forge-47.3.0", "1.20.1");

    let found = in_folder(&root, None);
    let short: Vec<_> = found
        .iter()
        .map(|f| {
            (
                f.name.as_str(),
                f.minecraft.as_deref().unwrap(),
                f.loader.as_ref().map(|l| (l.name, l.version.as_str())),
                f.shared,
            )
        })
        .collect();
    assert_eq!(
        short,
        [
            ("1.21.4", "1.21.4", None, true),
            ("Fabric", "1.21.1", Some(("fabric", "0.16.9")), false),
            ("Latest release", "latest", None, true),
            ("Old Forge", "1.20.1", Some(("forge", "47.3.0")), true),
        ]
    );
    assert_eq!(found[1].game, custom);
    assert_eq!(found[0].game, root);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn copies_an_instance_but_only_what_a_shared_folder_holds_for_one() {
    let root = scratch("copy");
    let game = root.join("game");
    for f in [
        "saves/World/level.dat",
        "mods/a.jar",
        "kubejs/startup.js",
        "options.txt",
        "logs/latest.log",
        "versions/1.21.1/1.21.1.jar",
        "launcher_profiles.json",
    ] {
        write(&game.join(f), f);
    }
    let mut found = Found {
        launcher: "Prism Launcher",
        name: "x".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    let listed = |dir: &Path| {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let own = root.join("own");
    copy_game(&found, &own).unwrap();
    assert_eq!(
        listed(&own),
        ["kubejs", "mods", "options.txt", "saves", "versions"]
    );
    assert_eq!(
        fs::read_to_string(own.join("saves/World/level.dat")).unwrap(),
        "saves/World/level.dat"
    );

    found.shared = true;
    let shared = root.join("shared");
    copy_game(&found, &shared).unwrap();
    assert_eq!(listed(&shared), ["mods", "options.txt", "saves"]);
    // The other launcher's folder is left as it was.
    assert!(game.join("logs/latest.log").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn curseforge_and_modrinth_app_instances_are_their_game_folders() {
    let root = scratch("apps");
    let curseforge = root.join("Documents/curseforge/minecraft");
    write(&curseforge.join("Instances/All the Mods/mods/a.jar"), "jar");
    write(
        &curseforge.join("Instances/All the Mods/minecraftinstance.json"),
        "{}",
    );
    write(&curseforge.join("Instances/All the Mods/.curseclient"), "");
    fs::create_dir_all(curseforge.join("Instances/empty")).unwrap();
    let modrinth = root.join("data/ModrinthApp");
    write(
        &modrinth.join("profiles/Fabulously Optimized/options.txt"),
        "",
    );

    let folders = Folders {
        home: root.clone(),
        data: root.join("data"),
        config: root.join("config"),
    };
    let found = scan(Os::MacOs, &folders);
    let short: Vec<_> = found
        .iter()
        .map(|f| (f.launcher, f.name.as_str(), f.minecraft.is_none(), f.shared))
        .collect();
    assert_eq!(
        short,
        [
            (MODRINTH_APP, "Fabulously Optimized", true, false),
            (CURSEFORGE, "All the Mods", true, false),
        ]
    );
    let pack = curseforge.join("Instances/All the Mods");
    assert_eq!(in_folder(&curseforge, None), [found[1].clone()]);
    assert_eq!(in_folder(&pack, None), [found[1].clone()]);
    assert_eq!(in_folder(&modrinth, None), [found[0].clone()]);

    // The app's own files stay behind.
    let to = root.join("copy");
    copy_game(&found[1], &to).unwrap();
    assert!(to.join("mods/a.jar").is_file());
    assert!(!to.join("minecraftinstance.json").exists() && !to.join(".curseclient").exists());

    let err = isolated_import(&root, &found[1], "x", None, true).unwrap_err();
    assert_eq!(
        err,
        "the CurseForge app doesn't say which Minecraft version All the Mods plays here: name \
         it with --minecraft."
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[cfg(unix)]
fn a_linked_file_or_folder_is_not_copied() {
    let root = scratch("links");
    let game = root.join("game");
    write(&game.join("mods/real.jar"), "jar");
    write(&game.join("saves/world/level.dat"), "level");
    write(&root.join("outside/secret.txt"), "secret");
    std::os::unix::fs::symlink(root.join("outside"), game.join("linked-dir")).unwrap();
    std::os::unix::fs::symlink(
        root.join("outside/secret.txt"),
        game.join("mods/linked.jar"),
    )
    .unwrap();
    let found = Found {
        launcher: "Prism Launcher",
        name: "Linked".into(),
        minecraft: None,
        loader: None,
        notes: None,
        icon: None,
        game,
        shared: false,
    };
    let to = root.join("copy");
    copy_game(&found, &to).unwrap();
    assert!(to.join("mods/real.jar").is_file());
    assert!(to.join("saves/world/level.dat").is_file());
    assert!(!to.join("mods/linked.jar").exists());
    assert!(!to.join("linked-dir").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_curseforge_record_says_its_version_and_loader() {
    let root = scratch("cf-json");
    let pack = root.join("Documents/curseforge/minecraft/Instances/ForgePack");
    write(&pack.join("mods/forge-mod.jar"), "jar");
    write(&pack.join("options.txt"), "");
    write(
        &pack.join("minecraftinstance.json"),
        r#"{"gameVersion":"1.20.1","baseModLoader":{"name":"forge-47.2.0"}}"#,
    );
    let folders = Folders {
        home: root.clone(),
        data: root.join("data"),
        config: root.join("config"),
    };
    let found = scan(Os::Linux, &folders);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].minecraft.as_deref(), Some("1.20.1"));
    let loader = found[0].loader.as_ref().expect("a loader");
    assert_eq!(loader.name, "forge");
    assert_eq!(loader.version, "47.2.0");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mods_that_could_never_load_are_refused_or_left_behind_never_silent() {
    let root = scratch("blocked");
    let game = root.join("game");
    write(&game.join("mods/a.jar"), "jar");
    write(&game.join("options.txt"), "lang:en_us");
    let base = Found {
        launcher: "Prism Launcher",
        name: "x".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };

    // No loader recorded, mods present: blocked, and the reason says why and how to proceed.
    let why = mods_blocked(&base).expect("unknown loader + mods is blocked");
    assert!(why.contains("records no mod loader"), "{why}");
    assert!(why.contains("1 mod(s)"), "{why}");

    // Fabric/Quilt loaders are installed: not blocked.
    let mut fabric = base.clone();
    fabric.loader = Some(Loader {
        name: "fabric",
        version: "0.16".into(),
    });
    assert_eq!(mods_blocked(&fabric), None);

    // Forge/NeoForge on a supported Minecraft: installed, mods carry.
    let mut forge = base.clone();
    forge.loader = Some(Loader {
        name: "forge",
        version: "47.2.0".into(),
    });
    assert_eq!(mods_blocked(&forge), None);

    // A Forge whose Minecraft predates the driver's 1.13 layout: blocked, naming why.
    let mut old_forge = base.clone();
    old_forge.minecraft = Some("1.12.2".into());
    old_forge.loader = Some(Loader {
        name: "forge",
        version: "14.23.5.2860".into(),
    });
    let why = mods_blocked(&old_forge).expect("pre-1.13 forge is blocked");
    assert!(why.contains("forge 14.23.5.2860"), "{why}");
    assert!(why.contains("1.13"), "{why}");

    // No mods: never blocked.
    let mut empty = base.clone();
    empty.game = root.join("empty");
    write(&empty.game.join("options.txt"), "");
    assert_eq!(mods_blocked(&empty), None);

    // A link in mods/ is not a jar the copy would carry.
    #[cfg(unix)]
    {
        write(&game.join("mods/real.jar"), "jar");
        std::os::unix::fs::symlink("/etc/hostname", game.join("mods/link.jar")).unwrap();
        let mut linked = base.clone();
        linked.loader = Some(Loader {
            name: "fabric",
            version: "0.16".into(),
        });
        assert_eq!(mods_blocked(&linked), None);
        let _ = fs::remove_file(game.join("mods/link.jar"));
        let _ = fs::remove_file(game.join("mods/real.jar"));
    }

    // The import refuses with the reason and the escape, and makes nothing.
    let err = isolated_import(&root, &base, "blocked-copy", Some("1.21.1"), true).unwrap_err();
    assert!(err.contains("records no mod loader"), "{err}");
    assert!(err.contains("--no-mods"), "{err}");

    // With mods left behind, the copy keeps the rest.
    let made = isolated_import(&root, &base, "light-copy", Some("1.21.1"), false).unwrap();
    assert!(made.home.join("options.txt").is_file());
    assert!(!made.home.join("mods").exists());
    assert!(root.join("store/instances.json").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn qt_unescape_matches_the_writers_output() {
    // Qt's writer on real values (the two-pass replace corrupted the first two, review 15:09):
    assert_eq!(qt_unescape("C:\\\\new"), "C:\\new"); // a Windows path, as instance.cfg stores it
    assert_eq!(qt_unescape("one\\ntwo"), "one\ntwo"); // a multi-line note
    assert_eq!(qt_unescape("back\\\\slash"), "back\\slash");
    assert_eq!(qt_unescape("\\\\n"), "\\n"); // a literal backslash then n
    assert_eq!(qt_unescape("say \\t hi"), "say \\t hi"); // not an escape: kept
    assert_eq!(qt_unescape("ends\\\\"), "ends\\");
    assert_eq!(qt_unescape("plain"), "plain");
}

#[test]
fn prism_notes_carry_to_the_imported_instance() {
    let root = scratch("prism-notes");
    let pack = root.join("instances/Noted");
    // Qt's INI writer escapes a newline as \n and a backslash as \\.
    write(
        &pack.join("instance.cfg"),
        "[General]\nname=Noted\niconKey=default\nnotes=first line\\nsecond C:\\\\path\\\\x\n",
    );
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}).to_string(),
    );
    write(&pack.join("minecraft/options.txt"), "opts");

    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].notes.as_deref(),
        Some("first line\nsecond C:\\path\\x")
    );

    let made = isolated_import(&root, &found[0], "noted-copy", Some("1.21.1"), false).unwrap();
    let listed = isolated_list(&root);
    let again = listed.iter().find(|i| i.id == made.id).unwrap();
    assert_eq!(
        again.notes.as_deref(),
        Some("first line\nsecond C:\\path\\x")
    );
    assert!(root.join("store/instances.json").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn import_without_notes_leaves_them_unset() {
    let root = scratch("no-notes");
    let game = root.join("game");
    write(&game.join("options.txt"), "opts");
    let base = Found {
        launcher: "Prism Launcher",
        name: "x".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    let made = isolated_import(&root, &base, "noteless-copy", Some("1.21.1"), false).unwrap();
    let listed = isolated_list(&root);
    let again = listed.iter().find(|i| i.id == made.id).unwrap();
    assert_eq!(again.notes, None);
    assert!(root.join("store/instances.json").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn prism_icons_carry() {
    let root = scratch("prism-icons");
    let pack = root.join("instances/Pack");
    write(
        &pack.join("instance.cfg"),
        "[General]\nname=Pack\niconKey=custom\n",
    );
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}).to_string(),
    );
    write(&pack.join("minecraft/saves/x/level.dat"), "dat");
    write(&root.join("icons/custom.png"), "icon");
    // Its own icon.png wins over the iconKey.
    let own = root.join("instances/Own");
    write(
        &own.join("instance.cfg"),
        "[General]\nname=Own\niconKey=custom\n",
    );
    write(
        &own.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}).to_string(),
    );
    write(&own.join("minecraft/options.txt"), "opts");
    write(&own.join("icon.png"), "own");

    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found[1].icon, Some(root.join("icons/custom.png")));
    assert_eq!(found[0].icon, Some(own.join("icon.png")));

    let to = root.join("imported");
    copy_game(&found[1], &to).unwrap();
    assert_eq!(fs::read(to.join("icon.png")).unwrap(), b"icon");
    assert!(to.join("saves/x/level.dat").is_file());
}

#[test]
fn a_path_like_icon_key_carries_nothing() {
    let root = scratch("prism-icon-key-escape");
    let pack = root.join("instances/Pack");
    write(
        &pack.join("instance.cfg"),
        "[General]\nname=Pack\niconKey=../../outside\n",
    );
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}).to_string(),
    );
    write(&pack.join("minecraft/options.txt"), "opts");
    write(&root.join("outside.png"), "secret");
    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].icon, None);
    let to = root.join("imported");
    copy_game(&found[0], &to).unwrap();
    assert!(!to.join("icon.png").exists());
}

// Links are a unix-only fixture here, as in a_linked_file_or_folder_is_not_copied.
#[cfg(unix)]
#[test]
fn a_linked_icon_is_left_behind() {
    let root = scratch("prism-icon-link");
    let pack = root.join("instances/Pack");
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.21.1"}]}).to_string(),
    );
    write(&pack.join("minecraft/options.txt"), "opts");
    write(&root.join("real.png"), "icon");
    std::os::unix::fs::symlink(root.join("real.png"), pack.join("icon.png")).unwrap();
    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found[0].icon, Some(pack.join("icon.png")));
    let to = root.join("imported");
    copy_game(&found[0], &to).unwrap();
    // Detected through the link, refused by the no-follow copy: the card falls back to
    // the instance's mark, and the import still happened.
    assert!(!to.join("icon.png").exists());
    assert!(to.join("options.txt").is_file());
}

#[test]
fn a_missing_icon_never_fails_the_import() {
    let root = scratch("prism-icon-gone");
    let game = root.join("game");
    write(&game.join("options.txt"), "opts");
    // One gone between scan and import: skipped, not an import failure.
    let found = Found {
        launcher: "Prism Launcher",
        name: "Gone".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        icon: Some(root.join("vanished.png")),
        notes: None,
        game: game.clone(),
        shared: false,
    };
    copy_game(&found, &root.join("imported")).unwrap();
    assert!(root.join("imported/options.txt").is_file());
}

#[test]
fn a_forge_instance_carries_its_loader_and_mods() {
    let root = scratch("forge-import");
    let pack = root.join("instances/ForgePack");
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.20.1"},
            {"uid": "net.minecraftforge", "version": "47.2.0"}]})
        .to_string(),
    );
    write(&pack.join("minecraft/options.txt"), "opts");
    write(&pack.join("minecraft/mods/a.jar"), "jar");

    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found.len(), 1);
    // The loader carries, and its mods are no longer blocked.
    assert_eq!(mods_blocked(&found[0]), None);

    let made = isolated_import(&root, &found[0], "forge-copy", None, true).unwrap();
    let listed = isolated_list(&root);
    let again = listed.iter().find(|i| i.id == made.id).unwrap();
    // The recorded bare build is named the way Maven does for the installer download.
    assert_eq!(
        again.java.as_ref().unwrap().loader,
        Some(crate::loaders::Loader {
            kind: crate::loaders::Kind::Forge,
            version: "1.20.1-47.2.0".into()
        })
    );
    assert!(made.home.join("mods/a.jar").is_file());
    assert!(root.join("store/instances.json").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_legacy_neoforge_instance_carries_its_loader_and_mods() {
    let root = scratch("neoforge-legacy-import");
    let pack = root.join("instances/NeoPack");
    write(
        &pack.join("mmc-pack.json"),
        &json!({"components": [{"uid": "net.minecraft", "version": "1.20.1"},
            {"uid": "net.neoforged", "version": "47.1.106"}]})
        .to_string(),
    );
    write(&pack.join("minecraft/options.txt"), "opts");
    write(&pack.join("minecraft/mods/a.jar"), "jar");

    let found = prism_instances(&root, "Prism Launcher");
    assert_eq!(found.len(), 1);
    assert_eq!(mods_blocked(&found[0]), None);

    let made = isolated_import(&root, &found[0], "neo-copy", None, true).unwrap();
    let listed = isolated_list(&root);
    let again = listed.iter().find(|i| i.id == made.id).unwrap();
    // 1.20.1 NeoForge lives on the legacy artifact, Minecraft-prefixed like a Forge build.
    assert_eq!(
        again.java.as_ref().unwrap().loader,
        Some(crate::loaders::Loader {
            kind: crate::loaders::Kind::NeoForge,
            version: "1.20.1-47.1.106".into()
        })
    );
    assert!(made.home.join("mods/a.jar").is_file());
    assert!(root.join("store/instances.json").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn atlauncher_instances_are_read_from_their_instance_json() {
    // Synthetic folders holding only the fields four real instance.json files agree on.
    let root = scratch("atl");
    let forge = json!({"id": "1.20.1", "launcher": {"name": "My Pack", "pack": "Minecraft",
        "loaderVersion": {"version": "47.3.12", "rawVersion": "1.20.1-47.3.12",
            "recommended": false, "type": "Forge"}}});
    let neo = json!({"id": "1.21.1", "launcher": {"name": "Neo",
        "loaderVersion": {"version": "21.1.219", "type": "NeoForge"}}});
    let plain = json!({"id": "1.21.1", "launcher": {"name": ""}});
    let unknown = json!({"id": "1.20.1", "launcher": {"name": "Odd",
        "loaderVersion": {"version": "1", "type": "SomethingElse"}}});
    for (dir, doc) in [
        ("Pack1", &forge),
        ("Neo", &neo),
        ("Plain", &plain),
        ("Odd", &unknown),
    ] {
        write(
            &root.join("instances").join(dir).join("instance.json"),
            &doc.to_string(),
        );
    }
    write(&root.join("instances/Pack1/mods/a.jar"), "x");
    write(&root.join("instances/NotOne/readme.txt"), "x");
    write(
        &root.join("instances/NoLauncher/instance.json"),
        r#"{"id": "1.20.1"}"#,
    );
    write(
        &root.join("instances/NoId/instance.json"),
        r#"{"launcher": {"name": "x"}}"#,
    );
    let found = atlauncher_instances(&root);
    let names: Vec<_> = found.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["My Pack", "Neo", "Odd", "Plain"]);
    let pack = &found[0];
    assert_eq!(pack.launcher, "ATLauncher");
    assert_eq!(pack.minecraft.as_deref(), Some("1.20.1"));
    assert_eq!(pack.loader.as_ref().unwrap().name, "forge");
    assert_eq!(pack.loader.as_ref().unwrap().version, "47.3.12");
    assert_eq!(pack.game, root.join("instances/Pack1"));
    assert_eq!(found[1].loader.as_ref().unwrap().name, "neoforge");
    assert!(found[2].loader.is_none());
    assert!(found[3].loader.is_none());
    assert_eq!(in_folder(&root, None).len(), 4);
    assert_eq!(in_folder(&root.join("instances"), None).len(), 4);
    assert_eq!(in_folder(&root.join("instances/Pack1"), None).len(), 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn atlauncher_loader_types_match_whatever_the_case() {
    for (kind, want) in [
        ("fabric", "fabric"),
        ("Quilt", "quilt"),
        ("NEOFORGE", "neoforge"),
    ] {
        let launcher = json!({"loaderVersion": {"type": kind, "version": "1.0"}});
        assert_eq!(atlauncher_loader(&launcher).unwrap().name, want);
    }
    assert!(atlauncher_loader(&json!({"loaderVersion": {"type": "Forge"}})).is_none());
    assert!(atlauncher_loader(&json!({})).is_none());
}

#[test]
fn parallel_imports_keep_their_destination_stores_separate() {
    let threads: Vec<_> = (0..4)
        .map(|n| {
            std::thread::spawn(move || {
                let root = scratch(&format!("parallel-import-{n}"));
                let game = root.join("source");
                write(&game.join("options.txt"), &format!("worker:{n}"));
                let found = Found {
                    launcher: "Prism Launcher",
                    name: "source".into(),
                    minecraft: Some("1.21.1".into()),
                    loader: None,
                    notes: Some(format!("worker {n}")),
                    icon: None,
                    game,
                    shared: false,
                };
                let made = isolated_import(&root, &found, "same-name", None, false).unwrap();
                let listed = isolated_list(&root);
                let again = listed.iter().find(|i| i.id == made.id).unwrap();
                assert_eq!(again.notes, Some(format!("worker {n}")));
                assert_eq!(
                    fs::read_to_string(made.home.join("options.txt")).unwrap(),
                    format!("worker:{n}")
                );
                assert!(made.home.starts_with(root.join("destination")));
                assert!(root.join("store/instances.json").is_file());
                fs::remove_dir_all(root).unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

fn isolated_import(
    root: &Path,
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
            copy: &copy_game_skipping,
            game_home: &root.join("destination"),
            data: &root.join("store"),
            rollback: &|id| {
                crate::instances::delete_in(
                    &root.join("destination"),
                    &root.join("store"),
                    id,
                    &|path| fs::remove_dir_all(path).map_err(|e| e.to_string()),
                )
                .map(|_| ())
            },
            versions: &|| {
                crate::minecraft_versions::Versions::parse(
                    r#"{
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [
                {"id":"1.21.1","type":"release","url":"unused","sha1":"unused"},
                {"id":"1.20.1","type":"release","url":"unused","sha1":"unused"}
            ]
        }"#,
                )
            },
        },
    )
}
fn isolated_list(root: &Path) -> Vec<Instance> {
    crate::instances::list_in(&root.join("destination"), &root.join("store"))
}

#[test]
fn a_copy_failure_calls_the_owners_rollback_on_the_published_instance() {
    let root = scratch("rollback-owner");
    let home = root.join("destination");
    let data = root.join("store");
    let found = Found {
        launcher: "Prism Launcher",
        name: "missing".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: root.join("missing-source"),
        shared: false,
    };
    write(&found.game.join("options.txt"), "options");
    let called = std::cell::RefCell::new(None);
    let result = import_in(
        &found,
        "failed-copy",
        None,
        false,
        &ImportStore {
            copy: &|found, to, skip| {
                // A real file-over-directory error after metadata publication.
                fs::create_dir_all(to.join("options.txt")).unwrap();
                copy_game_skipping(found, to, skip)
            },
            game_home: &home,
            data: &data,
            versions: &|| {
                crate::minecraft_versions::Versions::parse(
                    r#"{"versions":[{"id":"1.21.1","type":"release","url":"unused","sha1":"unused"}]}"#,
                )
            },
            rollback: &|id| {
                let published = crate::instances::list_in(&home, &data);
                assert!(published.iter().any(|i| i.id == id));
                *called.borrow_mut() = Some(id.to_string());
                crate::instances::delete_in(&home, &data, id, &|path| {
                    fs::remove_dir_all(path).map_err(|e| e.to_string())
                })
                .map(|_| ())
            },
        },
    );
    assert!(result.unwrap_err().contains("Could not copy"));
    let id = called.borrow().clone().expect("owner rollback called");
    assert!(!crate::instances::list_in(&home, &data)
        .iter()
        .any(|i| i.id == id));
    assert!(!home.join("instances").join(id).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_unreadable_game_folder_is_an_import_error_not_an_empty_copy() {
    let root = scratch("source-gone");
    let game = root.join("game");
    let found = Found {
        launcher: "Prism Launcher",
        name: "Vanished".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    for shared in [false, true] {
        let found = Found {
            shared,
            ..found.clone()
        };
        let to = root.join(if shared { "shared" } else { "own" });
        assert!(copy_game(&found, &to).is_err());
        fs::write(&game, b"not a directory").unwrap();
        assert!(copy_game(&found, &to).is_err());
        assert_eq!(fs::read(&game).unwrap(), b"not a directory");
        fs::remove_file(&game).unwrap();
        fs::create_dir(&game).unwrap();
        copy_game(&found, &to).unwrap();
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&game).unwrap().count(), 0);
        fs::remove_dir(&game).unwrap();
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_copy_failure_reports_when_rollback_leaves_the_partial_instance() {
    let root = scratch("rollback-failure");
    let home = root.join("destination");
    let data = root.join("store");
    let found = Found {
        launcher: "Prism Launcher",
        name: "Original".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: root.join("source"),
        shared: false,
    };
    write(&found.game.join("options.txt"), "original options");
    let called = std::cell::RefCell::new(None);
    let result = import_in(
        &found,
        "partial-copy",
        None,
        false,
        &ImportStore {
            copy: &|found, to, skip| {
                fs::create_dir_all(to.join("options.txt")).unwrap();
                copy_game_skipping(found, to, skip)
            },
            game_home: &home,
            data: &data,
            versions: &|| {
                crate::minecraft_versions::Versions::parse(
                    r#"{"versions":[{"id":"1.21.1","type":"release","url":"unused","sha1":"unused"}]}"#,
                )
            },
            rollback: &|id| {
                *called.borrow_mut() = Some(id.to_string());
                // A failed Trash operation must remain visible to the person importing.
                crate::instances::delete_in(&home, &data, id, &|_| Err("Trash denied".into()))
                    .map(|_| ())
            },
        },
    );
    let error = result.unwrap_err();
    let id = called.borrow().clone().expect("rollback called");
    assert!(error.contains("Could not copy"));
    assert!(error.contains("Trash denied"));
    assert!(error.contains(&id));
    assert!(error.contains("partial instance"));
    assert!(crate::instances::list_in(&home, &data)
        .iter()
        .any(|i| i.id == id));
    assert!(home.join("instances").join(&id).is_dir());
    assert_eq!(
        fs::read(found.game.join("options.txt")).unwrap(),
        b"original options"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn final_import_metadata_failure_rolls_back_or_identifies_the_partial_instance() {
    for refuse_cleanup in [false, true] {
        let root = scratch(if refuse_cleanup {
            "metadata-cleanup-denied"
        } else {
            "metadata-cleanup"
        });
        let home = root.join("destination");
        let data = root.join("store");
        let blocked = data.join(format!("instances.json.tmp-{}", std::process::id()));
        let found = Found {
            launcher: "Prism Launcher",
            name: "Original".into(),
            minecraft: Some("1.21.1".into()),
            loader: None,
            notes: Some("keep my notes".into()),
            icon: None,
            game: root.join("source"),
            shared: false,
        };
        write(&found.game.join("options.txt"), "original options");
        let called = std::cell::RefCell::new(None);
        let result = import_in(
            &found,
            "metadata-copy",
            None,
            false,
            &ImportStore {
                game_home: &home,
                data: &data,
                versions: &|| {
                    crate::minecraft_versions::Versions::parse(
                        r#"{"versions":[{"id":"1.21.1","type":"release","url":"unused","sha1":"unused"}]}"#,
                    )
                },
                copy: &|found, to, skip| {
                    copy_game_skipping(found, to, skip)?;
                    assert_eq!(
                        fs::read(to.join("options.txt")).unwrap(),
                        b"original options"
                    );
                    // Fail only the final metadata write, after creation and real copying.
                    fs::create_dir(&blocked)
                },
                rollback: &|id| {
                    *called.borrow_mut() = Some(id.to_string());
                    fs::remove_dir(&blocked).unwrap();
                    crate::instances::delete_in(&home, &data, id, &|path| {
                        if refuse_cleanup {
                            Err("Trash denied".into())
                        } else {
                            fs::remove_dir_all(path).map_err(|e| e.to_string())
                        }
                    })
                    .map(|_| ())
                },
            },
        );
        let error = result.unwrap_err();
        assert!(error.contains("instances.json.tmp-"));
        let id = called
            .borrow()
            .clone()
            .expect("final metadata failure requested rollback");
        let remains = crate::instances::list_in(&home, &data)
            .iter()
            .any(|i| i.id == id);
        assert_eq!(remains, refuse_cleanup);
        assert_eq!(home.join("instances").join(&id).exists(), refuse_cleanup);
        if refuse_cleanup {
            assert!(error.contains("Trash denied"));
            assert!(error.contains(&id));
            assert!(error.contains("partial instance"));
        }
        assert_eq!(
            fs::read(found.game.join("options.txt")).unwrap(),
            b"original options"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn special_files_are_skipped_at_both_levels_of_an_import() {
    use std::os::unix::ffi::OsStrExt;
    let root = scratch("special-files");
    let game = root.join("game");
    write(&game.join("options.txt"), "options");
    write(&game.join("saves/world/level.dat"), "world");
    for path in [game.join("pipe"), game.join("saves/world/pipe")] {
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the C string is valid and names a scratch path owned by this test.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }
    let found = Found {
        launcher: "Prism Launcher",
        name: "Special".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    let to = root.join("copy");
    copy_game(&found, &to).unwrap();
    assert_eq!(fs::read(to.join("options.txt")).unwrap(), b"options");
    assert_eq!(
        fs::read(to.join("saves/world/level.dat")).unwrap(),
        b"world"
    );
    assert!(!to.join("pipe").exists());
    assert!(!to.join("saves/world/pipe").exists());
    assert!(game.join("pipe").exists());
    assert!(game.join("saves/world/pipe").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn own_folder_import_leaves_root_credentials_and_sessions_behind() {
    let root = scratch("root-secrets");
    let game = root.join("game");
    let sensitive = [
        "accounts.json",
        "launcher_accounts.json",
        "launcher_profiles.json",
        "session.json",
    ];
    for name in sensitive {
        write(&game.join(name), "private fixture");
    }
    for name in [
        "options.txt",
        "saves/World/level.dat",
        "config/accounts.json",
    ] {
        write(&game.join(name), "game fixture");
    }
    let found = Found {
        launcher: "Prism Launcher",
        name: "Private".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    let to = root.join("copy");
    copy_game(&found, &to).unwrap();
    for name in sensitive {
        assert!(!to.join(name).exists(), "copied {name}");
        assert_eq!(fs::read(game.join(name)).unwrap(), b"private fixture");
    }
    for name in [
        "options.txt",
        "saves/World/level.dat",
        "config/accounts.json",
    ] {
        assert_eq!(fs::read(to.join(name)).unwrap(), b"game fixture");
        assert_eq!(fs::read(game.join(name)).unwrap(), b"game fixture");
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn root_copy_preserves_distinct_non_utf8_file_and_folder_names() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let root = scratch("raw-names");
    let game = root.join("source");
    fs::create_dir_all(&game).unwrap();
    let names: Vec<_> = [
        b"file-\xff".as_slice(),
        b"file-\xfe",
        b"dir-\xff",
        b"dir-\xfe",
    ]
    .iter()
    .map(|bytes| OsString::from_vec(bytes.to_vec()))
    .collect();
    for (i, name) in names.iter().enumerate() {
        let path = game.join(name);
        if i < 2 {
            fs::write(path, [i as u8]).unwrap();
        } else {
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("kept"), [i as u8]).unwrap();
        }
    }
    let found = Found {
        launcher: "Prism Launcher",
        name: "raw names".into(),
        minecraft: None,
        loader: None,
        notes: None,
        game: game.clone(),
        icon: None,
        shared: false,
    };
    let to = root.join("copy");
    copy_game_skipping(&found, &to, false).unwrap();
    assert_eq!(fs::read_dir(&to).unwrap().count(), 4);
    for (i, name) in names.iter().enumerate() {
        let relative = if i < 2 {
            PathBuf::from(name)
        } else {
            PathBuf::from(name).join("kept")
        };
        assert_eq!(fs::read(to.join(&relative)).unwrap(), [i as u8]);
        assert_eq!(fs::read(game.join(&relative)).unwrap(), [i as u8]);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_regular_jar_files_count_as_mods() {
    let root = scratch("jar-kinds");
    let game = root.join("source");
    fs::create_dir_all(game.join("mods/folder.jar")).unwrap();
    let found = Found {
        launcher: "Prism Launcher",
        name: "jar kinds".into(),
        minecraft: None,
        loader: None,
        notes: None,
        game: game.clone(),
        icon: None,
        shared: false,
    };
    assert_eq!(mod_jars(&found), 0);
    fs::write(game.join("mods/actual.jar"), b"fixture jar").unwrap();
    fs::write(game.join("mods/readme.txt"), b"not a mod").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(game.join("mods/actual.jar"), game.join("mods/link.jar")).unwrap();
    assert_eq!(mod_jars(&found), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn root_identity_names_are_excluded_regardless_of_ascii_case() {
    let root = scratch("identity-case");
    let game = root.join("source");
    fs::create_dir_all(&game).unwrap();
    let identities = [
        "Accounts.json",
        "LAUNCHER_ACCOUNTS.JSON",
        "Launcher_Profiles.Json",
        "SESSION.JSON",
    ];
    for name in identities {
        fs::write(game.join(name), b"fixture identity").unwrap();
    }
    fs::write(game.join("options.txt"), b"options").unwrap();
    fs::write(game.join("my-accounts.json"), b"ordinary file").unwrap();
    let found = Found {
        launcher: "Prism Launcher",
        name: "case variants".into(),
        minecraft: None,
        loader: None,
        notes: None,
        game: game.clone(),
        icon: None,
        shared: false,
    };
    let to = root.join("copy");
    copy_game_skipping(&found, &to, false).unwrap();
    for name in identities {
        assert!(!to.join(name).exists(), "identity copied: {name}");
        assert_eq!(fs::read(game.join(name)).unwrap(), b"fixture identity");
    }
    assert_eq!(fs::read(to.join("options.txt")).unwrap(), b"options");
    assert_eq!(
        fs::read(to.join("my-accounts.json")).unwrap(),
        b"ordinary file"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn own_folder_import_leaves_root_msa_token_behind() {
    let root = scratch("root-msa-token");
    let game = root.join("game");
    for name in ["msa_token.json", "MSA_TOKEN.JSON", "Msa_Token.Json"] {
        write(&game.join(name), "private token fixture");
    }
    write(&game.join("config/msa_token.json"), "mod config fixture");
    let found = Found {
        launcher: "Prism Launcher",
        name: "Private".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game: game.clone(),
        shared: false,
    };
    let to = root.join("copy");
    copy_game(&found, &to).unwrap();
    for name in ["msa_token.json", "MSA_TOKEN.JSON", "Msa_Token.Json"] {
        assert!(!to.join(name).exists(), "copied root sign-in token: {name}");
        assert_eq!(fs::read(game.join(name)).unwrap(), b"private token fixture");
    }
    assert_eq!(
        fs::read(to.join("config/msa_token.json")).unwrap(),
        b"mod config fixture"
    );
    assert_eq!(
        fs::read(game.join("config/msa_token.json")).unwrap(),
        b"mod config fixture"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_game_folder_replaced_by_a_link_is_not_read() {
    let root = scratch("root-link");
    let game = root.join("game");
    let outside = root.join("outside");
    write(&outside.join("options.txt"), "outside fixture");
    std::os::unix::fs::symlink(&outside, &game).unwrap();
    let found = Found {
        launcher: "Prism Launcher",
        name: "Changed".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        icon: None,
        game,
        shared: false,
    };
    let to = root.join("copy");
    assert!(
        copy_game(&found, &to).is_err(),
        "followed linked game folder"
    );
    assert!(!to.exists(), "created destination before checking source");
    assert_eq!(
        fs::read(outside.join("options.txt")).unwrap(),
        b"outside fixture"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn import_copy_matrix_preserves_game_data_and_originals_with_or_without_mods() {
    let root = scratch("copy-matrix");
    let game = root.join("source");
    let files = [
        ("saves/world/level.dat", "world fixture"),
        ("mods/mod.jar", "mod fixture"),
        ("config/mod/settings.json", "config fixture"),
        ("resourcepacks/pack.zip", "resource fixture"),
        ("shaderpacks/pack.zip", "shader fixture"),
        ("screenshots/screen.png", "screenshot fixture"),
        ("options.txt", "options fixture"),
        ("servers.dat", "servers fixture"),
        ("optionsshaders.txt", "shader options fixture"),
        ("kubejs/startup.js", "script fixture"),
        ("accounts.json", "private fixture"),
        ("msa_token.json", "private token fixture"),
        ("logs/latest.log", "log fixture"),
    ];
    for (name, contents) in files {
        write(&game.join(name), contents);
    }
    for shared in [false, true] {
        for skip_mods in [false, true] {
            let found = Found {
                launcher: "Prism Launcher",
                name: "matrix".into(),
                minecraft: Some("1.21.1".into()),
                loader: None,
                notes: None,
                icon: None,
                game: game.clone(),
                shared,
            };
            let to = root.join(format!("copy-{shared}-{skip_mods}"));
            copy_game_skipping(&found, &to, skip_mods).unwrap();
            for (name, contents) in files {
                let kept = match name {
                    "accounts.json" | "msa_token.json" | "logs/latest.log" => false,
                    "mods/mod.jar" => !skip_mods,
                    "kubejs/startup.js" => !shared,
                    _ => true,
                };
                if kept {
                    assert_eq!(fs::read(to.join(name)).unwrap(), contents.as_bytes());
                } else {
                    assert!(!to.join(name).exists(), "unexpected file: {name}");
                }
                assert_eq!(fs::read(game.join(name)).unwrap(), contents.as_bytes());
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overlapping_copy_folders_are_refused_before_destination_mutation() {
    let root = scratch("copy-overlap");
    let game = root.join("source");
    write(&game.join("options.txt"), "original fixture");
    let found = Found {
        launcher: "Prism Launcher",
        name: "overlap".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        game: game.clone(),
        icon: None,
        shared: false,
    };
    let nested = game.join("nested/deeper");
    assert!(copy_game(&found, &nested).is_err());
    assert!(!game.join("nested").exists());
    assert!(copy_game(&found, &game).is_err());
    assert_eq!(
        fs::read(game.join("options.txt")).unwrap(),
        b"original fixture"
    );
    assert!(copy_game(&found, &root).is_err());
    assert!(!root.join("options.txt").exists());
    let separate = root.join("copy");
    copy_game(&found, &separate).unwrap();
    assert_eq!(
        fs::read(separate.join("options.txt")).unwrap(),
        b"original fixture"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn destination_alias_inside_original_is_refused_before_copy() {
    let root = scratch("copy-overlap-alias");
    let game = root.join("source");
    write(&game.join("options.txt"), "original fixture");
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&game, &alias).unwrap();
    assert!(reject_copy_overlap(&game, &alias.join("nested")).is_err());
    assert!(!game.join("nested").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn import_destination_inside_original_is_refused_before_reserving_an_instance() {
    let root = scratch("import-overlap-preflight");
    let game = root.join("source");
    write(&game.join("options.txt"), "original fixture");
    let found = Found {
        launcher: "Prism Launcher",
        name: "overlap".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        game: game.clone(),
        icon: None,
        shared: false,
    };
    let destination = game.join("nested-home");
    let error = import_in(
        &found,
        "copy",
        None,
        false,
        &ImportStore {
            game_home: &destination,
            data: &root.join("data"),
            versions: &|| panic!("must refuse before loading versions"),
            rollback: &|_| panic!("must not create an instance"),
            copy: &|_, _, _| panic!("must not start copying"),
        },
    )
    .unwrap_err();
    assert!(error.contains("overlap"));
    assert!(!destination.exists());
    assert_eq!(
        fs::read(game.join("options.txt")).unwrap(),
        b"original fixture"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_import_source_keeps_the_copy_context_and_source_path() {
    let root = scratch("missing-source-context");
    let missing = root.join("gone-game");
    let found = Found {
        launcher: "Prism Launcher",
        name: "gone".into(),
        minecraft: Some("1.21.1".into()),
        loader: None,
        notes: None,
        game: missing.clone(),
        icon: None,
        shared: false,
    };
    let destination = root.join("destination");
    let error = import_in(
        &found,
        "copy",
        None,
        false,
        &ImportStore {
            game_home: &destination,
            data: &root.join("data"),
            versions: &|| panic!("must refuse before loading versions"),
            rollback: &|_| panic!("must not create an instance"),
            copy: &|_, _, _| panic!("must not start copying"),
        },
    )
    .unwrap_err();
    assert!(error.starts_with("Could not copy "));
    assert!(error.contains(&missing.display().to_string()));
    assert!(!destination.exists());
    fs::remove_dir_all(root).unwrap();
}

/// `skeleton` grown to exactly the settings cap by padding its `"@@"` marker into one long
/// string value: still valid JSON. `over` is one byte past it.
fn at_cap(skeleton: &str) -> String {
    let fixed = skeleton.replace("\"@@\"", "\"\"");
    let pad = crate::untrusted::MAX_SETTINGS as usize - fixed.len();
    let out = fixed.replacen("\"\"", &format!("\"{}\"", "x".repeat(pad)), 1);
    assert_eq!(out.len() as u64, crate::untrusted::MAX_SETTINGS);
    out
}

fn over(skeleton: &str) -> String {
    format!("{} ", at_cap(skeleton))
}

#[test]
fn past_the_cap_a_metadata_file_reads_as_no_instance() {
    let root = scratch("past-cap");

    // The official launcher: launcher_profiles.json past the cap is no profiles.
    let official = root.join("official");
    let profiles = r#"{"profiles":{"a":{"name":"@@","type":"custom","lastVersionId":"1.21.1"}}}"#;
    write(&official.join("launcher_profiles.json"), &at_cap(profiles));
    assert_eq!(official_profiles(&official).len(), 1, "at the cap");
    write(&official.join("launcher_profiles.json"), &over(profiles));
    assert!(
        official_profiles(&official).is_empty(),
        "past the cap: no profiles"
    );

    // A loader profile whose version file is past the cap: the id stands, no loader named.
    let fid = "fabric-loader-0.16.9-1.21.1";
    write(
        &official.join("launcher_profiles.json"),
        &format!(r#"{{"profiles":{{"a":{{"name":"F","lastVersionId":"{fid}"}}}}}}"#),
    );
    let vjson = r#"{"inheritsFrom":"1.21.1","_pad":"@@"}"#;
    write(
        &official.join(format!("versions/{fid}/{fid}.json")),
        &at_cap(vjson),
    );
    let f = official_profiles(&official);
    assert_eq!(f[0].minecraft.as_deref(), Some("1.21.1"), "at the cap");
    assert_eq!(f[0].loader.as_ref().map(|l| l.name), Some("fabric"));
    write(
        &official.join(format!("versions/{fid}/{fid}.json")),
        &over(vjson),
    );
    let f = official_profiles(&official);
    assert_eq!(
        f[0].minecraft.as_deref(),
        Some(fid),
        "past the cap the id stands"
    );
    assert_eq!(f[0].loader, None, "past the cap: no loader named");

    // Prism/MultiMC: mmc-pack.json is required; instance.cfg only enriches.
    let prism = root.join("prism/instances/Big");
    let pack = r#"{"components":[{"uid":"net.minecraft","version":"@@"}]}"#;
    write(&prism.join("mmc-pack.json"), &at_cap(pack));
    fs::create_dir_all(prism.join("minecraft")).unwrap();
    assert!(
        prism_instance(&prism, "Prism Launcher").is_some(),
        "at the cap"
    );
    write(&prism.join("mmc-pack.json"), &over(pack));
    assert!(
        prism_instance(&prism, "Prism Launcher").is_none(),
        "past the cap: no instance"
    );
    write(&prism.join("mmc-pack.json"), &at_cap(pack));
    let ini = "[General]\nname=\n";
    let cfg_at = format!(
        "[General]\nname={}\n",
        "y".repeat(crate::untrusted::MAX_SETTINGS as usize - ini.len())
    );
    assert_eq!(cfg_at.len() as u64, crate::untrusted::MAX_SETTINGS);
    write(&prism.join("instance.cfg"), &cfg_at);
    let f = prism_instance(&prism, "Prism Launcher").unwrap();
    assert_eq!(
        f.name.len(),
        crate::untrusted::MAX_SETTINGS as usize - ini.len(),
        "at the cap the name is whole"
    );
    write(&prism.join("instance.cfg"), &format!("{cfg_at}y"));
    let f = prism_instance(&prism, "Prism Launcher").unwrap();
    assert_eq!(f.name, "Big", "past the cap the folder names it");
    assert_eq!(f.notes, None, "past the cap: no notes");

    // ATLauncher: instance.json is required.
    let atl = root.join("atl/instances/BigAtl");
    let ajson = r#"{"id":"1.21.1","launcher":{"name":"@@"}}"#;
    write(&atl.join("instance.json"), &at_cap(ajson));
    assert!(atlauncher_instance(&atl).is_some(), "at the cap");
    write(&atl.join("instance.json"), &over(ajson));
    assert!(
        atlauncher_instance(&atl).is_none(),
        "past the cap: no instance"
    );

    // The CurseForge app: minecraftinstance.json only enriches the game folder find.
    let cf = root.join("cf/Instances/BigCF");
    fs::create_dir_all(cf.join("saves")).unwrap();
    let cjson = r#"{"gameVersion":"1.21.1","baseModLoader":{"name":"forge-47.2.0"},"_pad":"@@"}"#;
    write(&cf.join("minecraftinstance.json"), &at_cap(cjson));
    let f = curseforge_instances(&root.join("cf"));
    assert_eq!(f[0].minecraft.as_deref(), Some("1.21.1"), "at the cap");
    assert_eq!(f[0].loader.as_ref().map(|l| l.name), Some("forge"));
    write(&cf.join("minecraftinstance.json"), &over(cjson));
    let f = curseforge_instances(&root.join("cf"));
    assert_eq!(f.len(), 1, "the folder still imports");
    assert_eq!(f[0].minecraft, None, "past the cap: no version from it");
    assert_eq!(f[0].loader, None, "past the cap: no loader from it");

    fs::remove_dir_all(&root).unwrap();
}
