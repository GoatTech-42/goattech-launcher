use super::*;
use crate::backend::Links;
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "horizon-launcher-servers-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn s(v: &str) -> Tag {
    Tag::String(v.into())
}

/// A real 1x1 PNG, as a server picture the game saved.
const TINY_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 231, 224, 252, 15, 0, 1,
    74, 1, 24, 147, 205, 55, 152, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// A servers.dat as the game writes it: one shown server with a picture and the fields the
/// launcher doesn't use, then one joined through Direct Connection.
fn vanilla_file(home: &Path) -> Vec<u8> {
    let icon = base64::engine::general_purpose::STANDARD.encode(TINY_PNG);
    let root = NamedTag {
        name: "".into(),
        tag: Tag::compound([(
            "servers",
            Tag::List(vec![
                Tag::compound([
                    ("name", s("Friends")),
                    ("ip", s("friends.example:25570")),
                    ("icon", s(&icon)),
                    ("acceptTextures", Tag::Byte(1)),
                    ("acceptedCodeOfConduct", Tag::Int(-12345)),
                    ("hidden", Tag::Byte(0)),
                ]),
                Tag::compound([
                    ("name", s("Minecraft Server")),
                    ("ip", s("direct.example")),
                    ("hidden", Tag::Byte(1)),
                ]),
            ]),
        )]),
    };
    let bytes = nbt::write_named(&root, Limits::default()).unwrap();
    fs::write(home.join(FILE), &bytes).unwrap();
    bytes
}

fn entries(home: &Path) -> Vec<Tag> {
    let bytes = fs::read(home.join(FILE)).unwrap();
    match nbt::read_named(&bytes, Limits::default())
        .unwrap()
        .0
        .tag
        .get("servers")
    {
        Some(Tag::List(list)) => list.clone(),
        other => panic!("no servers list: {other:?}"),
    }
}

#[test]
fn reads_the_shown_servers_with_their_pictures() {
    let home = scratch("reads");
    vanilla_file(home.as_path());
    let list = List::load(home.as_path());
    assert_eq!(
        list.servers(),
        vec![Server {
            name: "Friends".into(),
            ip: "friends.example:25570".into(),
            icon: Some(fit1x1()),
        }]
    );
    // No file, or one that isn't NBT: an empty list, as in the game.
    assert!(List::load(&home.as_path().join("none"))
        .servers()
        .is_empty());
    fs::write(home.as_path().join(FILE), b"not nbt").unwrap();
    assert!(List::load(home.as_path()).servers().is_empty());
}

/// A `hidden` flag another tool wrote as a float or double hides as the game reads it (the low
/// byte of its floor): neither the Multiplayer screen nor an export lists the entry.
#[test]
fn a_floating_point_hidden_flag_hides_on_the_screen_and_in_an_export() {
    let home = scratch("float-hidden");
    for hidden in [Tag::Float(1.0f32.to_bits()), Tag::Double(1.0f64.to_bits())] {
        let root = NamedTag {
            name: "".into(),
            tag: Tag::compound([(
                "servers",
                Tag::List(vec![
                    Tag::compound([("name", s("Shown")), ("ip", s("shown.example"))]),
                    Tag::compound([
                        ("name", s("Hidden")),
                        ("ip", s("hidden.example")),
                        ("hidden", hidden),
                    ]),
                ]),
            )]),
        };
        let bytes = nbt::write_named(&root, Limits::default()).unwrap();
        fs::write(home.join(FILE), &bytes).unwrap();
        let list = List::load(&home);
        assert_eq!(
            list.servers()
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            ["Shown"],
            "the Multiplayer screen hides it"
        );
        assert_eq!(
            entries_of(&list.shown_file().unwrap()).len(),
            1,
            "an export hides the same entry"
        );
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn adding_and_removing_keeps_every_other_field_and_the_hidden_servers() {
    let home = scratch("keeps");
    let original = vanilla_file(home.as_path());
    let before = entries(home.as_path());

    let mut list = List::load(home.as_path());
    list.add("  Hub ", " hub.example ").unwrap();
    assert!(list.add("x", "  ").is_err());
    list.save(home.as_path()).unwrap();
    // The game's own backup of what was there.
    assert_eq!(
        fs::read(home.as_path().join("servers.dat_old")).unwrap(),
        original
    );
    assert!(!home.as_path().join("servers.dat_new").exists());

    let after = entries(home.as_path());
    assert_eq!(after.len(), 3);
    assert_eq!(
        after[0], before[0],
        "the first server is written back untouched"
    );
    assert_eq!(
        after[1],
        Tag::compound([
            ("name", s("Hub")),
            ("ip", s("hub.example")),
            ("hidden", Tag::Byte(0)),
        ]),
        "a new server goes after the shown ones, before the hidden ones"
    );
    assert_eq!(after[2], before[1], "the hidden server stays");

    let mut list = List::load(home.as_path());
    let (i, found) = find(&list, "friends").unwrap();
    assert_eq!((i, found.ip.as_str()), (0, "friends.example:25570"));
    assert_eq!(find(&list, "2").unwrap().1.name, "Hub");
    assert_eq!(find(&list, "HUB.example").unwrap().0, 1);
    assert!(find(&list, "3").is_err(), "the hidden one can't be named");
    assert_eq!(list.remove(0).unwrap().name, "Friends");
    assert!(list.remove(5).is_err());
    list.save(home.as_path()).unwrap();
    assert_eq!(
        entries(home.as_path()),
        vec![after[1].clone(), before[1].clone()]
    );
}

#[test]
fn a_server_without_a_name_gets_the_games_default() {
    let home = scratch("default");
    let mut list = List::load(home.as_path());
    list.add("", "play.example").unwrap();
    list.save(home.as_path()).unwrap();
    assert!(!home.as_path().join("servers.dat_old").exists());
    assert_eq!(
        List::load(home.as_path()).servers()[0].name,
        "Minecraft Server"
    );
}

/// The official server at its built-in addresses: the default links carry none since the
/// launcher stopped offering one, so the tests name it themselves.
fn add_official_default(home: &Path) -> Result<(), String> {
    let previous: Vec<String> = OFFICIAL_PREVIOUS.iter().map(|a| a.to_string()).collect();
    add_official(home, OFFICIAL_ADDRESS, &previous)
}

fn ips(home: &Path) -> Vec<String> {
    List::load(home)
        .servers()
        .into_iter()
        .map(|s| s.ip)
        .collect()
}

fn shown(home: &Path) -> Vec<(String, String)> {
    List::load(home)
        .servers()
        .into_iter()
        .map(|s| (s.name, s.ip))
        .collect()
}

#[test]
fn the_official_server_is_put_on_top_once() {
    let (name, address) = (OFFICIAL_NAME, OFFICIAL_ADDRESS);
    // A fresh list: just the official server.
    let home = scratch("official-fresh");
    add_official_default(&home).unwrap();
    assert_eq!(shown(&home), [(name.into(), address.into())]);
    assert_eq!(
        fs::read_to_string(home.join(OFFICIAL_MARKER)).unwrap(),
        format!("{address}\n")
    );
    // An existing list: on top of the shown ones, every entry and field kept.
    let home = scratch("official-existing");
    let before = entries_of(&vanilla_file(&home));
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), [address, "friends.example:25570"]);
    assert_eq!(
        entries(&home)[1..],
        before[..],
        "the player's entries stay as they were"
    );
    // Once only.
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), [address, "friends.example:25570"]);
    // Removed by the player: never back.
    let mut list = List::load(&home);
    list.remove(0).unwrap();
    list.save(&home).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), ["friends.example:25570"]);
    // Already there under the player's own name and spelling: not duplicated.
    let home = scratch("official-present");
    let mut list = List::load(&home);
    list.add("SMP", "Play.PlayHorizon.dev:25565").unwrap();
    list.save(&home).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), ["Play.PlayHorizon.dev:25565"]);
    // A list that can't be read is left alone, and offered again once it can be.
    let home = scratch("official-broken");
    fs::write(home.join(FILE), b"not nbt").unwrap();
    assert!(add_official_default(&home).is_err());
    assert_eq!(fs::read(home.join(FILE)).unwrap(), b"not nbt");
    assert!(!home.join(OFFICIAL_MARKER).exists());
    // No official server in links.json: nothing offered, nothing written.
    let home = scratch("official-none");
    add_official(&home, " ", &["horizon.bunchy7s.dev".into()]).unwrap();
    assert!(!home.join(FILE).exists());
    assert!(!home.join(OFFICIAL_MARKER).exists());
}

/// A list offered the official server at its old address, as launchers and games before the move
/// left it: the marker names the old address.
fn offered_at(home: &Path, servers: &[(&str, &str)], marker: &str) {
    let mut list = List::load(home);
    for (name, ip) in servers {
        list.add(name, ip).unwrap();
    }
    list.save(home).unwrap();
    fs::write(home.join(OFFICIAL_MARKER), format!("{marker}\n")).unwrap();
}

#[test]
fn a_moved_official_server_moves_the_players_entry_once() {
    let new = OFFICIAL_ADDRESS;
    // Under the player's own name, in any spelling of the old address: the address moves, the
    // name, the picture and the place stay.
    let home = scratch("moved");
    offered_at(
        &home,
        &[
            ("Friends", "friends.example"),
            ("Our SMP", "Horizon.Bunchy7s.DEV:25565"),
        ],
        "horizon.bunchy7s.dev",
    );
    let mut list = List::load(&home);
    list.entries[1].insert(key("icon"), s("AAAA"));
    list.save(&home).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(
        shown(&home),
        [
            ("Friends".into(), "friends.example".into()),
            ("Our SMP".into(), new.into())
        ]
    );
    assert_eq!(text(&List::load(&home).entries[1], "icon"), "AAAA");
    assert_eq!(
        fs::read_to_string(home.join(OFFICIAL_MARKER)).unwrap(),
        format!("{new}\n")
    );
    // Once: nothing changes on the next look, not even the file.
    let file = fs::read(home.join(FILE)).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(fs::read(home.join(FILE)).unwrap(), file);
    // An old address the player adds back after the move is theirs.
    let mut list = List::load(&home);
    list.add("Old", "horizon.bunchy7s.dev").unwrap();
    list.save(&home).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home)[2], "horizon.bunchy7s.dev");

    // The new address already in the list: the old entry goes instead of making a second one.
    let home = scratch("moved-present");
    offered_at(
        &home,
        &[
            ("Old", "horizon.bunchy7s.dev"),
            ("New", "play.playhorizon.dev"),
        ],
        "horizon.bunchy7s.dev",
    );
    add_official_default(&home).unwrap();
    assert_eq!(shown(&home), [("New".into(), new.into())]);
    // Two entries for the old address: one is kept, moved.
    let home = scratch("moved-twice");
    offered_at(
        &home,
        &[
            ("A", "horizon.bunchy7s.dev"),
            ("B", "horizon.bunchy7s.dev:25565"),
        ],
        "horizon.bunchy7s.dev",
    );
    add_official_default(&home).unwrap();
    assert_eq!(shown(&home), [("A".into(), new.into())]);

    // Removed by the player before the move: not offered again.
    let home = scratch("moved-removed");
    offered_at(
        &home,
        &[("Friends", "friends.example")],
        "horizon.bunchy7s.dev",
    );
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), ["friends.example"]);
    // Another port is another server: left alone.
    let home = scratch("moved-port");
    offered_at(
        &home,
        &[("Test", "horizon.bunchy7s.dev:25570")],
        "horizon.bunchy7s.dev",
    );
    add_official_default(&home).unwrap();
    assert_eq!(ips(&home), ["horizon.bunchy7s.dev:25570"]);
    // A list that was never offered it but has the old address: moved, nothing added.
    let home = scratch("moved-unoffered");
    let mut list = List::load(&home);
    list.add("SMP", "horizon.bunchy7s.dev").unwrap();
    list.save(&home).unwrap();
    add_official_default(&home).unwrap();
    assert_eq!(shown(&home), [("SMP".into(), new.into())]);
}

#[test]
fn the_official_address_comes_from_links_json() {
    // The defaults: no official server (ad-free), the old host kept for past moves.
    let defaults = Links::default();
    assert_eq!(defaults.official_server, "");
    assert_eq!(defaults.official_server_previous, ["horizon.bunchy7s.dev"]);
    // The file on main says the same.
    let file = Links::parse(include_str!("../../links.json"));
    assert_eq!(file, defaults);
    // A later move is a links.json edit: the list follows it, from either earlier address.
    let links = Links::parse(
        r#"{"official_server": " next.example ",
            "official_server_previous": ["play.playhorizon.dev", "horizon.bunchy7s.dev", ""]}"#,
    );
    assert_eq!(links.official_server, "next.example");
    assert_eq!(
        links.official_server_previous,
        ["play.playhorizon.dev", "horizon.bunchy7s.dev"]
    );
    let home = scratch("links-move");
    offered_at(
        &home,
        &[
            ("SMP", "play.playhorizon.dev"),
            ("Old", "horizon.bunchy7s.dev"),
        ],
        "play.playhorizon.dev",
    );
    add_official(
        &home,
        &links.official_server,
        &links.official_server_previous,
    )
    .unwrap();
    assert_eq!(shown(&home), [("SMP".into(), "next.example".into())]);
    // A fresh list gets the address links.json gives.
    let home = scratch("links-fresh");
    add_official(
        &home,
        &links.official_server,
        &links.official_server_previous,
    )
    .unwrap();
    assert_eq!(
        shown(&home),
        [(OFFICIAL_NAME.into(), "next.example".into())]
    );
    // A previous list that is not a list of addresses keeps the built-in one.
    for bad in [
        r#"{"official_server_previous": "x"}"#,
        r#"{"official_server_previous": [1]}"#,
    ] {
        assert_eq!(
            Links::parse(bad).official_server_previous,
            defaults.official_server_previous
        );
    }
    // Empty: no official server.
    assert_eq!(
        Links::parse(r#"{"official_server": ""}"#).official_server,
        ""
    );
}

fn entries_of(bytes: &[u8]) -> Vec<Tag> {
    match nbt::read_named(bytes, Limits::default())
        .unwrap()
        .0
        .tag
        .get("servers")
    {
        Some(Tag::List(list)) => list.clone(),
        other => panic!("no servers list: {other:?}"),
    }
}

#[test]
fn a_save_that_fails_says_so_and_leaves_the_players_list_as_it_was() {
    let home = scratch("save-fails");
    let original = vanilla_file(home.as_path());
    let mut list = List::load(home.as_path());
    list.add("Hub", "hub.example").unwrap();
    let file = home.join("servers.dat");

    // Something in the way of the new file, then of the backup: each step's failure is an
    // error that says the list was not saved, and the list on disk is the bytes it was.
    for blocker in ["servers.dat_new", "servers.dat_old"] {
        let path = home.join(blocker);
        fs::create_dir(&path).unwrap();
        let e = list.save(home.as_path()).unwrap_err();
        assert!(
            e.starts_with("Could not save the server list"),
            "{blocker}: {e}"
        );
        assert_eq!(fs::read(&file).unwrap(), original, "{blocker}");
        assert_eq!(entries(home.as_path()).len(), 2, "{blocker}");
        // Out of the way, the same list saves, and no half-written servers.dat_new is left (the
        // servers.dat_old backup may stay, as the game keeps it).
        fs::remove_dir(&path).unwrap();
        list.save(home.as_path()).unwrap();
        assert_eq!(entries(home.as_path()).len(), 3, "{blocker}");
        assert!(!home.join("servers.dat_new").exists(), "{blocker}");
        // Back to the first list for the next blocker.
        fs::write(&file, &original).unwrap();
        let _ = fs::remove_file(home.join("servers.dat_old"));
    }

    // A home that is a file cannot be made into a folder: an error, not a panic.
    let blocked = home.join("not-a-folder");
    fs::write(&blocked, b"x").unwrap();
    let e = list.save(&blocked).unwrap_err();
    assert!(e.starts_with("Could not save the server list"), "{e}");
    assert_eq!(fs::read(&blocked).unwrap(), b"x");
}

#[test]
fn editing_refuses_an_unreadable_list_without_replacing_it_or_its_backup() {
    let home = scratch("edit-unreadable");
    let current = home.join(FILE);
    let backup = home.join("servers.dat_old");
    fs::write(&current, b"not nbt").unwrap();
    fs::write(&backup, b"previous list").unwrap();
    let add = || -> Result<(), String> {
        let mut list = List::load_for_edit(&home)?;
        list.add("New", "new.example")?;
        list.save(&home)
    };
    let error = add().unwrap_err();
    assert!(error.contains("can't be read"), "{error}");
    assert_eq!(fs::read(&current).unwrap(), b"not nbt");
    assert_eq!(fs::read(&backup).unwrap(), b"previous list");
    assert!(!home.join("servers.dat_new").exists());

    fs::remove_file(&current).unwrap();
    fs::create_dir(&current).unwrap();
    assert!(add().is_err(), "an unreadable path is not an empty list");
    assert!(current.is_dir());
    assert_eq!(fs::read(&backup).unwrap(), b"previous list");
    assert!(!home.join("servers.dat_new").exists());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn editing_a_readable_or_missing_list_keeps_existing_servers() {
    let home = scratch("edit-readable");
    let mut list = List::load_for_edit(&home).unwrap();
    list.add("First", "first.example").unwrap();
    list.save(&home).unwrap();
    let mut list = List::load_for_edit(&home).unwrap();
    list.add("Second", "second.example").unwrap();
    list.save(&home).unwrap();
    let ips: Vec<_> = List::load(&home)
        .servers()
        .into_iter()
        .map(|s| s.ip)
        .collect();
    assert_eq!(ips, ["first.example", "second.example"]);
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn editing_rejects_a_servers_tag_that_is_not_a_list() {
    let home = scratch("edit-wrong-tag");
    let current = home.join(FILE);
    let backup = home.join("servers.dat_old");
    fs::write(&backup, b"previous list").unwrap();
    for servers in [Tag::Int(7), s("not a list"), Tag::Compound(Compound::new())] {
        let root = NamedTag {
            name: "".into(),
            tag: Tag::compound([("servers", servers)]),
        };
        let bytes = nbt::write_named(&root, Limits::default()).unwrap();
        fs::write(&current, &bytes).unwrap();
        let add = || -> Result<(), String> {
            let mut list = List::load_for_edit(&home)?;
            list.add("New", "new.example")?;
            list.save(&home)
        };
        assert!(add().is_err(), "a wrong tag type must not be saved over");
        assert_eq!(fs::read(&current).unwrap(), bytes);
        assert_eq!(fs::read(&backup).unwrap(), b"previous list");
        assert!(!home.join("servers.dat_new").exists());
        assert!(
            List::load(&home).servers().is_empty(),
            "display stays forgiving"
        );
    }
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn editing_rejects_a_root_tag_that_is_not_a_compound() {
    let home = scratch("edit-wrong-root");
    let current = home.join(FILE);
    let backup = home.join("servers.dat_old");
    fs::write(&backup, b"previous list").unwrap();
    for tag in [Tag::Int(7), s("not a compound"), Tag::List(Vec::new())] {
        let root = NamedTag {
            name: "".into(),
            tag,
        };
        let bytes = nbt::write_named(&root, Limits::default()).unwrap();
        fs::write(&current, &bytes).unwrap();
        let add = || -> Result<(), String> {
            let mut list = List::load_for_edit(&home)?;
            list.add("New", "new.example")?;
            list.save(&home)
        };
        assert!(add().is_err(), "a wrong root type must not be saved over");
        assert_eq!(fs::read(&current).unwrap(), bytes);
        assert_eq!(fs::read(&backup).unwrap(), b"previous list");
        assert!(!home.join("servers.dat_new").exists());
        assert!(List::load(&home).servers().is_empty());
    }
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn editing_rejects_a_servers_list_with_non_compound_entries() {
    let home = scratch("edit-wrong-entry");
    let current = home.join(FILE);
    let backup = home.join("servers.dat_old");
    fs::write(&backup, b"previous list").unwrap();
    for item in [Tag::Int(7), s("not a server"), Tag::List(Vec::new())] {
        let root = NamedTag {
            name: "".into(),
            tag: Tag::compound([("servers", Tag::List(vec![item]))]),
        };
        let bytes = nbt::write_named(&root, Limits::default()).unwrap();
        fs::write(&current, &bytes).unwrap();
        let add = || -> Result<(), String> {
            let mut list = List::load_for_edit(&home)?;
            list.add("New", "new.example")?;
            list.save(&home)
        };
        assert!(
            add().is_err(),
            "invalid entries must not be silently dropped"
        );
        assert_eq!(fs::read(&current).unwrap(), bytes);
        assert_eq!(fs::read(&backup).unwrap(), b"previous list");
        assert!(!home.join("servers.dat_new").exists());
        assert!(List::load(&home).servers().is_empty());
    }
    let root = NamedTag {
        name: "".into(),
        tag: Tag::compound([("servers", Tag::List(Vec::new()))]),
    };
    fs::write(
        &current,
        nbt::write_named(&root, Limits::default()).unwrap(),
    )
    .unwrap();
    let mut list = List::load_for_edit(&home).unwrap();
    list.add("New", "new.example").unwrap();
    list.save(&home).unwrap();
    assert_eq!(List::load(&home).servers()[0].ip, "new.example");
    fs::remove_dir_all(home).unwrap();
}

/// A servers.dat past the read cap can't be read: the screen shows the list empty and an
/// edit refuses to replace it, as for a file that can't be read (upstream horizon #20120).
#[test]
fn oversized_servers_dat_is_neither_shown_nor_replaced() {
    let home = scratch("oversized");
    let root = NamedTag {
        name: "".into(),
        tag: Tag::compound([(
            "servers",
            Tag::List(vec![Tag::compound([
                ("name", s("Friends")),
                ("ip", s("friends.example:25570")),
                ("icon", s("aGk=")),
                ("filler", Tag::ByteArray(vec![0u8; 4_500_000])),
            ])]),
        )]),
    };
    let bytes = nbt::write_named(&root, Limits::default()).unwrap();
    assert!(bytes.len() as u64 > MAX_SERVERS);
    fs::write(home.join(FILE), &bytes).unwrap();
    assert!(List::load(&home).servers().is_empty());
    assert!(List::load_for_edit(&home).is_err());
    fs::remove_dir_all(&home).unwrap();
}

/// A directory where servers.dat should be is a list that can't be read: shown empty, never
/// replaced by an edit (upstream horizon #20120).
#[test]
fn a_directory_where_the_list_should_be_is_unreadable() {
    let home = scratch("dir-list");
    fs::create_dir(home.join(FILE)).unwrap();
    assert!(List::load(&home).servers().is_empty());
    assert!(List::load_for_edit(&home).is_err());
    assert!(home.join(FILE).is_dir(), "left as it was");
    fs::remove_dir_all(&home).unwrap();
}

/// A picture bigger than the box comes out at the box's size, checked by decoding the result:
/// the expected size is the game's own geometry, not fit_png's word for its output (upstream
/// horizon #20354).
#[test]
fn a_big_server_picture_comes_out_at_the_box_size() {
    let home = scratch("big-icon");
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(400, 200, image::Rgba([9, 8, 7, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let icon = base64::engine::general_purpose::STANDARD.encode(&png);
    let root = NamedTag {
        name: "".into(),
        tag: Tag::compound([(
            "servers",
            Tag::List(vec![Tag::compound([
                ("name", s("Big")),
                ("ip", s("big.example")),
                ("icon", s(&icon)),
            ])]),
        )]),
    };
    fs::write(
        home.join(FILE),
        nbt::write_named(&root, Limits::default()).unwrap(),
    )
    .unwrap();
    let list = List::load(&home).servers();
    assert_eq!(list.len(), 1);
    let bytes = list[0].icon.as_ref().expect("a real picture is kept");
    let decoded = image::load_from_memory(bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (128, 64));
    fs::remove_dir_all(&home).unwrap();
}

/// The bytes the bounded 1x1 fixture picture comes out as.
fn fit1x1() -> Vec<u8> {
    crate::browser::images::fit_png(TINY_PNG.to_vec(), 128, 4096, 64 << 20).unwrap()
}

/// A picture that isn't a picture doesn't draw; the server still lists (upstream horizon
/// #20354).
#[test]
fn a_server_picture_is_bounded() {
    let home = scratch("bad-icon");
    let root = NamedTag {
        name: "".into(),
        tag: Tag::compound([(
            "servers",
            Tag::List(vec![Tag::compound([
                ("name", s("A")),
                ("ip", s("a.example")),
                ("icon", s("AAAA")),
            ])]),
        )]),
    };
    fs::write(
        home.join(FILE),
        nbt::write_named(&root, Limits::default()).unwrap(),
    )
    .unwrap();
    let list = List::load(&home).servers();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].icon, None, "garbage bytes are not a picture");
    fs::remove_dir_all(&home).unwrap();
}
