use super::*;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-prepared-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn only_installed_or_prepared_versions_count() {
    let root = scratch("any");
    let versions = root.join("versions");

    // Missing and empty folders, and a stray file: nothing.
    assert!(!any_prepared_in(&versions));
    fs::create_dir_all(&versions).unwrap();
    assert!(!any_prepared_in(&versions));
    fs::write(versions.join("stray"), "x").unwrap();
    assert!(!any_prepared_in(&versions));

    // An interrupted install's partial folder, with neither marker nor manifest yet:
    // still nothing.
    fs::create_dir_all(versions.join(".v1.partial/download")).unwrap();
    assert!(!any_prepared_in(&versions));

    // A version folder with neither marker nor manifest: nothing finished.
    let v1 = versions.join("v1");
    fs::create_dir_all(&v1).unwrap();
    assert!(!any_prepared_in(&versions));

    // The finished-install marker alone counts: the player was here even when preparation
    // is still pending (the owner gate's returning offline player).
    fs::write(v1.join(COMPLETE), "").unwrap();
    assert!(any_prepared_in(&versions));

    // The manifest alone counts too, pinned independently of the marker.
    let _ = fs::remove_file(v1.join(COMPLETE));
    assert!(!any_prepared_in(&versions));
    let res = v1.join(".local/horizon-client/26.3");
    fs::create_dir_all(&res).unwrap();
    fs::write(
        v1.join("research-lock.json"),
        r#"{"minecraft":{"version":"26.3"}}"#,
    )
    .unwrap();
    fs::write(res.join(RESOURCES_MANIFEST), "{}").unwrap();
    assert!(any_prepared_in(&versions));
}

/// A player deleted a version's folder while the window was open: Prepare and Play refuse
/// with one sentence, never the folder's OS error, and the window's list and selection are
/// read again from the disk.
#[test]
fn a_version_deleted_while_the_window_is_open_is_refused_and_the_list_refreshed() {
    let root = scratch("deleted-version");
    let versions = root.join("versions");
    for tag in ["scratch-a", "scratch-b"] {
        fs::create_dir_all(versions.join(tag)).unwrap();
        fs::write(versions.join(tag).join(COMPLETE), b"").unwrap();
    }
    assert_eq!(gone_from(&versions, &["scratch-a"]), None);

    fs::remove_dir_all(versions.join("scratch-a")).unwrap();
    let (gone, installed) = gone_from(&versions, &["scratch-a", "scratch-b"]).unwrap();
    assert_eq!(gone, "scratch-a");
    assert_eq!(installed, ["scratch-b"]);

    // Back before Reinstall was pressed (another process replacing it): the list again.
    assert_eq!(installed_again_in(&versions, "scratch-a"), None);
    fs::create_dir_all(versions.join("scratch-a")).unwrap();
    fs::write(versions.join("scratch-a").join(COMPLETE), b"").unwrap();
    let mut again = installed_again_in(&versions, "scratch-a").unwrap();
    again.sort();
    assert_eq!(again, ["scratch-a", "scratch-b"]);

    // The whole `versions` folder gone: nothing left to select.
    fs::remove_dir_all(&versions).unwrap();
    let (gone, installed) = gone_from(&versions, &["scratch-b"]).unwrap();
    assert_eq!((gone.as_str(), installed.len()), ("scratch-b", 0));

    // Prepare itself, for a version not on the disk (the command line, or a delete while
    // the window's check was already past): the sentence, not `canonicalize`'s error.
    let error = preparer(
        "deleted-scratch-version",
        &root,
        MinecraftFrom::Install,
        &|_| {},
    )
    .err()
    .unwrap();
    assert_eq!(
        error,
        "deleted-scratch-version is no longer on this computer."
    );
    fs::remove_dir_all(&root).unwrap();
}

/// The only folders with the game lack one of its libraries and the download from Mojang
/// failed: one sentence naming the library, and the window offers the download again.
#[test]
fn incomplete_minecraft_files_name_the_library_and_offer_the_download() {
    let download = "\n  • Downloading 26.3 from Mojang needs your Microsoft account";
    let chosen = Path::new("chosen");
    let checked = vec![(chosen.to_path_buf(), "no Minecraft 26.3 client jar".into())];
    let error = incomplete_or_not_found(
        "26.3",
        &checked,
        chosen,
        Some("azure-json-1.4.0.jar".into()),
        download,
    );
    assert_eq!(
        error,
        "Your Minecraft 26.3 files are incomplete (azure-json-1.4.0.jar is missing). \
         Downloading 26.3 from Mojang needs your Microsoft account"
    );
    assert!(prepare_offers_mojang());
    // Nothing found at all: every folder looked in, as before.
    let error = incomplete_or_not_found("26.3", &checked, chosen, None, download);
    assert!(
        error.starts_with("Minecraft 26.3 was not found."),
        "{error}"
    );
    assert!(error.ends_with(download), "{error}");
}
