use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
pub struct Config {
    pub base: String,
    pub versions: Vec<String>,
    #[serde(rename = "library")]
    pub libraries: Vec<Library>,
}

#[derive(Deserialize, Serialize)]
pub struct Library {
    pub name: String,
    pub soname: Vec<String>,
    /// A private library of the TV has no devel package, and only `own` headers declare it.
    #[serde(default)]
    pub devel: Option<String>,
    #[serde(default)]
    pub headers: Vec<String>,
    /// Headers of the devel package that are not public API.
    #[serde(default)]
    pub internal: Vec<String>,
    /// Headers in `xtask/headers` for functions that the library exports and no Tizen header declares.
    #[serde(default)]
    pub own: Vec<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    /// Generate just these declarations and their dependent types for large umbrella headers.
    #[serde(default)]
    pub items: Vec<String>,
    /// Share the complete header package set of another library.
    #[serde(default)]
    pub packages_from: Option<String>,
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub clang_args: Vec<String>,
    #[serde(default)]
    pub block: Vec<String>,
    #[serde(default)]
    pub accepted: Vec<Accepted>,
    #[serde(default)]
    pub packages: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub struct Accepted {
    pub item: String,
    pub forms: Vec<String>,
    pub reason: String,
}

impl Library {
    pub fn allow_patterns(&self) -> Vec<String> {
        let own = self.own.iter().map(|header| format!(".*/xtask/headers/{}", header.replace('.', "\\.")));
        if !self.allow.is_empty() {
            return self.allow.iter().map(|pattern| format!(".*/{pattern}")).chain(own).collect();
        }
        self.tizen_headers().map(|header| format!(".*/{}", header.replace('.', "\\."))).chain(own).collect()
    }

    /// The public and the internal headers, in `usr/include`.
    pub fn tizen_headers(&self) -> impl Iterator<Item = &String> {
        self.headers.iter().chain(&self.internal)
    }

    pub fn own_paths(&self) -> Vec<PathBuf> {
        self.own.iter().map(|header| xtask_dir().join("headers").join(header)).collect()
    }

    /// The package that must be in a snapshot for the library to be there: the devel package, or for a private
    /// library the first of its packages.
    pub fn marker(&self) -> Option<&String> {
        self.devel.as_ref().or(self.packages.first())
    }
}

impl Config {
    pub fn library(&self, name: &str) -> Result<&Library> {
        self.libraries.iter().find(|library| library.name == name).ok_or_else(|| anyhow::anyhow!("{name} is not a library"))
    }

    pub fn with_dependencies<'a>(&'a self, selected: &[&'a Library]) -> Result<Vec<&'a Library>> {
        let mut out: Vec<&Library> = Vec::new();
        for library in selected {
            for item in std::iter::once(*library).chain(self.dependencies(library)?) {
                if !out.iter().any(|known| known.name == item.name) {
                    out.push(item);
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn dependencies(&self, library: &Library) -> Result<Vec<&Library>> {
        let mut out: Vec<&Library> = Vec::new();
        let mut todo: Vec<&str> = library.depends.iter().map(String::as_str).collect();
        while let Some(name) = todo.pop() {
            if out.iter().any(|known| known.name == name) {
                continue;
            }
            let dependency = self.library(name)?;
            todo.extend(dependency.depends.iter().map(String::as_str));
            out.push(dependency);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct Lock {
    pub snapshots: BTreeMap<String, String>,
    #[serde(default, rename = "package")]
    pub packages: Vec<Locked>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Locked {
    pub version: String,
    pub name: String,
    pub path: String,
    pub sha256: String,
}

impl Lock {
    pub fn find(&self, version: &str, name: &str) -> Option<&Locked> {
        self.packages.iter().find(|locked| locked.version == version && locked.name == name)
    }
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub fn xtask_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

pub fn cache() -> PathBuf {
    root().join("target/tizen")
}

pub fn load() -> Result<Config> {
    let path = xtask_dir().join("bindgen.toml");
    let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    let mut config: Config = toml::from_str(&text)?;
    for index in 0..config.libraries.len() {
        if let Some(name) = &config.libraries[index].packages_from {
            let source = config.library(name)?;
            if source.packages_from.is_some() || !config.libraries[index].packages.is_empty() {
                anyhow::bail!("{}: packages_from requires one explicit source package list", config.libraries[index].name);
            }
            config.libraries[index].packages = source.packages.clone();
        }
    }
    for library in &config.libraries {
        match &library.devel {
            Some(devel) if !library.packages.contains(devel) => {
                anyhow::bail!("{}: the packages must contain the devel package {devel}", library.name)
            }
            None if library.own.is_empty() => anyhow::bail!("{}: a library without a devel package needs `own` headers", library.name),
            _ => {}
        }
        if library.devel.is_none() && !(library.headers.is_empty() && library.internal.is_empty()) {
            anyhow::bail!("{}: a library without a devel package can have only `own` headers", library.name);
        }
        for path in library.own_paths() {
            if !path.is_file() {
                anyhow::bail!("{}: {} is missing", library.name, path.display());
            }
        }
        for dependency in &library.depends {
            config.library(dependency).with_context(|| format!("{} depends on it", library.name))?;
        }
    }
    Ok(config)
}

fn lock_path() -> PathBuf {
    xtask_dir().join("tizen.lock")
}

pub fn load_lock() -> Result<Lock> {
    let path = lock_path();
    let text = std::fs::read_to_string(&path).with_context(|| format!("{} is missing: run `cargo xtask pin`", path.display()))?;
    Ok(toml::from_str(&text)?)
}

pub fn save_lock(lock: &mut Lock) -> Result<()> {
    let number = |version: &str| version.split('.').map(|part| part.parse().unwrap_or(0)).collect::<Vec<u32>>();
    lock.packages.sort_by(|a, b| (number(&a.version), &a.name).cmp(&(number(&b.version), &b.name)));
    std::fs::write(lock_path(), toml::to_string(lock)?)?;
    Ok(())
}
