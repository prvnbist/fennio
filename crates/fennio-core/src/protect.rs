//! Paths that fennio never removes, moves or replaces with a folder.

use std::path::{Component, Path};

use crate::{Context, Error, ErrorCode, Result};

const HOME_FOLDERS: &[&str] = &[
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
    ".ssh",
    ".config",
];

/// Everything inside these belongs to the system.
const SYSTEM_TREES: &[&str] = &[
    "/System",
    "/bin",
    "/sbin",
    "/usr",
    "/dev",
    "/etc",
    "/private/etc",
];

/// Only these folders themselves are protected, not what is inside them.
const SYSTEM_FOLDERS: &[&str] = &[
    "/Applications",
    "/Library",
    "/Users",
    "/Volumes",
    "/cores",
    "/opt",
    "/opt/homebrew",
    "/private",
    "/private/tmp",
    "/private/var",
    "/tmp",
    "/usr/local",
    "/var",
];

/// Refuses paths whose loss would be a disaster. `path` must come from
/// [`Context::resolve_entry`], so that `..` and symlinked parents are gone.
pub fn check_removable(ctx: &Context, path: &Path) -> Result<()> {
    match reason(ctx, path) {
        None => Ok(()),
        Some(why) => Err(Error::new(
            ErrorCode::ProtectedPath,
            format!("refusing to remove {}: {why}", path.display()),
        )
        .hint("Name the specific files or folders to remove instead.")),
    }
}

fn reason(ctx: &Context, path: &Path) -> Option<&'static str> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Some("the path was not resolved");
    }
    if path.parent().is_none() {
        return Some("it is the whole disk");
    }
    if ctx.cwd().starts_with(path) {
        return Some("it contains the working folder");
    }
    if ctx.data_dir().starts_with(path) || path.starts_with(ctx.data_dir()) {
        return Some("it holds fennio's own history");
    }
    if let Some(home) = ctx.home() {
        if home.starts_with(path) {
            return Some("it contains your home folder");
        }
        if let Ok(rest) = path.strip_prefix(home) {
            let mut parts = rest.components();
            if let (Some(Component::Normal(name)), None) = (parts.next(), parts.next())
                && HOME_FOLDERS.iter().any(|f| name.eq_ignore_ascii_case(f))
            {
                return Some("it is a standard folder in your home");
            }
        }
    }
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(n) if n.eq_ignore_ascii_case(".git")))
    {
        return Some("it holds a repository's history");
    }
    let is = |other: &str| path.as_os_str().eq_ignore_ascii_case(other);
    if SYSTEM_FOLDERS.iter().any(|f| is(f)) {
        return Some("it is a system folder");
    }
    if SYSTEM_TREES.iter().any(|t| path.starts_with(t)) && !path.starts_with("/usr/local") {
        return Some("it belongs to the system");
    }
    if path.parent() == Some(Path::new("/Volumes")) {
        return Some("it is a whole volume");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // These only ever call the check. Nothing here removes anything.
    #[test]
    fn protects_what_matters() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let project = base.join("project/src");
        std::fs::create_dir_all(&project).unwrap();
        let ctx = Context::new(&project, &base.join("data")).unwrap();
        let home = ctx.home().unwrap().to_owned();

        let refused = [
            Path::new("/").to_owned(),
            "/Users".into(),
            "/System/Library".into(),
            "/usr/bin/git".into(),
            "/Volumes/Backup".into(),
            "/private/tmp".into(),
            home.clone(),
            home.join("Documents"),
            home.join("documents"),
            home.join("Library"),
            project.clone(),
            base.join("project"),
            base.clone(),
            base.join("other/.git"),
            base.join("other/.git/config"),
            base.join("data"),
            base.join("data/blobs"),
            base.join("project/src/../.."),
            "relative".into(),
        ];
        for path in refused {
            let result = check_removable(&ctx, &path);
            assert_eq!(
                result.map_err(|e| e.code),
                Err(ErrorCode::ProtectedPath),
                "{}",
                path.display()
            );
        }

        let allowed = [
            project.join("main.rs"),
            base.join("project/target"),
            base.join("other"),
            base.join("project/.gitignore"),
            home.join("Documents/old.txt"),
            "/usr/local/bin/thing".into(),
            "/Volumes/Backup/file".into(),
        ];
        for path in allowed {
            assert!(check_removable(&ctx, &path).is_ok(), "{}", path.display());
        }
    }
}
