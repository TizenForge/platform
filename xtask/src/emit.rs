use crate::config::{self, Config, Library};
use crate::{diff, generate, since};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn module_name(library: &Library) -> String {
    library.name.replace('-', "_")
}

fn strip_comments(text: &str) -> String {
    static COMMENT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    COMMENT.get_or_init(|| regex::Regex::new(r"(?s)/\*.*?\*/|//[^\n]*").unwrap()).replace_all(text, " ").into_owned()
}

/// The names that a header declares or calls: each identifier before a `(`, outside of comments.
pub fn declared(text: &str) -> BTreeSet<String> {
    static CALL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let call = CALL.get_or_init(|| regex::Regex::new(r"\b([A-Za-z_]\w*)\s*\(").unwrap());
    call.captures_iter(&strip_comments(text)).map(|capture| capture[1].to_string()).collect()
}

enum Origin {
    Public,
    Internal(String),
    Own,
}

struct Docs {
    notes: BTreeMap<String, since::Notes>,
    public: BTreeSet<String>,
    internal: Vec<(String, BTreeSet<String>)>,
    own: BTreeSet<String>,
    own_comments: BTreeMap<String, String>,
    gates: BTreeMap<String, String>,
    removed: BTreeMap<String, String>,
}

impl Docs {
    fn read(usr: &Path, library: &Library) -> Result<Docs> {
        let mut docs = Docs {
            notes: BTreeMap::new(),
            public: BTreeSet::new(),
            internal: Vec::new(),
            own: BTreeSet::new(),
            own_comments: BTreeMap::new(),
            gates: BTreeMap::new(),
            removed: BTreeMap::new(),
        };
        static COMMENTED: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let commented = COMMENTED.get_or_init(|| regex::Regex::new(r"(?s)/\*([^*]*(?:\*[^/][^*]*)*)\*/\s*[^;/(]*?\b(\w+)\s*\(").unwrap());
        for path in library.own_paths() {
            let text = fs::read_to_string(&path)?;
            docs.own.extend(declared(&text));
            for capture in commented.captures_iter(&text) {
                let comment =
                    capture[1].lines().map(|line| line.trim().trim_start_matches("* ")).collect::<Vec<_>>().join(" ").trim().to_string();
                docs.own_comments.insert(capture[2].to_string(), comment);
            }
        }
        for header in library.tizen_headers() {
            let path = usr.join(header);
            if !path.exists() {
                continue;
            }
            let text = fs::read_to_string(&path)?;
            for (name, notes) in since::functions(&text) {
                docs.notes.entry(name).or_insert(notes);
            }
            if library.headers.contains(header) {
                docs.public.extend(declared(&text));
            } else {
                docs.internal.push((header.clone(), declared(&text)));
            }
        }
        Ok(docs)
    }

    // With `allow`, public items also come from headers that `headers` only includes, so an unknown name is public.
    fn origin(&self, name: &str) -> Origin {
        if self.own.contains(name) {
            return Origin::Own;
        }
        if self.public.contains(name) {
            return Origin::Public;
        }
        match self.internal.iter().find(|(_, names)| names.contains(name)) {
            Some((header, _)) => Origin::Internal(header.clone()),
            None => Origin::Public,
        }
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let mut lines: Vec<String> = match self.own_comments.get(name) {
            Some(comment) => vec![format!(" {comment}"), String::new()],
            None => Vec::new(),
        };
        let notes = self.notes.get(name).cloned().unwrap_or_default();
        if let Some(version) = &notes.since {
            lines.push(format!(" Added in Tizen {version}."));
        }
        if let Some(version) = self.removed.get(name) {
            lines.push(format!(" Removed from the headers in Tizen {version}. A TV that does not export it gives an error."));
        }
        if let Some(version) = self.gates.get(name) {
            lines.push(format!(" Needs the feature `tizen-{version}`."));
        }
        let level = notes.privlevel.as_deref().map(|level| format!(" ({level} level)")).unwrap_or_default();
        match notes.privileges.as_slice() {
            [] if !level.is_empty() => lines.push(format!(" The header names no privilege, but a privilege level{level}.")),
            [] => {}
            [one] => lines.push(format!(" Needs the privilege `{one}`{level}.")),
            many => {
                let names = many.iter().map(|privilege| format!("`{privilege}`")).collect::<Vec<_>>().join(", ");
                lines.push(format!(" Needs the privileges {names}{level}."));
            }
        }
        let unknown = notes.privileges.is_empty() && notes.privlevel.is_none();
        match self.origin(name) {
            Origin::Public => {}
            Origin::Internal(header) => {
                lines.push(format!(" Not public API: the internal header `{header}` declares it."));
                if unknown {
                    lines.push(" The header gives no privilege information.".to_string());
                }
            }
            Origin::Own => {
                lines.push(" Not in a Tizen header: the crate declares it from the exports of the TV library.".to_string());
                lines.push(" No privilege information is known.".to_string());
            }
        }
        lines
    }
}

fn annotate(attributes: &mut Vec<syn::Attribute>, name: &str, docs: &Docs) {
    for text in docs.lines(name) {
        attributes.push(syn::parse_quote!(#[doc = #text]));
    }
    if let Some(version) = docs.gates.get(name) {
        let feature = format!("tizen-{version}");
        attributes.push(syn::parse_quote!(#[cfg(feature = #feature)]));
    }
}

/// The TV version from which on each function is there: the later of its `@since_tizen` tag and the first headers that
/// declare it. A function of the oldest version gets no entry.
fn gates(config: &Config, library: &Library, analysis: &diff::Analysis, docs: &Docs) -> BTreeMap<String, String> {
    let Some(oldest) = config.versions.first() else { return BTreeMap::new() };
    // Without all headers of the library, the absence of a function in a version says nothing.
    let complete = analysis.versions.iter().position(|version| {
        let usr = crate::fetch::include_dir(version).join("usr/include");
        library.tizen_headers().all(|header| usr.join(header).exists())
    });
    let mut gates = BTreeMap::new();
    for (key, hashes) in &analysis.items {
        let Some(name) = key.strip_prefix("fn ") else { continue };
        let declared = complete
            .zip(hashes.iter().position(Option::is_some))
            .filter(|(complete, first)| first > complete)
            .map(|(_, first)| analysis.versions[first].as_str());
        let tagged = docs.notes.get(name).and_then(|notes| notes.since.as_deref()).map(|since| {
            let since = since::number(since);
            config.versions.iter().find(|version| since::number(version) >= since).unwrap_or(oldest).as_str()
        });
        let version = declared.into_iter().chain(tagged).max_by_key(|version| since::number(version));
        if let Some(version) = version.filter(|version| *version != oldest) {
            gates.insert(name.to_string(), version.to_string());
        }
    }
    gates
}

/// The names that the `own` headers of a library declare.
pub fn own_names(library: &Library) -> Result<BTreeSet<String>> {
    let mut own = BTreeSet::new();
    for path in library.own_paths() {
        // A callback typedef is a function type, not a library export.
        let text = strip_comments(&fs::read_to_string(&path)?);
        let declarations = text.lines().filter(|line| !line.trim_start().starts_with("typedef ")).collect::<Vec<_>>().join("\n");
        own.extend(declared(&declarations));
    }
    Ok(own)
}

/// Fails if a Tizen header of the snapshot declares a function of an `own` header: then that header must be used.
fn check_own(usr: &Path, library: &Library) -> Result<()> {
    let own = own_names(library)?;
    let mut todo = vec![usr.to_path_buf()];
    let mut clashes = Vec::new();
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|extension| extension == "h") {
                let Ok(text) = fs::read_to_string(&path) else { continue };
                for name in declared(&text).intersection(&own) {
                    clashes.push(format!("{name} in {}", path.strip_prefix(usr).unwrap_or(&path).display()));
                }
            }
        }
    }
    if !clashes.is_empty() {
        bail!("{}: Tizen headers declare functions of the own headers: {}", library.name, clashes.join(", "));
    }
    Ok(())
}

#[derive(Default)]
struct Declarations {
    functions: Vec<syn::ForeignItem>,
    variadic: Vec<syn::ForeignItem>,
    statics: Vec<syn::ForeignItem>,
}

impl Declarations {
    fn take(file: &mut syn::File, docs: &Docs) -> Result<Declarations> {
        let mut declarations = Declarations::default();
        let mut items = Vec::new();
        for item in file.items.drain(..) {
            let syn::Item::ForeignMod(block) = item else {
                items.push(item);
                continue;
            };
            for mut member in block.items {
                let (attributes, name) = match &mut member {
                    syn::ForeignItem::Fn(function) => (&mut function.attrs, function.sig.ident.to_string()),
                    syn::ForeignItem::Static(variable) => (&mut variable.attrs, variable.ident.to_string()),
                    other => bail!("bindgen made an unknown declaration: {}", quote::quote!(#other)),
                };
                if attributes.iter().any(|attribute| attribute.path().is_ident("link_name")) {
                    bail!("{name} has a link_name, which the macros of runtime.rs do not support");
                }
                annotate(attributes, &name, docs);
                match &mut member {
                    syn::ForeignItem::Fn(function) if function.sig.variadic.is_some() => declarations.variadic.push(member),
                    syn::ForeignItem::Fn(function) => {
                        // A function that does not return gives `()` here: `!` is not a type parameter on stable Rust.
                        if matches!(&function.sig.output, syn::ReturnType::Type(_, output) if matches!(**output, syn::Type::Never(_))) {
                            function.sig.output = syn::ReturnType::Default;
                        }
                        declarations.functions.push(member)
                    }
                    syn::ForeignItem::Static(variable) => {
                        // The macro gives a `*mut` pointer for each variable, so `mut` adds nothing.
                        variable.mutability = syn::StaticMutability::None;
                        declarations.statics.push(member)
                    }
                    _ => {}
                }
            }
        }
        file.items = items;
        Ok(declarations)
    }

    fn render(self) -> String {
        let mut text = String::new();
        for (name, members) in [("functions", self.functions), ("variadic", self.variadic), ("statics", self.statics)] {
            if members.is_empty() {
                continue;
            }
            let block = syn::Item::ForeignMod(syn::ItemForeignMod {
                attrs: Vec::new(),
                unsafety: None,
                abi: syn::parse_quote!(extern "C"),
                brace_token: Default::default(),
                items: members,
            });
            let pretty = prettyplease::unparse(&syn::File { shebang: None, attrs: Vec::new(), items: vec![block] });
            let body = pretty.trim_end().strip_prefix("extern \"C\" {").and_then(|rest| rest.strip_suffix('}')).unwrap_or_default();
            text.push_str(&format!("\ncrate::runtime::{name}! {{{body}}}\n"));
        }
        text
    }
}

/// The functions that the newest headers do not declare, by the index of the last version that does.
fn removed_functions(analysis: &diff::Analysis) -> BTreeMap<usize, Vec<String>> {
    let mut out: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for key in analysis.removed() {
        let Some(name) = key.strip_prefix("fn ") else { continue };
        if let Some(last) = analysis.items[key].iter().rposition(Option::is_some) {
            out.entry(last).or_default().push(name.to_string());
        }
    }
    out
}

fn defined_name(item: &syn::Item) -> Option<String> {
    match item {
        syn::Item::Struct(s) => Some(s.ident.to_string()),
        syn::Item::Union(u) => Some(u.ident.to_string()),
        syn::Item::Enum(e) => Some(e.ident.to_string()),
        syn::Item::Type(t) => Some(t.ident.to_string()),
        syn::Item::Const(c) => Some(c.ident.to_string()),
        syn::Item::Impl(i) => match &*i.self_ty {
            syn::Type::Path(path) => path.path.get_ident().map(|ident| ident.to_string()),
            _ => None,
        },
        _ => None,
    }
}

/// A module `removed` with the removed functions, from the last headers that declare each. A type with the same ABI in
/// the newest headers comes from the parent module, so that the values of both modules fit together.
fn removed_module(
    config: &Config,
    library: &Library,
    analysis: &diff::Analysis,
    groups: &BTreeMap<usize, Vec<String>>,
    docs: &Docs,
) -> Result<String> {
    if groups.is_empty() {
        return Ok(String::new());
    }
    let newest = analysis.versions.len() - 1;
    let mut items: Vec<syn::Item> = Vec::new();
    let mut declarations = Declarations::default();
    let mut seen = BTreeSet::new();
    // From the newest group to the oldest, so that a type comes from the newest headers that have it.
    for (&index, names) in groups.iter().rev() {
        let same: Vec<&str> = analysis
            .items
            .iter()
            .filter(|(_, hashes)| hashes[index].is_some() && hashes[index] == hashes[newest])
            .filter_map(|(key, _)| key.split_once(' ').map(|(_, name)| name).filter(|name| !name.contains("::")))
            .collect();
        let functions: Vec<&str> = names.iter().map(String::as_str).collect();
        let code = generate::removed_builder(config, &analysis.versions[index], library, &functions, &same)?
            .generate()
            .map_err(|error| anyhow::anyhow!("bindgen: {error}"))?
            .to_string();
        let mut file = syn::parse_file(&code)?;
        let group = Declarations::take(&mut file, docs)?;
        declarations.functions.extend(group.functions);
        declarations.variadic.extend(group.variadic);
        declarations.statics.extend(group.statics);
        let mut defined = BTreeSet::new();
        for item in file.items {
            match defined_name(&item) {
                Some(name) if seen.contains(&name) => {}
                Some(name) => {
                    defined.insert(name);
                    items.push(item);
                }
                None => items.push(item),
            }
        }
        seen.extend(defined);
    }
    let file = syn::File { shebang: None, attrs: Vec::new(), items };
    let tokens = quote::quote!(#file);
    let libc_uses: String =
        generate::LIBC_TYPES.iter().filter(|name| mentions(tokens.clone(), name)).map(|name| format!("use ::libc::{name};\n")).collect();
    let body = format!("use super::*;\n{libc_uses}\n{}{}", prettyplease::unparse(&file), declarations.render());
    let body: String = body.lines().map(|line| if line.is_empty() { "\n".to_string() } else { format!("    {line}\n") }).collect();
    Ok(format!(
        "\n/// The functions that older headers declare and the newest headers do not. The types that they share with the\n/// newest headers come from the parent module.\npub mod removed {{\n{body}}}\n"
    ))
}

fn mentions(stream: proc_macro2::TokenStream, name: &str) -> bool {
    stream.into_iter().any(|tree| match tree {
        proc_macro2::TokenTree::Ident(ident) => ident == name,
        proc_macro2::TokenTree::Group(group) => mentions(group.stream(), name),
        _ => false,
    })
}

/// Formats a generated file with `rustfmt` and the settings of the repository.
fn rustfmt(text: &str) -> Result<String> {
    let mut child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout", "--config-path"])
        .arg(config::root().join("rustfmt.toml"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("start rustfmt")?;
    let mut stdin = child.stdin.take().context("no stdin of rustfmt")?;
    let input = text.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let result = child.wait_with_output()?;
    writer.join().map_err(|_| anyhow!("the stdin thread of rustfmt failed"))??;
    if !result.status.success() {
        bail!("rustfmt failed on a generated file");
    }
    Ok(String::from_utf8(result.stdout)?)
}

pub fn output(path: &Path, text: &str, check: bool) -> Result<bool> {
    let text = if path.extension().is_some_and(|extension| extension == "rs") { rustfmt(text)? } else { text.to_string() };
    if check {
        let same = fs::read_to_string(path).is_ok_and(|current| current == text);
        if !same {
            println!("{} is out of date", path.display());
        }
        return Ok(same);
    }
    fs::write(path, text)?;
    println!("{}", path.display());
    Ok(true)
}

pub struct Output {
    pub path: PathBuf,
    pub text: String,
}

pub fn render(config: &Config, library: &Library) -> Result<Output> {
    let analysis = diff::analyze(config, library)?;
    let Some(newest) = analysis.versions.last() else { bail!("{}: no version has the headers", library.name) };
    let lock = config::load_lock()?;
    let mut elsewhere = BTreeMap::new();
    for dependency in config.dependencies(library)? {
        elsewhere.extend(generate::items(config, &lock, newest, dependency)?);
    }
    let mut failures = Vec::new();
    for name in analysis.changed() {
        let found = diff::forms(&analysis.items[name]);
        match library.accepted.iter().find(|accepted| &accepted.item == name) {
            Some(accepted) if accepted.forms == found => {}
            Some(accepted) => {
                failures.push(format!("changed: {name}: forms {} are not the accepted {}", found.join(", "), accepted.forms.join(", ")))
            }
            None => failures.push(format!("changed: {name}: forms {}", found.join(", "))),
        }
    }
    for accepted in &library.accepted {
        if !analysis.changed().contains(&&accepted.item) {
            failures.push(format!("accepted, but not changed: {}", accepted.item));
        }
    }
    let removed = analysis
        .removed()
        .into_iter()
        .filter(|name| {
            let hashes = &analysis.items[*name];
            !hashes.iter().flatten().all(|hash| elsewhere.get(*name) == Some(hash))
        })
        .count();
    if removed > 0 {
        println!(
            "{}: {removed} items of older versions are not in the newest headers, see `cargo xtask diff {}`",
            library.name, library.name
        );
    }
    if !failures.is_empty() {
        for failure in &failures {
            println!("{}: {failure}", library.name);
        }
        bail!("{} has changes that no entry of `accepted` matches: run `cargo xtask diff {}` and decide", library.name, library.name);
    }
    let Some(newest) = analysis.versions.last() else { bail!("{}: no version has the headers", library.name) };
    let usr = crate::fetch::include_dir(newest).join("usr/include");
    let code = generate::builder(config, newest, library)?.generate().map_err(|error| anyhow::anyhow!("bindgen: {error}"))?.to_string();
    let mut file = syn::parse_file(&code)?;
    let mut docs = Docs::read(&usr, library)?;
    let groups = removed_functions(&analysis);
    for (&index, names) in &groups {
        let old = Docs::read(&crate::fetch::include_dir(&analysis.versions[index]).join("usr/include"), library)?;
        for name in names {
            if let Some(notes) = old.notes.get(name) {
                docs.notes.entry(name.clone()).or_insert_with(|| notes.clone());
            }
            if let Some(next) = analysis.versions.get(index + 1) {
                docs.removed.insert(name.clone(), next.clone());
            }
        }
    }
    docs.gates = gates(config, library, &analysis, &docs);
    let removed = removed_module(config, library, &analysis, &groups, &docs)?;
    if !library.own.is_empty() {
        check_own(&usr, library)?;
    }
    let tokens = quote::quote!(#file);
    let declarations = Declarations::take(&mut file, &docs)?;
    let names = library.soname.iter().map(|name| format!("{name:?}")).collect::<Vec<_>>().join(", ");
    let uses: String =
        config.dependencies(library)?.iter().map(|dependency| format!("use super::{}::*;\n", module_name(dependency))).collect();
    let libc_uses: String =
        generate::LIBC_TYPES.iter().filter(|name| mentions(tokens.clone(), name)).map(|name| format!("use ::libc::{name};\n")).collect();
    let uses = uses + &libc_uses;
    let uses = if uses.is_empty() { uses } else { uses + "\n" };
    let source = match library.devel {
        Some(_) => format!("the headers of Tizen {}", analysis.versions.join(", ")),
        None => format!("`xtask/headers/{}`", library.own.join("`, `xtask/headers/")),
    };
    let text = format!(
        "// Generated by `cargo xtask bindgen {}` from {source}. Do not edit.\n\n{uses}pub static LIBRARY: crate::Library = crate::Library::new(&[{names}]);\n\n{}{}",
        library.name,
        prettyplease::unparse(&file),
        declarations.render() + &removed
    );
    Ok(Output { path: config::root().join("crates/tizenforge-sys/src").join(format!("{}.rs", module_name(library))), text })
}

pub fn write_lib(config: &Config, check: bool) -> Result<bool> {
    let oldest = config.versions.first().map_or("", String::as_str);
    let mut lib = format!(
        "#![doc = include_str!(\"../README.md\")]\n#![cfg_attr(docsrs, feature(doc_cfg))]\n//!\n//! A function that a TV version after Tizen {oldest} added needs the feature `tizen-N` of that version. Each feature\n//! `tizen-N` turns on the features of the older versions. The newest headers decide which functions are here.\n\n#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_imports, clippy::all, clippy::undocumented_unsafe_blocks)]\n\n// Generated by `cargo xtask bindgen`. Do not edit.\n\nmod runtime;\n\npub use runtime::{{Error, ErrorKind, Failed, Library, Returned}};\n",
    );
    let mut features = String::from("[features]\n");
    let mut libraries: Vec<&Library> = config.libraries.iter().collect();
    libraries.sort_by(|a, b| a.name.cmp(&b.name));
    let generated =
        |library: &&Library| config::root().join("crates/tizenforge-sys/src").join(format!("{}.rs", module_name(library))).exists();
    for library in libraries.into_iter().filter(generated) {
        lib.push_str(&format!("\n#[cfg(feature = \"{}\")]\npub mod {};\n", library.name, module_name(library)));
        let depends: Vec<String> = library.depends.iter().map(|name| format!("{name:?}")).collect();
        features.push_str(&format!("{} = [{}]\n", library.name, depends.join(", ")));
    }
    for pair in config.versions.windows(2) {
        let older = if Some(&pair[0]) == config.versions.first() { String::new() } else { format!("\"tizen-{}\"", pair[0]) };
        features.push_str(&format!("\"tizen-{}\" = [{older}]\n", pair[1]));
    }
    let lib_ok = output(&config::root().join("crates/tizenforge-sys/src/lib.rs"), &lib, check)?;
    let manifest_path = config::root().join("crates/tizenforge-sys/Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path)?;
    let start = manifest.find("[features]\n").ok_or_else(|| anyhow::anyhow!("crates/tizenforge-sys/Cargo.toml has no [features]"))?;
    let end = manifest[start + 1..].find("\n[").map_or(manifest.len(), |index| start + 2 + index);
    let text = format!("{}{features}\n{}", &manifest[..start], &manifest[end..]);
    let manifest_ok = output(&manifest_path, &text, check)?;
    Ok(lib_ok && manifest_ok)
}
