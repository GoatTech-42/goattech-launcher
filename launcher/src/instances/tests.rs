use super::*;
use std::collections::BTreeMap;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-instances-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Every file under `dir`, relative, with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.insert(p.strip_prefix(root).unwrap().into(), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A game home as a player has it before instances: worlds, options, packs, a session, an
/// imported modpack and a registry modpack with their own worlds.
fn player_home(home: &Path) {
    put(&home.join("saves/World/level.dat"), "world");
    put(&home.join("saves/World/region/r.0.0.mca"), "region");
    put(&home.join("saves/Other/level.dat"), "other");
    put(&home.join("options.txt"), "fov:90\n");
    put(&home.join("horizon-player.txt"), "name:Player123\n");
    put(&home.join("resourcepacks/faithful.zip"), "pack");
    put(&home.join("logs/latest.log"), "log");
    put(&home.join("sessions/a.json"), "token");
    put(&home.join("telemetry/consent.json"), "{}");
    let pack = horizon_port_pack::import::Pack {
        name: "Small Pack".into(),
        ..Default::default()
    };
    put(
        &home.join("ports/small-pack/pack.json"),
        &serde_json::to_string(&pack).unwrap(),
    );
    put(
        &home.join("ports/small-pack/home/saves/Modded/level.dat"),
        "modded",
    );
    put(
        &home.join("horizon-packs/cozy/pack.json"),
        r#"{"id":"cozy","name":"Cozy","version":"1.0.0","sha256":"00","mods":[]}"#,
    );
    put(
        &home.join("horizon-packs/cozy/home/saves/Cozy/level.dat"),
        "cozy",
    );
}

#[test]
fn a_new_player_name_replaces_the_kept_one_everywhere() {
    let root = scratch("newname");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    // An own instance that has the old name, and one with no file yet.
    put(
        &home.join("instances/one/horizon-player.txt"),
        "name:Player123\n",
    );
    fs::create_dir_all(home.join("instances/two")).unwrap();
    let name = new_player_name_in(&home, &data).unwrap();
    assert_ne!(name, "Player123");
    assert!(name.starts_with("Player") && name.len() == 11);
    let kept = |home: &Path| fs::read_to_string(home.join("horizon-player.txt")).unwrap();
    for h in [
        &home,
        &home.join("instances/one"),
        &home.join("instances/two"),
        &home.join("ports/small-pack/home"),
        &home.join("horizon-packs/cozy/home"),
    ] {
        assert_eq!(kept(h), format!("name:{name}\n"), "{}", h.display());
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn existing_worlds_stay_where_they_are_and_every_folder_becomes_an_instance() {
    let root = scratch("migrate");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    let before = files(&home);

    // A launcher with instances, on a player's existing folders: no instances.json yet.
    let all = list_in(&home, &data);
    let ids: Vec<&str> = all.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, [DEFAULT, "pack:cozy", "port:small-pack"]);
    assert_eq!(all[0].name, "Horizon");
    assert_eq!(all[0].home, home);
    assert_eq!(all[1].home, home.join("horizon-packs/cozy/home"));
    assert_eq!(all[2].name, "Small Pack");
    assert_eq!(all[2].home, home.join("ports/small-pack/home"));

    // Everything the player can do with instances, then not one byte of theirs has moved.
    let empty = create_in(&home, &data, "Survival", None, None).unwrap();
    let copy = create_in(&home, &data, "My copy", Some(&all[0]), None).unwrap();
    edit_in(&home, &data, DEFAULT, |m| m.name = Some("Main".into())).unwrap();
    edit_in(&home, &data, "Small Pack", |m| {
        m.icon = Some(Icon::Texture("diamond".into()));
        m.group = Some("Modded".into());
    })
    .unwrap();
    let after = files(&home);
    for (path, bytes) in &before {
        assert_eq!(after.get(path), Some(bytes), "{} changed", path.display());
    }
    assert!(!data.join("settings.json").exists());

    // The empty one has only the player's options and name; the copy has the worlds and
    // packs, never the sessions, logs, data collection or other instances.
    assert_eq!(empty.home, home.join("instances/survival"));
    let empty_files: Vec<PathBuf> = files(&empty.home).into_keys().collect();
    assert_eq!(
        empty_files,
        [PathBuf::from("horizon-player.txt"), "options.txt".into()]
    );
    let copied = files(&copy.home);
    for kept in [
        "saves/World/region/r.0.0.mca",
        "saves/Other/level.dat",
        "resourcepacks/faithful.zip",
    ] {
        assert_eq!(copied[Path::new(kept)], before[Path::new(kept)]);
    }
    assert!(copied.keys().all(|p| {
        let top = p.components().next().unwrap().as_os_str().to_str().unwrap();
        !NOT_COPIED.contains(&top)
    }));

    let all = list_in(&home, &data);
    assert_eq!(all[0].name, "Main");
    let port = find_in(&all, "port:small-pack").unwrap();
    assert_eq!(port.group.as_deref(), Some("Modded"));
    assert_eq!(port.home, home.join("ports/small-pack/home"));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn names_stay_unique_and_packs_are_not_copied() {
    let root = scratch("names");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    create_in(&home, &data, "Survival", None, None).unwrap();
    assert!(create_in(&home, &data, "survival", None, None).is_err());
    assert!(create_in(&home, &data, "  ", None, None).is_err());
    // Another name with the same folder name gets the next free folder.
    let second = create_in(&home, &data, "Survival!", None, None).unwrap();
    assert_eq!(second.id, "survival-2");
    assert_eq!(second.name, "Survival!");
    assert!(edit_in(&home, &data, "survival-2", |m| m.name =
        Some("SURVIVAL".into()))
    .is_err());
    let port = find_in(&list_in(&home, &data), "small-pack").unwrap();
    assert!(create_in(&home, &data, "Pack copy", Some(&port), None).is_err());
    assert!(!home.join("instances/pack-copy").exists());
    // An empty group is no group.
    let grouped = edit_in(&home, &data, "Survival", |m| m.group = Some(" ".into())).unwrap();
    assert_eq!(grouped.group, None);
    // An import named like an instance: both can still change everything but their names.
    let mut store = Store::load(&data);
    store.instances.entry(port.id.clone()).or_default().name = Some("Survival".into());
    store.save(&data).unwrap();
    let launched = edit_in(&home, &data, "survival", |m| {
        m.launch.wrapper = "nice".into()
    })
    .unwrap();
    assert_eq!(launched.launch.wrapper, "nice");
    assert!(edit_in(&home, &data, "survival-2", |m| m.name =
        Some("survival".into()))
    .is_err());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_instance_follows_the_players_answers() {
    let root = scratch("follow");
    let (main, own) = (root.join("main"), root.join("own"));
    put(&main.join("options.txt"), "fov:90\n");
    put(&main.join("horizon-player.txt"), "name:Player123\n");
    put(&main.join("telemetry/consent.json"), r#"{"version":1}"#);
    horizon_core::no_ai::set(&main, true).unwrap();
    put(&own.join("options.txt"), "fov:70\n");
    follow_player(&main, &own);
    assert_eq!(
        fs::read_to_string(own.join("options.txt")).unwrap(),
        "fov:70\n"
    );
    assert_eq!(
        fs::read_to_string(own.join("horizon-player.txt")).unwrap(),
        "name:Player123\n"
    );
    assert_eq!(
        fs::read_to_string(own.join("telemetry/consent.json")).unwrap(),
        r#"{"version":1}"#
    );
    assert!(horizon_core::no_ai::is_on(&own));
    horizon_core::no_ai::set(&main, false).unwrap();
    follow_player(&main, &own);
    assert!(!horizon_core::no_ai::is_on(&own));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn icons_are_a_texture_name_or_a_colour() {
    assert_eq!(Icon::parse("#3FA7D6"), Ok(Icon::Colour("#3fa7d6".into())));
    assert_eq!(
        Icon::parse("grass_block"),
        Ok(Icon::Texture("grass_block".into()))
    );
    for bad in ["#12345", "../x", "Grass", "", "#zzzzzz"] {
        assert!(Icon::parse(bad).is_err(), "{bad}");
    }
    let root = scratch("icon");
    put(
        &root.join("assets/minecraft/textures/item/diamond.png"),
        "png",
    );
    let diamond = Icon::Texture("diamond".into()).texture(&root).unwrap();
    assert!(diamond.ends_with("item/diamond.png"));
    assert_eq!(Icon::Texture("stone".into()).texture(&root), None);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_instance_keeps_its_own_version_until_it_follows_updates_again() {
    let root = scratch("version");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    create_in(&home, &data, "Old world", None, None).unwrap();
    let pinned = edit_in(&home, &data, "Old world", |m| {
        m.version = Some("v0.1.0".into())
    })
    .unwrap();
    assert_eq!(pinned.version.as_deref(), Some("v0.1.0"));
    // Renaming keeps it; the other instances follow the launcher's version.
    let renamed = edit_in(&home, &data, "old-world", |m| m.name = Some("Older".into())).unwrap();
    assert_eq!(renamed.version.as_deref(), Some("v0.1.0"));
    assert!(list_in(&home, &data)
        .iter()
        .filter(|i| i.id != "old-world")
        .all(|i| i.version.is_none()));
    let follows = edit_in(&home, &data, "Older", |m| m.version = None).unwrap();
    assert_eq!(follows.version, None);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn play_time_adds_up_per_instance_and_survives_a_rename() {
    let root = scratch("play-time");
    let (home, data) = (root.join("home"), root.join("data"));
    fs::create_dir_all(home.join(OWN).join("skyblock")).unwrap();
    let ended = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    record_play_in(&data, "skyblock", Duration::from_secs(25 * 60 + 10), ended).unwrap();
    edit_in(&home, &data, "skyblock", |m| m.name = Some("Sky".into())).unwrap();
    let later = ended + Duration::from_secs(3600);
    record_play_in(&data, "skyblock", Duration::from_secs(40 * 60), later).unwrap();
    let all = list_in(&home, &data);
    let sky = find_in(&all, "Sky").unwrap();
    assert_eq!(sky.played, Duration::from_secs(65 * 60 + 10));
    assert_eq!(sky.last_played, Some(later));
    let default = find_in(&all, DEFAULT).unwrap();
    assert_eq!(
        (default.played, default.last_played),
        (Duration::ZERO, None)
    );
    // Never played: nothing written for it.
    let text = fs::read_to_string(data.join(FILE)).unwrap();
    assert!(!text.contains("horizon"), "{text}");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn play_time_reads_as_minutes_then_hours() {
    let t = |s| play_time(Duration::from_secs(s));
    assert_eq!(t(59), "under a minute");
    assert_eq!(t(12 * 60 + 59), "12 min");
    assert_eq!(t(3 * 3600 + 5 * 60), "3 h 05 min");
    assert_eq!(t(140 * 3600 + 7 * 60), "140 h");
}

/// A Java instance: an empty folder of its own (the real game keeps its own options), its
/// version in instances.json, kept by a copy, and refused by Play until the launcher starts
/// the real game; Horizon instances' entries stay as they were.
#[test]
fn a_java_instance_plays_one_minecraft_version_in_its_own_folder() {
    let root = scratch("java");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    let java = create_in(&home, &data, "Vanilla 1.21.4", None, Some("1.21.4")).unwrap();
    assert_eq!(java.home, home.join(OWN).join("vanilla-1-21-4"));
    assert_eq!(fs::read_dir(&java.home).unwrap().count(), 0);
    assert_eq!(java.java.as_ref().unwrap().minecraft, "1.21.4");
    let copy = create_in(&home, &data, "Second", Some(&java), None).unwrap();
    assert_eq!(copy.java, java.java);
    let horizon = create_in(&home, &data, "Horizon two", None, None).unwrap();
    assert_eq!(horizon.java, None);
    let store = fs::read_to_string(data.join(FILE)).unwrap();
    assert_eq!(
        store.matches("\"minecraft\": \"1.21.4\"").count(),
        2,
        "{store}"
    );
    let mut cmd = Command::new("game");
    let refused = apply(&mut cmd, &java).unwrap_err();
    assert!(
        refused.contains("plays Minecraft 1.21.4 (Java Edition)"),
        "{refused}"
    );
    edit_in(&home, &data, &java.id, |m| {
        m.java.as_mut().unwrap().memory_mb = Some(6144)
    })
    .unwrap();
    let edited = find_in(&list_in(&home, &data), &java.id).unwrap();
    assert_eq!(edited.java.unwrap().memory_mb, Some(6144));
    fs::remove_dir_all(&root).unwrap();
}

/// Delete moves an instance's folder to the Trash and forgets it; one deleted outside the
/// launcher is forgotten when the list is next read (#horizon-bugs: an instance that stayed).
#[test]
fn deleted_instances_go_to_the_trash_and_are_forgotten() {
    let root = scratch("delete");
    let (home, data, trash) = (root.join("home"), root.join("data"), root.join("trash"));
    player_home(&home);
    let to_trash = |p: &Path| crate::desktop_seams::to_folder(p, &trash);
    let survival = create_in(&home, &data, "Survival", None, None).unwrap();
    put(&survival.home.join("saves/Base/level.dat"), "base");
    edit_in(&home, &data, "Survival", |m| m.group = Some("Mine".into())).unwrap();
    let gone = delete_in(&home, &data, "Survival", &to_trash).unwrap();
    assert_eq!(gone.id, "survival");
    assert_eq!(
        fs::read(trash.join("survival/saves/Base/level.dat")).unwrap(),
        b"base"
    );
    assert!(find_in(&list_in(&home, &data), "Survival").is_err());
    assert!(!Store::load(&data).instances.contains_key("survival"));
    // The game's home stays; an imported pack goes like an instance.
    assert!(delete_in(&home, &data, DEFAULT, &to_trash)
        .unwrap_err()
        .contains("can't be deleted"));
    assert!(home.join("saves/World/level.dat").is_file());
    delete_in(&home, &data, "small-pack", &to_trash).unwrap();
    assert!(trash
        .join("small-pack/home/saves/Modded/level.dat")
        .is_file());
    // A folder removed by hand: its choices are dropped, a new one of that name starts clean.
    create_in(&home, &data, "Skyblock", None, None).unwrap();
    edit_in(&home, &data, "Skyblock", |m| m.group = Some("Old".into())).unwrap();
    fs::remove_dir_all(home.join(OWN).join("skyblock")).unwrap();
    assert!(find_in(&list_in(&home, &data), "Skyblock").is_err());
    assert!(!Store::load(&data).instances.contains_key("skyblock"));
    let again = create_in(&home, &data, "Skyblock", None, None).unwrap();
    assert_eq!(again.group, None);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_trash_that_fails_keeps_the_instance_folder_and_choices_and_can_be_retried() {
    let root = scratch("delete-fails");
    let (home, data, trash) = (root.join("home"), root.join("data"), root.join("trash"));
    player_home(&home);
    let survival = create_in(&home, &data, "Survival", None, None).unwrap();
    put(&survival.home.join("saves/Base/level.dat"), "base");
    edit_in(&home, &data, "Survival", |m| m.group = Some("Mine".into())).unwrap();
    let before = fs::read(data.join(FILE)).unwrap();
    let tree_before = files(&survival.home);
    let refuse = |_: &Path| Err("the Trash is full".to_string());
    let e = delete_in(&home, &data, "Survival", &refuse).unwrap_err();
    assert!(e.contains("could not go to the Trash"), "{e}");
    assert!(e.contains("the Trash is full"), "{e}");
    assert_eq!(
        fs::read(data.join(FILE)).unwrap(),
        before,
        "store untouched"
    );
    assert_eq!(files(&survival.home), tree_before, "folder untouched");
    let listed = find_in(&list_in(&home, &data), "Survival").unwrap();
    assert_eq!(listed.group.as_deref(), Some("Mine"));
    // Once the Trash works the same call finishes the job.
    let to_trash = |p: &Path| crate::desktop_seams::to_folder(p, &trash);
    delete_in(&home, &data, "Survival", &to_trash).unwrap();
    assert!(find_in(&list_in(&home, &data), "Survival").is_err());
    assert!(!Store::load(&data).instances.contains_key("survival"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_mod_browser_installs_for_the_instance_loader() {
    let vanilla = JavaGame {
        minecraft: "1.21.1".into(),
        ..JavaGame::default()
    };
    assert_eq!(vanilla.target().loader, None);
    let quilt = JavaGame {
        loader: Some(crate::loaders::Loader {
            kind: crate::loaders::Kind::Quilt,
            version: "0.30.1".into(),
        }),
        ..vanilla
    };
    let target = quilt.target();
    assert_eq!(
        (target.minecraft.as_str(), target.loader.as_deref()),
        ("1.21.1", Some("quilt"))
    );
    // A Quilt instance takes Fabric mods too.
    assert!(target.accepts("fabric") && !target.accepts("neoforge"));
}

/// A chosen picture is kept scaled to 128 pixels in the instance's folder; removing it moves it
/// to the trash; a file that isn't an image is refused.
#[test]
fn a_picture_is_kept_small_and_goes_to_the_trash() {
    let root = scratch("picture");
    let (home, trash) = (root.join("home"), root.join("trash"));
    let mut photo = Vec::new();
    image::RgbaImage::from_pixel(600, 400, image::Rgba([200, 90, 40, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut photo),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png = picture(photo).unwrap();
    let to_trash = |p: &Path| crate::desktop_seams::to_folder(p, &trash);
    set_picture(&home, Some(&png), &to_trash).unwrap();
    let kept = image::open(home.join(PICTURE)).unwrap();
    assert_eq!((kept.width(), kept.height()), (128, 85));
    set_picture(&home, None, &to_trash).unwrap();
    assert!(!home.join(PICTURE).exists());
    assert!(trash.join(PICTURE).is_file());
    // Nothing to remove is fine.
    set_picture(&home, None, &to_trash).unwrap();
    assert!(picture(b"not an image".to_vec()).is_err());
    fs::remove_dir_all(&root).unwrap();
}

/// A chosen banner is kept scaled to 512 pixels wide in the instance's folder; removing it
/// moves it to the trash; a file that isn't an image is refused.
#[test]
fn a_banner_is_kept_small_and_goes_to_the_trash() {
    let root = scratch("banner");
    let (home, trash) = (root.join("home"), root.join("trash"));
    let mut photo = Vec::new();
    image::RgbaImage::from_pixel(1200, 400, image::Rgba([30, 30, 34, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut photo),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png = banner(photo).unwrap();
    let to_trash = |p: &Path| crate::desktop_seams::to_folder(p, &trash);
    set_banner(&home, Some(&png), &to_trash).unwrap();
    let kept = image::open(home.join(BANNER)).unwrap();
    // 1200x400 fit to 512 wide: the image crate's aspect-preserving resize rounds up.
    assert_eq!((kept.width(), kept.height()), (512, 171));
    set_banner(&home, None, &to_trash).unwrap();
    assert!(!home.join(BANNER).exists());
    assert!(trash.join(BANNER).is_file());
    // Nothing to remove is fine.
    set_banner(&home, None, &to_trash).unwrap();
    assert!(banner(b"not an image".to_vec()).is_err());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn meta_without_notes_reads_as_none_and_notes_roundtrip() {
    // Old metadata (written before notes existed) must read as no notes, not fail.
    let old: Meta = serde_json::from_str(r#"{"name": "Old", "group": "g"}"#).unwrap();
    assert_eq!(old.notes, None);
    let with: Meta = serde_json::from_str(r#"{"notes": "seed 42, village north"}"#).unwrap();
    assert_eq!(with.notes.as_deref(), Some("seed 42, village north"));
    let saved = serde_json::to_value(&with).unwrap();
    assert_eq!(saved["notes"], "seed 42, village north");
    // None stays out of the file.
    assert!(serde_json::to_value(&old).unwrap().get("notes").is_none());
}

#[test]
fn play_falls_back_to_a_java_instance_before_horizons_own() {
    let root = scratch("java-first");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);

    // A fresh install: Horizon's own is the only one, and the fallback.
    let all = list_in(&home, &data);
    assert_eq!(selected_in(&all, None).id, DEFAULT);
    assert_eq!(selected_in(&all, Some("gone")), all[0]);

    // With a Java instance the fallback picks it: the Rust game never starts unpicked.
    let java = create_in(&home, &data, "Fabric", None, Some("1.21.1")).unwrap();
    let all = list_in(&home, &data);
    assert_eq!(selected_in(&all, None).id, java.id);
    assert_eq!(selected_in(&all, Some("gone")).id, java.id);

    // A saved pick still wins, including Horizon's own.
    assert_eq!(selected_in(&all, Some(DEFAULT)).id, DEFAULT);
    assert_eq!(selected_in(&all, Some(&java.id.clone())).id, java.id);
}

#[test]
fn an_explicit_pick_of_the_rust_game_is_honored_and_visible() {
    let root = scratch("explicit-rust");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    let java = create_in(&home, &data, "Fabric", None, Some("1.21.1")).unwrap();

    // The built-in's own id saved - as select() and the window now write it: the pick wins
    // over the Java fallback everywhere, and the first-pick ask sees it and stays quiet.
    let all = list_in(&home, &data);
    assert_eq!(
        picked(&all, Some(DEFAULT)).map(|i| i.id.as_str()),
        Some(DEFAULT)
    );
    assert!(!needs_first_pick(&all, Some(DEFAULT), false));
    // Never picked still falls to Java, and a stale id does too.
    assert_eq!(
        picked(&all, None).map(|i| i.id.as_str()),
        Some(java.id.as_str())
    );
    assert_eq!(
        picked(&all, Some("gone")).map(|i| i.id.as_str()),
        Some(java.id.as_str())
    );
}

#[test]
fn play_asks_for_a_first_pick_instead_of_starting_the_rust_game_silently() {
    let root = scratch("first-pick");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);

    // Fresh install, nothing prepared: Play must ask, not start Horizon's own.
    let all = list_in(&home, &data);
    assert!(needs_first_pick(&all, None, false));
    assert!(needs_first_pick(&all, Some("gone"), false));

    // A version prepared here before: a returning player keeps their game as the fallback.
    assert!(!needs_first_pick(&all, None, true));
    // So does one who played or pinned a version, even with the builds since pruned.
    edit_in(&home, &data, DEFAULT, |m| m.played_secs = 60).unwrap();
    assert!(!needs_first_pick(&list_in(&home, &data), None, false));
    edit_in(&home, &data, DEFAULT, |m| {
        m.played_secs = 0;
        m.version = Some("v2026.10.15".into());
    })
    .unwrap();
    assert!(!needs_first_pick(&list_in(&home, &data), None, false));
    edit_in(&home, &data, DEFAULT, |m| m.version = None).unwrap();
    assert!(needs_first_pick(&list_in(&home, &data), None, false));

    // Any Java instance, or any pick that still exists, settles it too.
    let java = create_in(&home, &data, "Fabric", None, Some("1.21.1")).unwrap();
    let all = list_in(&home, &data);
    assert!(!needs_first_pick(&all, None, false));
    let rust = create_in(&home, &data, "Rusty", None, None).unwrap();
    let all = list_in(&home, &data);
    assert!(!needs_first_pick(&all, Some(&rust.id), false));
    let _ = java;
}

// ----- First start: nothing on disk ---------------------------------------------------------------

#[test]
fn a_first_start_lists_only_horizon_and_asks_for_the_first_pick() {
    let root = scratch("first-start");
    // Neither the game home nor the data folder exists yet.
    let home = root.join("no-game-home");
    let data = root.join("no-data");
    let all = list_in(&home, &data);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, DEFAULT);
    assert_eq!(all[0].kind, Kind::Default);
    assert_eq!(all[0].home, home);
    assert!(all[0].java.is_none());
    // Listing is a read: it made no folder.
    assert!(!home.exists() && !data.exists());
    // A fresh player is asked once; a saved id that is not there changes nothing.
    assert!(needs_first_pick(&all, None, false));
    assert!(needs_first_pick(&all, Some("gone"), false));
    // Horizon already prepared, or the saved id being Horizon itself, is no reason to ask.
    assert!(!needs_first_pick(&all, None, true));
    assert!(!needs_first_pick(&all, Some(DEFAULT), false));
    // Either way, Horizon is what plays.
    assert_eq!(picked(&all, None).unwrap().id, DEFAULT);
    assert_eq!(picked(&all, Some("gone")).unwrap().id, DEFAULT);
    assert_eq!(selected_in(&all, Some("gone")).id, DEFAULT);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_empty_list_picks_nothing_and_asks_for_a_pick() {
    // `list_in` never returns this (Horizon is always first), but the pickers take any slice.
    assert!(picked(&[], None).is_none());
    assert!(picked(&[], Some("x")).is_none());
    assert!(needs_first_pick(&[], None, false));
    assert!(needs_first_pick(&[], Some("x"), false));
    assert!(!needs_first_pick(&[], None, true));
}

// ----- A damaged instances.json at startup ----------------------------------------------------------

#[test]
fn a_damaged_store_still_lists_the_instances_on_disk_and_is_never_overwritten_by_a_listing() {
    for damaged in ["", "not json", "{\"instances\": [", "null"] {
        let root = scratch("damaged-store");
        let (home, data) = (root.join("home"), root.join("data"));
        // One own instance on disk; the store is unreadable.
        fs::create_dir_all(home.join(OWN).join("survival")).unwrap();
        put(&data.join(FILE), damaged);
        let all = list_in(&home, &data);
        let ids: Vec<_> = all.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, [DEFAULT, "survival"], "store {damaged:?}");
        // The listing is a read: the damaged file is exactly as it was, so nothing is lost for
        // whoever repairs it, and no temporary file is left next to it.
        assert_eq!(fs::read_to_string(data.join(FILE)).unwrap(), damaged);
        assert_eq!(files(&data).len(), 1, "store {damaged:?}");
        // Every write path refuses it instead of starting over.
        assert!(Store::load_strict(&data).is_err(), "store {damaged:?}");
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn every_change_refuses_a_damaged_store_and_leaves_nothing_behind() {
    let root = scratch("damaged-writes");
    let (home, data) = (root.join("home"), root.join("data"));
    fs::create_dir_all(home.join(OWN).join("keep")).unwrap();
    let damaged = "{\"instances\": [";
    put(&data.join(FILE), damaged);
    let untouched = || {
        assert_eq!(fs::read_to_string(data.join(FILE)).unwrap(), damaged);
        // Only the store, and the lock file the write paths take.
        let beside: Vec<_> = files(&data)
            .into_keys()
            .filter(|k| k != Path::new("instances.json.lock"))
            .collect();
        assert_eq!(
            beside,
            [PathBuf::from(FILE)],
            "no temporary file beside the store"
        );
    };
    // A new instance is not made: no folder is left that would show up as one.
    let e = create_in(&home, &data, "Fresh", None, None).unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    let folders = || -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(home.join(OWN))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(folders(), ["keep"]);
    let e = create_in(&home, &data, "Fresh Java", None, Some("1.21.4")).unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    assert_eq!(folders(), ["keep"]);
    let ids: Vec<_> = list_in(&home, &data).into_iter().map(|i| i.id).collect();
    assert_eq!(ids, [DEFAULT, "keep"]);
    untouched();
    // Edits and play time are refused.
    let e = edit_in(&home, &data, "keep", |m| m.group = Some("G".into())).unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    let e = record_play_in(&data, "keep", Duration::from_secs(60), UNIX_EPOCH).unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    untouched();
    // A delete does not send the folder to the Trash when it cannot forget it.
    let sent = std::cell::Cell::new(false);
    let trash = |_: &Path| {
        sent.set(true);
        Ok(())
    };
    let e = delete_in(&home, &data, "keep", &trash).unwrap_err();
    assert!(e.contains("nothing was written"), "{e}");
    assert!(!sent.get() && home.join(OWN).join("keep").is_dir());
    untouched();
    // Once the store is whole again the same name can be made.
    fs::remove_file(data.join(FILE)).unwrap();
    assert_eq!(
        create_in(&home, &data, "Fresh", None, None).unwrap().id,
        "fresh"
    );
    let _ = fs::remove_dir_all(&root);
}

/// Unix: a dangling link in the source cannot be copied, which is how a copy fails here.
#[cfg(unix)]
#[test]
fn a_copy_that_fails_leaves_no_folder_and_no_choices_and_can_be_retried() {
    let root = scratch("copy-fails");
    let (home, data) = (root.join("home"), root.join("data"));
    player_home(&home);
    let survival = create_in(&home, &data, "Survival", None, None).unwrap();
    put(&survival.home.join("saves/Base/level.dat"), "base");
    std::os::unix::fs::symlink(root.join("nowhere"), survival.home.join("dead-link")).unwrap();
    let store_before = fs::read(data.join(FILE)).unwrap();
    let e = create_in(&home, &data, "Copy", Some(&survival), None).unwrap_err();
    assert!(e.starts_with("Could not make"), "{e}");
    assert!(!home.join(OWN).join("copy").exists());
    assert_eq!(fs::read(data.join(FILE)).unwrap(), store_before);
    let ids: Vec<_> = list_in(&home, &data).into_iter().map(|i| i.id).collect();
    assert!(!ids.contains(&"copy".to_string()), "{ids:?}");
    // The same name is free again, and once the link is gone the copy is whole.
    fs::remove_file(survival.home.join("dead-link")).unwrap();
    let copy = create_in(&home, &data, "Copy", Some(&survival), None).unwrap();
    assert_eq!(copy.id, "copy");
    assert_eq!(
        fs::read(copy.home.join("saves/Base/level.dat")).unwrap(),
        b"base"
    );
    let _ = fs::remove_dir_all(&root);
}

/// Unix: the folder of instances is a link; the plain route must refuse it as the client route
/// does, not write the new instance through the link.
#[cfg(unix)]
#[test]
fn a_linked_instances_folder_is_refused_by_the_plain_route_and_stays_empty() {
    let root = scratch("linked-plain");
    let (home, data, elsewhere) = (root.join("home"), root.join("data"), root.join("elsewhere"));
    player_home(&home);
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join(OWN)).unwrap();
    let e = create_in(&home, &data, "Fresh", None, None).unwrap_err();
    assert!(e.contains("must be a real directory"), "{e}");
    assert_eq!(
        fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "nothing written through the link"
    );
    assert!(!data.join(FILE).exists(), "no store written");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_instances_entry_that_is_not_a_folder_stops_the_making_of_an_instance() {
    let root = scratch("not-a-folder");
    let (home, data) = (root.join("home"), root.join("data"));
    player_home(&home);
    put(&home.join(OWN), "a file, not a folder");
    let e = create_in(&home, &data, "Fresh", None, None).unwrap_err();
    assert!(e.contains("must be a real directory"), "{e}");
    let called = std::cell::Cell::new(false);
    let prepare = |_: &Path| {
        called.set(true);
        Ok(())
    };
    let e = create_client_in(&home, &data, "Client", JavaGame::default(), prepare).unwrap_err();
    assert!(e.contains("must be a real directory"), "{e}");
    assert!(!called.get(), "nothing is prepared first");
    assert_eq!(
        fs::read_to_string(home.join(OWN)).unwrap(),
        "a file, not a folder"
    );
    assert!(!data.join(FILE).exists(), "no store written");
    let stages: Vec<_> = fs::read_dir(&home)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".client-stage-")
        })
        .collect();
    assert!(stages.is_empty(), "no staging folder left");
    let _ = fs::remove_dir_all(&root);
}

/// Unix: the folder of instances is a link, which the client route refuses to make into.
#[cfg(unix)]
#[test]
fn a_linked_instances_folder_is_refused_by_the_client_route_and_stays_empty() {
    let root = scratch("linked-instances");
    let (home, data, elsewhere) = (root.join("home"), root.join("data"), root.join("elsewhere"));
    player_home(&home);
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join(OWN)).unwrap();
    let called = std::cell::Cell::new(false);
    let prepare = |_: &Path| {
        called.set(true);
        Ok(())
    };
    let e = create_client_in(&home, &data, "Client", JavaGame::default(), prepare).unwrap_err();
    assert!(e.contains("must be a real directory"), "{e}");
    assert!(!called.get());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert!(!data.join(FILE).exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_damaged_store_with_an_instance_gone_from_disk_is_left_alone() {
    // A store that cannot be read lists as empty, so nothing counts as forgotten and the prune
    // (a write) never starts; the file stays byte for byte.
    let root = scratch("damaged-prune");
    let (home, data) = (root.join("home"), root.join("data"));
    fs::create_dir_all(home.join(OWN).join("a")).unwrap();
    put(&data.join(FILE), "{\"instances\": {\"b\": ");
    let all = list_in(&home, &data);
    assert_eq!(all.len(), 2);
    assert_eq!(
        fs::read_to_string(data.join(FILE)).unwrap(),
        "{\"instances\": {\"b\": "
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_missing_store_is_an_empty_one_for_reads_and_writes_alike() {
    let root = scratch("no-store");
    let data = root.join("data");
    assert!(Store::load(&data).instances.is_empty());
    assert!(Store::load_strict(&data).unwrap().instances.is_empty());
    // An empty object, and one without the `instances` key, are valid and empty.
    for text in ["{}", "{\"instances\": {}}"] {
        put(&data.join(FILE), text);
        assert!(Store::load_strict(&data).unwrap().instances.is_empty());
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_first_pick_check_reads_the_versions_folder_only_when_nothing_else_decides_it() {
    let root = scratch("first-pick-lazy");
    let (home, data) = (root.join("horizon"), root.join("launcher"));
    player_home(&home);
    let all = list_in(&home, &data);
    let probes = std::cell::Cell::new(0);
    let probe = |answer: bool| {
        let probes = &probes;
        move || {
            probes.set(probes.get() + 1);
            answer
        }
    };

    // A saved pick that exists settles it: the folder is never read, however often it is asked.
    for _ in 0..100 {
        assert!(!needs_first_pick_with(&all, Some(DEFAULT), probe(false)));
    }
    assert_eq!(probes.get(), 0);

    // Undecided (nothing picked, nothing used): the folder is read once per ask and decides.
    assert!(needs_first_pick_with(&all, None, probe(false)));
    assert!(!needs_first_pick_with(&all, None, probe(true)));
    assert_eq!(probes.get(), 2);

    // A Java instance settles it without the folder too.
    create_in(&home, &data, "Fabric", None, Some("1.21.1")).unwrap();
    let with_java = list_in(&home, &data);
    assert!(!needs_first_pick_with(&with_java, None, probe(false)));
    assert_eq!(probes.get(), 2);

    // The plain form is the same answer as the lazy one.
    for saved in [None, Some(DEFAULT), Some("gone")] {
        for prepared in [false, true] {
            assert_eq!(
                needs_first_pick(&all, saved, prepared),
                needs_first_pick_with(&all, saved, || prepared)
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_instances_directory_never_prunes_saved_metadata() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("unreadable-own");
    let (home, data) = (root.join("home"), root.join("data"));
    let own = home.join(OWN);
    fs::create_dir_all(own.join("survival")).unwrap();
    put(
        &data.join(FILE),
        r#"{"instances":{"survival":{"name":"Kept name","notes":"Keep notes"}}}"#,
    );
    let original = fs::read(data.join(FILE)).unwrap();
    struct RestorePermissions(PathBuf, fs::Permissions);
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, self.1.clone()).expect("restore fixture permissions");
        }
    }
    let restore = RestorePermissions(own.clone(), fs::metadata(&own).unwrap().permissions());
    fs::set_permissions(&own, fs::Permissions::from_mode(0o000)).unwrap();
    let denied = fs::read_dir(&own).is_err();
    if !denied {
        drop(restore);
        fs::remove_dir_all(root).unwrap();
        eprintln!("skipped permission-denial fixture: process can read mode-000 directory");
        return;
    }
    let listed = list_in(&home, &data);
    let after = fs::read(data.join(FILE)).unwrap();
    drop(restore);
    assert_eq!(
        after, original,
        "listing must not mistake unreadable for empty"
    );
    assert!(listed.iter().all(|i| i.id != "survival"));
    let restored = list_in(&home, &data);
    let kept = restored.iter().find(|i| i.id == "survival").unwrap();
    assert_eq!(kept.name, "Kept name");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_dangling_instance_link_does_not_block_pruning_a_gone_instance() {
    let root = scratch("dangling-prune");
    let (home, data) = (root.join("home"), root.join("data"));
    fs::create_dir_all(home.join(OWN).join("kept")).unwrap();
    std::os::unix::fs::symlink("missing-target", home.join(OWN).join("dangling")).unwrap();
    put(
        &data.join(FILE),
        r#"{"instances":{"gone":{"name":"Gone"},"kept":{"name":"Kept"}}}"#,
    );
    let all = list_in(&home, &data);
    assert!(all.iter().any(|i| i.id == "kept" && i.name == "Kept"));
    assert!(!all.iter().any(|i| i.id == "dangling"));
    let store = Store::load_strict(&data).unwrap();
    assert!(!store.instances.contains_key("gone"));
    assert_eq!(
        store.instances.get("kept").unwrap().name.as_deref(),
        Some("Kept")
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn cloning_skips_special_files_at_the_root_and_inside_folders() {
    use std::os::unix::ffi::OsStrExt;
    let root = scratch("clone-special");
    let source = root.join("source");
    put(&source.join("options.txt"), "options");
    put(&source.join("saves/world/level.dat"), "world");
    for path in [source.join("pipe"), source.join("saves/world/pipe")] {
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid C string names a scratch path owned by this test.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }
    std::os::unix::fs::symlink(source.join("pipe"), source.join("linked-pipe")).unwrap();
    std::os::unix::fs::symlink(
        source.join("saves/world/pipe"),
        source.join("saves/world/linked-pipe"),
    )
    .unwrap();
    std::os::unix::fs::symlink(source.join("options.txt"), source.join("linked-options")).unwrap();
    let to = root.join("copy");
    copy_home(&source, &to).unwrap();
    assert_eq!(fs::read(to.join("options.txt")).unwrap(), b"options");
    assert_eq!(
        fs::read(to.join("saves/world/level.dat")).unwrap(),
        b"world"
    );
    assert_eq!(fs::read(to.join("linked-options")).unwrap(), b"options");
    assert!(!to.join("linked-pipe").exists());
    assert!(!to.join("saves/world/linked-pipe").exists());
    assert!(!to.join("pipe").exists());
    assert!(!to.join("saves/world/pipe").exists());
    assert!(source.join("pipe").symlink_metadata().is_ok());
    assert!(source.join("saves/world/pipe").symlink_metadata().is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reservations_are_distinct_and_never_reuse_existing_paths() {
    let root = scratch("reserve-instance");
    let own = root.join("instances");
    fs::create_dir_all(own.join("copy")).unwrap();
    fs::write(own.join("copy/keep"), b"existing").unwrap();
    let mut workers = Vec::new();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    for _ in 0..8 {
        let (own, barrier) = (own.clone(), barrier.clone());
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            reserve_instance_dir(&own, "copy").unwrap()
        }));
    }
    let mut names: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 8);
    assert!(names.iter().all(|name| name != "copy"));
    assert_eq!(fs::read(own.join("copy/keep")).unwrap(), b"existing");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("nowhere", own.join("linked")).unwrap();
        assert_eq!(reserve_instance_dir(&own, "linked").unwrap(), "linked-2");
        assert!(own
            .join("linked")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn failed_creation_reports_leftover_cleanup_without_losing_the_cause() {
    let root = scratch("create-cleanup");
    let partial = root.join("partial");
    fs::write(&partial, b"leftover").unwrap();
    let error = cleanup_failed_creation(&partial, "metadata save failed".into());
    assert!(error.contains("metadata save failed"));
    assert!(error.contains("could not remove partial instance"));
    assert!(error.contains(partial.to_string_lossy().as_ref()));
    assert_eq!(fs::read(&partial).unwrap(), b"leftover");
    fs::remove_file(&partial).unwrap();
    assert_eq!(
        cleanup_failed_creation(&partial, "copy failed".into()),
        "copy failed"
    );
    fs::create_dir_all(&partial).unwrap();
    fs::write(partial.join("copied"), b"partial").unwrap();
    assert_eq!(
        cleanup_failed_creation(&partial, "copy failed".into()),
        "copy failed"
    );
    assert!(!partial.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_temp_reservation_preserves_preexisting_bytes() {
    let root = scratch("store-temp-owner");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let path = data.join(FILE);
    let original = b"{\"instances\":{}}";
    fs::write(&path, original).unwrap();
    let tmp = data.join(format!("{FILE}.tmp-{}", std::process::id()));
    fs::write(&tmp, b"not owned by this save").unwrap();
    let store = Store::default();
    assert!(store.save(&data).is_err());
    assert_eq!(fs::read(&tmp).unwrap(), b"not owned by this save");
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::remove_file(&tmp).unwrap();
    store.save(&data).unwrap();
    assert!(Store::load_strict(&data).unwrap().instances.is_empty());
    assert!(!tmp.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_store_rename_does_not_block_the_next_save() {
    let root = scratch("store-rename-retry");
    let data = root.join("data");
    let path = data.join(FILE);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("keep"), b"obstruction").unwrap();
    let store = Store::default();
    let error = store.save(&data).unwrap_err();
    assert!(error.contains(path.to_string_lossy().as_ref()));
    assert_eq!(fs::read(path.join("keep")).unwrap(), b"obstruction");
    let tmp = data.join(format!("{FILE}.tmp-{}", std::process::id()));
    assert!(!tmp.exists(), "owned temp must not block the next save");
    fs::remove_dir_all(&path).unwrap();
    store.save(&data).unwrap();
    assert!(Store::load_strict(&data).unwrap().instances.is_empty());
    assert!(!tmp.exists());
    fs::remove_dir_all(root).unwrap();
}

/// A clone leaves linked folders out: one of them must not abort the whole copy, and following
/// one could leave the instance or loop back into it. Linked files still copy through, and the
/// source keeps its links.
#[cfg(unix)]
#[test]
fn a_clone_leaves_linked_folders_out_and_copies_linked_files() {
    use std::os::unix::fs::symlink;
    let root = scratch("clone-links");
    let src = root.join("source");
    put(&src.join("options.txt"), "opts");
    put(&src.join("mods/real.jar"), "real");
    put(&src.join("saves/world/level.dat"), "level");
    put(&root.join("outside/shared.txt"), "shared");
    put(&root.join("outside/big/tree.cfg"), "tree");
    symlink(root.join("outside/shared.txt"), src.join("linked.txt")).unwrap();
    symlink(root.join("outside/big"), src.join("linked-folder")).unwrap();
    symlink(root.join("outside/big"), src.join("saves/linked-deeper")).unwrap();
    symlink(&src, src.join("loop")).unwrap();

    let dest = root.join("dest");
    copy_home(&src, &dest).unwrap();

    assert_eq!(fs::read(dest.join("linked.txt")).unwrap(), b"shared");
    assert_eq!(fs::read(dest.join("mods/real.jar")).unwrap(), b"real");
    assert_eq!(
        fs::read(dest.join("saves/world/level.dat")).unwrap(),
        b"level"
    );
    for gone in ["linked-folder", "saves/linked-deeper", "loop"] {
        assert!(!dest.join(gone).exists(), "{gone} was copied");
    }
    assert!(src.join("linked-folder").is_symlink());
    assert!(src.join("loop").is_symlink());
    fs::remove_dir_all(root).unwrap();
}

/// An instance pinned to a version that is gone keeps its pin: Play refuses rather than open its
/// worlds in the launcher's version. One that follows the launcher, or plays Java, has no pin.
#[test]
fn a_pinned_version_that_is_gone_stays_unresolved() {
    let instance = |version: Option<&str>, java: Option<JavaGame>| Instance {
        id: "own".into(),
        name: "Own".into(),
        kind: Kind::Own,
        work: PathBuf::new(),
        home: PathBuf::new(),
        icon: None,
        group: None,
        notes: None,
        version: version.map(String::from),
        played: Duration::ZERO,
        last_played: None,
        launch: Launch::default(),
        java,
    };
    let installed = ["v-b".to_string()];
    assert_eq!(
        instance(Some("v-a"), None).missing_pin(&installed),
        Some("v-a")
    );
    assert_eq!(instance(Some("v-b"), None).missing_pin(&installed), None);
    assert_eq!(instance(None, None).missing_pin(&installed), None);
    let java = Some(JavaGame::default());
    assert_eq!(instance(Some("v-a"), java).missing_pin(&installed), None);
}
