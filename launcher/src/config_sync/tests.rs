use super::*;

fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-sync-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let data = root.join("data");
    let a = root.join("a");
    let b = root.join("b");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    (root, data, a, b)
}

fn put(home: &Path, text: &str) {
    fs::write(home.join(OPTIONS_FILE), text).unwrap();
}

fn get(home: &Path) -> String {
    fs::read_to_string(home.join(OPTIONS_FILE)).unwrap()
}

fn backups(dir: &Path) -> Vec<PathBuf> {
    // Sorted: the zero-padded names order by creation time, oldest first.
    let mut list: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .contains(BACKUP_INFIX)
        })
        .collect();
    list.sort();
    list
}

#[test]
fn a_new_group_seeds_from_the_joining_instance_without_touching_it() {
    let (root, data, a, _b) = scratch("seed");
    put(&a, "version:3465\nfov:90\nkey_key.jump:32\n");
    let before = get(&a);
    let (m, report) = join(&data, &a, "main", None).unwrap();
    assert!(report.seeded);
    assert_eq!(get(&a), before, "the seeding instance's file is untouched");
    let shared = read_shared(&data, "main").unwrap();
    assert_eq!(shared.get("fov").unwrap(), b"90");
    assert_eq!(
        shared.get("version").unwrap(),
        b"3465",
        "the marker rides in the shared file, so format and values are one atomic write"
    );
    assert_eq!(group_format(&data, "main").unwrap().unwrap(), b"3465");
    assert_eq!(
        m.shared.len(),
        2,
        "the marker never enters baselines or syncs"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn joining_with_differences_needs_a_chosen_side_and_writes_nothing_without_one() {
    let (root, data, a, b) = scratch("joinpick");
    put(&a, "version:3465\nfov:90\n");
    let (_m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:70\nrenderDistance:12\n");
    let before = get(&b);
    let err = join(&data, &b, "main", None).unwrap_err();
    assert!(err.contains("fov"), "names the differing settings: {err}");
    assert!(err.contains("--take"), "says how to choose: {err}");
    assert_eq!(get(&b), before, "nothing written without a choice");
    assert!(backups(&b).is_empty());

    // Choosing the group's side: backed up, only the differing setting moves, and
    // settings the file doesn't have are never added.
    let (_m_b, report) = join(&data, &b, "main", Some(Side::Theirs)).unwrap();
    assert_eq!(report.pulled, vec!["fov".to_string()]);
    let text = get(&b);
    assert!(text.contains("fov:90"));
    assert!(
        text.contains("renderDistance:12"),
        "untouched keys keep their bytes"
    );
    assert!(!text.contains("key_key"), "group-only keys are never added");
    assert_eq!(backups(&b).len(), 1);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn choosing_my_side_moves_my_values_into_the_group_with_a_backup() {
    let (root, data, a, b) = scratch("takemine");
    put(&a, "version:3465\nfov:90\n");
    let (_m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:70\n");
    let (_m_b, report) = join(&data, &b, "main", Some(Side::Mine)).unwrap();
    assert_eq!(report.pushed, vec!["fov".to_string()]);
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"70"
    );
    let group_backups = backups(&data.join("sync").join("main"));
    assert_eq!(group_backups.len(), 1, "the group's file was backed up too");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn different_options_formats_never_exchange_values() {
    let (root, data, a, b) = scratch("formats");
    put(&a, "version:1343\nkey_key.jump:32\n");
    let (_m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nkey_key.jump:key.keyboard.space\n");
    let before = get(&b);
    let err = join(&data, &b, "main", Some(Side::Theirs)).unwrap_err();
    assert!(err.contains("formats differ"), "{err}");
    assert_eq!(
        get(&b),
        before,
        "a format mismatch writes nothing, even with --take"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn edits_push_after_a_clean_exit_and_pull_per_setting() {
    let (root, data, a, b) = scratch("twoway");
    put(&a, "version:3465\nfov:90\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:90\n");
    let (mut m_b, _) = join(&data, &b, "main", None).unwrap();

    put(&a, "version:3465\nfov:100\n");
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert_eq!(report.pushed, vec!["fov".to_string()]);
    let report = sync(&data, &b, "b", &mut m_b, Pass::PreLaunch).unwrap();
    assert_eq!(report.pulled, vec!["fov".to_string()]);
    assert_eq!(get(&b), "version:3465\nfov:100\n");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_prelaunch_pass_never_pushes_a_torn_crashed_file() {
    let (root, data, a, _b) = scratch("torn");
    put(&a, "version:3465\nfov:90\nkey_key.jump:32\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    // A crash leaves a valid-looking partial write: one real setting truncated.
    put(&a, "version:3465\nfov:9\n");
    let report = sync(&data, &a, "a", &mut m_a, Pass::PreLaunch).unwrap();
    assert!(
        report.pushed.is_empty(),
        "pre-launch never pushes: {report:?}"
    );
    let shared = read_shared(&data, "main").unwrap();
    assert_eq!(
        shared.get("fov").unwrap(),
        b"90",
        "the torn value stayed local"
    );
    assert_eq!(
        shared.get("key_key.jump").unwrap(),
        b"32",
        "a vanished key deletes nothing"
    );
    // And an empty crashed file is just as safe.
    put(&a, "");
    let report = sync(&data, &a, "a", &mut m_a, Pass::PreLaunch).unwrap();
    assert!(report.pushed.is_empty());
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"90"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_fresh_default_never_overwrites_the_groups_tuned_value() {
    let (root, data, a, b) = scratch("freshdefault");
    put(&a, "version:3465\nfov:90\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:90\n");
    let (mut m_b, _) = join(&data, &b, "main", None).unwrap();
    // A tunes a mod setting; it pushes. B installs the mod later: its file gains the key
    // with a default. The group's tuned value lands instead of the default pushing up.
    put(&a, "version:3465\nfov:90\nmodsetting:tuned\n");
    sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    put(&b, "version:3465\nfov:90\nmodsetting:default\n");
    let report = sync(&data, &b, "b", &mut m_b, Pass::CleanExit).unwrap();
    assert_eq!(report.pulled, vec!["modsetting".to_string()], "{report:?}");
    assert!(report.pushed.is_empty());
    assert_eq!(
        read_shared(&data, "main")
            .unwrap()
            .get("modsetting")
            .unwrap(),
        b"tuned"
    );
    assert!(get(&b).contains("modsetting:tuned"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn conflicts_are_held_per_instance_and_only_the_owner_resolves() {
    let (root, data, a, b) = scratch("ownconflict");
    put(&a, "version:3465\nfov:90\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:90\n");
    let (mut m_b, _) = join(&data, &b, "main", None).unwrap();

    put(&a, "version:3465\nfov:100\n");
    sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    put(&b, "version:3465\nfov:70\n");
    let report = sync(&data, &b, "b", &mut m_b, Pass::CleanExit).unwrap();
    assert_eq!(report.conflicts.len(), 1);

    // A has no conflict of its own and cannot clear B's.
    assert!(conflicts(&data, "main", "a").unwrap().is_empty());
    assert!(resolve(&data, &a, "a", &mut m_a, "fov", false).is_err());
    assert_eq!(
        conflicts(&data, "main", "b").unwrap().len(),
        1,
        "B's conflict intact"
    );

    let done = resolve(&data, &b, "b", &mut m_b, "fov", false).unwrap();
    assert_eq!(done, vec!["fov".to_string()]);
    assert!(get(&b).contains("fov:100"));
    assert!(conflicts(&data, "main", "b").unwrap().is_empty());
    let report = sync(&data, &b, "b", &mut m_b, Pass::CleanExit).unwrap();
    assert!(report.conflicts.is_empty() && report.pulled.is_empty() && report.pushed.is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn untouched_lines_keep_their_exact_bytes() {
    let (root, data, a, b) = scratch("bytesexact");
    put(&a, "version:3465\nfov:90\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    // The group moves fov to 100 through A's clean exit.
    put(&a, "version:3465\nfov:100\n");
    sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    // B's file has CRLFs, a blank line, a colon-less line and no final newline.
    fs::write(
        b.join(OPTIONS_FILE),
        b"version:3465\r\nfov:70\r\n\r\nweird line without colon\r\nlast:no-newline",
    )
    .unwrap();
    let (_m_b, report) = join(&data, &b, "main", Some(Side::Theirs)).unwrap();
    assert_eq!(report.pulled, vec!["fov".to_string()]);
    let bytes = fs::read(b.join(OPTIONS_FILE)).unwrap();
    let expected: &[u8] =
        b"version:3465\r\nfov:100\r\n\r\nweird line without colon\r\nlast:no-newline";
    assert_eq!(bytes, expected, "only the changed setting's value moved");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn two_backups_in_one_second_never_overwrite() {
    let (root, data, a, _b) = scratch("backuprace");
    put(&a, "version:3465\nfov:90\n");
    let path = a.join(OPTIONS_FILE);
    backup(&path).unwrap();
    put(&a, "version:3465\nfov:91\n");
    backup(&path).unwrap();
    let list = backups(&a);
    assert_eq!(list.len(), 2, "unique names: {list:?}");
    let first = fs::read(&list[0]).unwrap();
    assert_eq!(first, b"version:3465\nfov:90\n");
    let _ = data;
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_foreign_file_is_never_rewritten() {
    let (root, data, a, _b) = scratch("foreign");
    put(&a, "version:3465\nfov:90\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    fs::write(a.join(OPTIONS_FILE), b"\xff\xfe not options at all").unwrap();
    let before = fs::read(a.join(OPTIONS_FILE)).unwrap();
    assert!(sync(&data, &a, "a", &mut m_a, Pass::Manual).is_err());
    assert_eq!(fs::read(a.join(OPTIONS_FILE)).unwrap(), before, "untouched");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn non_utf8_values_round_trip_byte_exact() {
    let (root, data, a, b) = scratch("nonutf8");
    fs::write(
        a.join(OPTIONS_FILE),
        b"version:3465\nfov:90\nodd:\xc3\x28\n",
    )
    .unwrap();
    let (m_a, _) = join(&data, &a, "main", None).unwrap();
    assert!(matches!(m_a.shared.get("odd"), Some(Bytes::Hex { .. })));
    fs::write(b.join(OPTIONS_FILE), b"version:3465\nodd:plain\n").unwrap();
    let (_m_b, _) = join(&data, &b, "main", Some(Side::Theirs)).unwrap();
    let bytes = fs::read(b.join(OPTIONS_FILE)).unwrap();
    assert!(
        bytes.windows(6).any(|w| w == b"odd:\xc3\x28"),
        "raw bytes landed: {bytes:?}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn corrupt_conflict_metadata_is_an_error_not_a_silent_reset() {
    let (root, data, a, _b) = scratch("corruptmeta");
    put(&a, "version:3465\nfov:90\n");
    let (_m_a, _) = join(&data, &a, "main", None).unwrap();
    let dir = data.join("sync").join("main");
    fs::write(dir.join("conflicts.json"), "{ not json").unwrap();
    assert!(conflicts(&data, "main", "a").is_err());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn group_names_stay_inside_the_sync_folder() {
    let (root, data, a, _b) = scratch("names");
    for bad in ["../escape", "a/b", "", ".hidden"] {
        assert!(join(&data, &a, bad, None).is_err(), "{bad:?} refused");
    }
    assert!(join(&data, &a, "my group-1", None).is_ok());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_setting_new_to_the_file_moves_through_the_real_pass_gate() {
    let (root, data, a, _b) = scratch("newkey");
    put(&a, "version:3465\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    assert!(!pending(&data, &a, &m), "quiet right after joining");
    // A mod install writes its own line into the file.
    put(&a, "version:3465\nfov:90\nmodsetting:tuned\n");
    assert!(
        pending(&data, &a, &m),
        "a brand-new local setting is noticed"
    );
    let report = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap();
    assert_eq!(report.pushed, vec!["modsetting".to_string()]);
    assert_eq!(
        read_shared(&data, "main")
            .unwrap()
            .get("modsetting")
            .unwrap(),
        b"tuned"
    );
    assert!(!pending(&data, &a, &m), "settled after the pass");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_prelaunch_pass_defers_a_local_edit_until_a_trusted_pass() {
    let (root, data, a, _b) = scratch("defer");
    put(&a, "version:3465\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    // The player tunes fov; the game crashes before it can exit cleanly.
    put(&a, "version:3465\nfov:100\n");
    let r = sync(&data, &a, "a", &mut m, Pass::PreLaunch).unwrap();
    assert!(r.pushed.is_empty() && r.pulled.is_empty());
    assert_eq!(
        get(&a),
        "version:3465\nfov:100\n",
        "a pre-launch pass never overwrites a local edit"
    );
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"90",
        "and never pushes it"
    );
    assert!(pending(&data, &a, &m), "the edit stays pending");
    let r = sync(&data, &a, "a", &mut m, Pass::CleanExit).unwrap();
    assert_eq!(r.pushed, vec!["fov".to_string()]);
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"100"
    );
    assert!(!pending(&data, &a, &m), "settled after the trusted pass");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_torn_file_defers_then_the_games_rewrite_syncs() {
    let (root, data, a, _b) = scratch("torndefer");
    put(&a, "version:3465\nfov:90\nkey_key.jump:32\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    // A crash leaves a torn file; the next launch's pre-launch pass must not trust it.
    put(&a, "version:3465\nfov:9");
    let r = sync(&data, &a, "a", &mut m, Pass::PreLaunch).unwrap();
    assert!(r.pushed.is_empty() && r.conflicts.is_empty());
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"90"
    );
    assert!(
        pending(&data, &a, &m),
        "torn bytes stay pending, not adopted"
    );
    // The game starts and rewrites the file in full with the real values.
    put(&a, "version:3465\nfov:100\nkey_key.jump:32\n");
    let r = sync(&data, &a, "a", &mut m, Pass::CleanExit).unwrap();
    assert_eq!(r.pushed, vec!["fov".to_string()]);
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"100"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_unknown_local_format_is_never_compatible() {
    let (root, data, a, b) = scratch("unknownfmt");
    put(&a, "version:1343\nkey_key.jump:32\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    // A file with no marker at all: its format is unknown, and unknown is not compatible.
    put(&b, "key_key.jump:key.keyboard.space\n");
    let err = join(&data, &b, "main", Some(Side::Theirs)).unwrap_err();
    assert!(err.contains("no `version` marker"), "{err}");
    assert_eq!(
        get(&b),
        "key_key.jump:key.keyboard.space\n",
        "nothing was written"
    );
    assert_eq!(
        read_shared(&data, "main")
            .unwrap()
            .get("key_key.jump")
            .unwrap(),
        b"32"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn resolve_checks_the_format_every_time() {
    let (root, data, a, _b) = scratch("resolvegate");
    put(&a, "version:1343\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    // Both sides move: a conflict is recorded while the formats match.
    fs::write(
        shared_file(&data, "main").unwrap(),
        b"version:1343\nfov:80\n",
    )
    .unwrap();
    put(&a, "version:1343\nfov:100\n");
    let r = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap();
    assert_eq!(r.conflicts.len(), 1);
    // The instance's game updates to a new format before the conflict is settled.
    put(&a, "version:3465\nfov:100\n");
    let err = resolve(&data, &a, "a", &mut m, "fov", false).unwrap_err();
    assert!(err.contains("formats differ"), "{err}");
    assert_eq!(get(&a), "version:3465\nfov:100\n", "nothing was written");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_held_lock_blocks_a_second_writer_until_dropped() {
    let (root, data, _a, _b) = scratch("lock");
    let one = GroupLock::take(&data, "main").unwrap();
    let err = GroupLock::take(&data, "main").unwrap_err();
    // Wording differs per platform (unix advisory lock vs token lock); the contract is
    // that the second writer wrote nothing.
    assert!(err.contains("nothing was written"), "{err}");
    drop(one);
    let _two = GroupLock::take(&data, "main").unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn corrupt_baselines_stop_the_pass_before_any_write() {
    let (root, data, a, _b) = scratch("corruptbase");
    put(&a, "version:3465\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    put(&a, "version:3465\nfov:100\n");
    let group_before = fs::read(shared_file(&data, "main").unwrap()).unwrap();
    m.local
        .insert("fov".to_string(), Bytes::Hex { hex: "zz".into() });
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("corrupt"), "{err}");
    assert_eq!(
        fs::read(shared_file(&data, "main").unwrap()).unwrap(),
        group_before,
        "the group file is untouched"
    );
    assert_eq!(
        get(&a),
        "version:3465\nfov:100\n",
        "the local file is untouched"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_running_game_refuses_the_pass_until_it_releases() {
    let (root, data, a, _b) = scratch("running");
    put(&a, "version:3465\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    put(&a, "version:3465\nfov:100\n");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // A live mark is never taken over: a second run gets no claim.
    assert!(
        claim_running(&a).unwrap().is_none(),
        "no takeover of a live mark"
    );
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("running"), "{err}");
    assert_eq!(get(&a), "version:3465\nfov:100\n", "nothing was written");
    mark.release().unwrap();
    assert!(!a.join(RUNNING_FILE).exists(), "the mark is gone at exit");
    // The pass runs once the game is done.
    let r = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap();
    assert_eq!(r.pushed, vec!["fov".to_string()]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_released_mark_is_never_taken_by_someone_elses_token() {
    let (root, _data, a, _b) = scratch("markowner");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // Another run's token never deletes this run's mark, and vice versa.
    fs::write(a.join(RUNNING_FILE), b"another-run 1 2").unwrap();
    mark.release().unwrap();
    assert_eq!(
        fs::read(a.join(RUNNING_FILE)).unwrap(),
        b"another-run 1 2",
        "a foreign mark survives this run's release"
    );
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn a_dead_launcher_with_a_live_game_still_counts_as_running() {
    let (root, _data, a, _b) = scratch("childlives");
    // Launcher pid dead, game pid = this test process (alive): still running.
    fs::write(
        a.join(RUNNING_FILE),
        format!("token 99999999 {}", std::process::id()),
    )
    .unwrap();
    let err = guard_not_running(&a).unwrap_err();
    assert!(err.contains("running"), "{err}");
    // Both pids dead: the crashed launcher's leftover is cleaned up, not a permanent block.
    fs::write(a.join(RUNNING_FILE), b"token 99999998 99999999").unwrap();
    guard_not_running(&a).unwrap();
    assert!(
        !a.join(RUNNING_FILE).exists(),
        "the stale mark was cleaned up"
    );
    let _ = fs::remove_dir_all(root);
}

#[cfg(not(unix))]
#[test]
fn without_a_liveness_check_every_mark_counts_as_running() {
    let (root, _data, a, _b) = scratch("nonunixmark");
    fs::write(a.join(RUNNING_FILE), b"token 1 2").unwrap();
    assert!(
        guard_not_running(&a).is_err(),
        "conservative: no liveness check means no stale guessing"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_token_lock_is_exclusive_and_only_its_owner_releases_it() {
    let (root, _data, a, _b) = scratch("tokenlock");
    let path = a.join(".lock");
    let lock = TokenLock::take(path.clone()).unwrap();
    let err = TokenLock::take(path.clone()).unwrap_err();
    assert!(err.contains("held"), "{err}");
    // A token that is no longer ours is never deleted on drop.
    fs::write(&path, b"another-writer").unwrap();
    drop(lock);
    assert_eq!(fs::read(&path).unwrap(), b"another-writer");
    fs::remove_file(&path).unwrap(); // that writer finished and released its own token
                                     // A token that IS ours is released on drop.
    let lock = TokenLock::take(path.clone()).unwrap();
    drop(lock);
    assert!(!path.exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_fresh_join_writes_nothing_until_the_games_first_run_establishes_the_file() {
    let (root, data, a, b) = scratch("freshseed");
    put(&a, "version:3465\nfov:90\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    // A brand-new instance has no file at all: the join writes NOTHING into its game
    // folder. Values copied before the game's own format is known could be settings the
    // game misreads on its first read.
    let (mut m_b, report) = join(&data, &b, "main", None).unwrap();
    assert!(
        !b.join(OPTIONS_FILE).exists(),
        "no options payload before the game's first run"
    );
    assert!(report.pulled.is_empty(), "{report:?}");
    assert!(
        report.notes.iter().any(|n| n.contains("first run")),
        "{report:?}"
    );
    // The game's first run creates the file with its own marker and defaults; the group's
    // standing values land on the next pass, never the fresh defaults upward.
    put(&b, "version:3465\nfov:70\n");
    let r = sync(&data, &b, "b", &mut m_b, Pass::Manual).unwrap();
    assert_eq!(r.pulled, vec!["fov".to_string()], "{r:?}");
    assert_eq!(get(&b), "version:3465\nfov:90\n");
    // A game on another format writes a different marker: the pass holds, nothing moves.
    put(&b, "version:9999\nfov:90\n");
    let group_before = fs::read(shared_file(&data, "main").unwrap()).unwrap();
    let r = sync(&data, &b, "b", &mut m_b, Pass::Manual).unwrap();
    assert!(
        r.notes.iter().any(|n| n.contains("formats differ")),
        "{r:?}"
    );
    assert!(r.pushed.is_empty() && r.pulled.is_empty());
    assert_eq!(
        fs::read(shared_file(&data, "main").unwrap()).unwrap(),
        group_before
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_unknown_format_on_both_sides_is_still_unknown_and_refused() {
    let (root, data, _a, b) = scratch("unknownboth");
    // A group with values but no format marker (hand-written, or an older tool).
    fs::create_dir_all(group_dir(&data, "main").unwrap()).unwrap();
    write_shared(
        &data,
        "main",
        &BTreeMap::from([("fov".to_string(), b"90".to_vec())]),
    )
    .unwrap();
    put(&b, "fov:90\n"); // a real file whose game never wrote a marker
    let err = join(&data, &b, "main", None).unwrap_err();
    assert!(err.contains("format"), "{err}");
    assert_eq!(get(&b), "fov:90\n", "nothing was written");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_joining_real_file_establishes_the_group_by_replacing_untrusted_bytes() {
    let (root, data, _a, b) = scratch("establish");
    // A group with values but no format marker (hand-written, or seeded from a file whose
    // game never ran): those bytes are untrusted, never relabelled compatible.
    fs::create_dir_all(group_dir(&data, "main").unwrap()).unwrap();
    write_shared(
        &data,
        "main",
        &BTreeMap::from([
            ("fov".to_string(), b"90".to_vec()),
            ("key_key.jump".to_string(), b"32".to_vec()),
        ]),
    )
    .unwrap();
    put(&b, "version:3465\nkey.keyboard.jump:57\nfov:70\n");
    let (_m, report) = join(&data, &b, "main", Some(Side::Theirs)).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains("now established")),
        "{report:?}"
    );
    // The group now holds exactly the known-format source's settings; the replaced file
    // was backed up, and the joining file is untouched (nothing differed from itself).
    let shared = read_shared(&data, "main").unwrap();
    assert_eq!(shared.get("version").unwrap(), b"3465");
    assert_eq!(shared.get("fov").unwrap(), b"70");
    assert!(
        !shared.contains_key("key_key.jump"),
        "untrusted bytes dropped"
    );
    assert_eq!(shared.get("key.keyboard.jump").unwrap(), b"57");
    let dir = group_dir(&data, "main").unwrap();
    assert_eq!(
        backups(&dir).len(),
        1,
        "the replaced group file was backed up"
    );
    assert_eq!(get(&b), "version:3465\nkey.keyboard.jump:57\nfov:70\n");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_refuses_to_write_when_the_conflict_record_is_corrupt() {
    let (root, data, a, b) = scratch("joincorrupt");
    put(&a, "version:3465\nfov:90\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    fs::write(conflicts_file(&data, "main").unwrap(), b"not json").unwrap();
    put(&b, "version:3465\nfov:70\n");
    let group_before = fs::read(shared_file(&data, "main").unwrap()).unwrap();
    let err = join(&data, &b, "main", Some(Side::Theirs)).unwrap_err();
    assert!(err.contains("conflict"), "{err}");
    assert_eq!(get(&b), "version:3465\nfov:70\n", "nothing was written");
    assert_eq!(
        fs::read(shared_file(&data, "main").unwrap()).unwrap(),
        group_before,
        "the group file is untouched either - validation precedes every write"
    );
    assert!(backups(&b).is_empty(), "no backup was made either");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn resolve_validates_everything_before_any_write() {
    let (root, data, a, _b) = scratch("resolvepre");
    put(&a, "version:3465\nfov:90\n");
    let (mut m, _) = join(&data, &a, "main", None).unwrap();
    // A corrupt remembered baseline errors before anything is written or resolved.
    m.shared.insert(
        "fov".to_string(),
        Bytes::Hex {
            hex: "zz".to_string(),
        },
    );
    let group_before = fs::read(shared_file(&data, "main").unwrap()).unwrap();
    let file_before = get(&a);
    let err = resolve(&data, &a, "a", &mut m, "fov", true).unwrap_err();
    assert!(err.contains("corrupt"), "{err}");
    assert_eq!(
        fs::read(shared_file(&data, "main").unwrap()).unwrap(),
        group_before
    );
    assert_eq!(get(&a), file_before);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn set_child_records_the_pid_and_fails_closed_when_the_mark_is_gone_or_foreign() {
    let (root, _data, a, _b) = scratch("childrecord");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // Positive: the pid is recorded in the live mark.
    mark.set_child(std::process::id()).unwrap();
    let text = fs::read_to_string(a.join(RUNNING_FILE)).unwrap();
    assert_eq!(text.split_whitespace().count(), 3, "{text}");
    assert!(
        text.ends_with(&std::process::id().to_string()),
        "child pid recorded: {text}"
    );
    // A mark that disappeared: error, not a silent Ok with no protection.
    fs::remove_file(a.join(RUNNING_FILE)).unwrap();
    let err = mark.set_child(12345).unwrap_err();
    assert!(err.contains("unreadable"), "{err}");
    // A mark replaced by another run: error, never recorded over.
    let mark2 = claim_running(&a).unwrap().expect("mark is free again");
    fs::write(a.join(RUNNING_FILE), b"another-run 1 2").unwrap();
    let err = mark2.set_child(12345).unwrap_err();
    assert!(err.contains("NOT"), "{err}");
    assert_eq!(
        fs::read(a.join(RUNNING_FILE)).unwrap(),
        b"another-run 1 2",
        "the foreign mark is untouched"
    );
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn set_child_fails_closed_when_the_mark_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let (root, _data, a, _b) = scratch("childwrite");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    let mut perms = fs::metadata(&a).unwrap().permissions();
    perms.set_mode(0o555);
    fs::set_permissions(&a, perms).unwrap();
    let err = mark.set_child(12345).unwrap_err();
    assert!(err.contains("not recorded"), "{err}");
    // The durable hold written at claim time is intact (the failed write never
    // half-replaced it) and still blocks passes - no new guard write was needed at the
    // failure moment.
    let text = fs::read_to_string(a.join(RUNNING_FILE)).unwrap();
    assert_eq!(text.split_whitespace().nth(1), Some("unsafe"), "{text}");
    assert!(
        guard_not_running(&a).is_err(),
        "the pending hold still protects the folder"
    );
    let mut perms = fs::metadata(&a).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&a, perms).unwrap();
    mark.release().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_fail_closed_mark_holds_forever_until_its_owner_or_a_person_clears_it() {
    let (root, _data, a, _b) = scratch("failclosed");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // The mark is the durable hold from claim time; fail_closed restores it after the
    // pid was recorded.
    mark.set_child(99999999).unwrap();
    assert_eq!(
        fs::read_to_string(a.join(RUNNING_FILE))
            .unwrap()
            .split_whitespace()
            .nth(2),
        Some("99999999"),
        "recorded: stale-cleanable once both processes are gone"
    );
    mark.fail_closed().unwrap();
    assert_eq!(
        fs::read_to_string(a.join(RUNNING_FILE))
            .unwrap()
            .split_whitespace()
            .nth(1),
        Some("unsafe")
    );
    let err = guard_not_running(&a).unwrap_err();
    assert!(err.contains("not confirmed stopped"), "{err}");
    // Never stale-cleaned, even though the sentinel names no live pid at all.
    assert!(
        a.join(RUNNING_FILE).exists(),
        "the hold survives the guard's stale cleanup"
    );
    // The owning run can still clear it; a foreign token cannot.
    mark.release().unwrap();
    assert!(!a.join(RUNNING_FILE).exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn fail_closed_reports_missing_or_foreign_marks_instead_of_noop() {
    let (root, _data, a, _b) = scratch("failclosedneg");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // A missing mark: error, never a silent Ok while protection is gone.
    fs::remove_file(a.join(RUNNING_FILE)).unwrap();
    let err = mark.fail_closed().unwrap_err();
    assert!(err.contains("unreadable"), "{err}");
    // A foreign mark: error, and the foreign content is untouched.
    let mark = claim_running(&a).unwrap().expect("mark is free again");
    fs::write(a.join(RUNNING_FILE), b"another-run 1 2").unwrap();
    let err = mark.fail_closed().unwrap_err();
    assert!(err.contains("NOT"), "{err}");
    assert_eq!(fs::read(a.join(RUNNING_FILE)).unwrap(), b"another-run 1 2");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn ensure_hold_rebuilds_a_malformed_own_token_mark() {
    let (root, _data, a, _b) = scratch("malformed");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // Only the matching token (a torn or partial write): NO protective state, and the
    // guard's own stale-cleanup would delete it. Verification must rebuild the hold,
    // never "verify" this.
    fs::write(a.join(RUNNING_FILE), mark.token.as_bytes()).unwrap();
    mark.ensure_hold().unwrap();
    let text = fs::read_to_string(a.join(RUNNING_FILE)).unwrap();
    assert_eq!(text.split_whitespace().nth(1), Some("unsafe"), "{text}");
    assert!(
        guard_not_running(&a).is_err(),
        "the rebuilt hold really guards the folder"
    );
    mark.release().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn ensure_hold_rebuilds_a_numeric_shaped_corrupt_own_token_mark() {
    let (root, _data, a, _b) = scratch("numcorrupt");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    // Two DEAD arbitrary pids with our token: parses as the recorded form but
    // protects nothing - the guard's stale-cleanup would delete it. Verification must
    // rebuild the non-expiring hold, never take protection from syntax alone.
    let corrupt = format!("{} 4294967294 4294967293", mark.token);
    fs::write(a.join(RUNNING_FILE), corrupt.as_bytes()).unwrap();
    mark.ensure_hold().unwrap();
    let text = fs::read_to_string(a.join(RUNNING_FILE)).unwrap();
    assert_eq!(text.split_whitespace().nth(1), Some("unsafe"), "{text}");
    assert!(
        guard_not_running(&a).is_err(),
        "the rebuilt hold really guards the folder"
    );
    mark.release().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_lost_hold_is_re_established_without_overwriting_anyone() {
    let (root, _data, a, _b) = scratch("losthold");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    fs::remove_file(a.join(RUNNING_FILE)).unwrap();
    mark.ensure_hold().unwrap();
    let text = fs::read_to_string(a.join(RUNNING_FILE)).unwrap();
    assert_eq!(text.split_whitespace().nth(1), Some("unsafe"), "{text}");
    assert!(
        guard_not_running(&a).is_err(),
        "the re-established hold protects the folder again"
    );
    mark.release().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn ensure_hold_never_overwrites_a_foreign_mark() {
    let (root, _data, a, _b) = scratch("foreignhold");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    fs::write(a.join(RUNNING_FILE), b"another-run 1 2").unwrap();
    let err = mark.ensure_hold().unwrap_err();
    assert!(err.contains("another run"), "{err}");
    assert_eq!(
        fs::read(a.join(RUNNING_FILE)).unwrap(),
        b"another-run 1 2",
        "the foreign mark is untouched"
    );
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn ensure_hold_fails_loudly_when_the_folder_is_unwritable() {
    use std::os::unix::fs::PermissionsExt;
    let (root, _data, a, _b) = scratch("holdwrite");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    fs::remove_file(a.join(RUNNING_FILE)).unwrap();
    let mut perms = fs::metadata(&a).unwrap().permissions();
    perms.set_mode(0o555);
    fs::set_permissions(&a, perms).unwrap();
    let err = mark.ensure_hold().unwrap_err();
    assert!(err.contains("re-establish"), "{err}");
    assert!(
        guard_not_running(&a).is_ok(),
        "no hold on disk means no guard - the caller must surface this"
    );
    let mut perms = fs::metadata(&a).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&a, perms).unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_fresh_claim_is_a_durable_hold_until_the_child_is_recorded() {
    let (root, _data, a, _b) = scratch("pending");
    let mark = claim_running(&a).unwrap().expect("no mark held yet");
    assert_eq!(
        fs::read_to_string(a.join(RUNNING_FILE))
            .unwrap()
            .split_whitespace()
            .nth(1),
        Some("unsafe"),
        "the claim itself is the non-expiring hold"
    );
    // A launcher crash before recording never leaves a cleanable mark.
    assert!(guard_not_running(&a).is_err());
    mark.release().unwrap();
    let _ = fs::remove_dir_all(root);
}
#[test]
fn join_diff_reports_an_absent_group_and_writes_nothing() {
    let (root, data, a, _b) = scratch("join-diff-absent");
    put(&a, "version:3465\nfov:90\n");
    let before = get(&a);
    assert_eq!(join_diff(&data, &a, "main").unwrap(), None);
    assert!(
        !shared_file(&data, "main").unwrap().exists(),
        "a read-only preview never creates the group"
    );
    assert_eq!(get(&a), before);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_diff_names_the_differing_settings_and_writes_nothing() {
    let (root, data, a, b) = scratch("join-diff-keys");
    put(&a, "version:3465\nfov:90\nsensitivity:5\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:70\nguiScale:3\n");
    let local_before = get(&b);
    let shared_before = fs::read(shared_file(&data, "main").unwrap()).unwrap();
    let diff = join_diff(&data, &b, "main").unwrap().unwrap();
    // Only settings the file ALREADY holds can differ: the group's sensitivity is never
    // added, the file's guiScale is its own.
    assert_eq!(diff, vec!["fov".to_string()]);
    assert_eq!(get(&b), local_before, "the instance's file is untouched");
    assert_eq!(
        fs::read(shared_file(&data, "main").unwrap()).unwrap(),
        shared_before,
        "the group's file is untouched"
    );
    assert!(backups(&b).is_empty(), "no backup without a write");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_diff_is_empty_when_the_sides_agree() {
    let (root, data, a, b) = scratch("join-diff-agree");
    put(&a, "version:3465\nfov:90\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:90\nrenderDistance:12\n");
    assert_eq!(join_diff(&data, &b, "main").unwrap(), Some(Vec::new()));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_diff_refuses_a_format_mismatch_and_unknown_formats_like_join() {
    let (root, data, a, b) = scratch("join-diff-gate");
    put(&a, "version:3465\nfov:90\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:9999\nfov:90\n");
    let err = join_diff(&data, &b, "main").unwrap_err();
    assert!(err.contains("formats differ"), "{err}");
    // Unknown on the file's side is refused too, never read as compatible.
    put(&b, "fov:90\n");
    assert!(join_diff(&data, &b, "main").is_err());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_diff_offers_a_fresh_instance_no_choice() {
    let (root, data, a, b) = scratch("join-diff-fresh");
    put(&a, "version:3465\nfov:90\n");
    let (_m, _) = join(&data, &a, "main", None).unwrap();
    // b has no options file yet: a join writes nothing into it, so there is nothing to
    // pick a side over.
    assert_eq!(join_diff(&data, &b, "main").unwrap(), Some(Vec::new()));
    assert!(!b.join(OPTIONS_FILE).exists(), "still no file written");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn join_diff_mirrors_joins_establishment_and_corrupt_record_refusals() {
    let (root, data, _a, b) = scratch("join-diff-establish");
    // A group file with values but no format marker is unestablished: a joining real
    // file takes it over whole, so the preview offers no side choice.
    let shared = shared_file(&data, "main").unwrap();
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    fs::write(&shared, b"fov:60\n").unwrap();
    put(&b, "version:3465\nfov:90\n");
    assert_eq!(join_diff(&data, &b, "main").unwrap(), Some(Vec::new()));
    // A corrupt conflict record is the same hard stop join has.
    fs::write(conflicts_file(&data, "main").unwrap(), b"not json").unwrap();
    let err = join_diff(&data, &b, "main").unwrap_err();
    assert!(err.contains("conflict"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_narrowed_membership_moves_only_the_selected_settings() {
    let (root, data, a, b) = scratch("narrow-pass");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&b, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_b, _) = join(&data, &b, "main", None).unwrap();
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::from(["fov".to_string()])),
        |_, _, _| Ok(()),
    )
    .unwrap();
    // A edits both; a pass pushes only the selected one.
    put(&a, "version:3465\nfov:80\ngamma:0.2\n");
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert_eq!(report.pushed, vec!["fov".to_string()]);
    let shared = read_shared(&data, "main").unwrap();
    assert_eq!(shared.get("fov").unwrap(), b"80");
    assert_eq!(shared.get("gamma").unwrap(), b"0.5", "unselected stays");
    // B edits gamma and pushes; A's next pass does not pull it into A's file.
    put(&b, "version:3465\nfov:80\ngamma:0.9\n");
    let report = sync(&data, &b, "b", &mut m_b, Pass::CleanExit).unwrap();
    assert_eq!(report.pushed, vec!["gamma".to_string()]);
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert!(report.pulled.is_empty());
    assert_eq!(get(&a), "version:3465\nfov:80\ngamma:0.2\n");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_key_coming_back_surfaces_a_standing_difference_as_a_conflict() {
    let (root, data, a, _b) = scratch("widen-conflict");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::from(["fov".to_string()])),
        |_, _, _| Ok(()),
    )
    .unwrap();
    // While gamma is out, the sides drift apart on it.
    put(&a, "version:3465\nfov:90\ngamma:0.2\n");
    sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    // Widening back to everything neither adopts nor overwrites the drift: it conflicts.
    set_keys(&data, &a, "a", &mut m_a, None, |_, _, _| Ok(())).unwrap();
    let held = conflicts(&data, "main", "a").unwrap();
    assert!(held.contains_key("gamma"), "{held:?}");
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert!(report.pushed.is_empty() && report.pulled.is_empty());
    assert_eq!(get(&a), "version:3465\nfov:90\ngamma:0.2\n");
    assert_eq!(
        read_shared(&data, "main").unwrap().get("gamma").unwrap(),
        b"0.5"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_key_leaving_the_set_drops_its_held_conflict() {
    let (root, data, a, _b) = scratch("narrow-drops-conflict");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    // Both sides move gamma: a conflict is held.
    put(&a, "version:3465\nfov:90\ngamma:0.2\n");
    let shared = shared_file(&data, "main").unwrap();
    fs::write(&shared, b"version:3465\nfov:90\ngamma:0.9\n").unwrap();
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert_eq!(report.conflicts.len(), 1);
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::from(["fov".to_string()])),
        |_, _, _| Ok(()),
    )
    .unwrap();
    assert!(conflicts(&data, "main", "a").unwrap().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn a_failed_store_save_on_widening_keeps_the_entering_choice_until_recovered() {
    use std::os::unix::fs::PermissionsExt;
    let (root, data, a, _b) = scratch("set-keys-widen-save-fails");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    // Narrow to nothing, then the instance drifts from the group on gamma.
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::new()),
        |_, _, _| Ok(()),
    )
    .unwrap();
    put(&a, "version:3465\nfov:90\ngamma:0.2\n");
    let shared = shared_file(&data, "main").unwrap();
    fs::write(&shared, b"version:3465\nfov:90\ngamma:0.9\n").unwrap();
    let store_path = conflicts_file(&data, "main").unwrap();
    let group_dir = store_path.parent().unwrap().to_path_buf();
    // Widening re-baselines gamma from the current files and must record the standing
    // difference as a conflict; the membership commit lands, the conflict save fails.
    let group_dir_c = group_dir.clone();
    let result = set_keys(&data, &a, "a", &mut m_a, None, move |_, _, _| {
        fs::set_permissions(&group_dir_c, fs::Permissions::from_mode(0o555)).unwrap();
        Ok(())
    });
    fs::set_permissions(&group_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    assert!(conflicts(&data, "main", "a").unwrap().is_empty());
    // The pending record keeps the entering choice durable: the next sync finishes the
    // commit instead of silently adopting the baselines as settled.
    let report = sync(&data, &a, "a", &mut m_a, Pass::Manual).unwrap();
    assert!(report.pushed.is_empty() && report.pulled.is_empty());
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn an_unfinished_commit_keeps_the_pass_ready_until_settled() {
    use std::os::unix::fs::PermissionsExt;
    let (root, data, a, _b) = scratch("pending-keeps-ready");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::new()),
        |_, _, _| Ok(()),
    )
    .unwrap();
    put(&a, "version:3465\nfov:90\ngamma:0.2\n");
    let shared = shared_file(&data, "main").unwrap();
    fs::write(&shared, b"version:3465\nfov:90\ngamma:0.9\n").unwrap();
    let group_dir = conflicts_file(&data, "main")
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let group_dir_c = group_dir.clone();
    // The membership commit lands, the conflict-cache save fails: only the journal is
    // left, and every baseline already matches its file.
    let result = set_keys(&data, &a, "a", &mut m_a, None, move |_, _, _| {
        fs::set_permissions(&group_dir_c, fs::Permissions::from_mode(0o555)).unwrap();
        Ok(())
    });
    fs::set_permissions(&group_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    // The glue regression: readiness must still run the pass, or the record would wait
    // forever for an explicit operation or a file change.
    assert!(
        pending(&data, &a, &m_a),
        "an unfinished commit must keep the instance ready for a pass"
    );
    sync(&data, &a, "a", &mut m_a, Pass::Manual).unwrap();
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    assert!(!pending(&data, &a, &m_a), "settled: quiet again");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_malformed_journal_keeps_the_pass_ready_and_surfaces() {
    let (root, data, a, _b) = scratch("pending-malformed-ready");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (m_a, _) = join(&data, &a, "main", None).unwrap();
    // Every baseline matches its file: without the journal nothing reads as pending.
    assert!(!pending(&data, &a, &m_a));
    fs::write(pending_file(&data, "main").unwrap(), b"{not json").unwrap();
    assert!(
        pending(&data, &a, &m_a),
        "even an unreadable record must keep the instance ready for a pass"
    );
    let mut m = m_a.clone();
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("left untouched"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn a_failed_pending_write_changes_nothing_in_memory_or_on_disk() {
    use std::os::unix::fs::PermissionsExt;
    let (root, data, a, mut m_a) = held_conflict("set-keys-save-fails");
    let before = m_a.clone();
    let store_path = conflicts_file(&data, "main").unwrap();
    let store_before = fs::read(&store_path).unwrap();
    let group_dir = store_path.parent().unwrap().to_path_buf();
    fs::set_permissions(&group_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let result = set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::new()),
        |_, _, _| Ok(()),
    );
    fs::set_permissions(&group_dir, fs::Permissions::from_mode(0o755)).unwrap();
    // The pending record can't even be written: nothing commits anywhere.
    assert!(result.is_err());
    assert_eq!(m_a, before);
    assert_eq!(fs::read(&store_path).unwrap(), store_before);
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    let _ = fs::remove_dir_all(root);
}

/// A valid interrupted-commit record as `set_keys` would write it for `instance`:
/// `membership` narrowed to fov alone, the conflict cache leg left unfinished.
fn fake_pending(instance: &str, membership: &crate::config_sync::Sync) -> PendingSetKeys {
    let mut narrowed = membership.clone();
    narrowed.keys = Some(BTreeSet::from(["fov".to_string()]));
    narrowed.shared.retain(|k, _| k == "fov");
    narrowed.local.retain(|k, _| k == "fov");
    PendingSetKeys {
        instance: instance.to_string(),
        old: membership.clone(),
        new: narrowed,
        store: ConflictStore::default(),
        store_changed: false,
    }
}

#[test]
fn a_foreign_pending_record_fails_every_mutation_closed_and_survives() {
    let (root, data, _a, m_a) = held_conflict("pending-foreign");
    let b = root.join("b");
    save_pending(&data, "main", &fake_pending("a", &m_a)).unwrap();
    let journal = pending_file(&data, "main").unwrap();
    let journal_before = fs::read(&journal).unwrap();
    // Another instance, even holding an identical membership, must not consume it.
    let mut m_b = m_a.clone();
    let err = set_keys(&data, &b, "b", &mut m_b, None, |_, _, _| {
        panic!("a foreign pending record must never reach the membership commit")
    })
    .unwrap_err();
    assert!(err.contains("only that instance can finish it"), "{err}");
    assert_eq!(m_b, m_a);
    let mut m_b = m_a.clone();
    let err = sync(&data, &b, "b", &mut m_b, Pass::Manual).unwrap_err();
    assert!(err.contains("only that instance can finish it"), "{err}");
    let mut m_b = m_a.clone();
    let err = resolve(&data, &b, "b", &mut m_b, "gamma", true).unwrap_err();
    assert!(err.contains("only that instance can finish it"), "{err}");
    assert_eq!(fs::read(&journal).unwrap(), journal_before);
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_divergent_membership_fails_every_mutation_closed_and_keeps_the_record() {
    let (root, data, a, m_a) = held_conflict("pending-divergent");
    save_pending(&data, "main", &fake_pending("a", &m_a)).unwrap();
    let journal = pending_file(&data, "main").unwrap();
    let journal_before = fs::read(&journal).unwrap();
    let shared = shared_file(&data, "main").unwrap();
    let shared_before = fs::read(&shared).unwrap();
    // A third membership state - neither side of the interrupted change.
    let third = |m: &crate::config_sync::Sync| {
        let mut t = m.clone();
        t.keys = Some(BTreeSet::from(["gamma".to_string()]));
        t
    };
    let err = set_keys(&data, &a, "a", &mut third(&m_a), None, |_, _, _| {
        panic!("a divergent membership must never reach the membership commit")
    })
    .unwrap_err();
    assert!(err.contains("newer membership"), "{err}");
    let err = sync(&data, &a, "a", &mut third(&m_a), Pass::Manual).unwrap_err();
    assert!(err.contains("newer membership"), "{err}");
    let err = resolve(&data, &a, "a", &mut third(&m_a), "gamma", true).unwrap_err();
    assert!(err.contains("newer membership"), "{err}");
    // Nothing moved anywhere: the record and the group's values are exactly as before.
    assert_eq!(fs::read(&journal).unwrap(), journal_before);
    assert_eq!(fs::read(&shared).unwrap(), shared_before);
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_pending_record_spanning_groups_is_rejected_before_any_write() {
    let (root, data, a, m_a) = held_conflict("pending-wrong-group");
    let mut record = fake_pending("a", &m_a);
    record.new.group = "other".to_string();
    save_pending(&data, "main", &record).unwrap();
    let journal = pending_file(&data, "main").unwrap();
    let journal_before = fs::read(&journal).unwrap();
    let mut m = m_a.clone();
    let err = set_keys(&data, &a, "a", &mut m, None, |_, _, _| {
        panic!("a record about another group must never reach the membership commit")
    })
    .unwrap_err();
    assert!(err.contains("left untouched"), "{err}");
    assert_eq!(m, m_a);
    let mut m = m_a.clone();
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("left untouched"), "{err}");
    assert_eq!(fs::read(&journal).unwrap(), journal_before);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_pending_record_with_a_bad_shape_is_rejected_before_any_write() {
    let (root, data, a, m_a) = held_conflict("pending-bad-shape");
    let journal = pending_file(&data, "main").unwrap();
    let journal_bytes = |raw: &serde_json::Value| serde_json::to_string_pretty(raw).unwrap();
    // A field serde would quietly default must instead close every mutation.
    for mutate in [
        (vec!["old"], "keys"),
        (vec!["new"], "local"),
        (vec!["store"], "conflicts"),
        (vec![], "store_changed"),
        (vec![], "instance"),
    ] {
        let mut raw = serde_json::to_value(fake_pending("a", &m_a)).unwrap();
        let target = mutate
            .0
            .iter()
            .fold(&mut raw, |value, step| &mut value[*step]);
        target.as_object_mut().unwrap().remove(mutate.1);
        fs::write(&journal, journal_bytes(&raw)).unwrap();
        let mut m = m_a.clone();
        let err = set_keys(&data, &a, "a", &mut m, None, |_, _, _| {
            panic!("a misshapen record must never reach the membership commit")
        })
        .unwrap_err();
        assert!(err.contains("left untouched"), "{err}");
        assert_eq!(m, m_a);
    }
    // An extra field is just as suspect.
    let mut raw = serde_json::to_value(fake_pending("a", &m_a)).unwrap();
    raw.as_object_mut()
        .unwrap()
        .insert("comment".to_string(), serde_json::Value::Null);
    fs::write(&journal, journal_bytes(&raw)).unwrap();
    let mut m = m_a.clone();
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("left untouched"), "{err}");
    // And plain malformed JSON, on every mutation.
    fs::write(&journal, b"{not json").unwrap();
    let mut m = m_a.clone();
    let err = sync(&data, &a, "a", &mut m, Pass::Manual).unwrap_err();
    assert!(err.contains("left untouched"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn finishing_the_store_leg_preserves_conflicts_recorded_by_other_instances() {
    let (root, data, a, m_a) = held_conflict("pending-merge-store");
    // The interrupted change narrows to fov, dropping the held gamma conflict.
    let mut record = fake_pending("a", &m_a);
    record.store_changed = true;
    save_pending(&data, "main", &record).unwrap();
    // The membership commit landed; meanwhile another instance recorded a conflict.
    let mut store = load_conflicts(&data, "main").unwrap();
    store.conflicts.insert(
        "b".to_string(),
        BTreeMap::from([(
            "fov".to_string(),
            ConflictNote {
                local: Bytes::of(b"1"),
                shared: Bytes::of(b"2"),
                at: 0,
            },
        )]),
    );
    save_conflicts(&data, "main", &store).unwrap();
    let mut m_now = record.new.clone();
    let _ = sync(&data, &a, "a", &mut m_now, Pass::Manual).unwrap();
    // The interrupted instance's own delta landed; the other instance's work survived.
    assert!(conflicts(&data, "main", "a").unwrap().is_empty());
    assert!(conflicts(&data, "main", "b").unwrap().contains_key("fov"));
    assert!(!pending_file(&data, "main").unwrap().exists());
    let _ = fs::remove_dir_all(root);
}

/// A held conflict on gamma for member "a" of "main".
fn held_conflict(root_name: &str) -> (PathBuf, PathBuf, PathBuf, crate::config_sync::Sync) {
    let (root, data, a, _b) = scratch(root_name);
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    put(&a, "version:3465\nfov:90\ngamma:0.2\n");
    let shared = shared_file(&data, "main").unwrap();
    fs::write(&shared, b"version:3465\nfov:90\ngamma:0.9\n").unwrap();
    sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    (root, data, a, m_a)
}

#[test]
fn a_failed_set_keys_persist_changes_nothing_in_memory_or_on_disk() {
    let (root, data, a, mut m_a) = held_conflict("set-keys-persist-fails");
    let before = m_a.clone();
    let store_path = conflicts_file(&data, "main").unwrap();
    let store_before = fs::read(&store_path).unwrap();
    let options_before = fs::read(a.join("options.txt")).unwrap();
    let result = set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::new()),
        |_, _, _| Err("simulated persist failure".to_string()),
    );
    assert!(result.is_err());
    assert_eq!(m_a, before);
    assert_eq!(fs::read(&store_path).unwrap(), store_before);
    assert_eq!(fs::read(a.join("options.txt")).unwrap(), options_before);
    assert!(conflicts(&data, "main", "a").unwrap().contains_key("gamma"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn set_keys_persists_the_membership_before_the_conflict_store() {
    let (root, data, a, mut m_a) = held_conflict("set-keys-commit-order");
    let store_path = conflicts_file(&data, "main").unwrap();
    let store_before = fs::read(&store_path).unwrap();
    let path_c = store_path.clone();
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::new()),
        move |_, _, _| {
            // The conflict cache must still be the old one when the membership commits.
            assert_eq!(fs::read(&path_c).unwrap(), store_before);
            Ok(())
        },
    )
    .unwrap();
    assert!(conflicts(&data, "main", "a").unwrap().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_key_union_lists_shared_and_local_keys_without_version() {
    let (root, data, a, _b) = scratch("key-union");
    put(&a, "version:3465\nfov:90\nlocalonly:1\n");
    let _ = join(&data, &a, "main", None).unwrap();
    let shared = shared_file(&data, "main").unwrap();
    fs::write(&shared, b"version:3465\nfov:90\nsharedonly:2\n").unwrap();
    let union = key_union(&data, &a, "main").unwrap();
    assert_eq!(
        union.into_iter().collect::<Vec<_>>(),
        vec![
            "fov".to_string(),
            "localonly".to_string(),
            "sharedonly".to_string()
        ]
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_kept_key_keeps_its_pending_change_through_a_set_change() {
    let (root, data, a, _b) = scratch("narrow-keeps-pending");
    put(&a, "version:3465\nfov:90\ngamma:0.5\n");
    let (mut m_a, _) = join(&data, &a, "main", None).unwrap();
    // A pre-launch pass defers the fov edit (torn-write protection).
    put(&a, "version:3465\nfov:80\ngamma:0.5\n");
    let report = sync(&data, &a, "a", &mut m_a, Pass::PreLaunch).unwrap();
    assert!(report.pushed.is_empty());
    // Narrowing to fov alone keeps that pending edit: the next trusted pass pushes it.
    set_keys(
        &data,
        &a,
        "a",
        &mut m_a,
        Some(BTreeSet::from(["fov".to_string()])),
        |_, _, _| Ok(()),
    )
    .unwrap();
    let report = sync(&data, &a, "a", &mut m_a, Pass::CleanExit).unwrap();
    assert_eq!(report.pushed, vec!["fov".to_string()]);
    assert_eq!(
        read_shared(&data, "main").unwrap().get("fov").unwrap(),
        b"80"
    );
    let _ = fs::remove_dir_all(root);
}

/// The settings read cap (named by path: the pre-patch file does not import it).
const CAP: u64 = crate::untrusted::MAX_SETTINGS;

/// An options.txt of exactly `len` bytes: real lines, then one padding setting.
fn options_of_len(len: usize) -> String {
    let base = "version:3465\nfov:90\n";
    let pad = len - base.len() - "pad:\n".len();
    format!("{base}pad:{}\n", "x".repeat(pad))
}

#[test]
fn an_options_file_at_the_read_cap_reads_and_one_byte_past_it_is_an_error() {
    let (root, _data, a, _b) = scratch("cap");
    put(&a, &options_of_len(CAP as usize));
    let (bytes, file) = read_local(&a).unwrap().unwrap();
    assert_eq!(bytes.len() as u64, CAP);
    assert_eq!(file.values().get("fov").unwrap(), b"90");
    put(&a, &options_of_len(CAP as usize + 1));
    let err = read_local(&a).err().unwrap();
    assert!(err.contains("past the settings read cap"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_sync_pass_over_an_options_file_past_the_cap_refuses_and_writes_nothing() {
    let (root, data, a, _b) = scratch("bigjoin");
    put(&a, &options_of_len(CAP as usize + 1));
    let before = fs::read(a.join(OPTIONS_FILE)).unwrap();
    let err = join(&data, &a, "main", None).err().unwrap();
    assert!(err.contains("past the settings read cap"), "{err}");
    assert_eq!(fs::read(a.join(OPTIONS_FILE)).unwrap(), before);
    assert!(backups(&a).is_empty(), "no backup, no write");
    assert!(
        read_shared(&data, "main").unwrap().is_empty(),
        "the group was not seeded from it"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_guarded_write_re_read_is_capped_too() {
    let (root, _data, a, _b) = scratch("bigguard");
    let path = a.join(OPTIONS_FILE);
    put(&a, &options_of_len(CAP as usize + 1));
    let before = fs::read(&path).unwrap();
    let file = OptionsFile::parse(b"fov:1\n").unwrap();
    let err = write_local_guarded(&path, b"fov:1\n", &file, &BTreeMap::new())
        .err()
        .unwrap();
    assert!(err.contains("past the settings read cap"), "{err}");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(backups(&a).is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_local_backup_copies_the_verified_bytes_and_never_reads_the_file_again() {
    let (root, _data, a, _b) = scratch("bakbytes");
    let path = a.join(OPTIONS_FILE);
    // The file on disk is now far past the cap (a writer grew it after the compare): the backup
    // of the verified snapshot still succeeds with exactly the snapshot, reading nothing from it.
    put(&a, &options_of_len(CAP as usize * 4));
    let to = backup_bytes(&path, b"fov:90\n").unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"fov:90\n");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_guarded_write_backs_up_the_bytes_it_verified() {
    let (root, _data, a, _b) = scratch("bakverified");
    let path = a.join(OPTIONS_FILE);
    put(&a, "version:3465\nfov:90\n");
    let (original, file) = read_local(&a).unwrap().unwrap();
    let mut changes = BTreeMap::new();
    changes.insert("fov".to_string(), b"70".to_vec());
    write_local_guarded(&path, &original, &file, &changes).unwrap();
    let made = backups(&a);
    assert_eq!(made.len(), 1);
    assert_eq!(fs::read(&made[0]).unwrap(), original);
    assert!(get(&a).contains("fov:70"));
    let _ = fs::remove_dir_all(root);
}
