//! Reads the sonames of each library from the runtime packages of each version, and compares them with `soname` of
//! `xtask/bindgen.toml`. The lock does not hold the runtime packages, so this check needs the network once.

use crate::config::{self, Config, Library, Locked};
use crate::fetch;
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;

fn metadata(config: &Config, lock: &config::Lock, locked: &Locked) -> Result<rpm::PackageMetadata> {
    let bytes = fetch::rpm_bytes(config, lock, &locked.version, locked)?;
    rpm::PackageMetadata::parse(&mut std::io::Cursor::new(bytes)).with_context(|| locked.path.clone())
}

// The devel package requires its runtime packages with its version, and sometimes with its release too.
fn runtime_packages(devel: &rpm::PackageMetadata) -> Result<Vec<String>> {
    let version = devel.get_version()?;
    let evr = format!("{version}-{}", devel.get_release()?);
    let requires = devel.get_requires()?;
    Ok(requires
        .into_iter()
        .filter(|dependency| dependency.version == version || dependency.version == evr)
        .map(|dependency| dependency.name)
        .collect())
}

fn stem(soname: &str) -> &str {
    soname.find(".so").map_or(soname, |end| &soname[..end])
}

fn sonames_of(config: &Config, lock: &config::Lock, version: &str, library: &Library, devel: &str) -> Result<Option<BTreeSet<String>>> {
    let Some(locked) = lock.find(version, devel) else { return Ok(None) };
    let stems: BTreeSet<&str> = library.soname.iter().map(|name| stem(name)).collect();
    // RPM gives each shared library a provide with its soname, and one more for each symbol version.
    let matching = |names: Vec<rpm::Dependency>| -> BTreeSet<String> {
        names
            .into_iter()
            .map(|dependency| dependency.name)
            .filter(|name| name.contains(".so") && !name.contains('(') && stems.contains(stem(name)))
            .collect()
    };
    let mut found = BTreeSet::new();
    for runtime in runtime_packages(&metadata(config, lock, locked)?)? {
        // A requirement can name a virtual package, which no file has.
        let Some(path) = fetch::find_rpm(config, lock, version, &runtime)? else { continue };
        let runtime = Locked { version: version.to_string(), name: runtime, path, sha256: String::new() };
        found.extend(matching(metadata(config, lock, &runtime)?.get_provides()?));
    }
    // Some devel RPMs (including efl-devel) require the shared object
    // directly, without a versioned dependency on the runtime package.
    // In that case verify the provides of the matching base RPM as well.
    if found.is_empty()
        && let Some(base) = devel.strip_suffix("-devel")
        && let Some(path) = fetch::find_rpm(config, lock, version, base)?
    {
        let runtime = Locked { version: version.to_string(), name: base.into(), path, sha256: String::new() };
        found.extend(matching(metadata(config, lock, &runtime)?.get_provides()?));
    }
    Ok(Some(found))
}

pub fn sonames(config: &Config, libraries: &[&Library]) -> Result<()> {
    let lock = config::load_lock()?;
    let mut errors = Vec::new();
    for library in libraries {
        let Some(devel) = &library.devel else { continue };
        let mut runs: Vec<(String, String, BTreeSet<String>)> = Vec::new();
        for version in &config.versions {
            let Some(names) = sonames_of(config, &lock, version, library, devel)? else { continue };
            match runs.last_mut() {
                Some(run) if run.2 == names => run.1 = version.clone(),
                _ => runs.push((version.clone(), version.clone(), names)),
            }
        }
        let text: Vec<String> = runs
            .iter()
            .map(|(from, to, names)| {
                let range = if from == to { from.clone() } else { format!("{from}-{to}") };
                let names = if names.is_empty() { "none".to_string() } else { names.iter().cloned().collect::<Vec<_>>().join(" ") };
                format!("{range} {names}")
            })
            .collect();
        println!("{}: {}", library.name, text.join(" | "));
        let found: BTreeSet<&String> = runs.iter().flat_map(|run| &run.2).collect();
        let missing: Vec<&str> = found.iter().filter(|name| !library.soname.contains(name)).map(|name| name.as_str()).collect();
        if !missing.is_empty() {
            errors.push(format!("{}: `soname` does not list {}", library.name, missing.join(", ")));
        }
        if runs.iter().any(|run| run.2.is_empty()) {
            errors.push(format!("{}: a runtime package provides no soname of `soname`", library.name));
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    Ok(())
}
