//! `mkdir`, `cp`, `mv` and `rm`, and the disk work behind them.

use std::{
    ffi::{CStr, CString},
    fs,
    io::{self, ErrorKind},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

use trash::macos::{DeleteMethod, TrashContextExtMacos};

use super::change::{Last, Plan, count, same_ignoring_case, set_mode};
use crate::{
    Context, Error, ErrorCode, Result,
    contract::{
        ChangeAction, ChangeResponse, CopyRequest, EntryKind, FileChange, MkdirRequest,
        MoveRequest, RemoveRequest,
    },
    fsio,
    limits::DEFAULT_MAX_REMOVE,
    store::PathState,
};

/// Stands in for the Trash when set, so that tests never fill the real one.
const TRASH_DIR_VAR: &str = "FENNIO_TRASH_DIR";

pub fn mkdir(ctx: &Context, request: &MkdirRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    plan_mkdir(&mut plan, &request.path, request.parents)?;
    let summary = plan.summary("mkdir");
    plan.finish("mkdir", summary, None)
}

pub fn copy(ctx: &Context, request: &CopyRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    plan_copy(&mut plan, &request.from, &request.to, request.overwrite)?;
    let summary = plan.summary("cp");
    plan.finish("cp", summary, None)
}

pub fn rename(ctx: &Context, request: &MoveRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    plan_move(&mut plan, &request.from, &request.to, request.overwrite)?;
    let summary = plan.summary("mv");
    plan.finish("mv", summary, None)
}

pub fn remove(ctx: &Context, request: &RemoveRequest) -> Result<ChangeResponse> {
    if request.paths.is_empty() {
        return Err(Error::invalid("name at least one path to remove"));
    }
    let mut plan = Plan::new(ctx, request.dry_run)?;
    let limit = request.max_items.unwrap_or(DEFAULT_MAX_REMOVE);
    plan_remove(&mut plan, &request.paths, limit)?;
    let summary = plan.summary("rm");
    plan.finish("rm", summary, None)
}

// ------------------------------------------------------------------- planning

pub(super) fn plan_mkdir(plan: &mut Plan<'_>, path: &Path, parents: bool) -> Result<()> {
    let real = plan.resolve(path, Last::Follow)?;
    match plan.kind(&real)? {
        Some(EntryKind::Dir) if parents => {
            let shown = plan.show(&real);
            plan.note(format!("{shown} already exists."));
            return Ok(());
        }
        Some(kind) => {
            let error = Error::new(
                ErrorCode::AlreadyExists,
                format!("{} already exists", plan.show(&real)),
            );
            return Err(if kind == EntryKind::Dir {
                error.hint("Pass `--parents` to accept a folder that exists.")
            } else {
                error
            });
        }
        None => {}
    }
    if !parents {
        plan.need_parent(&real)?;
    }
    for folder in plan.make_dirs(&real)? {
        let change = plan.file(&folder, ChangeAction::Created);
        plan.files.push(change);
    }
    Ok(())
}

pub(super) fn plan_copy(
    plan: &mut Plan<'_>,
    from: &Path,
    to: &Path,
    overwrite: bool,
) -> Result<()> {
    // Like `cp`, a link that is named directly is followed.
    let from = plan.resolve_existing(from, Last::Follow)?;
    let to = plan.resolve(to, Last::Keep)?;
    clear_destination(plan, &from, &to, overwrite)?;
    let (state, inside) = plan.copy(&from, &to)?;
    if inside > 0 {
        let shown = plan.show(&to);
        let things = count(inside, "item", "items");
        plan.note(format!("{shown} holds {things}."));
    }
    let change = from_to(plan, ChangeAction::Copied, &from, &to, &state);
    plan.files.push(change);
    Ok(())
}

pub(super) fn plan_move(
    plan: &mut Plan<'_>,
    from: &Path,
    to: &Path,
    overwrite: bool,
) -> Result<()> {
    let from = plan.resolve_existing(from, Last::Keep)?;
    let mut target = plan.resolve(to, Last::Keep)?;
    plan.check_removable(&from)?;
    if let (true, Some(Component::Normal(typed))) = (target == from, to.components().next_back())
        && Some(typed) != from.file_name()
    {
        // Only the case differs, as in `mv readme.md README.md`.
        target.set_file_name(typed);
    } else {
        clear_destination(plan, &from, &target, overwrite)?;
    }
    let state = plan.rename(&from, &target)?;
    let change = from_to(plan, ChangeAction::Moved, &from, &target, &state);
    plan.files.push(change);
    Ok(())
}

fn from_to(
    plan: &Plan<'_>,
    action: ChangeAction,
    from: &Path,
    to: &Path,
    state: &PathState,
) -> FileChange {
    FileChange {
        from: Some(plan.ctx.show(from)),
        hash: match state {
            PathState::File { hash, .. } => Some(fsio::short_hash(hash).to_owned()),
            _ => None,
        },
        ..plan.file(to, action)
    }
}

/// Checks that `to` can be created or replaced. A folder there goes to the
/// Trash; a file is left for the copy or move to replace in one step.
fn clear_destination(plan: &mut Plan<'_>, from: &Path, to: &Path, overwrite: bool) -> Result<()> {
    let (shown_from, shown) = (plan.show(from), plan.show(to));
    if from == to {
        return Err(Error::invalid(format!(
            "{shown_from} and {shown} are the same"
        )));
    }
    if to.starts_with(from) {
        return Err(Error::invalid(format!(
            "{shown_from} cannot be put inside itself"
        )));
    }
    if from.starts_with(to) {
        return Err(Error::invalid(format!(
            "{shown} cannot be replaced by something inside it"
        )));
    }
    plan.need_parent(to)?;
    let Some(kind) = plan.kind(to)? else {
        return Ok(());
    };
    let is_folder = kind == EntryKind::Dir;
    if !overwrite {
        let mut hint = "Pass `--overwrite` to replace it.".to_owned();
        if let (true, Some(name)) = (is_folder, from.file_name()) {
            hint = format!(
                "To put it inside, use {} as the destination. {hint}",
                Path::new(&shown).join(name).display()
            );
        }
        return Err(
            Error::new(ErrorCode::AlreadyExists, format!("{shown} already exists")).hint(hint),
        );
    }
    plan.check_removable(to)?;
    if is_folder != (plan.kind(from)? == Some(EntryKind::Dir)) {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("only one of {shown_from} and {shown} is a folder"),
        )
        .hint("Remove the destination first if it really should be replaced."));
    }
    if is_folder {
        plan.trash(to)?;
        plan.note(format!("The old {shown} goes to the Trash."));
    }
    Ok(())
}

pub(super) fn plan_remove(plan: &mut Plan<'_>, paths: &[PathBuf], limit: usize) -> Result<usize> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in paths {
        let real = plan.resolve_existing(path, Last::Keep)?;
        plan.check_removable(&real)?;
        if !roots.iter().any(|root| real.starts_with(root)) {
            roots.retain(|root| !root.starts_with(&real));
            roots.push(real);
        }
    }
    let mut total = roots.len();
    let mut only_in_trash = false;
    for root in &roots {
        if plan.kind(root)? == Some(EntryKind::Dir) {
            total += plan.walk(root)?.len();
            only_in_trash = true;
        }
    }
    if total > limit {
        return Err(Error::new(
            ErrorCode::TooManyItems,
            format!("this would remove {total} files and folders, more than the limit of {limit}"),
        )
        .hint(format!(
            "If that is right, repeat with `--max-items {total}`."
        )));
    }
    for root in &roots {
        let state = plan.trash(root)?;
        only_in_trash |= matches!(state, PathState::File { saved: false, .. });
        let change = plan.file(root, ChangeAction::Trashed);
        plan.files.push(change);
    }
    if total > roots.len() {
        plan.note(format!("{total} files and folders in total."));
    }
    if only_in_trash {
        plan.note("Undo takes them back from the Trash, so it needs them to still be there.");
    }
    Ok(total)
}

// ----------------------------------------------------------------------- disk

/// The path of an entry as the system knows it, with the right upper and lower
/// case. Does not follow a link in the last part.
pub(super) fn true_path(path: &Path) -> Option<PathBuf> {
    path_of(&open_entry(path)?)
}

/// Opens an entry only to learn about it. A link itself is opened, not what it
/// points to.
fn open_entry(path: &Path) -> Option<fs::File> {
    fs::File::options()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_SYMLINK | libc::O_NONBLOCK)
        .open(path)
        .ok()
}

fn path_of(file: &fs::File) -> Option<PathBuf> {
    let mut buffer = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: the descriptor is open, and `F_GETPATH` writes at most
    // `PATH_MAX` bytes, which is the size of the buffer.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
    if result < 0 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&buffer).ok()?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
}

/// A path that macOS keeps valid wherever the entry is moved on its volume.
pub(super) fn by_number(path: &Path) -> Option<PathBuf> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some(PathBuf::from(format!(
        "/.vol/{}/{}",
        meta.dev(),
        meta.ino()
    )))
}

pub(super) fn same_entry(a: &Path, b: &Path) -> bool {
    by_number(a).is_some_and(|number| Some(number) == by_number(b))
}

fn trash_dir() -> Option<PathBuf> {
    std::env::var_os(TRASH_DIR_VAR)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// Where something that was removed from `original` is in the Trash now, if it
/// is still there.
pub(super) fn find_in_trash(location: &Path, original: &Path) -> Option<PathBuf> {
    let found = if location.starts_with("/.vol") {
        // The number of a volume can change when the Mac restarts, but the
        // Trash is on the same volume as the original.
        let folder = original.ancestors().skip(1).find(|p| p.exists())?;
        let volume = fs::metadata(folder).ok()?.dev();
        let entry = location.file_name()?;
        true_path(&Path::new("/.vol").join(volume.to_string()).join(entry))?
    } else {
        location.to_owned()
    };
    fs::symlink_metadata(&found).ok()?;
    let in_trash = match trash_dir() {
        Some(folder) => found.starts_with(fs::canonicalize(folder).ok()?),
        None => found
            .components()
            .any(|c| c.as_os_str() == ".Trash" || c.as_os_str() == ".Trashes"),
    };
    in_trash.then_some(found)
}

/// Returns how to find the entry again. The Trash does not say where it puts
/// things, and most programs may not list it, but macOS can look up an entry by
/// its number. That also cannot be confused with something else of the same
/// name. The first value is false when the entry could not be found.
pub(super) fn send_to_trash(path: &Path) -> Result<(bool, PathBuf)> {
    let number = by_number(path).ok_or_else(|| Error::io(path, &ErrorKind::NotFound.into()))?;
    // For volumes without such numbers: an open file knows its own path.
    let open = open_entry(path);
    match trash_dir() {
        Some(folder) => move_to_folder(path, &folder)?,
        None => {
            let mut trash = trash::TrashContext::new();
            // The other method scripts Finder, which asks for permission.
            trash.set_delete_method(DeleteMethod::NsFileManager);
            trash.delete(path).map_err(|e| {
                Error::new(
                    ErrorCode::Io,
                    format!("{} could not be moved to the Trash: {e}", path.display()),
                )
                .hint("Check that you may change its folder, and that its volume has a Trash.")
            })?;
        }
    }
    if find_in_trash(&number, path).is_some() {
        return Ok((true, number));
    }
    let known = open.as_ref().and_then(path_of);
    Ok(match known.and_then(|p| find_in_trash(&p, path)) {
        Some(location) => (true, location),
        None => (false, number),
    })
}

fn move_to_folder(path: &Path, folder: &Path) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for attempt in 1.. {
        let target = if attempt == 1 {
            folder.join(&*name)
        } else {
            folder.join(format!("{name} {attempt}"))
        };
        match rename_new(path, &target) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            result => return result.map_err(|e| Error::io(path, &e)),
        }
    }
    unreachable!("some name is free")
}

/// Renames without ever replacing something.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (source, target) = (
        CString::new(from.as_os_str().as_bytes())?,
        CString::new(to.as_os_str().as_bytes())?,
    );
    // SAFETY: both are valid NUL-terminated strings that outlive the call.
    let result = unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    // Some network and external volumes cannot check and rename in one step.
    if matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
        if fs::symlink_metadata(to).is_ok() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        return fs::rename(from, to);
    }
    Err(error)
}

/// Moves an entry, copying it when `to` is on another volume. Returns what was
/// left behind if the original could not be deleted completely.
pub(super) fn move_entry(from: &Path, to: &Path, replace: bool) -> Result<Option<PathBuf>> {
    let only_case = same_ignoring_case(from, to) && same_entry(from, to);
    let renamed = if replace || only_case {
        fs::rename(from, to)
    } else {
        rename_new(from, to)
    };
    match renamed {
        Ok(()) => Ok(None),
        Err(e) if e.kind() == ErrorKind::CrossesDevices => move_by_copying(from, to, replace),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(Error::io(to, &e)),
        Err(e) => Err(Error::io(from, &e)),
    }
}

fn move_by_copying(from: &Path, to: &Path, replace: bool) -> Result<Option<PathBuf>> {
    copy_into_place(from, to, replace)?;
    // Renaming first shows whether the original may be removed at all, and
    // never leaves half of it under its own name.
    let mut name = std::ffi::OsString::from(".fennio-moved-");
    name.push(from.file_name().unwrap_or_default());
    let aside = from.with_file_name(name);
    if let Err(e) = rename_new(from, &aside) {
        delete_tree(to)?;
        return Err(Error::io(from, &e));
    }
    Ok(delete_tree(&aside).is_err().then_some(aside))
}

/// Copies a file, link or folder. It appears at `to` only once it is complete.
pub(super) fn copy_into_place(from: &Path, to: &Path, replace: bool) -> Result<()> {
    let parent = to.parent().unwrap_or(Path::new("/"));
    let stage = tempfile::Builder::new()
        .prefix(".fennio-")
        .tempdir_in(parent)
        .map_err(|e| Error::io(to, &e))?;
    let copy = stage.path().join("copy");
    let mut modes = Vec::new();
    copy_tree(from, &copy, to, &mut modes)?;
    if replace {
        fs::rename(&copy, to)
    } else {
        rename_new(&copy, to)
    }
    .map_err(|e| Error::io(to, &e))?;
    // Last, because a read-only folder could not have been filled or renamed.
    modes
        .iter()
        .try_for_each(|(folder, mode)| set_mode(folder, *mode))
}

/// Collects the permissions of folders, by their final path.
fn copy_tree(
    from: &Path,
    to: &Path,
    final_path: &Path,
    modes: &mut Vec<(PathBuf, u32)>,
) -> Result<()> {
    let fail = |e: &io::Error| Error::io(from, e);
    let meta = fs::symlink_metadata(from).map_err(|e| fail(&e))?;
    if !meta.is_dir() {
        fsio::clone_or_copy(from, to)?;
        return Ok(());
    }
    fs::create_dir(to).map_err(|e| Error::io(to, &e))?;
    for entry in fs::read_dir(from).map_err(|e| fail(&e))? {
        let name = entry.map_err(|e| fail(&e))?.file_name();
        copy_tree(
            &from.join(&name),
            &to.join(&name),
            &final_path.join(&name),
            modes,
        )?;
    }
    modes.push((final_path.to_owned(), meta.permissions().mode() & 0o7777));
    Ok(())
}

/// Deletes for good. Only for copies that fennio made itself.
pub(super) fn delete_tree(path: &Path) -> Result<()> {
    let fail = |e: &io::Error| Error::io(path, e);
    let meta = fs::symlink_metadata(path).map_err(|e| fail(&e))?;
    if !meta.is_dir() {
        return fs::remove_file(path).map_err(|e| fail(&e));
    }
    // Copied folders may be read-only.
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o700 != 0o700 {
        set_mode(path, mode | 0o700)?;
    }
    for entry in fs::read_dir(path).map_err(|e| fail(&e))? {
        delete_tree(&entry.map_err(|e| fail(&e))?.path())?;
    }
    fs::remove_dir(path).map_err(|e| fail(&e))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(base.join("a/locked")).unwrap();
        fs::write(base.join("a/f"), "f").unwrap();
        fs::write(base.join("a/locked/g"), "g").unwrap();
        symlink("f", base.join("a/link")).unwrap();
        set_mode(&base.join("a/locked"), 0o555).unwrap();
        (dir, base)
    }

    // What happens when a rename to another volume is refused.
    #[test]
    fn moving_by_copying_keeps_everything() {
        let (_dir, base) = tree();
        let (from, to) = (base.join("a"), base.join("b"));
        assert_eq!(move_by_copying(&from, &to, false).unwrap(), None);
        assert_eq!(fs::read(to.join("locked/g")).unwrap(), b"g");
        assert_eq!(fs::read_link(to.join("link")).unwrap(), Path::new("f"));
        let mode = fs::metadata(to.join("locked"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o555);
        let names: Vec<_> = fs::read_dir(&base).unwrap().collect();
        assert_eq!(names.len(), 1, "nothing else is left: {names:?}");
        delete_tree(&to).unwrap();
    }

    #[test]
    fn a_removed_entry_is_found_by_number_but_only_in_the_trash() {
        let (_dir, base) = tree();
        let trash = base.join(".Trash");
        fs::create_dir(&trash).unwrap();
        // macOS does not move a read-only folder.
        set_mode(&base.join("a/locked"), 0o755).unwrap();
        for name in ["f", "link", "locked"] {
            let original = base.join("a").join(name);
            let number = by_number(&original).unwrap();
            let there = trash.join("other name");
            fs::rename(&original, &there).unwrap();
            let volume_changed = Path::new("/.vol/1").join(number.file_name().unwrap());
            for location in [&number, &volume_changed] {
                assert_eq!(find_in_trash(location, &original), Some(there.clone()));
            }
            fs::rename(&there, base.join("elsewhere")).unwrap();
            assert_eq!(find_in_trash(&number, &original), None);
            delete_tree(&base.join("elsewhere")).unwrap();
            assert_eq!(find_in_trash(&number, &original), None);
        }
        delete_tree(&base.join("a")).unwrap();
    }

    #[test]
    fn renaming_never_replaces() {
        let (_dir, base) = tree();
        fs::write(base.join("b"), "b").unwrap();
        let error = rename_new(&base.join("a/f"), &base.join("b")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(base.join("b")).unwrap(), b"b");
        delete_tree(&base.join("a")).unwrap();
    }
}
