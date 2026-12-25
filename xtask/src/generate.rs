use crate::config::{Config, Library, Lock};
use crate::fetch::sha256;
use crate::fetch::{LIBRARY_INCLUDES, include_dir};
use anyhow::{Context, Result, anyhow, bail};
use quote::ToTokens;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

pub const TARGET: &str = "armv7-unknown-linux-gnueabi";

pub const LIBC_TYPES: &[&str] = &["FILE", "_IO_FILE", "pthread_mutex_t", "siginfo_t", "statvfs", "tm"];

fn include_dirs(root: &Path) -> Vec<String> {
    let mut dirs = vec![root.display().to_string()];
    if let Ok(read) = std::fs::read_dir(root) {
        let mut subdirs: Vec<_> = read.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
        subdirs.sort();
        dirs.extend(subdirs.iter().map(|path| path.display().to_string()));
    }
    dirs
}

fn resource_dir() -> Result<String> {
    let output = Command::new("clang").arg("-print-resource-dir").output().context("clang is not installed")?;
    if !output.status.success() {
        bail!("clang -print-resource-dir failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

pub fn builder(config: &Config, version: &str, library: &Library) -> Result<bindgen::Builder> {
    let mut builder = base(config, version, library)?;
    if library.items.is_empty() {
        for pattern in library.allow_patterns() {
            builder = builder.allowlist_file(pattern);
        }
    } else {
        for item in &library.items {
            builder = builder.allowlist_item(format!("^{}$", regex::escape(item)));
        }
    }
    Ok(builder)
}

/// Generates only `functions` and the types that they use, except the types in `same`.
pub fn removed_builder(config: &Config, version: &str, library: &Library, functions: &[&str], same: &[&str]) -> Result<bindgen::Builder> {
    let mut builder = base(config, version, library)?;
    for name in functions {
        builder = builder.allowlist_function(format!("^{name}$"));
    }
    for name in same {
        builder = builder.blocklist_item(format!("^{name}$")).blocklist_type(format!("^{name}$"));
    }
    Ok(builder)
}

fn base(config: &Config, version: &str, library: &Library) -> Result<bindgen::Builder> {
    let root = include_dir(version);
    let usr = root.join("usr/include");
    let mut builder = bindgen::Builder::default()
        .layout_tests(false)
        .generate_comments(false)
        .derive_default(false)
        .use_core()
        .rust_target(bindgen::RustTarget::stable(100, 0).map_err(|e| anyhow::anyhow!("bindgen: {e}"))?)
        .rust_edition(bindgen::RustEdition::Edition2024)
        .wrap_unsafe_ops(true)
        .ctypes_prefix("::core::ffi")
        .default_enum_style(bindgen::EnumVariation::NewType { is_bitfield: false, is_global: false })
        .clang_arg(format!("--target={TARGET}"))
        .clang_arg("-nostdinc")
        .clang_arg(format!("-isystem{}/include", resource_dir()?));
    for dir in include_dirs(&usr).into_iter().chain(LIBRARY_INCLUDES.iter().flat_map(|dir| include_dirs(&root.join(dir)))) {
        builder = builder.clang_arg(format!("-isystem{dir}"));
    }
    for dir in &library.include {
        builder = builder.clang_arg(format!("-isystem{}", usr.join(dir).display()));
    }
    let present: Vec<&String> = library.tizen_headers().filter(|header| usr.join(header).exists()).collect();
    if present.is_empty() && library.own.is_empty() {
        bail!("{} {version}: no header of {} is there", library.name, library.devel.as_deref().unwrap_or("the library"));
    }
    for header in present {
        builder = builder.header(usr.join(header).display().to_string());
    }
    for path in library.own_paths() {
        builder = builder.header(path.display().to_string());
    }
    for dependency in config.dependencies(library)? {
        for pattern in dependency.allow_patterns() {
            builder = builder.blocklist_file(pattern);
        }
    }
    for name in LIBC_TYPES {
        builder = builder.blocklist_type(format!("^{name}(__.*)?$"));
    }
    for arg in &library.clang_args {
        builder = builder.clang_arg(arg);
    }
    if !library.block.is_empty() {
        for pattern in &library.block {
            builder = builder.blocklist_item(format!("^({pattern})$"));
        }
        let patterns = library.block.iter().map(|pattern| format!("^({pattern})$"));
        builder = builder.parse_callbacks(Box::new(Blocked(regex::RegexSet::new(patterns)?)));
    }
    Ok(builder)
}

// `blocklist_item` does not reach the variants of an enum.
#[derive(Debug)]
struct Blocked(regex::RegexSet);

impl bindgen::callbacks::ParseCallbacks for Blocked {
    fn enum_variant_behavior(
        &self,
        _enum_name: Option<&str>,
        variant: &str,
        _value: bindgen::callbacks::EnumVariantValue,
    ) -> Option<bindgen::callbacks::EnumVariantCustomBehavior> {
        self.0.is_match(variant).then_some(bindgen::callbacks::EnumVariantCustomBehavior::Hide)
    }
}

pub type Items = BTreeMap<String, u64>;

// The ABI check ignores parameter names, const pointers and `!` returns, because they do not change the calls.
struct Unnamed;

impl syn::visit_mut::VisitMut for Unnamed {
    fn visit_bare_fn_arg_mut(&mut self, arg: &mut syn::BareFnArg) {
        arg.name = None;
        syn::visit_mut::visit_bare_fn_arg_mut(self, arg);
    }

    fn visit_signature_mut(&mut self, signature: &mut syn::Signature) {
        signature.inputs.pop_punct();
        syn::visit_mut::visit_signature_mut(self, signature);
    }

    fn visit_type_ptr_mut(&mut self, pointer: &mut syn::TypePtr) {
        pointer.const_token = None;
        pointer.mutability = Some(Default::default());
        syn::visit_mut::visit_type_ptr_mut(self, pointer);
    }

    fn visit_return_type_mut(&mut self, output: &mut syn::ReturnType) {
        if matches!(output, syn::ReturnType::Type(_, ty) if matches!(**ty, syn::Type::Never(_))) {
            *output = syn::ReturnType::Default;
        }
        syn::visit_mut::visit_return_type_mut(self, output);
    }

    fn visit_angle_bracketed_generic_arguments_mut(&mut self, arguments: &mut syn::AngleBracketedGenericArguments) {
        arguments.args.pop_punct();
        syn::visit_mut::visit_angle_bracketed_generic_arguments_mut(self, arguments);
    }

    fn visit_type_bare_fn_mut(&mut self, function: &mut syn::TypeBareFn) {
        function.inputs.pop_punct();
        syn::visit_mut::visit_type_bare_fn_mut(self, function);
    }

    fn visit_pat_type_mut(&mut self, arg: &mut syn::PatType) {
        *arg.pat = syn::parse_quote!(_);
        syn::visit_mut::visit_pat_type_mut(self, arg);
    }
}

fn entry(kind: &str, ident: &syn::Ident, item: &impl quote::ToTokens) -> Vec<(String, String)> {
    vec![(format!("{kind} {ident}"), item.to_token_stream().to_string())]
}

fn keyed(item: &syn::Item) -> Vec<(String, String)> {
    match item {
        syn::Item::Struct(s) => entry("struct", &s.ident, s),
        syn::Item::Union(u) => entry("union", &u.ident, u),
        syn::Item::Enum(e) => entry("enum", &e.ident, e),
        syn::Item::Type(t) => entry("type", &t.ident, t),
        syn::Item::Const(c) => entry("const", &c.ident, c),
        syn::Item::Impl(i) => match &*i.self_ty {
            syn::Type::Path(path) => i
                .items
                .iter()
                .map(|member| match member {
                    syn::ImplItem::Const(c) => (format!("const {}::{}", path.to_token_stream(), c.ident), c.to_token_stream().to_string()),
                    other => (format!("impl {}", path.to_token_stream()), other.to_token_stream().to_string()),
                })
                .collect(),
            _ => Vec::new(),
        },
        syn::Item::ForeignMod(m) => m
            .items
            .iter()
            .filter_map(|item| match item {
                syn::ForeignItem::Fn(f) => Some((format!("fn {}", f.sig.ident), f.to_token_stream().to_string())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn cache_key(config: &Config, lock: &Lock, version: &str, library: &Library) -> Result<String> {
    static EXECUTABLE: OnceLock<String> = OnceLock::new();
    let executable = EXECUTABLE.get_or_init(|| {
        std::env::current_exe()
            .and_then(std::fs::metadata)
            .and_then(|metadata| Ok(format!("{} {:?}", metadata.len(), metadata.modified()?)))
            .unwrap_or_default()
    });
    if executable.is_empty() {
        bail!("xtask cannot read its own executable");
    }
    let mut text = format!("{executable}\n{}\n", toml::to_string(library)?);
    for dependency in config.dependencies(library)? {
        text.push_str(&toml::to_string(dependency)?);
    }
    for item in std::iter::once(library).chain(config.dependencies(library)?) {
        for path in item.own_paths() {
            text.push_str(&sha256(&std::fs::read(&path).with_context(|| path.display().to_string())?));
            text.push('\n');
        }
    }
    for locked in lock.packages.iter().filter(|locked| locked.version == version) {
        text.push_str(&format!("{} {}\n", locked.name, locked.sha256));
    }
    Ok(sha256(text.as_bytes()))
}

pub fn items(config: &Config, lock: &Lock, version: &str, library: &Library) -> Result<Items> {
    let path = crate::config::cache().join("items").join(version).join(&library.name);
    let key = cache_key(config, lock, version, library)?;
    if let Ok(text) = std::fs::read_to_string(&path) {
        let mut lines = text.lines();
        if lines.next() == Some(key.as_str()) {
            let mut items = Items::new();
            for line in lines {
                let (hash, name) = line.split_once(' ').ok_or_else(|| anyhow!("{} is damaged", path.display()))?;
                items.insert(name.to_string(), u64::from_str_radix(hash, 16)?);
            }
            return Ok(items);
        }
    }
    let items = generate_items(config, version, library)?;
    let mut text = key + "\n";
    for (name, hash) in &items {
        text.push_str(&format!("{hash:016x} {name}\n"));
    }
    std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow!("no cache folder"))?)?;
    std::fs::write(&path, text)?;
    Ok(items)
}

fn generate_items(config: &Config, version: &str, library: &Library) -> Result<Items> {
    let code = builder(config, version, library)?.generate().map_err(|e| anyhow!("bindgen: {e}"))?.to_string();
    let mut file = syn::parse_file(&code)?;
    let mut items = Items::new();
    for (name, text) in texts(&mut file) {
        let digest = Sha256::digest(text.as_bytes());
        items.insert(name, u64::from_be_bytes(digest[..8].try_into()?));
    }
    Ok(items)
}

pub fn item_texts(config: &Config, version: &str, library: &Library) -> Result<BTreeMap<String, String>> {
    let code = builder(config, version, library)?.generate().map_err(|e| anyhow!("bindgen: {e}"))?.to_string();
    Ok(texts(&mut syn::parse_file(&code)?).into_iter().collect())
}

fn texts(file: &mut syn::File) -> Vec<(String, String)> {
    syn::visit_mut::VisitMut::visit_file_mut(&mut Unnamed, file);
    let mut resolved = Resolved::default();
    for item in &file.items {
        match item {
            syn::Item::Type(alias) if alias.generics.params.is_empty() => {
                resolved.aliases.insert(alias.ident.to_string(), (*alias.ty).clone());
            }
            syn::Item::Struct(s) => match &s.fields {
                syn::Fields::Unnamed(fields)
                    if fields.unnamed.len() == 1 && s.attrs.iter().any(|a| a.to_token_stream().to_string().contains("transparent")) =>
                {
                    resolved.aliases.insert(s.ident.to_string(), fields.unnamed[0].ty.clone());
                    resolved.newtypes.insert(s.ident.to_string());
                }
                syn::Fields::Named(fields)
                    if fields.named.len() == 1 && fields.named[0].ident.as_ref().is_some_and(|ident| ident == "_unused") =>
                {
                    resolved.opaque.insert(s.ident.to_string());
                    resolved.records.insert(s.ident.to_string());
                }
                _ => {
                    resolved.records.insert(s.ident.to_string());
                }
            },
            syn::Item::Union(u) => {
                resolved.records.insert(u.ident.to_string());
            }
            _ => {}
        }
    }
    let names: Vec<String> = file.items.iter().flat_map(keyed).map(|(name, _)| name).collect();
    syn::visit_mut::VisitMut::visit_file_mut(&mut resolved, file);
    names
        .into_iter()
        .zip(file.items.iter().flat_map(keyed))
        // A substituted type keeps its own token groups, so equal code prints apart until it is tokenized again.
        .map(|(name, (_, text))| (name, text.parse::<proc_macro2::TokenStream>().map_or(text.clone(), |tokens| tokens.to_string())))
        .collect()
}

// The ABI check compares types after typedefs, newtype enums and the C integer names of 32-bit ARM, and constants by value.
// A pointer to void or to any struct or union is the same to it, also when the struct is opaque in one version.
#[derive(Default)]
struct Resolved {
    aliases: BTreeMap<String, syn::Type>,
    newtypes: std::collections::BTreeSet<String>,
    opaque: std::collections::BTreeSet<String>,
    records: std::collections::BTreeSet<String>,
    depth: usize,
}

fn primitive(name: &str) -> Option<&'static str> {
    Some(match name {
        "c_char" | "c_uchar" => "u8",
        "c_schar" => "i8",
        "c_short" => "i16",
        "c_ushort" => "u16",
        "c_int" | "c_long" => "i32",
        "c_uint" | "c_ulong" => "u32",
        "c_longlong" => "i64",
        "c_ulonglong" => "u64",
        "c_float" => "f32",
        "c_double" => "f64",
        _ => return None,
    })
}

impl syn::visit_mut::VisitMut for Resolved {
    fn visit_type_mut(&mut self, ty: &mut syn::Type) {
        if let syn::Type::Path(path) = ty {
            let last = path.path.segments.last().map(|segment| segment.ident.to_string()).unwrap_or_default();
            if let Some(name) = primitive(&last).filter(|_| path.path.segments.len() > 1) {
                *ty = syn::parse_str(name).expect("a primitive type parses");
                return;
            }
            if let (None, Some(ident)) = (&path.qself, path.path.get_ident()) {
                if self.opaque.contains(&ident.to_string()) {
                    *ty = syn::parse_quote!(Record);
                    return;
                }
                // A depth limit, because a header can declare a typedef through itself in a struct.
                if let Some(target) = self.aliases.get(&ident.to_string()).filter(|_| self.depth < 16) {
                    *ty = target.clone();
                    self.depth += 1;
                    self.visit_type_mut(ty);
                    self.depth -= 1;
                    return;
                }
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }

    fn visit_type_ptr_mut(&mut self, pointer: &mut syn::TypePtr) {
        syn::visit_mut::visit_type_ptr_mut(self, pointer);
        if let syn::Type::Path(path) = &*pointer.elem {
            let void = path.path.segments.last().is_some_and(|segment| segment.ident == "c_void");
            if void || path.path.get_ident().is_some_and(|ident| self.records.contains(&ident.to_string())) {
                *pointer.elem = syn::parse_quote!(Record);
            }
        }
    }

    fn visit_item_const_mut(&mut self, item: &mut syn::ItemConst) {
        syn::visit_mut::visit_item_const_mut(self, item);
        *item.ty = syn::parse_quote!(_);
    }

    fn visit_impl_item_const_mut(&mut self, item: &mut syn::ImplItemConst) {
        syn::visit_mut::visit_impl_item_const_mut(self, item);
        item.ty = syn::parse_quote!(_);
    }

    fn visit_item_type_mut(&mut self, item: &mut syn::ItemType) {
        syn::visit_mut::visit_item_type_mut(self, item);
        if let syn::Type::Path(path) = &*item.ty
            && path.path.get_ident().is_some_and(|ident| self.records.contains(&ident.to_string()))
        {
            *item.ty = syn::parse_quote!(Record);
        }
    }

    fn visit_expr_mut(&mut self, expr: &mut syn::Expr) {
        syn::visit_mut::visit_expr_mut(self, expr);
        if let syn::Expr::Call(call) = expr {
            let newtype = matches!(&*call.func, syn::Expr::Path(path) if path.path.get_ident().is_some_and(|ident| self.newtypes.contains(&ident.to_string())));
            if newtype && call.args.len() == 1 {
                *expr = call.args[0].clone();
            }
        }
    }
}
