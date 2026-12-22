//! Compares the exports of the libraries of a TV with the generated bindings. It reads a copy of the `/usr` of a TV,
//! so it runs only on a computer that has one, and not in CI.

use crate::config::{self, Config, Library};
use crate::emit::module_name;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes.get(offset..offset + 2).context("the ELF file is too short")?.try_into()?))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes.get(offset..offset + 4).context("the ELF file is too short")?.try_into()?))
}

fn c_string(bytes: &[u8], offset: usize) -> Result<String> {
    let rest = bytes.get(offset..).context("a name is outside of the string table")?;
    let end = rest.iter().position(|byte| *byte == 0).context("a name has no end")?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// The functions and variables that a 32-bit little-endian ELF file defines in `.dynsym`.
fn elf_exports(bytes: &[u8]) -> Result<BTreeSet<String>> {
    if bytes.get(..6) != Some(&[0x7f, b'E', b'L', b'F', 1, 1][..]) {
        bail!("not a 32-bit little-endian ELF file");
    }
    let section_offset = u32_at(bytes, 0x20)? as usize;
    let section_size = u16_at(bytes, 0x2e)? as usize;
    let section_count = u16_at(bytes, 0x30)? as usize;
    let section = |index: usize| section_offset + index * section_size;
    let mut out = BTreeSet::new();
    for index in 0..section_count {
        let header = section(index);
        // SHT_DYNSYM
        if u32_at(bytes, header + 4)? != 11 {
            continue;
        }
        let offset = u32_at(bytes, header + 16)? as usize;
        let size = u32_at(bytes, header + 20)? as usize;
        let strings = u32_at(bytes, section(u32_at(bytes, header + 24)? as usize) + 16)? as usize;
        for symbol in (offset..offset + size).step_by(16) {
            let info = *bytes.get(symbol + 12).context("a symbol is outside of the file")?;
            let defined = u16_at(bytes, symbol + 14)? != 0;
            let global = matches!(info >> 4, 1 | 2);
            let object = matches!(info & 0xf, 1 | 2);
            if defined && global && object {
                out.insert(c_string(bytes, strings + u32_at(bytes, symbol)? as usize)?);
            }
        }
    }
    Ok(out)
}

// A link in the copy can be absolute, so it must resolve inside the copy and not on this computer.
fn resolve(root: &Path, path: &Path) -> Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..16 {
        let Ok(target) = fs::read_link(&path) else { return Ok(path) };
        path = if target.is_absolute() {
            root.join(target.strip_prefix("/")?)
        } else {
            path.parent().context("a link has no folder")?.join(target)
        };
    }
    bail!("{} is a loop of links", path.display())
}

fn library_file(root: &Path, library: &Library) -> Option<PathBuf> {
    library.soname.iter().flat_map(|name| ["usr/lib", "lib"].map(|dir| root.join(dir).join(name))).find(|path| path.exists())
}

fn generated(library: &Library) -> Result<BTreeSet<String>> {
    let path = config::root().join("crates/tizenforge-sys/src").join(format!("{}.rs", module_name(library)));
    let text = fs::read_to_string(&path).with_context(|| format!("{}: run `cargo xtask bindgen` first", path.display()))?;
    // The macro blocks come after all types, which also have `pub fn` accessors for bitfields.
    let declarations = text.find("crate::runtime::").map_or("", |start| &text[start..]);
    let pattern = regex::Regex::new(r"pub (?:fn|static) (\w+)\s*[(:]")?;
    Ok(pattern.captures_iter(declarations).map(|capture| capture[1].to_string()).collect())
}

fn tv_version(root: &Path) -> Result<String> {
    let text = fs::read_to_string(root.join("etc/tizen-release")).context("the copy has no etc/tizen-release")?;
    let line = text.lines().find_map(|line| line.strip_prefix("VERSION")).context("etc/tizen-release has no VERSION")?;
    let version = line.trim_start_matches([' ', '=']).trim();
    Ok(version.split('.').take(2).collect::<Vec<_>>().join("."))
}

fn sample(names: &BTreeSet<String>) -> String {
    let mut text = names.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 8 {
        text.push_str(&format!(", and {} more", names.len() - 8));
    }
    text
}

pub fn exports(config: &Config, root: &Path, libraries: &[&Library]) -> Result<()> {
    let version = tv_version(root)?;
    let lock = config::load_lock()?;
    println!("TV copy {} with Tizen {version}", root.display());
    let mut errors = Vec::new();
    for library in libraries {
        let Some(file) = library_file(root, library) else {
            println!("{}: the TV has no {}", library.name, library.soname.join(" or "));
            continue;
        };
        let exported = elf_exports(&fs::read(resolve(root, &file)?)?).with_context(|| file.display().to_string())?;
        let ours = generated(library)?;
        let c_exports: BTreeSet<String> = exported.iter().filter(|name| !name.starts_with("_Z")).cloned().collect();
        let missing: BTreeSet<String> = ours.difference(&exported).cloned().collect();
        let extra: BTreeSet<String> = c_exports.difference(&ours).cloned().collect();
        println!(
            "{}: {} exports ({} C++), {} generated, {} generated but not exported, {} C exports not generated",
            library.name,
            exported.len(),
            exported.len() - c_exports.len(),
            ours.len(),
            missing.len(),
            extra.len()
        );
        if !missing.is_empty() {
            println!("  not exported: {}", sample(&missing));
        }
        let own = crate::emit::own_names(library)?;
        let lost: BTreeSet<String> = own.difference(&exported).cloned().collect();
        if !lost.is_empty() {
            errors.push(format!("{}: the TV does not export the own functions {}", library.name, sample(&lost)));
        }
        if extra.is_empty() {
            continue;
        }
        let mut by_header: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let unused = match library.devel.as_ref().and_then(|devel| lock.find(&version, devel)) {
            Some(locked) => crate::fetch::package_headers(config, &lock, &version, locked)?
                .into_iter()
                .filter(|header| !library.tizen_headers().any(|known| known == header))
                .collect(),
            None => Vec::new(),
        };
        let usr = crate::fetch::include_dir(&version).join("usr/include");
        let mut rest = extra.clone();
        for header in unused {
            let Ok(text) = fs::read_to_string(usr.join(&header)) else { continue };
            let names = crate::emit::declared(&text);
            let found: BTreeSet<String> = rest.intersection(&names).cloned().collect();
            if !found.is_empty() {
                rest.retain(|name| !found.contains(name));
                by_header.insert(header, found);
            }
        }
        for (header, names) in &by_header {
            println!("  {} in {header}, which the config does not list: {}", names.len(), sample(names));
        }
        if !rest.is_empty() {
            println!("  {} in no header of the devel package: {}", rest.len(), sample(&rest));
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    Ok(())
}
