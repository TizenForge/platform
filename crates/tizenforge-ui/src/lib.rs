#![doc = include_str!("../README.md")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The library for `slint_build::CompilerConfiguration::with_library_paths`. An app imports it as `@tizenforge`.
pub fn library_paths() -> HashMap<String, PathBuf> {
    HashMap::from([("tizenforge".into(), Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/tizenforge.slint"))])
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_library_file_exists() {
        assert!(super::library_paths()["tizenforge"].is_file());
    }
}
