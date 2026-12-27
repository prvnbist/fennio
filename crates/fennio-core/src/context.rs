use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::{Error, ErrorCode, Result, store::Store};

/// Where an operation runs and what it may touch. Every path that comes from a
/// caller must go through one of the `resolve` methods, because they enforce
/// the folder limits that the MCP server relies on.
#[derive(Debug, Clone)]
pub struct Context {
    cwd: PathBuf,
    home: Option<PathBuf>,
    data_dir: PathBuf,
    roots: Option<Vec<PathBuf>>,
    read_only: bool,
    helper: Option<PathBuf>,
}

impl Context {
    /// `data_dir` holds history, checkpoints and logs.
    pub fn new(cwd: &Path, data_dir: &Path) -> Result<Self> {
        let cwd = fs::canonicalize(cwd).map_err(|e| Error::io(cwd, &e))?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .and_then(|p| fs::canonicalize(p).ok());
        let mut ctx = Self {
            cwd,
            home,
            data_dir: data_dir.to_owned(),
            roots: None,
            read_only: false,
            helper: None,
        };
        // Links are followed so that the folder can be recognised and protected.
        // It need not be usable: reading files works without it.
        if let Ok(real) = ctx.resolve_new(data_dir) {
            ctx.data_dir = real;
        }
        Ok(ctx)
    }

    /// `FENNIO_DATA_DIR`, or the standard folder for this user.
    pub fn default_data_dir() -> Result<PathBuf> {
        if let Some(dir) = std::env::var_os("FENNIO_DATA_DIR").filter(|d| !d.is_empty()) {
            let dir = PathBuf::from(dir);
            return if dir.is_absolute() {
                Ok(dir)
            } else {
                Err(Error::invalid("FENNIO_DATA_DIR must be an absolute path"))
            };
        }
        std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Library/Application Support/fennio"))
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                Error::invalid("HOME is not set").hint("Set HOME, or set FENNIO_DATA_DIR.")
            })
    }

    /// Limits every path to these folders.
    pub fn with_roots(mut self, roots: &[PathBuf]) -> Result<Self> {
        let roots = roots
            .iter()
            .map(|root| {
                let full =
                    fs::canonicalize(self.absolute(root)).map_err(|e| Error::io(root, &e))?;
                if full.is_dir() {
                    Ok(full)
                } else {
                    Err(Error::invalid(format!(
                        "{} is not a folder",
                        root.display()
                    )))
                }
            })
            .collect::<Result<Vec<_>>>()?;
        if roots.is_empty() {
            return Err(Error::invalid("at least one root folder is needed"));
        }
        self.roots = Some(roots);
        Ok(self)
    }

    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// The `fennio` program, needed to run background jobs.
    pub fn with_helper(mut self, program: &Path) -> Self {
        self.helper = Some(program.to_owned());
        self
    }

    pub fn helper(&self) -> Result<&Path> {
        self.helper.as_deref().ok_or_else(|| {
            Error::new(
                ErrorCode::Unsupported,
                "background jobs need the fennio program",
            )
        })
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn roots(&self) -> Option<&[PathBuf]> {
        self.roots.as_deref()
    }

    pub fn store(&self) -> Result<Store> {
        Store::open(&self.data_dir)
    }

    /// Call first in every operation that changes something.
    pub fn ensure_writable(&self) -> Result<()> {
        if self.read_only {
            return Err(Error::new(ErrorCode::ReadOnly, "this session is read-only")
                .hint("Restart fennio without `--read-only` to make changes."));
        }
        Ok(())
    }

    /// An existing path with every symlink followed. Use it for contents.
    pub fn resolve(&self, path: &Path) -> Result<PathBuf> {
        let full = self.absolute(path);
        let real = fs::canonicalize(&full).map_err(|e| self.lookup_error(path, &e))?;
        self.check_root(path, real)
    }

    /// An existing path with symlinks followed except in the last part. Use it
    /// to move, remove or describe the entry itself.
    pub fn resolve_entry(&self, path: &Path) -> Result<PathBuf> {
        let full = self.absolute(path);
        let (Some(parent), Some(Component::Normal(name))) =
            (full.parent(), full.components().next_back())
        else {
            return self.resolve(path);
        };
        let parent = fs::canonicalize(parent).map_err(|e| self.lookup_error(path, &e))?;
        let entry = parent.join(name);
        fs::symlink_metadata(&entry).map_err(|e| self.lookup_error(path, &e))?;
        self.check_root(path, entry)
    }

    /// A path that may not exist yet. Existing symlinks are followed, so the
    /// result is where a write would really land.
    pub fn resolve_new(&self, path: &Path) -> Result<PathBuf> {
        let full = self.absolute(path);
        let mut missing = Vec::new();
        let mut current = full.as_path();
        loop {
            match fs::canonicalize(current) {
                Ok(real) => {
                    let target = missing.iter().rev().fold(real, |p, name| p.join(name));
                    return self.check_root(path, target);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if fs::symlink_metadata(current).is_ok() {
                        return Err(Error::new(
                            ErrorCode::NotFound,
                            format!("{} is a broken symlink", current.display()),
                        ));
                    }
                    match (current.components().next_back(), current.parent()) {
                        (Some(Component::Normal(name)), Some(parent)) => {
                            missing.push(name.to_owned());
                            current = parent;
                        }
                        _ => return Err(self.lookup_error(path, &e)),
                    }
                }
                Err(e) => return Err(self.lookup_error(path, &e)),
            }
        }
    }

    /// The form of a path to show: relative when inside the working folder.
    pub fn show(&self, path: &Path) -> PathBuf {
        match path.strip_prefix(&self.cwd) {
            Ok(rest) if rest.as_os_str().is_empty() => PathBuf::from("."),
            Ok(rest) => rest.to_owned(),
            Err(_) => path.to_owned(),
        }
    }

    fn absolute(&self, path: &Path) -> PathBuf {
        self.cwd.join(path)
    }

    fn lookup_error(&self, path: &Path, error: &io::Error) -> Error {
        // Without this, a limited session could tell which outside paths exist.
        if let Some(roots) = &self.roots {
            let full = self.absolute(path);
            let plain = !full.components().any(|c| c == Component::ParentDir);
            if !(plain && roots.iter().any(|root| full.starts_with(root))) {
                return self.outside(path);
            }
        }
        let mapped = Error::io(path, error);
        if path.starts_with("~") {
            return mapped.hint("`~` is not expanded. Use the full path.");
        }
        mapped
    }

    fn check_root(&self, asked: &Path, real: PathBuf) -> Result<PathBuf> {
        match &self.roots {
            Some(roots) if !roots.iter().any(|root| real.starts_with(root)) => {
                Err(self.outside(asked))
            }
            _ => Ok(real),
        }
    }

    fn outside(&self, path: &Path) -> Error {
        let allowed: Vec<_> = self
            .roots
            .iter()
            .flatten()
            .map(|r| r.display().to_string())
            .collect();
        Error::new(
            ErrorCode::OutsideRoot,
            format!("{} is outside the allowed folders", path.display()),
        )
        .hint(format!("Allowed: {}", allowed.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let (root, outside) = (base.join("root"), base.join("outside"));
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(outside.join("secret"), "s").unwrap();
        symlink(outside.join("secret"), root.join("link")).unwrap();
        symlink(&outside, root.join("linkdir")).unwrap();
        symlink(root.join("gone"), root.join("broken")).unwrap();
        Fixture {
            _dir: dir,
            root,
            outside,
        }
    }

    fn limited(f: &Fixture) -> Context {
        Context::new(&f.root, &f.root.join("data"))
            .unwrap()
            .with_roots(std::slice::from_ref(&f.root))
            .unwrap()
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> ErrorCode {
        result.unwrap_err().code
    }

    #[test]
    fn escapes_are_refused() {
        let f = fixture();
        let ctx = limited(&f);
        for path in ["../outside/secret", "link", "linkdir/secret", "../nothing"] {
            assert_eq!(
                code(ctx.resolve(path.as_ref())),
                ErrorCode::OutsideRoot,
                "{path}"
            );
        }
        for path in ["../outside/new", "linkdir/new", "linkdir/a/b", "link"] {
            assert_eq!(
                code(ctx.resolve_new(path.as_ref())),
                ErrorCode::OutsideRoot,
                "{path}"
            );
        }
        assert_eq!(
            code(ctx.resolve_entry("linkdir/secret".as_ref())),
            ErrorCode::OutsideRoot
        );
        assert_eq!(code(ctx.resolve(&f.outside)), ErrorCode::OutsideRoot);
    }

    #[test]
    fn storage_is_recognised_through_a_link() {
        let f = fixture();
        let ctx = Context::new(&f.root, &f.root.join("linkdir/data")).unwrap();
        assert_eq!(ctx.data_dir(), f.outside.join("data"));
        assert!(crate::protect::check_removable(&ctx, &f.outside.join("data")).is_err());
    }

    #[test]
    fn a_link_itself_can_be_named() {
        let f = fixture();
        assert_eq!(
            limited(&f).resolve_entry("link".as_ref()).unwrap(),
            f.root.join("link")
        );
    }

    #[test]
    fn new_paths_keep_missing_parts() {
        let f = fixture();
        let ctx = limited(&f);
        assert_eq!(
            ctx.resolve_new("sub/x/y.txt".as_ref()).unwrap(),
            f.root.join("sub/x/y.txt")
        );
        assert!(ctx.resolve_new("nope/../../outside/x".as_ref()).is_err());
        assert_eq!(
            code(ctx.resolve_new("broken".as_ref())),
            ErrorCode::NotFound
        );
    }

    #[test]
    fn a_sibling_with_the_same_prefix_is_outside() {
        let f = fixture();
        let sibling = f.root.with_file_name("root-other");
        fs::create_dir(&sibling).unwrap();
        assert_eq!(code(limited(&f).resolve(&sibling)), ErrorCode::OutsideRoot);
    }

    #[test]
    fn shows_relative_paths() {
        let f = fixture();
        let ctx = limited(&f);
        assert_eq!(ctx.show(&f.root.join("a.txt")), Path::new("a.txt"));
        assert_eq!(ctx.show(&f.root), Path::new("."));
        assert_eq!(ctx.show(&f.outside), f.outside);
    }
}
