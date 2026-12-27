//! Project tasks, run as `cargo xtask NAME`.

mod dist;
mod examples;
mod reference;

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "usage:
  cargo xtask docs            write the generated reference pages
  cargo xtask docs --check    fail if they are out of date
  cargo xtask examples        print every shell example in the docs
  cargo xtask dist [--url U]  build everything a release needs into dist/";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["docs"] => reference::write(),
        ["docs", "--check"] => reference::check(),
        ["examples"] => examples::print(),
        ["dist"] => dist::run(None),
        ["dist", "--url", url] => dist::run(Some(url)),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(error) = result {
        eprintln!("error: {error}");
        std::process::exit(3);
    }
}

/// The top of the repository.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()).into())
}

/// Writes a file, creating its folder first.
fn write(path: &Path, text: &str) -> Result {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()).into())
}
