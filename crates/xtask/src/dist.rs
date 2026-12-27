//! Builds everything a release needs into `dist/`. Publishes nothing.
//!
//! ```text
//! dist/fennio-TARGET.tar.gz          the program, licence and README
//! dist/fennio-TARGET.tar.gz.sha256   its checksum, for the install script
//! dist/fennio.rb                     the Homebrew formula
//! dist/npm/NAME/                     three npm packages, ready to publish
//! ```

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use clap::CommandFactory;
use serde_json::Value;

use crate::{Result, read, root, write};

struct Target {
    /// Rust's name for the kind of Mac.
    triple: &'static str,
    npm: &'static str,
}

const ARM: Target = Target {
    triple: "aarch64-apple-darwin",
    npm: "fennio-darwin-arm64",
};
const INTEL: Target = Target {
    triple: "x86_64-apple-darwin",
    npm: "fennio-darwin-x64",
};

/// `url` is the folder the archives will be downloaded from. Tests pass a
/// `file://` address.
pub fn run(url: Option<&str>) -> Result {
    let root = root().canonicalize()?;
    let dist = root.join("dist");
    let version = version()?;
    let url = match url {
        Some(url) => url.trim_end_matches('/').to_owned(),
        None => format!("https://github.com/prvnbist/fennio/releases/download/v{version}"),
    };
    if dist.exists() {
        fs::remove_dir_all(&dist)?;
    }
    fs::create_dir_all(&dist)?;

    let arm = build(&root, &dist, &version, &ARM)?;
    let intel = build(&root, &dist, &version, &INTEL)?;
    write(
        &dist.join("fennio.rb"),
        &formula(&version, &url, &arm, &intel),
    )?;

    let main = npm_package(&root, &dist, &version, "fennio")?;
    fs::create_dir_all(main.join("bin"))?;
    fs::copy(
        root.join("npm/fennio/bin/fennio.js"),
        main.join("bin/fennio.js"),
    )?;
    println!("fennio {version} is ready in {}", dist.display());
    Ok(())
}

fn version() -> Result<String> {
    fennio::cli::Cli::command()
        .get_version()
        .map(str::to_owned)
        .ok_or_else(|| "the program has no version".into())
}

/// Builds one program and packs it. Returns the archive's checksum.
fn build(root: &Path, dist: &Path, version: &str, target: &Target) -> Result<String> {
    let triple = target.triple;
    call(
        Command::new("cargo")
            .args(["build", "--release", "--locked", "--package", "fennio"])
            .args(["--target", triple])
            .current_dir(root),
    )?;
    let folder = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("target"), |dir| root.join(dir));
    let program = folder.join(triple).join("release/fennio");

    let name = format!("fennio-{triple}");
    let stage = dist.join(&name);
    fs::create_dir_all(&stage)?;
    fs::copy(&program, stage.join("fennio"))?;
    for file in ["LICENSE", "README.md"] {
        fs::copy(root.join(file), stage.join(file))?;
    }
    let archive = format!("{name}.tar.gz");
    call(
        Command::new("tar")
            .args(["--no-mac-metadata", "-czf", &archive, &name])
            .current_dir(dist),
    )?;
    fs::remove_dir_all(&stage)?;

    let line = call(
        Command::new("shasum")
            .args(["-a", "256", &archive])
            .current_dir(dist),
    )?;
    write(&dist.join(format!("{archive}.sha256")), &line)?;

    let package = npm_package(root, dist, version, target.npm)?;
    fs::create_dir_all(package.join("bin"))?;
    fs::copy(&program, package.join("bin/fennio"))?;

    let sum = line.split_whitespace().next().unwrap_or_default();
    Ok(sum.to_owned())
}

/// Copies a package from `npm/` and fills in the version.
fn npm_package(root: &Path, dist: &Path, version: &str, name: &str) -> Result<PathBuf> {
    let folder = dist.join("npm").join(name);
    let manifest = read(&root.join("npm").join(name).join("package.json"))?;
    let manifest = with_version(&manifest, version)?;
    write(&folder.join("package.json"), &manifest)?;
    fs::copy(root.join("LICENSE"), folder.join("LICENSE"))?;
    let own_readme = root.join("npm").join(name).join("README.md");
    let readme = if own_readme.exists() {
        own_readme
    } else {
        root.join("README.md")
    };
    fs::copy(readme, folder.join("README.md"))?;
    Ok(folder)
}

/// The three packages always have the same version.
fn with_version(manifest: &str, version: &str) -> Result<String> {
    let mut json: Value = serde_json::from_str(manifest)?;
    json["version"] = version.into();
    if let Some(programs) = json
        .get_mut("optionalDependencies")
        .and_then(Value::as_object_mut)
    {
        for (_, wanted) in programs.iter_mut() {
            *wanted = version.into();
        }
    }
    Ok(serde_json::to_string_pretty(&json)? + "\n")
}

fn formula(version: &str, url: &str, arm: &str, intel: &str) -> String {
    format!(
        r##"# Written by `cargo xtask dist` for each release. Do not edit.
class Fennio < Formula
  desc "File tools for AI agents"
  homepage "https://github.com/prvnbist/fennio"
  if Hardware::CPU.arm?
    url "{url}/fennio-{}.tar.gz"
    sha256 "{arm}"
  else
    url "{url}/fennio-{}.tar.gz"
    sha256 "{intel}"
  end
  version "{version}"
  license "MIT"

  depends_on :macos

  def install
    bin.install "fennio"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/fennio --version")
  end
end
"##,
        ARM.triple, INTEL.triple
    )
}

/// Runs a program and returns what it printed. Its errors stay visible.
fn call(command: &mut Command) -> Result<String> {
    let output = command.stderr(std::process::Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(format!("{command:?} failed ({})", output.status).into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_npm_package_gets_the_version() {
        let main = read(&root().join("npm/fennio/package.json")).unwrap();
        let json: Value = serde_json::from_str(&with_version(&main, "1.2.3").unwrap()).unwrap();
        assert_eq!(json["version"], "1.2.3");
        for target in [ARM, INTEL] {
            assert_eq!(json["optionalDependencies"][target.npm], "1.2.3");
            let own = read(&root().join("npm").join(target.npm).join("package.json")).unwrap();
            let own: Value = serde_json::from_str(&own).unwrap();
            assert_eq!(own["name"], target.npm);
        }
        // Install scripts are often blocked, so there must be none.
        assert!(json.get("scripts").is_none());
    }

    #[test]
    fn formula_names_both_archives() {
        let text = formula("1.2.3", "https://example.com/v1.2.3", "aaa", "bbb");
        assert!(text.contains("https://example.com/v1.2.3/fennio-aarch64-apple-darwin.tar.gz"));
        assert!(text.contains("https://example.com/v1.2.3/fennio-x86_64-apple-darwin.tar.gz"));
        assert!(text.contains("#{bin}/fennio"));
    }
}
