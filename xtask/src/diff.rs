use crate::config::{Config, Library};
use crate::generate;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};

pub struct Analysis {
    pub versions: Vec<String>,
    pub items: BTreeMap<String, Vec<Option<u64>>>,
}

impl Analysis {
    pub fn changed(&self) -> Vec<&String> {
        self.items.iter().filter(|(_, hashes)| hashes.iter().flatten().collect::<BTreeSet<_>>().len() > 1).map(|(name, _)| name).collect()
    }

    pub fn removed(&self) -> Vec<&String> {
        self.items
            .iter()
            .filter(|(_, hashes)| hashes.last() == Some(&None) && hashes.iter().any(Option::is_some))
            .map(|(name, _)| name)
            .collect()
    }
}

pub fn analyze(config: &Config, library: &Library) -> Result<Analysis> {
    let lock = crate::config::load_lock()?;
    let mut versions = Vec::new();
    let mut per_version = Vec::new();
    for version in &config.versions {
        if let Some(marker) = library.marker().filter(|marker| lock.find(version, marker).is_none()) {
            println!("{}: {version} has no {marker}", library.name);
            continue;
        }
        let usr = crate::fetch::include_dir(version).join("usr/include");
        let absent: Vec<&String> = library.tizen_headers().filter(|header| !usr.join(header).exists()).collect();
        if !absent.is_empty() {
            println!("{}: {version} has no {}", library.name, absent.iter().map(|header| header.as_str()).collect::<Vec<_>>().join(", "));
        }
        let items = generate::items(config, &lock, version, library).with_context(|| format!("{} {version}", library.name))?;
        versions.push(version.clone());
        per_version.push(items);
    }
    let names: BTreeSet<&String> = per_version.iter().flat_map(|items| items.keys()).collect();
    let items = names.into_iter().map(|name| (name.clone(), per_version.iter().map(|items| items.get(name).copied()).collect())).collect();
    Ok(Analysis { versions, items })
}

pub fn diff(config: &Config, library: &Library) -> Result<()> {
    let analysis = analyze(config, library)?;
    let (mut same, mut different) = (0, 0);
    for (name, hashes) in &analysis.items {
        let mut runs: Vec<(usize, usize, Option<u64>)> = Vec::new();
        for (index, hash) in hashes.iter().enumerate() {
            match runs.last_mut() {
                Some(last) if last.2 == *hash => last.1 = index,
                _ => runs.push((index, index, *hash)),
            }
        }
        if runs.len() == 1 && runs[0].2.is_some() {
            same += 1;
            continue;
        }
        different += 1;
        let text: Vec<String> = runs
            .iter()
            .map(|(from, to, hash)| {
                let range = if from == to {
                    analysis.versions[*from].clone()
                } else {
                    format!("{}-{}", analysis.versions[*from], analysis.versions[*to])
                };
                match hash {
                    Some(hash) => format!("{range} {}", form(*hash)),
                    None => format!("{range} absent"),
                }
            })
            .collect();
        println!("{name}: {}", text.join(" | "));
    }
    println!("{same} items identical in all versions, {different} items differ");
    Ok(())
}

pub fn form(hash: u64) -> String {
    format!("{:08x}", hash >> 32)
}

pub fn forms(hashes: &[Option<u64>]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for hash in hashes.iter().flatten() {
        let form = form(*hash);
        if out.last() != Some(&form) {
            out.push(form);
        }
    }
    out
}

pub fn show(config: &Config, library: &Library, item: &str) -> Result<()> {
    let lock = crate::config::load_lock()?;
    let mut last: Option<String> = None;
    for version in &config.versions {
        if library.marker().is_some_and(|marker| lock.find(version, marker).is_none()) {
            continue;
        }
        let texts = generate::item_texts(config, version, library).with_context(|| format!("{} {version}", library.name))?;
        let text = texts.get(item).cloned();
        if text != last {
            match &text {
                Some(text) => {
                    let digest = <sha2::Sha256 as sha2::Digest>::digest(text.as_bytes());
                    println!("{version} {}:\n{}\n", form(u64::from_be_bytes(digest[..8].try_into()?)), pretty(text));
                }
                None => println!("{version}: absent\n"),
            }
            last = text;
        }
    }
    Ok(())
}

fn pretty(text: &str) -> String {
    let wrapped = format!("extern \"C\" {{ {text} }}");
    let source = if matches!(syn::parse_str::<syn::ForeignItem>(text), Ok(syn::ForeignItem::Fn(_))) { wrapped } else { text.to_string() };
    syn::parse_file(&source).map(|file| prettyplease::unparse(&file)).unwrap_or(source)
}
