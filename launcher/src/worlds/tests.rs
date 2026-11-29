use super::*;
use chrono::TimeZone;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-worlds-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// A world as the game saves it: a gzip level.dat with `data`'s fields under `Data`.
fn world(home: &Path, folder: &str, data: Vec<(&str, Tag)>) -> PathBuf {
    let dir = home.join("saves").join(folder);
    fs::create_dir_all(dir.join("region")).unwrap();
    let root = Tag::compound([("Data", Tag::compound(data))]);
    let bytes = nbt::write_named(
        &nbt::NamedTag {
            name: "".into(),
            tag: root,
        },
        Limits::default(),
    )
    .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&bytes).unwrap();
    fs::write(dir.join("level.dat"), gz.finish().unwrap()).unwrap();
    fs::write(dir.join("region/r.0.0.mca"), [7u8; 1000]).unwrap();
    fs::write(dir.join(LOCK), "lock").unwrap();
    dir
}

fn name(n: &str) -> Tag {
    Tag::String(n.into())
}

/// A real 1x1 PNG, as a world icon the game saved.
const TINY_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 231, 224, 252, 15, 0, 1,
    74, 1, 24, 147, 205, 55, 152, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn lists_what_each_world_is() {
    let home = scratch("list");
    let survival = world(
        &home,
        "Survival",
        vec![
            ("LevelName", name("My survival")),
            ("GameType", Tag::Int(0)),
            ("LastPlayed", Tag::Long(1_700_000_000_000)),
            ("Version", Tag::compound([("Name", name("26.3"))])),
        ],
    );
    fs::write(survival.join("icon.png"), TINY_PNG).unwrap();
    world(
        &home,
        "Hard",
        vec![
            ("LevelName", name("Hard")),
            ("GameType", Tag::Int(0)),
            ("LastPlayed", Tag::Long(1_800_000_000_000)),
            (
                "difficulty_settings",
                Tag::compound([("hardcore", Tag::Byte(1))]),
            ),
        ],
    );
    world(
        &home,
        "Old",
        vec![
            ("GameType", Tag::Int(1)),
            ("hardcore", Tag::Byte(0)),
            ("LastPlayed", Tag::Long(1_600_000_000_000)),
        ],
    );
    let bad = world(
        &home,
        "Bad",
        vec![("LastPlayed", Tag::Long(1_500_000_000_000))],
    );
    fs::write(bad.join("icon.png"), "not a picture").unwrap();
    fs::create_dir_all(home.join("saves/not a world")).unwrap();

    let all = list(&home);
    let names: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Hard", "My survival", "Old", "Bad"]);
    assert_eq!(all[0].mode, "Hardcore");
    assert_eq!(all[1].mode, "Survival");
    assert_eq!(all[1].folder, "Survival");
    assert_eq!(all[1].version.as_deref(), Some("26.3"));
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(all[1].icon.as_ref().unwrap()))
        .with_guessed_format()
        .unwrap()
        .into_dimensions()
        .unwrap();
    assert_eq!((w, h), (1, 1), "bounded and pre-sized PNG bytes");
    assert_eq!(all[3].icon, None, "a picture that isn't one doesn't draw");
    assert_eq!(
        all[1].last_played,
        UNIX_EPOCH + Duration::from_millis(1_700_000_000_000)
    );
    assert!(all[1].size >= 1000);
    // No LevelName: the folder's name.
    assert_eq!(all[2].mode, "Creative");
    assert_eq!(find(&home, "my SURVIVAL").unwrap().folder, "Survival");
    assert!(find(&home, "nope").is_err());
    fs::remove_dir_all(&home).unwrap();
}

/// Callers that never show the picture don't pay for it: the same worlds, every icon None
/// (upstream horizon #20354).
#[test]
fn listing_without_icons_skips_the_pictures() {
    let home = scratch("no-icons");
    let one = world(
        &home,
        "One",
        vec![
            ("LevelName", name("One")),
            ("LastPlayed", Tag::Long(1_700_000_000_000)),
        ],
    );
    fs::write(one.join("icon.png"), TINY_PNG).unwrap();
    let with = list(&home);
    let without = list_without_icons(&home);
    assert_eq!(with.len(), 1);
    assert!(with[0].icon.is_some(), "the plain list reads pictures");
    assert_eq!(without.len(), 1);
    assert_eq!(without[0].name, "One");
    assert_eq!(without[0].icon, None, "no picture read or decoded");
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_backup_is_named_and_laid_out_as_vanillas() {
    let home = scratch("backup");
    world(&home, "World", vec![("LevelName", name("World"))]);
    let w = find(&home, "World").unwrap();
    let at = chrono::Local
        .with_ymd_and_hms(2026, 10, 27, 1, 2, 3)
        .unwrap();
    let first = backup_at(&home, &w, at).unwrap();
    assert_eq!(first, home.join("backups/2026-10-27_01-02-03_World.zip"));
    // The same second again: the next free name.
    let second = backup_at(&home, &w, at).unwrap();
    assert_eq!(
        second,
        home.join("backups/2026-10-27_01-02-03_World (1).zip")
    );
    let mut zip = zip::ZipArchive::new(fs::File::open(&first).unwrap()).unwrap();
    let mut entries: Vec<String> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    entries.sort();
    assert_eq!(entries, ["World/level.dat", "World/region/r.0.0.mca"]);
    let mut region = Vec::new();
    zip.by_name("World/region/r.0.0.mca")
        .unwrap()
        .read_to_end(&mut region)
        .unwrap();
    assert_eq!(region, [7u8; 1000]);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_copy_gets_the_next_free_name_in_its_folder_and_level_dat() {
    let home = scratch("copy");
    world(
        &home,
        "Base",
        vec![("LevelName", name("Base")), ("GameType", Tag::Int(1))],
    );
    let base = find(&home, "Base").unwrap();
    let copy1 = copy(&base).unwrap();
    assert_eq!(copy1.folder, "Base (1)");
    assert_eq!(copy1.name, "Base (1)");
    assert_eq!(copy1.mode, "Creative");
    assert!(!copy1.path.join(LOCK).exists());
    assert_eq!(
        fs::read(copy1.path.join("region/r.0.0.mca")).unwrap(),
        [7u8; 1000]
    );
    assert_eq!(copy(&base).unwrap().folder, "Base (2)");
    // The original is untouched.
    assert_eq!(find(&home, "Base").unwrap(), base);
    // A name that can't be a folder name is made safe.
    assert_eq!(free_name(&home, "a/b: c?", "", 0), "a_b_ c_");
    // A world whose folder isn't its name: the copy still gets a new name.
    world(&home, "f", vec![("LevelName", name("Named"))]);
    let named = copy(&find(&home, "f").unwrap()).unwrap();
    assert_eq!(
        (named.folder.as_str(), named.name.as_str()),
        ("Named (1)", "Named (1)")
    );
    fs::remove_dir_all(&home).unwrap();
}

/// A corrupt or impossible LastPlayed never panics and never outranks real worlds: zero and
/// negative use the file's mtime, a huge one falls back instead of overflowing SystemTime
/// (upstream horizon #18537).
#[test]
fn impossible_last_played_falls_back_to_the_file_mtime() {
    let changed = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    assert_eq!(last_played(0, changed), changed);
    assert_eq!(last_played(-5, changed), changed);
    assert_eq!(
        last_played(1_700_000_000_000, changed),
        UNIX_EPOCH + Duration::from_millis(1_700_000_000_000)
    );
    assert_eq!(
        last_played(32_503_680_000_000, changed),
        UNIX_EPOCH + Duration::from_millis(32_503_680_000_000)
    );
    assert_eq!(last_played(32_503_680_000_001, changed), changed);
    assert_eq!(last_played(i64::MAX, changed), changed);
}

/// A level.dat bigger than the read cap, even a valid one, is treated as corrupt: the world
/// still lists, named by its folder, sorted by the file's mtime (upstream horizon #20120).
#[test]
fn oversized_level_dat_still_lists_the_world() {
    let home = scratch("oversized");
    // Incompressible filler keeps the gzip past the cap: huge but otherwise valid.
    let mut filler = vec![0u8; 2 * MAX_LEVEL_DAT as usize];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for b in filler.iter_mut() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *b = (state >> 32) as u8;
    }
    let big = world(
        &home,
        "big",
        vec![
            ("LevelName", name("Real name")),
            ("filler", Tag::ByteArray(filler)),
        ],
    );
    let dat = big.join("level.dat");
    assert!(fs::metadata(&dat).unwrap().len() > MAX_LEVEL_DAT);
    let changed = fs::metadata(&dat).unwrap().modified().unwrap();
    let worlds = list(&home);
    assert_eq!(worlds.len(), 1);
    let w = &worlds[0];
    assert_eq!(w.name, "big", "named by its folder, the huge file unread");
    assert_eq!(w.mode, "Survival");
    assert_eq!(w.last_played, changed, "sorted by the file's mtime");
    fs::remove_dir_all(&home).unwrap();
}
