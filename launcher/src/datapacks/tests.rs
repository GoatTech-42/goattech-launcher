use super::*;
use std::io::Write;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-datapacks-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn zip_file(path: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, text) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

const META: &str = r#"{"pack":{"pack_format":88,"description":"More trades"}}"#;

#[test]
fn lists_adds_and_removes_as_the_game_reads_them() {
    let root = scratch("all");
    let world = root.join("saves/My World");
    zip_file(
        &world.join("datapacks/Trades.zip"),
        &[
            ("pack.mcmeta", META),
            ("data/t/function/a.mcfunction", "say hi"),
        ],
    );
    fs::create_dir_all(world.join("datapacks/folder pack")).unwrap();
    fs::write(
        world.join("datapacks/folder pack/pack.mcmeta"),
        r#"{"pack":{"description":{"text":"Mine"}}}"#,
    )
    .unwrap();
    fs::write(world.join("datapacks/readme.txt"), "").unwrap();
    fs::write(
        world.join("datapacks.json"),
        r#"{"enabled":[],"disabled":["file/folder pack","file/Gone.zip"]}"#,
    )
    .unwrap();
    let packs = list(&world);
    let seen: Vec<(&str, &str, bool)> = packs
        .iter()
        .map(|p| (p.file.as_str(), p.description.as_str(), p.enabled))
        .collect();
    assert_eq!(
        seen,
        [
            ("folder pack", "Mine", false),
            ("Trades.zip", "More trades", true)
        ]
    );

    let drops = root.join("drops");
    zip_file(
        &drops.join("Gone.zip"),
        &[("pack.mcmeta", META), ("data/g/tags/x.json", "{}")],
    );
    zip_file(
        &drops.join("Trades.zip"),
        &[("pack.mcmeta", META), ("data/t/function/b.mcfunction", "")],
    );
    zip_file(
        &drops.join("Textures.zip"),
        &[
            ("pack.mcmeta", META),
            ("assets/minecraft/textures/a.png", ""),
        ],
    );
    // A pack disabled before it was taken out comes back on.
    let gone = add(&world, &drops.join("Gone.zip")).unwrap();
    assert!(gone.enabled);
    assert!(!fs::read_to_string(world.join("datapacks.json"))
        .unwrap()
        .contains("Gone.zip"));
    assert_eq!(
        add(&world, &drops.join("Trades.zip")).unwrap().file,
        "Trades (2).zip"
    );
    let refused = add(&world, &drops.join("Textures.zip")).unwrap_err();
    assert!(refused.contains("resource pack"), "{refused}");

    let folder = find(&world, "folder pack").unwrap();
    let trash = root.join("trash");
    std::env::set_var(crate::desktop_seams::TRASH_ENV, &trash);
    remove(&world, &folder).unwrap();
    std::env::remove_var(crate::desktop_seams::TRASH_ENV);
    assert!(trash.join("folder pack/pack.mcmeta").is_file());
    assert!(!fs::read_to_string(world.join("datapacks.json"))
        .unwrap()
        .contains("folder pack"));
    assert_eq!(find(&world, "Trades").unwrap().file, "Trades.zip");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn coverage_says_what_runs() {
    let root = scratch("coverage");
    let file = root.join("p.zip");
    zip_file(
        &file,
        &[
            ("pack.mcmeta", META),
            ("data/a/function/x.mcfunction", ""),
            ("data/a/predicate/p.json", "{}"),
            ("data/a/item_modifier/m.json", "{}"),
            ("data/a/tags/item/i.json", "{}"),
            ("data/a/loot_table/l.json", "{}"),
            ("data/a/loot_table/k.json", "{}"),
            ("data/a/worldgen/biome/b.json", "{}"),
            ("assets/a/lang/en_us.json", "{}"),
        ],
    );
    let c = coverage(&file).unwrap();
    assert_eq!(
        c.summary(),
        "Runs its 1 function, 1 item modifier, 1 predicate. Not read yet: 2 loot tables, 1 item \
         tag, 1 worldgen."
    );
    let many = Coverage {
        read: Vec::new(),
        unread: (1..=8).map(|n| (format!("kind{n}"), n)).collect(),
    };
    assert_eq!(
        many.not_read(),
        "8 kind8s, 7 kind7s, 6 kind6s, 5 kind5s, 4 kind4s, 3 kind3s and 2 other kinds"
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn forgetting_a_pack_replaces_datapacks_json_whole_and_keeps_the_rest_of_it() {
    let root = scratch("forget-whole");
    let world = root.join("saves/My World");
    fs::create_dir_all(&world).unwrap();
    fs::write(
        world.join(SETTINGS),
        r#"{"enabled":["file/A.zip","file/B.zip"],"disabled":["file/C.zip","file/B.zip"],"other":7}"#,
    )
    .unwrap();
    forget(&world, "B.zip").unwrap();
    let after: serde_json::Value =
        serde_json::from_slice(&fs::read(world.join(SETTINGS)).unwrap()).unwrap();
    assert_eq!(after["enabled"], serde_json::json!(["file/A.zip"]));
    assert_eq!(after["disabled"], serde_json::json!(["file/C.zip"]));
    assert_eq!(after["other"], 7);
    // Only the settings file is left in the world folder: no half-written sibling.
    let names: Vec<String> = fs::read_dir(&world)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [SETTINGS.to_string()]);
    // A pack the file does not list changes nothing, byte for byte.
    let before = fs::read(world.join(SETTINGS)).unwrap();
    forget(&world, "Nope.zip").unwrap();
    assert_eq!(fs::read(world.join(SETTINGS)).unwrap(), before);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn an_add_that_cannot_save_settings_leaves_no_copy_and_retries_same_name() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("add-settings-fails");
    let world = root.join("world");
    fs::create_dir_all(world.join("datapacks")).unwrap();
    let settings = br#"{"disabled":["file/New.zip"],"other":7}"#;
    fs::write(world.join(SETTINGS), settings).unwrap();
    let file = root.join("drops/New.zip");
    zip_file(
        &file,
        &[
            ("pack.mcmeta", META),
            ("data/t/function/a.mcfunction", "say hi"),
        ],
    );
    struct RestorePermissions(PathBuf, fs::Permissions);
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, self.1.clone()).expect("restore fixture permissions");
        }
    }
    let restore = RestorePermissions(world.clone(), fs::metadata(&world).unwrap().permissions());
    fs::set_permissions(&world, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = world.join("write-probe");
    if fs::write(&probe, b"probe").is_ok() {
        fs::remove_file(probe).unwrap();
        drop(restore);
        fs::remove_dir_all(root).unwrap();
        eprintln!("skipped permission-denial fixture: process can write mode-555 directory");
        return;
    }
    let error = add(&world, &file).unwrap_err();
    assert!(error.contains(SETTINGS), "{error}");
    assert!(
        !world.join("datapacks/New.zip").exists(),
        "a failed add must not leave a copied pack"
    );
    assert_eq!(fs::read(world.join(SETTINGS)).unwrap(), settings);
    assert_eq!(fs::read_dir(world.join("datapacks")).unwrap().count(), 0);
    assert!(file.is_file(), "source remains");
    drop(restore);
    let added = add(&world, &file).unwrap();
    assert_eq!(added.file, "New.zip", "retry uses the original free name");
    assert!(added.enabled);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_past_cap_datapacks_json_lists_as_default_and_refuses_the_rewrite() {
    let root = scratch("past-cap");
    let world = root.join("world");
    zip_file(
        &world.join("datapacks/Pack.zip"),
        &[
            ("pack.mcmeta", META),
            ("data/t/function/a.mcfunction", "say hi"),
        ],
    );
    // No settings file: the pack is on, as the game reads it.
    assert!(list(&world).iter().all(|p| p.enabled), "no file");
    // At the cap the settings still decide.
    let fixed = r#"{"disabled":["file/Pack.zip",""]}"#;
    let pad = crate::untrusted::MAX_SETTINGS as usize - fixed.len();
    let at = fixed.replacen("\"\"", &format!("\"{}\"", "x".repeat(pad)), 1);
    assert_eq!(at.len() as u64, crate::untrusted::MAX_SETTINGS);
    fs::write(world.join(SETTINGS), &at).unwrap();
    assert!(list(&world).iter().all(|p| !p.enabled), "at the cap");
    // One past the cap the list reads as the default (on)...
    let over = format!("{at} ");
    fs::write(world.join(SETTINGS), &over).unwrap();
    assert!(
        list(&world).iter().all(|p| p.enabled),
        "past the cap lists as default"
    );
    // ...and the rewrite is refused: add errors, leaves no copy, and the file is untouched,
    // byte for byte. remove goes through the same forget, so it refuses the same way.
    let drops = root.join("drops");
    zip_file(
        &drops.join("New.zip"),
        &[("pack.mcmeta", META), ("data/t/function/b.mcfunction", "")],
    );
    let err = add(&world, &drops.join("New.zip")).unwrap_err();
    assert!(err.contains("past the settings read cap"), "{err}");
    assert!(!world.join("datapacks/New.zip").exists(), "no copy left");
    assert_eq!(
        fs::read(world.join(SETTINGS)).unwrap(),
        over.as_bytes(),
        "settings untouched"
    );
    // remove refuses before anything moves: the pack is still in datapacks/ and the file is
    // still untouched. No trash env var needed - the refusal comes first, so there is no race
    // with the other tests over it.
    let pack = find(&world, "Pack.zip").unwrap();
    let err = remove(&world, &pack).unwrap_err();
    assert!(err.contains("past the settings read cap"), "{err}");
    assert!(
        world.join("datapacks/Pack.zip").is_file(),
        "pack left in place"
    );
    assert_eq!(
        fs::read(world.join(SETTINGS)).unwrap(),
        over.as_bytes(),
        "settings untouched after remove"
    );
    fs::remove_dir_all(&root).unwrap();
}
