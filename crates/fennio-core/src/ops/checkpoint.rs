//! Snapshots of a folder.
//!
//! A checkpoint folder holds `manifest.json`, which lists every entry, and
//! `files/N`, the contents of entry number N. Contents are kept apart from
//! their names so that permissions, long paths and names that differ only in
//! case need no care.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::CString,
    fs::{self, File, Metadata},
    io::{self, BufReader, BufWriter, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    thread,
};

use ignore::{
    Match, WalkBuilder,
    gitignore::{Gitignore, GitignoreBuilder},
};
use serde::{Deserialize, Serialize};

use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{
        Checkpoint, CheckpointCreateRequest, CheckpointDiffRequest, CheckpointDiffResponse,
        CheckpointListRequest, CheckpointListResponse, CheckpointRestoreRequest, DifferenceKind,
        Page, PathDifference, Truncation,
    },
    fsio,
    limits::{DEFAULT_RESULTS, paginate},
    protect,
    store::{NewCheckpoint, Store},
    timefmt,
};

/// Copying more than this is worth a warning.
const LARGE_COPY: u64 = 50 * 1024 * 1024;
/// Some disks record times to the nearest two seconds, so a file changed this
/// shortly before the snapshot could change again without its times showing it.
const TIME_STEP_SECS: i64 = 2;

// ---------------------------------------------------------------- snapshot

/// What a checkpoint holds. Every path is relative to its folder.
#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    /// Parents come before what is inside them.
    entries: Vec<Entry>,
    /// Found but left out: ignored files, repositories, sockets. A folder
    /// stands for everything inside it.
    skipped: BTreeSet<PathBuf>,
    /// Known not to exist, even though ignore rules might hide them later.
    absent: Vec<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    mode: u32,
    item: Item,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Item {
    Dir,
    Link(PathBuf),
    File {
        /// The name in `files/`.
        copy: usize,
        size: u64,
        stamp: Stamp,
        /// False when an equal stamp does not prove equal contents.
        settled: bool,
    },
}

/// Changes whenever a file does, on disks with precise times.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(meta: &Metadata) -> Self {
        Self {
            inode: meta.ino(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

struct Snapshot<'a> {
    root: &'a Path,
    all: bool,
    label: Option<String>,
    /// Existing paths to include even if they are ignored.
    include: &'a [PathBuf],
    absent: Vec<PathBuf>,
}

impl Snapshot<'_> {
    fn take(self, store: &Store) -> Result<(Checkpoint, Manifest)> {
        let dir = store.new_checkpoint_dir()?;
        let saved = self.fill(store, &dir);
        if saved.is_err() {
            // The first error matters more than one from cleaning up.
            let _ = store.discard_checkpoint_dir(&dir);
        }
        saved
    }

    fn fill(self, store: &Store, dir: &Path) -> Result<(Checkpoint, Manifest)> {
        let started = timefmt::now();
        let mut paths = walk(self.root, self.all, store.dir())?;
        for path in self.include {
            paths.extend(path.ancestors().map(Path::to_owned));
        }
        paths.remove(Path::new(""));

        let mut entries = Vec::with_capacity(paths.len());
        for path in paths {
            let full = self.root.join(&path);
            let Some(meta) = lstat(&full)? else { continue };
            let kind = meta.file_type();
            let item = if kind.is_dir() {
                Item::Dir
            } else if kind.is_symlink() {
                Item::Link(fs::read_link(&full).map_err(|e| Error::io(&full, &e))?)
            } else if kind.is_file() {
                Item::File {
                    copy: entries.len(),
                    size: meta.len(),
                    stamp: Stamp::of(&meta),
                    settled: meta.ctime() < started - TIME_STEP_SECS,
                }
            } else {
                continue;
            };
            entries.push(Entry {
                path,
                mode: mode_of(&meta),
                item,
            });
        }

        let files = dir.join("files");
        fs::create_dir(&files).map_err(|e| Error::io(&files, &e))?;
        // A file may be deleted between listing and copying it.
        let copied = in_parallel(&mut entries, |entry| {
            copy_in(&self.root.join(&entry.path), entry, &files)
        })?;
        let copied_bytes = copied.iter().flatten().sum();
        let mut present = copied.iter().map(Option::is_some);
        entries.retain(|_| present.next().unwrap_or(false));

        let skipped = left_out(self.root, &entries)?;
        let (count, bytes) = entries.iter().fold((0, 0), |(n, total), e| match e.item {
            Item::Dir => (n, total),
            Item::Link(_) => (n + 1, total),
            Item::File { size, .. } => (n + 1, total + size),
        });
        let manifest = Manifest {
            entries,
            skipped,
            absent: self.absent,
        };
        manifest.save(dir)?;
        let checkpoint = store.add_checkpoint(&NewCheckpoint {
            root: self.root.to_owned(),
            label: self.label,
            files: count,
            bytes,
            copied_bytes,
            all: self.all,
            dir: dir.to_owned(),
        })?;
        Ok((checkpoint, manifest))
    }
}

impl Manifest {
    fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join("manifest.json");
        let mut out = BufWriter::new(File::create(&path).map_err(|e| Error::io(&path, &e))?);
        serde_json::to_writer(&mut out, self).map_err(|e| {
            Error::new(
                ErrorCode::Unsupported,
                format!("the snapshot could not be recorded: {e}"),
            )
        })?;
        out.flush().map_err(|e| Error::io(&path, &e))
    }

    fn load(dir: &Path) -> Result<Self> {
        let damaged = |why: String| {
            Error::new(
                ErrorCode::Storage,
                format!("the checkpoint is damaged: {why}"),
            )
        };
        let file = File::open(dir.join("manifest.json")).map_err(|e| damaged(e.to_string()))?;
        serde_json::from_reader(BufReader::new(file)).map_err(|e| damaged(e.to_string()))
    }

    /// Whether the checkpoint knows nothing about a path that exists now, so
    /// it must be left alone.
    fn left_out(&self, path: &Path) -> bool {
        path.ancestors().any(|p| self.skipped.contains(p))
    }
}

/// Copies one entry's contents. Returns the bytes copied, or nothing when the
/// file is gone.
fn copy_in(from: &Path, entry: &mut Entry, files: &Path) -> Result<Option<u64>> {
    let Item::File { copy, size, .. } = &mut entry.item else {
        return Ok(Some(0));
    };
    let to = files.join(copy.to_string());
    let copied = match fsio::clone_or_copy(from, &to) {
        Err(e) if e.code == ErrorCode::NotFound && lstat(from)?.is_none() => return Ok(None),
        Err(e) if e.code == ErrorCode::PermissionDenied => {
            return Err(e.hint("Every file must be readable. Fix its permissions, or ignore it."));
        }
        other => other?,
    };
    let meta = fs::symlink_metadata(&to).map_err(|e| Error::io(&to, &e))?;
    // It may have grown since it was listed.
    *size = meta.len();
    let locked = libc::UF_IMMUTABLE | libc::UF_APPEND;
    if std::os::macos::fs::MetadataExt::st_flags(&meta) & locked != 0 {
        // Otherwise the copy could never be deleted.
        let path = c_path(&to)?;
        // SAFETY: `path` is a valid NUL-terminated string.
        unsafe { libc::lchflags(path.as_ptr(), 0) };
    }
    Ok(Some(copied))
}

/// Everything a checkpoint of `root` covers, as relative paths. Includes the
/// empty path, for the folder itself.
fn walk(root: &Path, all: bool, storage: &Path) -> Result<BTreeSet<PathBuf>> {
    let storage = storage.to_owned();
    // Outside a repository, a `.gitignore` higher up has nothing to do with
    // this folder.
    let in_repository = root.ancestors().any(|p| p.join(".git").exists());
    let sidecars = has_sidecars(root)?;
    let walker = WalkBuilder::new(root)
        .standard_filters(false)
        .git_ignore(!all)
        .git_exclude(!all)
        .git_global(!all)
        .parents(!all && in_repository)
        .require_git(false)
        .filter_entry(move |entry| {
            !is_git(entry.path())
                && entry.path() != storage
                && !(sidecars && entry.file_name().as_bytes().starts_with(b"._"))
        })
        .build();
    let mut paths = BTreeSet::new();
    for entry in walker {
        match entry {
            Ok(entry) => {
                if let Ok(path) = entry.path().strip_prefix(root) {
                    paths.insert(path.to_owned());
                }
            }
            Err(e) => match e.io_error().map(io::Error::kind) {
                Some(io::ErrorKind::NotFound) => {}
                Some(io::ErrorKind::PermissionDenied) => {
                    return Err(Error::new(ErrorCode::PermissionDenied, e.to_string()).hint(
                        "Every folder must be readable. Fix its permissions, or ignore it.",
                    ));
                }
                _ => return Err(Error::new(ErrorCode::Io, e.to_string())),
            },
        }
    }
    Ok(paths)
}

/// Whether macOS keeps attributes of `x` in a file `._x` on this disk. Those
/// files come and go with `x` by themselves.
fn has_sidecars(folder: &Path) -> Result<bool> {
    let path = c_path(folder)?;
    // SAFETY: all zeros is a valid `statfs`, `path` is a valid NUL-terminated
    // string, and both outlive the call.
    let (result, info) = unsafe {
        let mut info: libc::statfs = std::mem::zeroed();
        (libc::statfs(path.as_ptr(), &raw mut info), info)
    };
    if result != 0 {
        return Err(Error::io(folder, &io::Error::last_os_error()));
    }
    let name: Vec<u8> = info
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| c.cast_unsigned())
        .collect();
    Ok(name == b"exfat" || name == b"msdos")
}

fn is_git(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
}

/// What is on disk in the folders of a snapshot, but not in the snapshot.
fn left_out(root: &Path, entries: &[Entry]) -> Result<BTreeSet<PathBuf>> {
    let known: HashSet<&Path> = entries.iter().map(|e| e.path.as_path()).collect();
    let folders = entries
        .iter()
        .filter(|e| e.item == Item::Dir)
        .map(|e| e.path.as_path());
    let mut skipped = BTreeSet::new();
    for folder in std::iter::once(Path::new("")).chain(folders) {
        for name in names_in(&root.join(folder))? {
            let path = folder.join(name);
            if !known.contains(path.as_path()) {
                skipped.insert(path);
            }
        }
    }
    Ok(skipped)
}

// -------------------------------------------------------------- comparison

/// One difference between a checkpoint and the folder.
struct Change {
    path: PathBuf,
    /// The entry in the checkpoint.
    was: Option<Entry>,
    /// What is there now.
    now: Option<Now>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Now {
    Dir,
    File,
    Link,
    Other,
}

impl Now {
    fn of(meta: &Metadata) -> Self {
        let kind = meta.file_type();
        if kind.is_dir() {
            Self::Dir
        } else if kind.is_file() {
            Self::File
        } else if kind.is_symlink() {
            Self::Link
        } else {
            Self::Other
        }
    }
}

impl Change {
    fn status(&self) -> DifferenceKind {
        match (&self.was, self.now) {
            (None, _) => DifferenceKind::Added,
            (_, None) => DifferenceKind::Deleted,
            _ => DifferenceKind::Modified,
        }
    }

    fn was_dir(&self) -> bool {
        self.was.as_ref().is_some_and(|e| e.item == Item::Dir)
    }

    /// The path must be emptied before the old entry can be put there. Files
    /// and links can replace each other directly.
    fn must_go_first(&self) -> bool {
        match (&self.was, self.now) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(was), Some(now)) => (was.item == Item::Dir) != (now == Now::Dir),
        }
    }
}

/// All differences, sorted by path.
fn compare(
    root: &Path,
    all: bool,
    manifest: &Manifest,
    files: &Path,
    storage: &Path,
) -> Result<Vec<Change>> {
    let current = match lstat(root)? {
        Some(_) => walk(root, all, storage)?,
        None => BTreeSet::new(),
    };
    let mut changes = Vec::new();

    // Files that need their contents compared.
    let mut unsure = Vec::new();
    // Without this, a folder replaced by a link would be looked through.
    let mut real_folders: HashSet<&Path> = HashSet::new();
    if !current.is_empty() {
        real_folders.insert(Path::new(""));
    }
    for entry in &manifest.entries {
        let path = entry.path.as_path();
        let full = root.join(path);
        let reachable = path.parent().is_some_and(|p| real_folders.contains(p));
        // On most Macs `a` also finds `A`, which is a different name.
        let meta = if reachable && (current.contains(path) || has_exact_name(&full)?) {
            lstat(&full)?
        } else {
            None
        };
        if meta.as_ref().is_some_and(Metadata::is_dir) {
            real_folders.insert(path);
        }
        let same = match &meta {
            None => false,
            Some(meta) => match (&entry.item, Now::of(meta)) {
                (Item::Dir, Now::Dir) => mode_of(meta) == entry.mode,
                (Item::Link(target), Now::Link) => {
                    fs::read_link(&full).map_err(|e| Error::io(&full, &e))? == *target
                }
                (
                    Item::File {
                        copy,
                        size,
                        stamp,
                        settled,
                    },
                    Now::File,
                ) if mode_of(meta) == entry.mode && meta.len() == *size => {
                    if !settled || Stamp::of(meta) != *stamp {
                        unsure.push((full, files.join(copy.to_string()), entry));
                    }
                    true
                }
                _ => false,
            },
        };
        if !same {
            changes.push(Change {
                path: path.to_owned(),
                was: Some(entry.clone()),
                now: meta.as_ref().map(Now::of),
            });
        }
    }
    let equal = in_parallel(&mut unsure, |(now, then, _)| same_contents(now, then))?;
    for ((_, _, entry), equal) in unsure.iter().zip(equal) {
        if !equal {
            changes.push(Change {
                path: entry.path.clone(),
                was: Some((*entry).clone()),
                now: Some(Now::File),
            });
        }
    }

    let known: HashSet<&Path> = manifest.entries.iter().map(|e| e.path.as_path()).collect();
    let rules = OldRules::new(root, manifest, files);
    let mut added = BTreeSet::new();
    for path in current {
        if path.as_os_str().is_empty() || known.contains(path.as_path()) || manifest.left_out(&path)
        {
            continue;
        }
        let Some(meta) = lstat(&root.join(&path))? else {
            continue;
        };
        // Sockets and the like cannot be saved, so they do not count.
        if Now::of(&meta) != Now::Other && (all || !rules.ignored(&path, meta.is_dir())) {
            added.insert(path);
        }
    }
    for path in &manifest.absent {
        if exists_exactly(root, path)? {
            added.insert(path.clone());
        }
    }
    for path in added {
        if let Some(meta) = lstat(&root.join(&path))? {
            changes.push(Change {
                path,
                was: None,
                now: Some(Now::of(&meta)),
            });
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));

    // A new folder counts only if it is empty or holds something that counts.
    // One that holds nothing but ignored files stays.
    let mut kept: Vec<Change> = Vec::with_capacity(changes.len());
    for change in changes.into_iter().rev() {
        let empty_handed = change.was.is_none()
            && change.now == Some(Now::Dir)
            && !kept
                .last()
                .is_some_and(|c| c.path.starts_with(&change.path));
        if !(empty_handed && !names_in(&root.join(&change.path))?.is_empty()) {
            kept.push(change);
        }
    }
    kept.reverse();
    Ok(kept)
}

/// The `.gitignore` files as they were when the checkpoint was taken. If a
/// rule was removed since, the files it hid must still be left alone.
struct OldRules(HashMap<PathBuf, Gitignore>);

impl OldRules {
    fn new(root: &Path, manifest: &Manifest, files: &Path) -> Self {
        let mut rules = HashMap::new();
        for entry in &manifest.entries {
            let Item::File { copy, .. } = entry.item else {
                continue;
            };
            if entry.path.file_name() != Some(".gitignore".as_ref()) {
                continue;
            }
            let folder = entry.path.parent().unwrap_or(Path::new(""));
            let mut builder = GitignoreBuilder::new(root.join(folder));
            // Lines that cannot be understood are skipped, as git does.
            let text = fs::read(files.join(copy.to_string())).unwrap_or_default();
            for line in String::from_utf8_lossy(&text).lines() {
                let _ = builder.add_line(None, line);
            }
            if let Ok(parsed) = builder.build() {
                rules.insert(folder.to_owned(), parsed);
            }
        }
        Self(rules)
    }

    fn ignored(&self, path: &Path, is_dir: bool) -> bool {
        if self.0.is_empty() {
            return false;
        }
        path.ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .any(|p| self.matches(p, is_dir || p != path))
    }

    /// The closest `.gitignore` that says something decides.
    fn matches(&self, path: &Path, is_dir: bool) -> bool {
        for folder in path.ancestors().skip(1) {
            if let Some(rules) = self.0.get(folder) {
                match rules.matched(rules.path().join(relative(path, folder)), is_dir) {
                    Match::None => {}
                    Match::Ignore(_) => return true,
                    Match::Whitelist(_) => return false,
                }
            }
        }
        false
    }
}

fn relative<'a>(path: &'a Path, folder: &Path) -> &'a Path {
    path.strip_prefix(folder).unwrap_or(path)
}

// ----------------------------------------------------------------- restore

/// Puts entries back. Paths are absolute, and each parent is checked to be a
/// real folder first, so that nothing outside the root is reached.
struct Restorer<'a> {
    ctx: &'a Context,
    root: &'a Path,
    files: &'a Path,
    /// What the safety checkpoint recorded, to notice later changes.
    before: HashMap<&'a Path, &'a Entry>,
    /// Permissions to set at the end. Folders are made writable until then.
    modes: BTreeMap<PathBuf, u32>,
    /// Changed by someone else during the restore.
    left_alone: Vec<PathBuf>,
}

impl Restorer<'_> {
    fn run(&mut self, changes: &[Change]) -> Result<()> {
        fs::create_dir_all(self.root).map_err(|e| Error::io(self.root, &e))?;
        for change in changes.iter().rev().filter(|c| c.must_go_first()) {
            self.remove(change)?;
        }
        for change in changes {
            if let Some(was) = &change.was {
                self.put(change, was)?;
            }
        }
        Ok(())
    }

    /// Runs even after a failure.
    fn finish(&mut self) -> Result<()> {
        let mut result = Ok(());
        for (path, mode) in std::mem::take(&mut self.modes).into_iter().rev() {
            // It may have been removed.
            if lstat(&path)?.is_some_and(|m| m.is_dir()) {
                result = result.and(chmod(&path, mode));
            }
        }
        result
    }

    fn remove(&mut self, change: &Change) -> Result<()> {
        let full = self.root.join(&change.path);
        self.open_parent(&change.path)?;
        if change.now == Some(Now::Dir) {
            if change.was.is_none() && protect::check_removable(self.ctx, &full).is_err() {
                // Such as an empty folder that this program was started in.
                return Ok(());
            }
            return match fs::remove_dir(&full) {
                // It holds files that the checkpoint does not cover.
                Err(e) if change.was.is_none() && e.kind() == io::ErrorKind::DirectoryNotEmpty => {
                    Ok(())
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io(&full, &e)),
                _ => Ok(()),
            };
        }
        if !self.untouched(&change.path)? {
            self.left_alone.push(change.path.clone());
            return Ok(());
        }
        match fs::remove_file(&full) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io(&full, &e)),
            _ => Ok(()),
        }
    }

    fn put(&mut self, change: &Change, was: &Entry) -> Result<()> {
        let full = self.root.join(&change.path);
        self.open_parent(&change.path)?;
        if was.item == Item::Dir {
            if change.now != Some(Now::Dir) {
                match fs::create_dir(&full) {
                    // `Src` stayed because of ignored files, and is also `src`.
                    Err(e)
                        if e.kind() == io::ErrorKind::AlreadyExists
                            && lstat(&full)?.is_some_and(|m| m.is_dir()) => {}
                    other => other.map_err(|e| Error::io(&full, &e))?,
                }
            }
            chmod(&full, was.mode | 0o700)?;
            self.modes.insert(full, was.mode);
            return Ok(());
        }
        let replaces = change.now.is_some() && !change.must_go_first();
        if replaces && !self.untouched(&change.path)? {
            self.left_alone.push(change.path.clone());
            return Ok(());
        }

        // Prepared next to the target, then moved over it in one step.
        let parent = full.parent().unwrap_or(self.root);
        let mut builder = tempfile::Builder::new();
        builder.prefix(".fennio-");
        let temp = builder
            .make_in(parent, |temp| match &was.item {
                Item::Link(target) => symlink(target, temp),
                Item::File { copy, .. } => {
                    fsio::clone_or_copy(&self.files.join(copy.to_string()), temp)
                        .map_err(|e| io::Error::other(e.message))?;
                    fs::set_permissions(temp, fs::Permissions::from_mode(was.mode))?;
                    // Build tools compare times, so an old one would hide the
                    // change from them.
                    touch(temp)
                }
                Item::Dir => unreachable!("folders are handled above"),
            })
            .map_err(|e| Error::io(&full, &e))?;
        if replaces {
            temp.persist(&full)
                .map_err(|e| Error::io(&full, &e.error))?;
            return Ok(());
        }
        match temp.persist_noclobber(&full) {
            Ok(_) => Ok(()),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                self.left_alone.push(change.path.clone());
                Ok(())
            }
            // exFAT disks cannot rename without replacing.
            Err(e) if e.error.raw_os_error() == Some(libc::ENOTSUP) && lstat(&full)?.is_none() => e
                .file
                .persist(&full)
                .map(|_| ())
                .map_err(|e| Error::io(&full, &e.error)),
            Err(e) => Err(Error::io(&full, &e.error)),
        }
    }

    /// Checks that the way to `path` has no links, and that its folder can be
    /// changed.
    fn open_parent(&mut self, path: &Path) -> Result<()> {
        let mut folder = self.root.to_owned();
        let parents = path.parent().unwrap_or(Path::new(""));
        for part in std::iter::once(Path::new("")).chain(parents.iter().map(Path::new)) {
            if !part.as_os_str().is_empty() {
                folder.push(part);
            }
            let meta = fs::symlink_metadata(&folder).map_err(|e| Error::io(&folder, &e))?;
            if !meta.is_dir() {
                return Err(Error::new(
                    ErrorCode::WrongKind,
                    format!("{} is no longer a folder", folder.display()),
                ));
            }
            let mode = mode_of(&meta);
            if mode & 0o300 != 0o300 {
                chmod(&folder, mode | 0o700)?;
                self.modes.entry(folder.clone()).or_insert(mode);
            }
        }
        Ok(())
    }

    /// Whether a file or link is still what the safety checkpoint saved.
    fn untouched(&self, path: &Path) -> Result<bool> {
        let full = self.root.join(path);
        let Some(meta) = lstat(&full)? else {
            return Ok(true);
        };
        Ok(match self.before.get(path).map(|e| &e.item) {
            Some(Item::File { stamp, .. }) => meta.is_file() && Stamp::of(&meta) == *stamp,
            Some(Item::Link(target)) => {
                meta.is_symlink() && fs::read_link(&full).is_ok_and(|now| now == *target)
            }
            _ => false,
        })
    }
}

/// Problems that would stop a restore, found before anything is changed.
fn check_possible(ctx: &Context, root: &Path, changes: &[Change]) -> Result<()> {
    let listed: HashSet<&Path> = changes.iter().map(|c| c.path.as_path()).collect();
    for change in changes {
        let full = root.join(&change.path);
        if change.now == Some(Now::Other) {
            return Err(Error::new(
                ErrorCode::WrongKind,
                format!("{} is now a special file", full.display()),
            )
            .hint("Remove it first, or name the paths to restore."));
        }
        if !change.must_go_first() {
            continue;
        }
        // An added folder that cannot go is simply left where it is.
        if !(change.was.is_none() && change.now == Some(Now::Dir)) {
            protect::check_removable(ctx, &full)?;
        }
        if change.was.is_some()
            && change.now == Some(Now::Dir)
            && let Some(extra) = not_listed(root, &change.path, &listed)?
        {
            return Err(Error::new(
                ErrorCode::WrongKind,
                format!(
                    "{} was a file and is now a folder with files that the checkpoint does not cover, such as {}",
                    ctx.show(&full).display(),
                    ctx.show(&root.join(extra)).display(),
                ),
            )
            .hint("Move that folder away first, or name other paths to restore."));
        }
    }
    Ok(())
}

fn not_listed(root: &Path, folder: &Path, listed: &HashSet<&Path>) -> Result<Option<PathBuf>> {
    for name in names_in(&root.join(folder))? {
        let path = folder.join(name);
        if !listed.contains(path.as_path()) {
            return Ok(Some(path));
        }
        if lstat(&root.join(&path))?.is_some_and(|m| m.is_dir())
            && let Some(found) = not_listed(root, &path, listed)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Keeps the changes at or below the chosen paths, and the parent folders that
/// must come back for them.
fn select(changes: Vec<Change>, chosen: &[PathBuf]) -> Vec<Change> {
    let picked = |c: &Change| chosen.iter().any(|p| c.path.starts_with(p));
    let needed: HashSet<PathBuf> = changes
        .iter()
        .filter(|c| picked(c) && c.was.is_some())
        .flat_map(|c| c.path.ancestors().skip(1).map(Path::to_owned))
        .collect();
    changes
        .into_iter()
        .filter(|c| {
            picked(c) || (needed.contains(&c.path) && c.was_dir() && c.now != Some(Now::Dir))
        })
        .collect()
}

/// A path from the caller, relative to the checkpoint's folder. It may name
/// something that no longer exists.
fn inside(ctx: &Context, root: &Path, path: &Path) -> Result<PathBuf> {
    // Taken as written if possible: a folder on the way may have become a link.
    let plain = !path
        .components()
        .any(|c| c == std::path::Component::ParentDir);
    if plain && let Ok(rest) = ctx.cwd().join(path).strip_prefix(root) {
        return Ok(rest.to_owned());
    }
    let full = ctx.resolve_entry(path).or_else(|_| ctx.resolve_new(path))?;
    full.strip_prefix(root).map(Path::to_owned).map_err(|_| {
        Error::invalid(format!(
            "{} is not inside the checkpoint's folder, {}",
            path.display(),
            root.display()
        ))
    })
}

// -------------------------------------------------------------- operations

pub fn create(ctx: &Context, request: &CheckpointCreateRequest) -> Result<Checkpoint> {
    ctx.ensure_writable()?;
    let root = ctx.resolve(request.path.as_deref().unwrap_or(ctx.cwd()))?;
    let meta = fs::metadata(&root).map_err(|e| Error::io(&root, &e))?;
    if !meta.is_dir() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a folder", root.display()),
        )
        .hint("Take a checkpoint of the folder that holds it."));
    }
    let store = ctx.store()?;
    let refuse = |why: &str| {
        Err(Error::new(
            ErrorCode::ProtectedPath,
            format!("refusing to snapshot {}: {why}", root.display()),
        )
        .hint("Name a project folder instead."))
    };
    if ctx.home().is_some_and(|home| home.starts_with(&root)) {
        return refuse("it contains your home folder");
    }
    let is_disk = match root.parent() {
        None => true,
        Some(parent) => fs::metadata(parent).is_ok_and(|p| p.dev() != meta.dev()),
    };
    if is_disk {
        return refuse("it is a whole disk");
    }
    if root.starts_with(store.dir()) {
        return refuse("it holds fennio's own history");
    }
    let snapshot = Snapshot {
        root: &root,
        all: request.all,
        label: request.label.clone(),
        include: &[],
        absent: Vec::new(),
    };
    Ok(snapshot.take(&store)?.0)
}

pub fn list(ctx: &Context, request: &CheckpointListRequest) -> Result<CheckpointListResponse> {
    let mut all = ctx.store()?.checkpoints()?;
    all.retain(|c| allowed(ctx, &c.root));
    let (checkpoints, truncation) = paginate(all, &request.page, DEFAULT_RESULTS);
    Ok(CheckpointListResponse {
        checkpoints,
        truncation,
    })
}

pub fn diff(ctx: &Context, request: &CheckpointDiffRequest) -> Result<CheckpointDiffResponse> {
    let store = ctx.store()?;
    let (checkpoint, _, _, changes) = open(ctx, &store, request.id)?;
    respond(ctx, &checkpoint, &changes, &request.page)
}

pub fn restore(
    ctx: &Context,
    request: &CheckpointRestoreRequest,
) -> Result<CheckpointDiffResponse> {
    if request.apply {
        ctx.ensure_writable()?;
    }
    let store = ctx.store()?;
    let (checkpoint, files, manifest, mut changes) = open(ctx, &store, request.id)?;
    let root = checkpoint.root.as_path();
    if !request.paths.is_empty() {
        let mut chosen = Vec::new();
        for path in &request.paths {
            let inner = inside(ctx, root, path)?;
            let known = manifest.entries.iter().any(|e| e.path == inner)
                || inner.as_os_str().is_empty()
                || changes.iter().any(|c| c.path.starts_with(&inner));
            if !known {
                return Err(Error::new(
                    ErrorCode::NotFound,
                    format!(
                        "checkpoint {} does not cover {}",
                        request.id,
                        path.display()
                    ),
                )
                .hint(format!(
                    "See what changed with `fennio checkpoint diff {}`.",
                    request.id
                )));
            }
            chosen.push(inner);
        }
        changes = select(changes, &chosen);
    }

    let mut response = respond(ctx, &checkpoint, &changes, &request.page)?;
    let possible = check_possible(ctx, root, &changes);
    if !request.apply {
        if let Err(problem) = possible {
            response
                .notes
                .push(format!("This cannot be restored yet: {problem}."));
        } else if !changes.is_empty() {
            let paths: String = request
                .paths
                .iter()
                .map(|p| format!(" {}", quote(&p.to_string_lossy())))
                .collect();
            response.notes.push(format!(
                "Nothing was changed. To restore: `fennio checkpoint restore {}{paths} --apply`",
                request.id
            ));
        }
        return Ok(response);
    }
    possible?;
    response.restored = true;
    if let Some(truncation) = &mut response.truncation {
        // Asking again would compare with the restored folder.
        truncation.next_offset = None;
    }
    if changes.is_empty() {
        return Ok(response);
    }

    let (now, gone): (Vec<_>, Vec<_>) = changes.iter().partition(|c| c.now.is_some());
    let paths = |list: Vec<&Change>| list.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
    if lstat(root)?.is_none() {
        fs::create_dir_all(root).map_err(|e| Error::io(root, &e))?;
    }
    let (safety, before) = Snapshot {
        root,
        all: checkpoint.all,
        label: Some(format!("before restoring checkpoint {}", request.id)),
        include: &paths(now),
        absent: paths(gone),
    }
    .take(&store)?;
    response.safety_id = Some(safety.id);

    let mut restorer = Restorer {
        ctx,
        root,
        files: &files,
        before: before
            .entries
            .iter()
            .map(|e| (e.path.as_path(), e))
            .collect(),
        modes: BTreeMap::new(),
        left_alone: Vec::new(),
    };
    let result = restorer.run(&changes);
    result.and(restorer.finish()).map_err(|e| {
        Error::new(e.code, format!("the restore stopped part way: {e}")).hint(format!(
            "To go back: `fennio checkpoint restore {} --apply`",
            safety.id
        ))
    })?;
    if !restorer.left_alone.is_empty() {
        let names: Vec<_> = restorer
            .left_alone
            .iter()
            .take(5)
            .map(|p| ctx.show(&root.join(p)).display().to_string())
            .collect();
        response.notes.push(format!(
            "{} changed during the restore and left alone: {}",
            restorer.left_alone.len(),
            names.join(", ")
        ));
    }
    Ok(response)
}

/// Loads a checkpoint and compares its folder with it.
fn open(
    ctx: &Context,
    store: &Store,
    id: i64,
) -> Result<(Checkpoint, PathBuf, Manifest, Vec<Change>)> {
    let (checkpoint, dir) = store.checkpoint(id)?;
    // The folder itself may have been deleted.
    let root = ctx.resolve_new(&checkpoint.root)?;
    if root != checkpoint.root {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!(
                "{} now leads to {}",
                checkpoint.root.display(),
                root.display()
            ),
        )
        .hint("Put the original folder back first."));
    }
    if lstat(&root)?.is_some_and(|m| !m.is_dir()) {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is no longer a folder", root.display()),
        ));
    }
    let manifest = Manifest::load(&dir)?;
    let files = dir.join("files");
    let changes = compare(&root, checkpoint.all, &manifest, &files, store.dir())?;
    Ok((checkpoint, files, manifest, changes))
}

fn respond(
    ctx: &Context,
    checkpoint: &Checkpoint,
    changes: &[Change],
    page: &Page,
) -> Result<CheckpointDiffResponse> {
    let mut shown = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        // A folder is implied by what is listed inside it.
        let implied = (change.was_dir() || change.was.is_none())
            && change.status() != DifferenceKind::Modified
            && changes
                .get(i + 1)
                .is_some_and(|next| next.path.starts_with(&change.path));
        if !implied {
            shown.push(PathDifference {
                path: ctx.show(&checkpoint.root.join(&change.path)),
                status: change.status(),
            });
        }
    }
    if page.offset > 0 && page.offset >= shown.len() {
        // An empty answer would mean that nothing differs.
        return Err(Error::invalid(format!(
            "the offset is past the end: there are {}",
            count(shown.len(), "difference")
        )));
    }
    let (changes, truncation) = paginate(shown, page, DEFAULT_RESULTS);
    Ok(CheckpointDiffResponse {
        id: checkpoint.id,
        root: checkpoint.root.clone(),
        changes,
        truncation,
        restored: false,
        safety_id: None,
        notes: Vec::new(),
    })
}

/// Whether this session may see records about a folder, which may be gone.
pub(super) fn allowed(ctx: &Context, folder: &Path) -> bool {
    ctx.roots()
        .is_none_or(|roots| roots.iter().any(|root| folder.starts_with(root)))
}

// ------------------------------------------------------------- small tools

/// Nothing when the path does not exist.
fn lstat(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(Error::io(path, &e)),
    }
}

/// Empty when the folder is gone.
fn names_in(folder: &Path) -> Result<Vec<std::ffi::OsString>> {
    let list = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other.map_err(|e| Error::io(folder, &e))?,
    };
    list.map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<_>>()
        .map_err(|e| Error::io(folder, &e))
}

/// Whether something has this name, with the same upper and lower case.
fn has_exact_name(path: &Path) -> Result<bool> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(false);
    };
    if lstat(path)?.is_none() {
        return Ok(false);
    }
    Ok(names_in(parent)?.iter().any(|n| n == name))
}

/// Like [`has_exact_name`] for every part of the path, without using links.
fn exists_exactly(root: &Path, path: &Path) -> Result<bool> {
    let mut full = root.to_owned();
    for part in path {
        if !lstat(&full)?.is_some_and(|m| m.is_dir()) {
            return Ok(false);
        }
        full.push(part);
        if !has_exact_name(&full)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn mode_of(meta: &Metadata) -> u32 {
    meta.permissions().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| Error::io(path, &e))
}

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| Error::invalid("a path cannot contain a NUL byte"))
}

/// Sets the modification time to now, whatever the permissions are.
fn touch(path: &Path) -> io::Result<()> {
    let path = c_path(path).map_err(|e| io::Error::other(e.message))?;
    // SAFETY: `path` is a valid NUL-terminated string, and null means now.
    let result = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            std::ptr::null(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn same_contents(a: &Path, b: &Path) -> Result<bool> {
    let open = |path: &Path| File::open(path).map_err(|e| Error::io(path, &e));
    let (mut left, mut right) = (open(a)?, open(b)?);
    let (mut x, mut y) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let n = left.read(&mut x).map_err(|e| Error::io(a, &e))?;
        if n == 0 {
            let rest = right.read(&mut y[..1]).map_err(|e| Error::io(b, &e))?;
            return Ok(rest == 0);
        }
        match right.read_exact(&mut y[..n]) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            other => other.map_err(|e| Error::io(b, &e))?,
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Runs `work` on every item with a few threads, and keeps the order.
fn in_parallel<T: Send, R: Send>(
    items: &mut [T],
    work: impl Fn(&mut T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    const THREADS: usize = 4;
    if items.len() < 64 {
        return items.iter_mut().map(work).collect();
    }
    let size = items.len().div_ceil(THREADS);
    let parts: Vec<Result<Vec<R>>> = thread::scope(|scope| {
        let threads: Vec<_> = items
            .chunks_mut(size)
            .map(|chunk| scope.spawn(|| chunk.iter_mut().map(&work).collect()))
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    });
    let mut all = Vec::with_capacity(items.len());
    for part in parts {
        all.extend(part?);
    }
    Ok(all)
}

/// A word for a shell command line.
pub(super) fn quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

pub(super) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn human_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB"] {
        if value < 1000.0 {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1000.0;
    }
    format!("{value:.1} GB")
}

// ------------------------------------------------------------------ output

fn summary(c: &Checkpoint) -> String {
    let label = c.label.as_ref().map(|l| format!(" \"{l}\""));
    let all = if c.all { ", with ignored files" } else { "" };
    format!(
        "checkpoint {}{}: {}, {}{all}, {}",
        c.id,
        label.unwrap_or_default(),
        count(c.files, "file"),
        human_bytes(c.bytes),
        c.root.display(),
    )
}

impl Render for Checkpoint {
    fn render(&self) -> String {
        let mut out = summary(self);
        if self.files == 0 && !self.all {
            out += "\nwarning: no files were found. Add `--all` if they are ignored by git.";
        }
        if self.copied_bytes > LARGE_COPY {
            out += &format!(
                "\nwarning: {} had to be copied, because this disk cannot share storage with fennio's folder",
                human_bytes(self.copied_bytes)
            );
        }
        out + &format!(
            "\nCompare: fennio checkpoint diff {0}\nGo back: fennio checkpoint restore {0} --apply",
            self.id
        )
    }
}

impl Render for CheckpointListResponse {
    fn render(&self) -> String {
        if self.checkpoints.is_empty() {
            return "no checkpoints. Take one with `fennio checkpoint create`".into();
        }
        let lines: Vec<_> = self
            .checkpoints
            .iter()
            .map(|c| format!("{}  {}", c.time, summary(c)))
            .collect();
        lines.join("\n")
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for CheckpointDiffResponse {
    fn render(&self) -> String {
        let mut out = match (self.changes.is_empty(), self.restored) {
            (true, _) => format!("{} matches checkpoint {}", self.root.display(), self.id),
            (false, true) => format!("restored checkpoint {}. These were undone:", self.id),
            (false, false) => format!("differences from checkpoint {}:", self.id),
        };
        for change in &self.changes {
            let status = match change.status {
                DifferenceKind::Added => "added   ",
                DifferenceKind::Modified => "modified",
                DifferenceKind::Deleted => "deleted ",
            };
            out += &format!("\n{status} {}", change.path.display());
        }
        for note in &self.notes {
            out += &format!("\n{note}");
        }
        if let Some(id) = self.safety_id {
            out += &format!("\nTo go back: fennio checkpoint restore {id} --apply");
        }
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}
