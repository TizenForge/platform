mod config;
mod cpio;
mod diff;
mod emit;
mod exports;
mod fetch;
mod generate;
mod since;
mod sonames;

use anyhow::{Result, bail};

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let check = args.iter().any(|arg| arg == "--check");
    args.retain(|arg| arg != "--check");
    let root = args.iter().find_map(|arg| arg.strip_prefix("--root=")).map(std::path::PathBuf::from);
    args.retain(|arg| !arg.starts_with("--root="));
    let config = config::load()?;
    let name = args.get(1);
    let selected: Vec<&config::Library> = config.libraries.iter().filter(|library| name.is_none_or(|name| &library.name == name)).collect();
    if let Some(name) = name
        && selected.is_empty()
    {
        bail!("{name} is not a library of xtask/bindgen.toml");
    }
    match args.first().map(String::as_str) {
        Some("pin") => fetch::pin(&config),
        Some("fetch") => fetch::fetch(&config, &mut config::load_lock()?, &selected, name.is_none()),
        Some("diff") => match args.get(2) {
            Some(item) => diff::show(&config, selected[0], item),
            None => {
                for library in selected {
                    diff::diff(&config, library)?;
                }
                Ok(())
            }
        },
        Some("bindgen") => {
            let mut outputs = Vec::new();
            let mut failed = Vec::new();
            for library in config.with_dependencies(&selected)? {
                match emit::render(&config, library) {
                    Ok(output) => outputs.push(output),
                    Err(error) => {
                        println!("{error:#}");
                        failed.push(library.name.as_str());
                    }
                }
            }
            if !failed.is_empty() {
                bail!("nothing written, these libraries failed: {}", failed.join(", "));
            }
            let mut same = true;
            for output in &outputs {
                same &= emit::output(&output.path, &output.text, check)?;
            }
            same &= emit::write_lib(&config, check)?;
            if !same {
                bail!("the generated files are out of date: run `cargo xtask bindgen`");
            }
            Ok(())
        }
        Some("exports") => {
            let Some(root) = root else {
                bail!("exports needs --root=<a copy of the / of a TV>, for example ~/.cache/tizenforge/system/<id>")
            };
            exports::exports(&config, &root, &selected)
        }
        Some("sonames") => sonames::sonames(&config, &selected),
        _ => bail!(
            "usage: cargo xtask pin | fetch [library] | diff [library [item]] | bindgen [--check] [library] | exports --root=<path> [library] | sonames [library]"
        ),
    }
}
