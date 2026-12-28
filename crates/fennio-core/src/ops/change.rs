//! Shared by every operation that changes files.
//!
//! An operation builds a [`Plan`]: a list of small actions, checked against
//! the disk as the earlier actions would leave it. [`Plan::finish`] then
//! records the plan in the history and carries it out, or only describes it.
//! If an action fails, the ones before it are rolled back.
//!
//! Each action is recorded as one or more [`ChangeItem`]s, in order. `undo`
//! reads them back from the last to the first. Two shapes need more than one:
//!
//! - A move is `from: X → Absent` directly followed by `to: Absent → X`.
//!   Nothing else is recorded that way, because `rm` leaves `Trashed`.
//! - A copied folder is recorded with its contents first and the folder last.
//!   `mkdir` can never produce that order.

use std::{
    collections::{BTreeSet, HashSet},
    ffi::OsString,
    fs::{self, File},
    io,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use similar::TextDiff;

use super::{
    files,
    undo::{self, Rules},
};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{ChangeAction, ChangeResponse, EntryKind, FileChange, SyntaxStatus, Truncation},
    fsio,
    limits::{MAX_OUTPUT_BYTES, MAX_SNAPSHOT_BYTES, clip_line},
    protect,
    store::{ChangeItem, NewChange, PathState, Store},
    syntax,
};

/// The first note of a `replace` that found nothing it could change.
pub(super) const NO_MATCHES: &str = "No matches.";
const PREVIEW: &str = "Preview only. Nothing was changed.";
/// Most lines of one diff.
const DIFF_LINES: usize = 60;
/// Most files listed in one response.
const LISTED_FILES: usize = 200;
/// As many links as the system follows before giving up.
const MAX_LINKS: usize = 32;

#[derive(Debug, Clone)]
pub(super) enum Action {
    /// Creates a file or replaces its contents.
    Write {
        path: PathBuf,
        bytes: Rc<[u8]>,
        mode: Option<u32>,
    },
    Mkdir {
        path: PathBuf,
        mode: Option<u32>,
    },
    Link {
        path: PathBuf,
        target: PathBuf,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    Trash {
        path: PathBuf,
    },
    /// Brings something back from the Trash.
    Restore {
        location: PathBuf,
        path: PathBuf,
    },
    /// Deletes a file whose contents are in the history, a link or an empty
    /// folder.
    Delete {
        path: PathBuf,
    },
    /// Deletes something that this same change created. For rolling back only.
    Discard {
        path: PathBuf,
    },
}

#[derive(Debug)]
pub(super) struct Planned {
    pub action: Action,
    pub items: Vec<ChangeItem>,
}

/// What a path would hold after the actions planned so far.
#[derive(Debug)]
enum Origin {
    Absent,
    /// The same as what is at this path on disk now.
    Disk(PathBuf),
    Data {
        bytes: Rc<[u8]>,
        mode: Option<u32>,
    },
    Dir {
        mode: Option<u32>,
    },
    Link(PathBuf),
}

/// Whether a path names an entry itself or what a link there points to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Last {
    Follow,
    Keep,
}

pub(super) struct Plan<'a> {
    pub ctx: &'a Context,
    pub store: Option<Store>,
    pub files: Vec<FileChange>,
    pub notes: Vec<String>,
    pub preview_note: &'static str,
    planned: Vec<Planned>,
    /// Every path named by a planned action, to look up the others quickly.
    touched: HashSet<PathBuf>,
    dry_run: bool,
    /// Whether old contents are saved in the history.
    save: bool,
    /// Held so that two fennio processes cannot change files at once.
    _lock: Option<File>,
}

impl<'a> Plan<'a> {
    pub fn new(ctx: &'a Context, dry_run: bool) -> Result<Self> {
        let (mut store, mut lock) = (None, None);
        if !dry_run {
            ctx.ensure_writable()?;
            let opened = ctx.store()?;
            lock = Some(lock_changes(&opened)?);
            store = Some(opened);
        }
        Ok(Self {
            ctx,
            store,
            files: Vec::new(),
            notes: Vec::new(),
            preview_note: PREVIEW,
            planned: Vec::new(),
            touched: HashSet::new(),
            dry_run,
            save: !dry_run,
            _lock: lock,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.planned.is_empty()
    }

    pub fn note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    pub fn show(&self, path: &Path) -> String {
        self.ctx.show(path).display().to_string()
    }

    fn store(&mut self) -> Result<&mut Store> {
        self.store
            .as_mut()
            .ok_or_else(|| Error::new(ErrorCode::Storage, "fennio storage is not open"))
    }

    // --------------------------------------------------------------- paths

    /// Turns a caller's path into a full one without links in it, as the
    /// planned actions would leave things.
    pub fn resolve(&self, path: &Path, last: Last) -> Result<PathBuf> {
        if path.as_os_str().is_empty() {
            return Err(Error::invalid("a path is empty"));
        }
        // The disk is still as the plan sees it, so `Context` can judge.
        // Later, a link may be gone or moved, and only the plan knows.
        if self.planned.is_empty() {
            let full = self.ctx.cwd().join(path);
            match (full.parent(), full.components().next_back()) {
                (Some(parent), Some(Component::Normal(_))) if last == Last::Keep => {
                    self.ctx.resolve_new(parent)?
                }
                _ => self.ctx.resolve_new(path)?,
            };
        }
        let real = self.follow(path, last)?;
        if !self.in_roots(&real) {
            return Err(Error::new(
                ErrorCode::OutsideRoot,
                format!("{} is outside the allowed folders", path.display()),
            ));
        }
        if real.starts_with(self.storage()) {
            return Err(Error::new(
                ErrorCode::ProtectedPath,
                format!("{} is part of fennio's own history", path.display()),
            ));
        }
        Ok(real)
    }

    /// Like [`Self::resolve`], for something that must be there.
    pub fn resolve_existing(&self, path: &Path, last: Last) -> Result<PathBuf> {
        let real = self.resolve(path, last)?;
        if self.kind(&real)?.is_none() {
            if self.planned.is_empty() {
                self.ctx.resolve_entry(path)?;
            }
            return Err(Error::io(path, &io::ErrorKind::NotFound.into()));
        }
        Ok(real)
    }

    pub fn in_roots(&self, path: &Path) -> bool {
        self.ctx
            .roots()
            .is_none_or(|roots| roots.iter().any(|root| path.starts_with(root)))
    }

    /// Refuses to remove, move or replace what must stay.
    pub fn check_removable(&self, path: &Path) -> Result<()> {
        protect::check_removable(self.ctx, path)?;
        if self.storage().starts_with(path) {
            return Err(Error::new(
                ErrorCode::ProtectedPath,
                format!("{} holds fennio's own history", path.display()),
            ));
        }
        Ok(())
    }

    fn storage(&self) -> PathBuf {
        let dir = self.ctx.data_dir();
        fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned())
    }

    fn follow(&self, path: &Path, last: Last) -> Result<PathBuf> {
        let mut todo = parts(&self.ctx.cwd().join(path));
        let mut out = PathBuf::from("/");
        let mut links = 0;
        while let Some(name) = todo.pop() {
            if name == ".." {
                out.pop();
                continue;
            }
            let next = out.join(self.true_name(&out, name));
            let target = if last == Last::Follow || !todo.is_empty() {
                self.link_target(&next)?
            } else {
                None
            };
            let Some(target) = target else {
                out = next;
                continue;
            };
            links += 1;
            if links > MAX_LINKS {
                return Err(Error::invalid(format!(
                    "{} has too many links",
                    path.display()
                )));
            }
            if target.is_absolute() {
                out = PathBuf::from("/");
            }
            todo.extend(parts(&target));
        }
        Ok(out)
    }

    /// The name as it is on disk. Most Macs ignore case, so `readme` and
    /// `README` must not look like two files.
    fn true_name(&self, folder: &Path, name: OsString) -> OsString {
        if let Ok(Origin::Disk(path)) = self.origin(&folder.join(&name))
            && let Some(real) = files::true_path(&path)
            && let Some(found) = real.file_name()
            && same_ignoring_case(Path::new(found), Path::new(&name))
        {
            return found.to_owned();
        }
        name
    }

    fn link_target(&self, path: &Path) -> Result<Option<PathBuf>> {
        match self.origin(path)? {
            Origin::Link(target) => Ok(Some(target)),
            Origin::Disk(real) if is_link(&real) => fs::read_link(&real)
                .map(Some)
                .map_err(|e| Error::io(path, &e)),
            _ => Ok(None),
        }
    }

    // ------------------------------------------------- the planned contents

    /// Goes back through the planned actions to where a path's contents come
    /// from.
    fn origin(&self, path: &Path) -> Result<Origin> {
        let mut path = path.to_owned();
        let touched = path.ancestors().any(|p| self.touched.contains(p));
        for planned in self.planned.iter().rev().filter(|_| touched) {
            match &planned.action {
                Action::Write {
                    path: p,
                    bytes,
                    mode,
                } if *p == path => {
                    return Ok(Origin::Data {
                        bytes: bytes.clone(),
                        mode: *mode,
                    });
                }
                Action::Mkdir { path: p, mode } if *p == path => {
                    return Ok(Origin::Dir { mode: *mode });
                }
                Action::Link { path: p, target } if *p == path => {
                    return Ok(Origin::Link(target.clone()));
                }
                Action::Delete { path: p }
                | Action::Trash { path: p }
                | Action::Discard { path: p }
                    if path.starts_with(p) =>
                {
                    return Ok(Origin::Absent);
                }
                Action::Copy { from, to } => {
                    if let Some(source) = rebase(&path, to, from) {
                        path = source;
                    }
                }
                Action::Restore { location, path: p } => {
                    if let Some(source) = rebase(&path, p, location) {
                        path = source;
                    }
                }
                Action::Move { from, to } => {
                    if let Some(source) = rebase(&path, to, from) {
                        path = source;
                    } else if path.starts_with(from) {
                        return Ok(Origin::Absent);
                    }
                }
                _ => {}
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(_) => Ok(Origin::Disk(path)),
            Err(e) if is_missing(&e) => Ok(Origin::Absent),
            Err(e) => Err(Error::io(&path, &e)),
        }
    }

    /// `None` when nothing is there.
    pub fn kind(&self, path: &Path) -> Result<Option<EntryKind>> {
        Ok(match self.origin(path)? {
            Origin::Absent => None,
            Origin::Data { .. } => Some(EntryKind::File),
            Origin::Dir { .. } => Some(EntryKind::Dir),
            Origin::Link(_) => Some(EntryKind::Symlink),
            Origin::Disk(real) => {
                let kind = fs::symlink_metadata(&real)
                    .map_err(|e| Error::io(path, &e))?
                    .file_type();
                Some(if kind.is_symlink() {
                    EntryKind::Symlink
                } else if kind.is_dir() {
                    EntryKind::Dir
                } else if kind.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                })
            }
        })
    }

    /// The names in a folder.
    pub fn names(&self, folder: &Path) -> Result<BTreeSet<OsString>> {
        self.names_after(folder, self.planned.len())
    }

    fn names_after(&self, folder: &Path, count: usize) -> Result<BTreeSet<OsString>> {
        let Some(index) = count.checked_sub(1) else {
            return fs::read_dir(folder)
                .and_then(|entries| entries.map(|e| Ok(e?.file_name())).collect())
                .map_err(|e| Error::io(folder, &e));
        };
        let inside = |p: &Path| {
            (p.parent() == Some(folder))
                .then(|| p.file_name().map(OsString::from))
                .flatten()
        };
        let (mut removed, mut added) = (None, None);
        match &self.planned[index].action {
            Action::Mkdir { path, .. } if path == folder => return Ok(BTreeSet::new()),
            Action::Write { path, .. } | Action::Link { path, .. } | Action::Mkdir { path, .. } => {
                added = inside(path);
            }
            Action::Delete { path } | Action::Trash { path } | Action::Discard { path } => {
                if folder.starts_with(path) {
                    return Ok(BTreeSet::new());
                }
                removed = inside(path);
            }
            Action::Copy { from, to }
            | Action::Restore {
                location: from,
                path: to,
            } => {
                if let Some(source) = rebase(folder, to, from) {
                    return self.names_after(&source, index);
                }
                added = inside(to);
            }
            Action::Move { from, to } => {
                if let Some(source) = rebase(folder, to, from) {
                    return self.names_after(&source, index);
                }
                if folder.starts_with(from) {
                    return Ok(BTreeSet::new());
                }
                (removed, added) = (inside(from), inside(to));
            }
        }
        let mut names = self.names_after(folder, index)?;
        if let Some(name) = removed {
            names.remove(&name);
        }
        names.extend(added);
        Ok(names)
    }

    /// Everything inside a folder, contents before the folder that holds them.
    /// Links are listed, not followed.
    pub fn walk(&self, folder: &Path) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        self.walk_into(folder, &mut found)?;
        Ok(found)
    }

    fn walk_into(&self, folder: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
        for name in self.names(folder)? {
            let path = folder.join(name);
            if self.kind(&path)? == Some(EntryKind::Dir) {
                self.walk_into(&path, found)?;
            }
            found.push(path);
        }
        Ok(())
    }

    pub fn read(&self, path: &Path) -> Result<fsio::TextFile> {
        match self.origin(path)? {
            Origin::Data { bytes, .. } => fsio::decode(path, bytes.to_vec()),
            Origin::Disk(real) => fsio::read_text(&real),
            Origin::Absent => Err(Error::io(path, &io::ErrorKind::NotFound.into())),
            Origin::Dir { .. } | Origin::Link(_) => Err(Error::new(
                ErrorCode::WrongKind,
                format!("{} is not a file", self.show(path)),
            )),
        }
    }

    /// For a file that `read` refused as `NotText`: see [`fsio::guess_text`].
    pub fn guess_text(&self, path: &Path) -> Result<Option<String>> {
        Ok(match self.origin(path)? {
            Origin::Data { bytes, .. } => fsio::guess_text(&bytes),
            Origin::Disk(real) => fsio::guess_text(&fsio::read_bytes(&real)?),
            Origin::Absent | Origin::Dir { .. } | Origin::Link(_) => None,
        })
    }

    /// Contents for a diff. `None` for anything that is not a normal text file.
    fn read_for_diff(&self, path: &Path) -> Option<String> {
        if self.kind(path).ok()? != Some(EntryKind::File) {
            return None;
        }
        Some(self.read(path).ok()?.text)
    }

    /// What is at a path, without saving it.
    pub fn describe(&self, path: &Path) -> Result<PathState> {
        Ok(match self.origin(path)? {
            Origin::Absent => PathState::Absent,
            Origin::Disk(real) => describe_disk(&real)?,
            Origin::Dir { mode } => PathState::Dir {
                mode: mode.unwrap_or(0o755),
            },
            Origin::Link(target) => PathState::Symlink { target },
            Origin::Data { bytes, mode } => PathState::File {
                hash: fsio::hash_bytes(&bytes),
                size: bytes.len() as u64,
                mode: mode.unwrap_or(0o644),
                saved: false,
            },
        })
    }

    /// What is at a path, with a file's contents saved in the history unless
    /// it is too large.
    fn capture(&self, path: &Path) -> Result<PathState> {
        let store = self.store.as_ref().filter(|_| self.save);
        let origin = self.origin(path)?;
        if let (Some(store), Origin::Disk(real)) = (store, &origin) {
            return store.capture(real);
        }
        let mut state = self.describe(path)?;
        if let PathState::File { size, saved, .. } = &mut state {
            *saved = *size <= MAX_SNAPSHOT_BYTES;
            if let (true, Some(store), Origin::Data { bytes, .. }) = (*saved, store, &origin) {
                store.put_blob(bytes)?;
            }
        }
        Ok(state)
    }

    // ------------------------------------------------------- adding actions

    fn push(&mut self, action: Action, items: Vec<ChangeItem>) {
        match &action {
            Action::Write { path, .. }
            | Action::Mkdir { path, .. }
            | Action::Link { path, .. }
            | Action::Trash { path }
            | Action::Delete { path }
            | Action::Discard { path } => {
                self.touched.insert(path.clone());
            }
            Action::Copy { from, to }
            | Action::Move { from, to }
            | Action::Restore {
                location: from,
                path: to,
            } => {
                self.touched.extend([from.clone(), to.clone()]);
            }
        }
        self.planned.push(Planned { action, items });
    }

    /// The parent folder must be there already.
    pub fn need_parent(&self, path: &Path) -> Result<()> {
        let Some(parent) = path.parent() else {
            return Err(Error::invalid(format!("{} is not usable", path.display())));
        };
        match self.kind(parent)? {
            Some(EntryKind::Dir) => Ok(()),
            Some(_) => Err(Error::new(
                ErrorCode::WrongKind,
                format!("{} is not a folder", self.show(parent)),
            )),
            None => Err(Error::new(
                ErrorCode::NotFound,
                format!("the folder {} does not exist", self.show(parent)),
            )
            .hint("Create it first with `mkdir --parents`.")),
        }
    }

    /// Creates a folder and any missing parents. Returns the new ones.
    pub fn make_dirs(&mut self, path: &Path) -> Result<Vec<PathBuf>> {
        let mut missing = Vec::new();
        for folder in path.ancestors() {
            match self.kind(folder)? {
                None => missing.push(folder.to_owned()),
                Some(EntryKind::Dir) => break,
                Some(_) => {
                    return Err(Error::new(
                        ErrorCode::WrongKind,
                        format!("{} is not a folder", self.show(folder)),
                    ));
                }
            }
        }
        missing.reverse();
        for folder in &missing {
            self.mkdir(folder, None);
        }
        Ok(missing)
    }

    pub fn mkdir(&mut self, path: &Path, mode: Option<u32>) {
        let item = ChangeItem {
            path: path.to_owned(),
            before: PathState::Absent,
            after: PathState::Dir {
                mode: mode.unwrap_or(0o755),
            },
        };
        let path = path.to_owned();
        self.push(Action::Mkdir { path, mode }, vec![item]);
    }

    /// Writes a file and describes the change. `mode` of `None` keeps the
    /// permissions, or uses the normal ones for a new file.
    pub fn write(
        &mut self,
        path: &Path,
        bytes: Vec<u8>,
        mode: Option<u32>,
        action: ChangeAction,
    ) -> Result<FileChange> {
        // `shorten` leaves out the files after these, so a diff and a syntax
        // check of them would be slow work that nobody sees.
        let listed = self.files.len() < LISTED_FILES;
        let old_text = listed.then(|| self.read_for_diff(path)).flatten();
        let mut before = self.capture(path)?;
        let mut new_mode = mode;
        if let PathState::File {
            mode: old_mode,
            saved,
            ..
        } = before
        {
            new_mode = new_mode.or(Some(old_mode));
            if !saved {
                self.set_aside(path)?;
                before = PathState::Absent;
            }
        }
        let hash = fsio::hash_bytes(&bytes);
        let mut change = if listed {
            self.describe_text(path, action, old_text.as_deref(), &bytes)
        } else {
            self.file(path, action)
        };
        change.hash = Some(fsio::short_hash(&hash).to_owned());
        let item = ChangeItem {
            path: path.to_owned(),
            before,
            after: PathState::File {
                hash,
                size: bytes.len() as u64,
                mode: new_mode.unwrap_or(0o644),
                saved: false,
            },
        };
        let action = Action::Write {
            path: path.to_owned(),
            bytes: bytes.into(),
            mode: new_mode,
        };
        self.push(action, vec![item]);
        Ok(change)
    }

    fn describe_text(
        &self,
        path: &Path,
        action: ChangeAction,
        old: Option<&str>,
        new: &[u8],
    ) -> FileChange {
        let mut change = self.file(path, action);
        if let Ok(new) = fsio::decode(path, new.to_vec()) {
            change.diff = old.and_then(|old| diff(old, &new.text));
            let report = syntax::check(path, old, &new.text);
            if matches!(report.status, SyntaxStatus::Clean | SyntaxStatus::NewErrors) {
                change.syntax = Some(report);
            }
        }
        change
    }

    pub fn file(&self, path: &Path, action: ChangeAction) -> FileChange {
        FileChange {
            path: self.ctx.show(path),
            action,
            from: None,
            diff: None,
            replacements: 0,
            hash: None,
            syntax: None,
        }
    }

    /// Moves a file that is too large for the history to the Trash, so that
    /// replacing it can still be undone.
    fn set_aside(&mut self, path: &Path) -> Result<()> {
        self.trash(path)?;
        let shown = self.show(path);
        self.note(format!(
            "The old {shown} is over 50 MB, too large for the history, so it goes to the Trash. \
             Undo needs it to still be there."
        ));
        Ok(())
    }

    pub fn trash(&mut self, path: &Path) -> Result<PathState> {
        let before = self.capture(path)?;
        // Good enough to find it again if fennio is interrupted before it
        // learns where the Trash put it.
        let location = match self.origin(path)? {
            Origin::Disk(real) => files::by_number(&real).unwrap_or_default(),
            _ => PathBuf::new(),
        };
        let item = ChangeItem {
            path: path.to_owned(),
            before: before.clone(),
            after: PathState::Trashed { location },
        };
        let path = path.to_owned();
        self.push(Action::Trash { path }, vec![item]);
        Ok(before)
    }

    pub fn restore(&mut self, location: &Path, path: &Path) -> Result<PathState> {
        let after = self.describe(location)?;
        let item = ChangeItem {
            path: path.to_owned(),
            before: PathState::Trashed {
                location: location.to_owned(),
            },
            after: after.clone(),
        };
        let action = Action::Restore {
            location: location.to_owned(),
            path: path.to_owned(),
        };
        self.push(action, vec![item]);
        Ok(after)
    }

    pub fn link(&mut self, path: &Path, target: &Path) {
        let item = ChangeItem {
            path: path.to_owned(),
            before: PathState::Absent,
            after: PathState::Symlink {
                target: target.to_owned(),
            },
        };
        let action = Action::Link {
            path: path.to_owned(),
            target: target.to_owned(),
        };
        self.push(action, vec![item]);
    }

    /// Deletes a file, link or empty folder. A file too large for the history
    /// goes to the Trash instead. Returns true when it did.
    pub fn delete(&mut self, path: &Path) -> Result<bool> {
        let before = self.capture(path)?;
        if matches!(before, PathState::File { saved: false, .. }) {
            self.trash(path)?;
            return Ok(true);
        }
        let item = ChangeItem {
            path: path.to_owned(),
            before,
            after: PathState::Absent,
        };
        let path = path.to_owned();
        self.push(Action::Delete { path }, vec![item]);
        Ok(false)
    }

    /// See [`Action::Discard`].
    pub fn discard(&mut self, path: &Path) {
        let path = path.to_owned();
        self.push(Action::Discard { path }, Vec::new());
    }

    /// Anything at `to` must be a file or link, and is replaced.
    pub fn rename(&mut self, from: &Path, to: &Path) -> Result<PathState> {
        let state = self.describe(from)?;
        let mut items = Vec::new();
        // Changing only the case of a name replaces nothing.
        if !(same_ignoring_case(from, to) && files::same_entry(from, to)) {
            let old = self.capture(to)?;
            if matches!(old, PathState::File { saved: false, .. }) {
                self.set_aside(to)?;
            } else if old != PathState::Absent {
                items.push(ChangeItem {
                    path: to.to_owned(),
                    before: old,
                    after: PathState::Absent,
                });
            }
        }
        items.push(ChangeItem {
            path: from.to_owned(),
            before: state.clone(),
            after: PathState::Absent,
        });
        items.push(ChangeItem {
            path: to.to_owned(),
            before: PathState::Absent,
            after: state.clone(),
        });
        let action = Action::Move {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.push(action, items);
        Ok(state)
    }

    /// Anything at `to` must be a file or link, and is replaced. Returns what
    /// was copied and how many things are in it.
    pub fn copy(&mut self, from: &Path, to: &Path) -> Result<(PathState, usize)> {
        let state = self.describe(from)?;
        let mut items = Vec::new();
        if matches!(state, PathState::Dir { .. }) {
            for path in self.walk(from)? {
                let after = self.describe(&path)?;
                items.push(ChangeItem {
                    path: rebase(&path, from, to).unwrap_or(path),
                    before: PathState::Absent,
                    after,
                });
            }
        }
        let mut old = self.capture(to)?;
        if matches!(old, PathState::File { saved: false, .. }) {
            self.set_aside(to)?;
            old = PathState::Absent;
        }
        let inside = items.len();
        items.push(ChangeItem {
            path: to.to_owned(),
            before: old,
            after: state.clone(),
        });
        let action = Action::Copy {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        self.push(action, items);
        Ok((state, inside))
    }

    // ---------------------------------------------------------- carrying out

    /// One line for the history, such as `edit src/a.rs`.
    pub fn summary(&self, operation: &str) -> String {
        let mut names: Vec<String> = self
            .files
            .iter()
            .take(3)
            .map(|file| match &file.from {
                Some(from) => format!("{} to {}", from.display(), file.path.display()),
                None => file.path.display().to_string(),
            })
            .collect();
        if self.files.len() > names.len() {
            names.push(format!("{} more", self.files.len() - names.len()));
        }
        format!("{operation} {}", names.join(", "))
    }

    /// Carries out the plan, or only describes it for a preview.
    pub fn finish(
        mut self,
        operation: &str,
        summary: String,
        undoes: Option<i64>,
    ) -> Result<ChangeResponse> {
        let mut change_id = None;
        if self.dry_run {
            if !self.planned.is_empty() {
                self.note(self.preview_note);
            }
        } else if !self.planned.is_empty() || undoes.is_some() {
            let change = NewChange {
                operation: operation.to_owned(),
                summary,
                items: self.items(self.planned.len()),
                undoes,
            };
            let id = self.store()?.begin_change(&change)?;
            for index in 0..self.planned.len() {
                if let Err(error) = self.perform(index) {
                    return Err(self.roll_back(id, index + 1, error));
                }
            }
            let items = self.items(self.planned.len());
            if let Err(error) = self.store()?.finish_change(id, Some(&items)) {
                return Err(self.roll_back(id, self.planned.len(), error));
            }
            change_id = Some(id);
        }
        let (files, truncation, shortened) = shorten(self.files);
        if shortened {
            self.notes
                .push("Some diffs are left out to keep this short.".into());
        }
        Ok(ChangeResponse {
            change_id,
            applied: !self.dry_run,
            files,
            truncation,
            notes: self.notes,
        })
    }

    fn items(&self, actions: usize) -> Vec<ChangeItem> {
        self.planned[..actions]
            .iter()
            .flat_map(|p| p.items.iter().cloned())
            .collect()
    }

    fn perform(&mut self, index: usize) -> Result<()> {
        let Planned { action, items } = &mut self.planned[index];
        match action {
            Action::Write { path, bytes, mode } => {
                check_parent(path)?;
                check_unchanged(&items[0])?;
                fsio::write_atomic(path, bytes, *mode)?;
                let now = mode_of(path)?;
                if let Some(mode) = *mode
                    && mode != now
                {
                    set_mode(path, mode)?;
                }
                if let PathState::File { mode: recorded, .. } = &mut items[0].after {
                    *recorded = mode.unwrap_or(now);
                }
            }
            Action::Mkdir { path, mode } => {
                check_parent(path)?;
                fs::create_dir(&*path).map_err(|e| Error::io(path, &e))?;
                if let Some(mode) = mode {
                    set_mode(path, *mode)?;
                }
                items[0].after = PathState::Dir {
                    mode: mode_of(path)?,
                };
            }
            Action::Link { path, target } => {
                check_parent(path)?;
                std::os::unix::fs::symlink(target, &*path).map_err(|e| Error::io(path, &e))?;
            }
            Action::Copy { from, to } => {
                check_parent(from)?;
                check_parent(to)?;
                let old = items.last().filter(|i| i.before != PathState::Absent);
                if let Some(old) = old {
                    check_unchanged(old)?;
                }
                files::copy_into_place(from, to, old.is_some())?;
            }
            Action::Move { from, to } => {
                check_parent(from)?;
                check_parent(to)?;
                let replace = items.len() == 3;
                if replace {
                    check_unchanged(&items[0])?;
                }
                let left = files::move_entry(from, to, replace)?;
                if let Some(left) = left {
                    self.notes.push(format!(
                        "The copy left at {} could not be deleted.",
                        left.display()
                    ));
                }
            }
            Action::Trash { path } => {
                check_parent(path)?;
                let (found, location) = files::send_to_trash(path)?;
                items[0].after = PathState::Trashed { location };
                if !found {
                    self.notes.push(format!(
                        "{} is in the Trash, but its place there is not known. If undo cannot \
                         find it, put it back with Finder.",
                        path.display()
                    ));
                }
            }
            Action::Restore { location, path } => {
                check_parent(path)?;
                files::move_entry(location, path, false).map_err(|e| {
                    if e.code == ErrorCode::PermissionDenied {
                        e.hint("Put it back from the Trash with Finder instead.")
                    } else {
                        e
                    }
                })?;
            }
            Action::Delete { path } => {
                check_parent(path)?;
                check_unchanged(&items[0])?;
                let removed = if matches!(items[0].before, PathState::Dir { .. }) {
                    fs::remove_dir(&*path)
                } else {
                    fs::remove_file(&*path)
                };
                removed.map_err(|e| Error::io(path, &e))?;
            }
            Action::Discard { path } => {
                check_parent(path)?;
                files::delete_tree(path)?;
            }
        }
        Ok(())
    }

    /// Puts back everything that the first actions did, then forgets the
    /// change. Returns the error to report.
    fn roll_back(&mut self, id: i64, actions: usize, cause: Error) -> Error {
        let items = self.items(actions);
        let mut back = Plan {
            ctx: self.ctx,
            store: self.store.take(),
            files: Vec::new(),
            notes: Vec::new(),
            preview_note: PREVIEW,
            planned: Vec::new(),
            touched: HashSet::new(),
            dry_run: false,
            save: false,
            _lock: None,
        };
        let rules = Rules {
            finished: false,
            force: false,
            roll_back: true,
        };
        let result = undo::revert(&mut back, &items, rules)
            .and_then(|()| (0..back.planned.len()).try_for_each(|index| back.perform(index)));
        match result {
            Ok(()) => {
                // A record left behind is harmless: it reverts to what is
                // already there.
                let _ = back.store().and_then(|store| store.abandon_change(id));
                cause
            }
            Err(error) => Error {
                message: format!(
                    "{cause}. Part of the change was already made, and taking it back failed: \
                     {error}"
                ),
                ..cause
            }
            .hint(format!(
                "Fix the cause, then run `fennio undo {id}` to take back the rest."
            )),
        }
    }
}

// -------------------------------------------------------------------- helpers

/// The normal parts of a path, last one first, with `..` kept.
fn parts(path: &Path) -> Vec<OsString> {
    path.components()
        .rev()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect()
}

/// The same place under another folder, if `path` is `from` or inside it.
pub(super) fn rebase(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_owned()
    } else {
        to.join(rest)
    })
}

pub(super) fn same_ignoring_case(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.to_str(), b.to_str()) {
            (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
            _ => false,
        }
}

pub(super) fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
}

fn describe_disk(path: &Path) -> Result<PathState> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if is_missing(&e) => return Ok(PathState::Absent),
        other => other.map_err(|e| Error::io(path, &e))?,
    };
    let mode = meta.permissions().mode() & 0o7777;
    if meta.is_symlink() {
        let target = fs::read_link(path).map_err(|e| Error::io(path, &e))?;
        Ok(PathState::Symlink { target })
    } else if meta.is_dir() {
        Ok(PathState::Dir { mode })
    } else if meta.is_file() {
        Ok(PathState::File {
            hash: fsio::hash_file(path)?,
            size: meta.len(),
            mode,
            saved: false,
        })
    } else {
        Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a file or folder", path.display()),
        ))
    }
}

/// Compares contents. Permissions do not count, and neither does what is
/// inside a folder.
pub(super) fn matches_state(now: &PathState, expected: &PathState) -> bool {
    match (now, expected) {
        (PathState::Absent, PathState::Absent | PathState::Trashed { .. })
        | (PathState::Dir { .. }, PathState::Dir { .. }) => true,
        (PathState::File { hash: a, .. }, PathState::File { hash: b, .. }) => a == b,
        (PathState::Symlink { target: a }, PathState::Symlink { target: b }) => a == b,
        _ => false,
    }
}

/// Another program may have changed the file since the plan was made.
fn check_unchanged(item: &ChangeItem) -> Result<()> {
    if matches_state(&describe_disk(&item.path)?, &item.before) {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::StaleFile,
        format!("{} changed while fennio was working", item.path.display()),
    )
    .hint("Look at the file again, then repeat the change.")
    .retryable())
}

/// A folder may have been swapped for a link since the plan was made, which
/// could lead outside the allowed folders.
fn check_parent(path: &Path) -> Result<()> {
    let parent = path.parent().unwrap_or(Path::new("/"));
    let real = fs::canonicalize(parent).map_err(|e| Error::io(parent, &e))?;
    if same_ignoring_case(&real, parent) {
        return Ok(());
    }
    Err(Error::new(
        ErrorCode::StaleFile,
        format!("{} is now a link to another folder", parent.display()),
    ))
}

fn mode_of(path: &Path) -> Result<u32> {
    let meta = fs::symlink_metadata(path).map_err(|e| Error::io(path, &e))?;
    Ok(meta.permissions().mode() & 0o7777)
}

pub(super) fn set_mode(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| Error::io(path, &e))
}

/// Waits for other fennio processes that are changing files.
pub(super) fn lock_changes(store: &Store) -> Result<File> {
    let path = store.dir().join("change.lock");
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .and_then(|file| file.lock().map(|()| file))
        .map_err(|e| Error::io(&path, &e))
}

// --------------------------------------------------------------------- output

/// A short unified diff without file names. `None` when nothing differs.
fn diff(old: &str, new: &str) -> Option<String> {
    if old == new {
        return None;
    }
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(500))
        .diff_lines(old, new);
    let text = diff.unified_diff().context_radius(2).to_string();
    let mut lines = text.lines();
    let mut out = String::new();
    for line in lines.by_ref().take(DIFF_LINES) {
        out.push_str(&clip_line(line).0);
        out.push('\n');
    }
    let left = lines.count();
    if left > 0 {
        out.push_str(&format!("… {left} more diff lines\n"));
    }
    Some(out)
}

/// Keeps a response within the output limit. The last value is true when a
/// diff was dropped.
fn shorten(mut files: Vec<FileChange>) -> (Vec<FileChange>, Option<Truncation>, bool) {
    let total = files.len();
    files.truncate(LISTED_FILES);
    let truncation = (files.len() < total).then_some(Truncation {
        shown: files.len(),
        total: Some(total),
        next_offset: None,
    });
    let mut left = MAX_OUTPUT_BYTES * 3 / 4;
    let mut dropped = false;
    for file in &mut files {
        let size = file.diff.as_ref().map_or(0, String::len);
        if size > left {
            file.diff = None;
            dropped = true;
        } else {
            left -= size;
        }
    }
    (files, truncation, dropped)
}

impl Render for ChangeResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        for file in &self.files {
            render_file(&mut out, file, self.applied);
        }
        for note in &self.notes {
            out.push_str(note);
            out.push('\n');
        }
        if let Some(id) = self.change_id {
            out.push_str(&format!("Undo: fennio undo {id}\n"));
        }
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    /// Only a `replace` that found nothing. Other operations may have nothing
    /// to do, such as `mkdir --parents` on a folder that exists.
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.notes.first().is_some_and(|n| n == NO_MATCHES)
    }
}

fn render_file(out: &mut String, file: &FileChange, applied: bool) {
    let (did, would) = match file.action {
        ChangeAction::Created => ("Created", "create"),
        ChangeAction::Modified => ("Edited", "edit"),
        ChangeAction::Deleted => ("Deleted", "delete"),
        ChangeAction::Moved => ("Moved", "move"),
        ChangeAction::Copied => ("Copied", "copy"),
        ChangeAction::Trashed => ("Moved to the Trash:", "move to the Trash:"),
        ChangeAction::Restored => ("Restored", "restore"),
    };
    if applied {
        out.push_str(did);
    } else {
        out.push_str(&format!("Would {would}"));
    }
    if let Some(from) = &file.from {
        out.push_str(&format!(" {} to", from.display()));
    }
    out.push_str(&format!(" {}", file.path.display()));

    let mut details = Vec::new();
    match file.replacements {
        0 => {}
        1 => details.push("1 replacement".to_owned()),
        n => details.push(format!("{n} replacements")),
    }
    if let Some(hash) = &file.hash {
        details.push(format!("hash {hash}"));
    }
    let syntax = file.syntax.as_ref();
    if syntax.is_some_and(|s| s.status == SyntaxStatus::Clean) {
        details.push("syntax ok".to_owned());
    }
    if !details.is_empty() {
        out.push_str(&format!(" ({})", details.join(", ")));
    }
    out.push('\n');
    if let Some(syntax) = syntax.filter(|s| s.status == SyntaxStatus::NewErrors) {
        for error in &syntax.errors {
            out.push_str(&format!(
                "New syntax error on line {}: {}\n",
                error.line, error.message
            ));
        }
    }
    if let Some(diff) = &file.diff {
        out.push_str(diff);
    }
}

/// Counts things in words.
pub(super) fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}
