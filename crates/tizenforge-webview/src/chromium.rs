use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The Chromium of the web engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chromium {
    pub major: u32,
    /// For example `94.0.4606.81`. The last three numbers are 0 if the files of the engine do not have them.
    pub version: String,
}

/// The major version of Chromium in the web engine, from a small file. Tizen 5.0 and older do not have the file.
pub fn chromium_major() -> Option<u32> {
    major_in(Path::new("/"))
}

/// The version of Chromium in the web engine. It does not start the engine. It reads the library of the engine, which can
/// have more than 40 MB, so keep the result.
pub fn chromium() -> Option<Chromium> {
    chromium_in(Path::new("/"))
}

/// The file has `69.0.3497.106` in Tizen 5.5, and `1.1.76` for Chromium 76 from Tizen 6.0.
fn major_in(root: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(root.join("usr/share/chromium-efl/version")).ok()?;
    let text = text.trim();
    text.strip_prefix("1.1.").unwrap_or(text).split('.').next()?.parse().ok()
}

fn chromium_in(root: &Path) -> Option<Chromium> {
    let major = major_in(root);
    // From Tizen 5.5, libchromium-ewk.so only opens libchromium-impl.so.
    let version = ["usr/share/chromium-efl/lib/libchromium-impl.so", "usr/lib/libchromium-ewk.so"]
        .iter()
        .find_map(|path| find_version(File::open(root.join(path)).ok()?, major));
    match (version, major) {
        (Some(version), _) => Some(Chromium { major: version.split('.').next()?.parse().ok()?, version }),
        (None, Some(major)) => Some(Chromium { major, version: format!("{major}.0.0.0") }),
        (None, None) => None,
    }
}

/// Finds the version of the user agent, `Chrome/94.0.4606.81`. An engine that puts this text together at run time has only
/// the version, and an engine can also have versions of other components.
fn find_version(mut library: impl Read, major: Option<u32>) -> Option<String> {
    // Longer than the text with the characters before and after it.
    const OVERLAP: usize = 64;
    let mut buffer = vec![0; 1 << 20];
    let mut kept = 0;
    let mut first = None;
    loop {
        let read = library.read(&mut buffer[kept..]).ok()?;
        let bytes = &buffer[..kept + read];
        for dot in bytes.windows(3).enumerate().filter_map(|(at, window)| (window == b".0.").then_some(at)) {
            let Some((start, version)) = version_at(bytes, dot) else { continue };
            if bytes[..start].ends_with(b"Chrome/") {
                return Some(version.to_owned());
            }
            let known = major.is_none_or(|major| version.split('.').next() == Some(&major.to_string()));
            if first.is_none() && known {
                first = Some(version.to_owned());
            }
        }
        if read == 0 {
            return first;
        }
        let end = kept + read;
        kept = end.min(OVERLAP);
        buffer.copy_within(end - kept..end, 0);
    }
}

/// The version `<major>.0.<build>.<patch>` with its first `.` at `dot`, if a zero byte or a space follows it.
fn version_at(bytes: &[u8], dot: usize) -> Option<(usize, &str)> {
    let digits = |bytes: &[u8]| bytes.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let major = bytes[..dot].iter().rev().take_while(|byte| byte.is_ascii_digit()).count();
    let build = dot + 3;
    let patch = build + digits(&bytes[build..]) + 1;
    let end = patch + digits(bytes.get(patch..)?);
    let start = dot - major;
    let shape = (2..=3).contains(&major) && patch - build == 5 && bytes[patch - 1] == b'.' && (1..=3).contains(&(end - patch));
    let alone = matches!(bytes.get(end), Some(0 | b' ')) && (start == 0 || bytes[start - 1] != b'.');
    (shape && alone).then(|| std::str::from_utf8(&bytes[start..end]).ok()).flatten().map(|version| (start, version))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: &str = "usr/share/chromium-efl/version";
    const IMPL: &str = "usr/share/chromium-efl/lib/libchromium-impl.so";
    const EWK: &str = "usr/lib/libchromium-ewk.so";

    fn engine(name: &str, files: &[(&str, &[u8])]) -> (Option<u32>, Option<String>) {
        let root = std::env::temp_dir().join(format!("chromium-{name}-{}", std::process::id()));
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let found = (major_in(&root), chromium_in(&root).map(|chromium| chromium.version));
        let _ = std::fs::remove_dir_all(root);
        found
    }

    #[test]
    fn each_engine_has_its_version() {
        assert_eq!(engine("5.0", &[(EWK, b"\x001.0.2.3\x0063.0.3239.0\0%s\0")]), (None, Some("63.0.3239.0".into())));
        let two: &[u8] = b"\x0069.0.3497.106\0a Chrome/69.0.3497.128 b\0";
        assert_eq!(engine("5.5", &[(VERSION, b"69.0.3497.106\n"), (IMPL, two), (EWK, b"")]), (Some(69), Some("69.0.3497.128".into())));
        let other: &[u8] = b"\x00110.0.5415.0\0Chrome/76.0.3809.146\0";
        assert_eq!(engine("6.0", &[(VERSION, b"1.1.76\n"), (IMPL, other)]), (Some(76), Some("76.0.3809.146".into())));
        assert_eq!(engine("bare", &[(VERSION, b"1.1.76"), (IMPL, b"\x00110.0.5415.0\0")]), (Some(76), Some("76.0.0.0".into())));
        assert_eq!(engine("none", &[]), (None, None));
    }

    #[test]
    fn a_version_over_two_reads_is_found() {
        for before in (1 << 20) - 25..(1 << 20) + 5 {
            let mut library = vec![b'x'; before];
            library.extend_from_slice(b"\0Chrome/76.0.3809.146\0");
            library.resize(2 << 20, 0);
            assert_eq!(find_version(library.as_slice(), None).as_deref(), Some("76.0.3809.146"), "{before}");
        }
    }

    /// The TV mounts the engine from an image file, so `tests/firmware/run` does not have it. `EXPECT_CHROMIUM` is the version that the test must find.
    #[test]
    #[ignore = "needs the TV firmware"]
    fn the_engine_of_the_tv_has_a_version() {
        let chromium = chromium().unwrap();
        println!("{chromium:?}");
        assert!(chromium_major().is_none_or(|major| major == chromium.major));
        if let Ok(expected) = std::env::var("EXPECT_CHROMIUM") {
            assert_eq!(chromium.version, expected);
        }
    }
}
