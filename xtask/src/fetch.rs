use crate::config::{self, Config, Library, Lock, Locked};
use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

fn get(url: &str) -> Result<Vec<u8>> {
    let mut response = ureq::get(url).call().with_context(|| url.to_string())?;
    let mut bytes = Vec::new();
    response.body_mut().with_config().limit(512 << 20).reader().read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn hrefs(html: &str) -> Vec<&str> {
    html.split("href=\"").skip(1).filter_map(|part| part.split('"').next()).collect()
}

const REPOSITORIES: [&str; 2] = ["Unified", "Base"];
const ARCHES: [&str; 2] = ["armv7l", "noarch"];

pub fn pin(config: &Config) -> Result<()> {
    let mut lock = Lock::default();
    for version in &config.versions {
        for repository in REPOSITORIES {
            let url = format!("{0}/Tizen-{1}/Tizen-{1}-{2}/", config.base, version, repository);
            let html = String::from_utf8(get(&url)?)?;
            let prefix = format!("tizen-{version}-{}_", repository.to_lowercase());
            let newest = hrefs(&html)
                .into_iter()
                .filter(|name| name.starts_with(&prefix))
                .map(|name| name.trim_end_matches('/'))
                .max()
                .ok_or_else(|| anyhow!("no snapshot of {version} {repository}"))?;
            println!("{version} {repository}: {newest}");
            lock.snapshots.insert(format!("{version}-{}", repository.to_lowercase()), newest.to_string());
        }
    }
    config::save_lock(&mut lock)
}

fn snapshot<'a>(lock: &'a Lock, version: &str, repository: &str) -> Result<&'a str> {
    let key = format!("{version}-{}", repository.to_lowercase());
    lock.snapshots.get(&key).map(String::as_str).ok_or_else(|| anyhow!("{key} is not pinned: run `cargo xtask pin`"))
}

fn packages_url(config: &Config, lock: &Lock, version: &str, repository: &str) -> Result<String> {
    Ok(format!(
        "{0}/Tizen-{1}/Tizen-{1}-{2}/{3}/repos/standard/packages",
        config.base,
        version,
        repository,
        snapshot(lock, version, repository)?
    ))
}

fn listing(config: &Config, lock: &Lock, version: &str, repository: &str, arch: &str) -> Result<String> {
    let path = config::cache().join(format!("index/{}-{arch}.html", snapshot(lock, version, repository)?));
    if let Ok(text) = fs::read_to_string(&path) {
        return Ok(text);
    }
    let url = format!("{}/{arch}/", packages_url(config, lock, version, repository)?);
    let text = String::from_utf8(get(&url)?)?;
    fs::create_dir_all(config::cache().join("index"))?;
    fs::write(&path, &text)?;
    Ok(text)
}

fn evr<'a>(file: &'a str, package: &str, arch: &str) -> Option<&'a str> {
    let evr = file.strip_prefix(package)?.strip_prefix('-')?.strip_suffix(".rpm")?.strip_suffix(arch)?.strip_suffix('.')?;
    evr.starts_with(|c: char| c.is_ascii_digit()).then_some(evr)
}

pub fn find_rpm(config: &Config, lock: &Lock, version: &str, package: &str) -> Result<Option<String>> {
    for repository in REPOSITORIES {
        for arch in ARCHES {
            let html = listing(config, lock, version, repository, arch)?;
            let newest = hrefs(&html)
                .into_iter()
                .filter_map(|file| evr(file, package, arch).map(|evr| (evr, file)))
                .max_by(|a, b| rpm::rpm_evr_compare(a.0, b.0));
            if let Some((_, file)) = newest {
                return Ok(Some(format!("{repository}/{arch}/{file}")));
            }
        }
    }
    Ok(None)
}

/// The folders with the headers of one processor. GStreamer has such a folder only on Tizen 4.0.
pub const LIBRARY_INCLUDES: [&str; 2] = ["usr/lib/glib-2.0/include", "usr/lib/gstreamer-1.0/include"];

pub fn include_dir(version: &str) -> PathBuf {
    config::cache().join("include").join(version)
}

fn payload(rpm_bytes: &[u8]) -> Result<Vec<u8>> {
    let package = rpm::Package::parse(&mut std::io::Cursor::new(rpm_bytes))?;
    let mut out = Vec::new();
    match package.metadata.get_payload_compressor()? {
        rpm::CompressionType::Xz => liblzma::read::XzDecoder::new(&package.content[..]).read_to_end(&mut out)?,
        rpm::CompressionType::Gzip => flate2::read::GzDecoder::new(&package.content[..]).read_to_end(&mut out)?,
        other => bail!("the payload compressor {other} is not supported"),
    };
    Ok(out)
}

/// The headers in `/usr/include` of a package, relative to that folder.
pub fn package_headers(config: &Config, lock: &Lock, version: &str, locked: &Locked) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in crate::cpio::parse(&payload(&rpm_bytes(config, lock, version, locked)?)?)? {
        if let Some(header) = entry.name.trim_start_matches('.').strip_prefix("/usr/include/")
            && header.ends_with(".h")
            && (entry.is_regular() || entry.is_symlink())
        {
            out.push(header.to_string());
        }
    }
    Ok(out)
}

/// The version of the rules of `extract`. Change it with the rules, so that `fetch` extracts each package again.
const RULES: u32 = 1;

fn marker_text(sha256: &str) -> String {
    format!("rules {RULES} {sha256}")
}

/// A marker of an older version of the rules means that the headers of the version can have files that the rules now skip.
fn stale(markers: &Path) -> Result<bool> {
    let Ok(read) = fs::read_dir(markers) else { return Ok(false) };
    for entry in read {
        if !fs::read_to_string(entry?.path())?.starts_with(&format!("rules {RULES} ")) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn extract(rpm_bytes: &[u8], include: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in crate::cpio::parse(&payload(rpm_bytes)?)? {
        let path = entry.name.trim_start_matches('.');
        if !(path.starts_with("/usr/include/") || LIBRARY_INCLUDES.iter().any(|dir| path.starts_with(&format!("/{dir}/")))) {
            continue;
        }
        let target = include.join(path.trim_start_matches('/'));
        let parent = target.parent().ok_or_else(|| anyhow!("{path} has no folder"))?;
        if entry.is_symlink() {
            fs::create_dir_all(parent)?;
            let _ = fs::remove_file(&target);
            std::os::unix::fs::symlink(String::from_utf8(entry.data)?, &target)?;
        } else if entry.is_regular() {
            fs::create_dir_all(parent)?;
            fs::write(target, entry.data)?;
            count += 1;
        }
    }
    Ok(count)
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn rpm_bytes(config: &Config, lock: &Lock, version: &str, locked: &Locked) -> Result<Vec<u8>> {
    let file = locked.path.rsplit('/').next().unwrap_or(&locked.path);
    let cached = config::cache().join("rpm").join(version).join(file);
    let bytes = match fs::read(&cached) {
        Ok(bytes) => bytes,
        Err(_) => {
            let (repository, rest) = locked.path.split_once('/').ok_or_else(|| anyhow!("a wrong path {}", locked.path))?;
            let url = format!("{}/{rest}", packages_url(config, lock, version, repository)?);
            get(&url)
                .context("the pinned snapshot can be gone: run `cargo xtask pin` and `cargo xtask fetch`, then review `cargo xtask diff`")?
        }
    };
    let actual = sha256(&bytes);
    if !locked.sha256.is_empty() && actual != locked.sha256 {
        bail!("{version} {}: the SHA-256 is {actual}, the lock has {}", locked.path, locked.sha256);
    }
    fs::create_dir_all(cached.parent().ok_or_else(|| anyhow!("no rpm folder"))?)?;
    fs::write(&cached, &bytes)?;
    Ok(bytes)
}

fn extracted(markers: &Path) -> Result<BTreeSet<String>> {
    let Ok(read) = fs::read_dir(markers) else { return Ok(BTreeSet::new()) };
    let mut out = BTreeSet::new();
    for entry in read {
        let entry = entry?;
        out.insert(format!("{} {}", entry.file_name().to_string_lossy(), fs::read_to_string(entry.path())?));
    }
    Ok(out)
}

pub fn fetch(config: &Config, lock: &mut Lock, libraries: &[&Library], all: bool) -> Result<()> {
    let wanted: BTreeSet<&String> = libraries.iter().flat_map(|library| &library.packages).collect();
    if wanted.is_empty() {
        bail!("no library selected");
    }
    if all {
        lock.packages.retain(|locked| config.versions.contains(&locked.version) && wanted.contains(&locked.name));
    }
    for version in &config.versions {
        let include = include_dir(version);
        let markers = config::cache().join("extracted").join(version);
        let mut outdated = stale(&markers)?;
        if all {
            let expected: BTreeSet<String> = wanted
                .iter()
                .filter_map(|package| lock.find(version, package))
                .map(|locked| format!("{} {}", locked.name, marker_text(&locked.sha256)))
                .collect();
            let current = extracted(&markers)?;
            if expected.len() == wanted.len() && current == expected {
                continue;
            }
            // A package that the repository does not have for this version has no marker, and needs no new extraction.
            outdated |= !current.is_subset(&expected);
        }
        if outdated {
            for dir in [&include, &markers] {
                if dir.exists() {
                    fs::remove_dir_all(dir)?;
                }
            }
        }
        for package in &wanted {
            let mut locked = match lock.find(version, package) {
                Some(locked) => locked.clone(),
                None => match find_rpm(config, lock, version, package)? {
                    Some(path) => Locked { version: version.clone(), name: package.to_string(), path, sha256: String::new() },
                    None => {
                        println!("{version}: {package} is not in the repository");
                        continue;
                    }
                },
            };
            let marker = markers.join(package);
            if !locked.sha256.is_empty() && fs::read_to_string(&marker).is_ok_and(|text| text == marker_text(&locked.sha256)) {
                continue;
            }
            let bytes = rpm_bytes(config, lock, version, &locked)?;
            let count = extract(&bytes, &include)?;
            println!("{version}: {}, {count} files", locked.path);
            if locked.sha256.is_empty() {
                locked.sha256 = sha256(&bytes);
                lock.packages.push(locked.clone());
            }
            fs::create_dir_all(&markers)?;
            fs::write(marker, marker_text(&locked.sha256))?;
        }
        let usr = include.join("usr/include");
        // The kernel headers package makes `asm` in a script after the install.
        if usr.join("asm-arm").is_dir() && fs::symlink_metadata(usr.join("asm")).is_err() {
            std::os::unix::fs::symlink("asm-arm", usr.join("asm"))?;
        }
        config::save_lock(lock)?;
    }
    Ok(())
}
