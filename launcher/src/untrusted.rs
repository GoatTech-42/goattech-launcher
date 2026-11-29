//! Reads of files inside an instance's game folder: the instance owns them, so they can be
//! missing, huge or corrupt (upstream horizon #20120). Every read is capped and all-or-nothing:
//! past the cap the file is treated as unreadable, never silently truncated into something
//! that parses differently. The cap is hard: the read itself stops one byte past it.
use std::fs;
use std::io::Read;
use std::path::Path;

/// Why a capped read gave nothing.
#[derive(Debug)]
pub(crate) enum CappedRead {
    /// The file is not there.
    NotFound,
    /// Bigger than the cap.
    TooBig,
    /// Not UTF-8 (text reads).
    NotUtf8,
    /// The OS said no; kept for the caller's message.
    Io(std::io::Error),
}

/// The file at `path`, all of it, unless it is bigger than `cap` bytes: then TooBig, as a
/// corrupt or hostile file is to its reader the same as one that is not there.
pub(crate) fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>, CappedRead> {
    let mut bytes = Vec::new();
    let taken = match fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(CappedRead::NotFound),
        Err(e) => return Err(CappedRead::Io(e)),
        Ok(file) => file
            .take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(CappedRead::Io)?,
    };
    if taken as u64 > cap {
        return Err(CappedRead::TooBig);
    }
    Ok(bytes)
}

/// The UTF-8 text file at `path`, capped as `read_capped`.
pub(crate) fn read_string_capped(path: &Path, cap: u64) -> Result<String, CappedRead> {
    String::from_utf8(read_capped(path, cap)?).map_err(|_| CappedRead::NotUtf8)
}

/// A network body held in memory (version files, Mojang's Java index and manifests, asset
/// indexes): hundreds of kilobytes in practice. Bodies at or over this are streamed to disk
/// instead (`sources::stream_to`), so a hostile or broken answer never grows memory without
/// bound; a metadata body past the cap is refused, never truncated into something that parses
/// differently.
pub(crate) const MAX_BODY: u64 = 8 << 20;

/// A network body's reader, capped as `read_capped`: TooBig one byte past the cap.
pub(crate) fn read_body_capped(reader: impl Read, cap: u64) -> Result<Vec<u8>, CappedRead> {
    let mut bytes = Vec::new();
    let taken = reader
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(CappedRead::Io)?;
    if taken as u64 > cap {
        return Err(CappedRead::TooBig);
    }
    Ok(bytes)
}

/// Version files and asset indexes the launch path parses: Mojang's are 45 KB and ~600 KB
/// today, modded profiles well under. Past this a "version file" is not one.
pub(crate) const MAX_VERSION_FILE: u64 = 4 << 20;

/// Settings files (options.txt, horizon-graphics.txt): kilobytes of `key:value` lines in
/// practice; past 1 MiB the file is not settings and is treated as unreadable (upstream
/// horizon #20120).
pub(crate) const MAX_SETTINGS: u64 = 1 << 20;

/// A settings file as text. A file that is not there yet is empty; one that is there but
/// cannot be read (not UTF-8, past the read cap, a permission error) is an error, because
/// the change that follows rewrites the whole file and would replace what it could not
/// read with one line.
pub(crate) fn read_settings_file(path: &Path) -> Result<String, String> {
    match read_string_capped(path, MAX_SETTINGS) {
        Ok(text) => Ok(text),
        Err(CappedRead::NotFound) => Ok(String::new()),
        Err(CappedRead::TooBig) => Err(format!(
            "{}: past the settings read cap; nothing was changed",
            path.display()
        )),
        Err(CappedRead::NotUtf8) => Err(format!(
            "{}: stream did not contain valid UTF-8; nothing was changed",
            path.display()
        )),
        Err(CappedRead::Io(e)) => Err(format!("{}: {e}; nothing was changed", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "horizon-launcher-untrusted-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn reads_all_or_nothing_up_to_the_cap() {
        let home = scratch("cap");
        let file = home.join("f");
        assert!(
            matches!(read_capped(&file, 8), Err(CappedRead::NotFound)),
            "missing"
        );
        fs::write(&file, b"abc").unwrap();
        assert_eq!(
            read_capped(&file, 8).ok().as_deref(),
            Some(&b"abc"[..]),
            "under"
        );
        fs::write(&file, b"12345678").unwrap();
        assert_eq!(
            read_capped(&file, 8).ok().as_deref(),
            Some(&b"12345678"[..]),
            "at the cap"
        );
        fs::write(&file, b"123456789").unwrap();
        assert!(
            matches!(read_capped(&file, 8), Err(CappedRead::TooBig)),
            "one past the cap"
        );
        fs::create_dir(home.join("d")).unwrap();
        assert!(
            matches!(read_capped(&home.join("d"), 8), Err(CappedRead::Io(_))),
            "a directory is not a missing file"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    /// A network body at the cap reads; one byte past it is refused, never truncated.
    #[test]
    fn a_body_at_the_cap_reads_and_one_past_it_is_refused() {
        let at = vec![7u8; 64];
        assert_eq!(read_body_capped(at.as_slice(), 64).unwrap(), at);
        let past = vec![7u8; 65];
        assert!(matches!(
            read_body_capped(past.as_slice(), 64),
            Err(CappedRead::TooBig)
        ));
    }

    #[test]
    fn text_reads_are_capped_and_utf8() {
        let home = scratch("text");
        let file = home.join("f");
        fs::write(&file, "preset:custom\n").unwrap();
        assert_eq!(
            read_string_capped(&file, 64).ok().as_deref(),
            Some("preset:custom\n")
        );
        fs::write(&file, [0xff, 0xfe]).unwrap();
        assert!(
            matches!(read_string_capped(&file, 64), Err(CappedRead::NotUtf8)),
            "not UTF-8"
        );
        fs::write(&file, vec![b'x'; 65]).unwrap();
        assert!(
            matches!(read_string_capped(&file, 64), Err(CappedRead::TooBig)),
            "past the cap"
        );
        fs::remove_dir_all(&home).unwrap();
    }
}
