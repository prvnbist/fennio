//! `undo` and `history`. How changes are recorded is described in
//! [`super::change`].

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    change::{Last, Plan, count, lock_changes, matches_state, same_ignoring_case},
    files,
};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{
        ChangeAction, ChangeResponse, ClearRequest, ClearResponse, EntryKind, FileChange,
        HistoryRequest, HistoryResponse, Truncation, UndoRequest,
    },
    limits,
    store::{ChangeItem, PathState},
};

/// Changes listed by `history` unless asked for more.
const DEFAULT_CHANGES: usize = 20;
/// Most paths named when an undo is refused.
const LISTED_CONFLICTS: usize = 10;

pub fn history(ctx: &Context, request: &HistoryRequest) -> Result<HistoryResponse> {
    let store = ctx.store()?;
    let mut changes = store.changes()?;
    if ctx.roots().is_some() {
        // A limited session must not learn about other folders.
        let mut visible = Vec::new();
        for change in changes {
            if in_roots(ctx, &store.change(change.id)?.items) {
                visible.push(change);
            }
        }
        changes = visible;
    }
    let (mut changes, truncation) = limits::paginate(changes, &request.page, DEFAULT_CHANGES);
    for change in &mut changes {
        if !store.change(change.id)?.finished {
            change.summary.push_str(" (interrupted)");
        }
    }
    Ok(HistoryResponse {
        changes,
        truncation,
    })
}

pub fn clear(ctx: &Context, request: &ClearRequest) -> Result<ClearResponse> {
    ctx.ensure_writable()?;
    if !request.confirm {
        return Err(Error::invalid(
            "this deletes all history, checkpoints and job logs, and nothing can be undone \
             afterwards",
        )
        .hint("Pass `--yes` to confirm."));
    }
    let mut store = ctx.store()?;
    let _lock = lock_changes(&store)?;
    store.clear()
}

pub fn undo(ctx: &Context, request: &UndoRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    let store = match plan.store.take() {
        Some(store) => store,
        None => ctx.store()?,
    };
    let id = match request.id {
        Some(id) => id,
        None => store.latest_undoable(ctx.cwd())?.ok_or_else(|| {
            Error::new(
                ErrorCode::NotFound,
                "there is nothing to undo in this folder",
            )
            .hint("List all changes with `fennio history`, then name one.")
        })?,
    };
    let change = store.change(id)?;
    if !in_roots(ctx, &change.items) {
        return Err(Error::new(
            ErrorCode::OutsideRoot,
            format!("change {id} touched files outside the allowed folders"),
        ));
    }
    if let Some(by) = change.undone_by {
        return Err(
            Error::invalid(format!("change {id} was already undone by change {by}"))
                .hint(format!("To bring it back, run `fennio undo {by}`.")),
        );
    }
    plan.store = Some(store);
    let rules = Rules {
        finished: change.finished,
        force: request.force,
        roll_back: false,
    };
    revert(&mut plan, &change.items, rules).map_err(|e| {
        if e.code == ErrorCode::StaleFile {
            let message = format!("cannot undo change {id}: {}", e.message);
            Error { message, ..e }
        } else {
            e
        }
    })?;
    if !change.finished {
        plan.note(format!(
            "Change {id} was interrupted, so only the part that was made is undone."
        ));
    }
    if plan.is_empty() {
        plan.note("Everything was already as it was before the change.");
    }
    // An undo of an undo would otherwise repeat every step before it.
    let summary = change.summary.trim_start_matches("undo ");
    plan.finish("undo", format!("undo {id}: {summary}"), Some(id))
}

fn in_roots(ctx: &Context, items: &[ChangeItem]) -> bool {
    ctx.roots().is_none_or(|roots| {
        items
            .iter()
            .all(|item| roots.iter().any(|root| item.path.starts_with(root)))
    })
}

// ------------------------------------------------------------------ reverting

#[derive(Debug, Clone, Copy)]
pub(super) struct Rules {
    /// False when only the first part of the items may have been carried out.
    pub finished: bool,
    /// Go ahead even when something changed since. What is in the way goes to
    /// the Trash or the history, so this can be undone as well.
    pub force: bool,
    /// Taking back a change that just failed: what it created is deleted for
    /// good, since nobody else has seen it.
    pub roll_back: bool,
}

/// Items that belong together. See [`super::change`].
enum Unit<'a> {
    Move {
        from: &'a Path,
        to: &'a Path,
        state: &'a PathState,
    },
    Folder {
        root: &'a Path,
        inside: &'a [ChangeItem],
    },
    One(&'a ChangeItem),
}

/// The last unit, and the items before it.
fn last_unit(items: &[ChangeItem]) -> Option<(Unit<'_>, &[ChangeItem])> {
    let (last, rest) = items.split_last()?;
    if last.before == PathState::Absent {
        if let Some((from, earlier)) = rest.split_last()
            && from.after == PathState::Absent
            && from.before == last.after
        {
            let unit = Unit::Move {
                from: &from.path,
                to: &last.path,
                state: &last.after,
            };
            return Some((unit, earlier));
        }
        if matches!(last.after, PathState::Dir { .. }) {
            let inside = rest
                .iter()
                .rev()
                .take_while(|i| {
                    i.before == PathState::Absent
                        && i.path != last.path
                        && i.path.starts_with(&last.path)
                })
                .count();
            if inside > 0 {
                let (earlier, inside) = rest.split_at(rest.len() - inside);
                let root = &last.path;
                return Some((Unit::Folder { root, inside }, earlier));
            }
        }
    }
    Some((Unit::One(last), rest))
}

/// Plans the reverse of recorded items, from the last to the first.
pub(super) fn revert(plan: &mut Plan<'_>, items: &[ChangeItem], rules: Rules) -> Result<()> {
    let mut revert = Revert {
        plan,
        rules,
        conflicts: BTreeMap::new(),
        can_force: true,
    };
    let mut left = items;
    while let Some((unit, earlier)) = last_unit(left) {
        revert.unit(&unit, earlier)?;
        left = earlier;
    }
    revert.check_conflicts()
}

struct Revert<'p, 'a> {
    plan: &'p mut Plan<'a>,
    rules: Rules,
    /// What stands in the way, by path.
    conflicts: BTreeMap<PathBuf, &'static str>,
    /// False when `force` would not help either.
    can_force: bool,
}

impl Revert<'_, '_> {
    fn check_conflicts(&self) -> Result<()> {
        if self.conflicts.is_empty() || (self.rules.force && self.can_force) {
            return Ok(());
        }
        let mut listed: Vec<String> = self
            .conflicts
            .iter()
            .take(LISTED_CONFLICTS)
            .map(|(path, why)| format!("{} {why}", self.plan.show(path)))
            .collect();
        if self.conflicts.len() > listed.len() {
            let more = self.conflicts.len() - listed.len();
            listed.push(format!("and {}", count(more, "more", "more")));
        }
        let error = Error::new(ErrorCode::StaleFile, listed.join(", "));
        Err(if self.can_force {
            error.hint(
                "Check those files. Pass `--force` to undo anyway; that can be undone as well.",
            )
        } else {
            error
        })
    }

    fn conflict(&mut self, path: &Path, why: &'static str) {
        self.conflicts.entry(path.to_owned()).or_insert(why);
    }

    /// In an interrupted change, a path that fits neither before nor after may
    /// just be waiting for an earlier item, which will judge it.
    fn is_left_to(&self, earlier: &[ChangeItem], path: &Path) -> bool {
        !self.rules.finished
            && earlier
                .iter()
                .any(|i| path.starts_with(&i.path) || i.path.starts_with(path))
    }

    fn unit(&mut self, unit: &Unit<'_>, earlier: &[ChangeItem]) -> Result<()> {
        let path = match unit {
            Unit::Move { from, .. } => from,
            Unit::Folder { root, .. } => root,
            Unit::One(item) => item.path.as_path(),
        };
        // A link in the way could lead somewhere else entirely.
        if !same_ignoring_case(&self.plan.resolve(path, Last::Keep)?, path) {
            self.can_force = false;
            self.conflict(path, "is now reached through a link");
            return Ok(());
        }
        match unit {
            Unit::Move { from, to, state } => self.undo_move(from, to, state, earlier),
            Unit::Folder { root, inside } => self.undo_folder(root, inside, earlier),
            Unit::One(item) => self.undo_one(item, earlier),
        }
    }

    fn undo_move(
        &mut self,
        from: &Path,
        to: &Path,
        state: &PathState,
        earlier: &[ChangeItem],
    ) -> Result<()> {
        let now = self.plan.describe(to)?;
        let only_case = same_ignoring_case(from, to) && files::same_entry(from, to);
        let old_place = if only_case {
            PathState::Absent
        } else {
            self.plan.describe(from)?
        };
        let moved = matches_state(&now, state);
        if !moved && matches_state(&old_place, state) {
            return Ok(()); // Already back.
        }
        if !moved || old_place != PathState::Absent {
            if self.is_left_to(earlier, from) || self.is_left_to(earlier, to) {
                return Ok(());
            }
            if now == PathState::Absent {
                self.can_force = false;
                self.conflict(to, "is gone");
                return Ok(());
            }
            if !moved {
                self.conflict(to, "changed");
            }
            if old_place != PathState::Absent {
                self.conflict(from, "exists again");
                self.clear(from)?;
            }
        }
        self.need_parent(from)?;
        if !self.rules.roll_back {
            self.plan.check_removable(to)?;
        }
        self.plan.rename(to, from)?;
        let change = FileChange {
            from: Some(self.plan.ctx.show(to)),
            ..self.plan.file(from, ChangeAction::Moved)
        };
        self.plan.files.push(change);
        Ok(())
    }

    /// A copied folder leaves as a whole, once nothing in it is new.
    fn undo_folder(
        &mut self,
        root: &Path,
        inside: &[ChangeItem],
        earlier: &[ChangeItem],
    ) -> Result<()> {
        match self.plan.kind(root)? {
            None => return Ok(()),
            Some(EntryKind::Dir) => {}
            Some(_) if self.is_left_to(earlier, root) => return Ok(()),
            Some(_) => self.conflict(root, "is no longer a folder"),
        }
        let mut expected: BTreeMap<&Path, &PathState> = inside
            .iter()
            .map(|i| (i.path.as_path(), &i.after))
            .collect();
        if self.plan.kind(root)? == Some(EntryKind::Dir) {
            for path in self.plan.walk(root)? {
                match expected.remove(path.as_path()) {
                    None => self.conflict(&path, "is new"),
                    Some(state) => {
                        if !matches_state(&self.plan.describe(&path)?, state) {
                            self.conflict(&path, "changed");
                        }
                    }
                }
            }
            for path in expected.into_keys() {
                self.conflict(path, "is gone");
            }
        }
        if self.rules.roll_back {
            self.plan.discard(root);
            return Ok(());
        }
        self.plan.check_removable(root)?;
        self.plan.trash(root)?;
        let change = self.plan.file(root, ChangeAction::Trashed);
        self.plan.files.push(change);
        Ok(())
    }

    fn undo_one(&mut self, item: &ChangeItem, earlier: &[ChangeItem]) -> Result<()> {
        let path = item.path.as_path();
        let now = self.plan.describe(path)?;
        if !matches_state(&now, &item.after) {
            if matches_state(&now, &item.before) || self.is_left_to(earlier, path) {
                return Ok(());
            }
            let why = match (&now, &item.after) {
                (PathState::Absent, _) => "is gone",
                (_, PathState::Absent | PathState::Trashed { .. }) => "exists again",
                _ => "changed",
            };
            self.conflict(path, why);
        }
        match &item.before {
            PathState::Absent => {
                let has_contents =
                    matches!(now, PathState::Dir { .. }) && !self.plan.names(path)?.is_empty();
                if has_contents {
                    self.conflict(path, "holds new files");
                }
                if let Some(action) = self.clear(path)? {
                    let change = self.plan.file(path, action);
                    self.plan.files.push(change);
                }
                Ok(())
            }
            PathState::Trashed { .. } => {
                if now != PathState::Absent {
                    self.plan.check_removable(path)?;
                    self.plan.trash(path)?;
                    let change = self.plan.file(path, ChangeAction::Trashed);
                    self.plan.files.push(change);
                }
                Ok(())
            }
            before => self.bring_back(path, before, &item.after, &now),
        }
    }

    /// Makes `path` what it was, when that was not nothing.
    fn bring_back(
        &mut self,
        path: &Path,
        before: &PathState,
        after: &PathState,
        now: &PathState,
    ) -> Result<()> {
        self.need_parent(path)?;
        if let PathState::Trashed { location } = after {
            if let Some(found) = self.find_in_trash(location, path, before)? {
                self.clear(path)?;
                self.plan.restore(&found, path)?;
                let change = self.plan.file(path, ChangeAction::Restored);
                self.plan.files.push(change);
                return Ok(());
            }
            if matches!(
                before,
                PathState::Dir { .. } | PathState::File { saved: false, .. }
            ) {
                return Err(Error::new(
                    ErrorCode::NotFound,
                    format!("{} is no longer in the Trash", self.plan.show(path)),
                )
                .hint("It was only kept there, so fennio cannot bring it back."));
            }
            let shown = self.plan.show(path);
            self.plan.note(format!(
                "{shown} is no longer in the Trash, so it is restored from the history."
            ));
        }
        let change = match before {
            PathState::File {
                hash, mode, saved, ..
            } => {
                if !saved {
                    return Err(Error::new(
                        ErrorCode::TooLarge,
                        format!(
                            "the old contents of {} were too large to save",
                            self.plan.show(path)
                        ),
                    ));
                }
                let store =
                    self.plan.store.as_ref().ok_or_else(|| {
                        Error::new(ErrorCode::Storage, "fennio storage is not open")
                    })?;
                let bytes = store.get_blob(hash)?;
                if !matches!(now, PathState::File { .. }) {
                    self.clear(path)?;
                }
                self.plan
                    .write(path, bytes, Some(*mode), ChangeAction::Restored)?
            }
            PathState::Symlink { target } => {
                self.clear(path)?;
                self.plan.link(path, target);
                self.plan.file(path, ChangeAction::Restored)
            }
            PathState::Dir { mode } => {
                if !matches!(now, PathState::Dir { .. }) {
                    self.clear(path)?;
                    self.plan.mkdir(path, Some(*mode));
                }
                self.plan.file(path, ChangeAction::Restored)
            }
            PathState::Absent | PathState::Trashed { .. } => return Ok(()),
        };
        self.plan.files.push(change);
        Ok(())
    }

    /// Only accepts what was really removed, not something else that has its
    /// place now.
    fn find_in_trash(
        &self,
        location: &Path,
        original: &Path,
        before: &PathState,
    ) -> Result<Option<PathBuf>> {
        let Some(found) = files::find_in_trash(location, original) else {
            return Ok(None);
        };
        let state = self.plan.describe(&found)?;
        Ok(matches_state(&state, before).then_some(found))
    }

    /// Takes away whatever is at a path, in a way that can be undone. Returns
    /// what was done.
    fn clear(&mut self, path: &Path) -> Result<Option<ChangeAction>> {
        let Some(kind) = self.plan.kind(path)? else {
            return Ok(None);
        };
        if self.rules.roll_back {
            self.plan.discard(path);
            return Ok(Some(ChangeAction::Deleted));
        }
        if kind == EntryKind::Dir {
            self.plan.check_removable(path)?;
            if !self.plan.names(path)?.is_empty() {
                self.plan.trash(path)?;
                return Ok(Some(ChangeAction::Trashed));
            }
        }
        Ok(Some(if self.plan.delete(path)? {
            ChangeAction::Trashed
        } else {
            ChangeAction::Deleted
        }))
    }

    /// The folder that held something may be gone.
    fn need_parent(&mut self, path: &Path) -> Result<()> {
        let Some(parent) = path.parent() else {
            return Ok(());
        };
        match self.plan.kind(parent)? {
            Some(EntryKind::Dir) => {}
            None => {
                self.conflict(parent, "is gone");
                self.plan.make_dirs(parent)?;
            }
            Some(_) => {
                self.can_force = false;
                self.conflict(parent, "is no longer a folder");
            }
        }
        Ok(())
    }
}

// --------------------------------------------------------------------- output

impl Render for HistoryResponse {
    fn render(&self) -> String {
        if self.changes.is_empty() {
            return "No changes are recorded.".into();
        }
        self.changes
            .iter()
            .map(|change| {
                let undone = change
                    .undone_by
                    .map(|by| format!(" (undone by {by})"))
                    .unwrap_or_default();
                format!("{} {} {}{undone}\n", change.id, change.time, change.summary)
            })
            .collect()
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for ClearResponse {
    fn render(&self) -> String {
        #[allow(clippy::cast_precision_loss)]
        let megabytes = self.bytes_freed as f64 / 1e6;
        format!(
            "Deleted {}, {} and {}. {megabytes:.1} MB freed.",
            count(self.changes, "change", "changes"),
            count(self.checkpoints, "checkpoint", "checkpoints"),
            count(self.jobs, "job", "jobs"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewChange, Store};

    struct Fixture {
        _dir: tempfile::TempDir,
        ctx: Context,
        store: Store,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let work = dir.path().join("work");
            std::fs::create_dir(&work).unwrap();
            let ctx = Context::new(&work, &dir.path().join("data")).unwrap();
            let store = ctx.store().unwrap();
            Self {
                _dir: dir,
                ctx,
                store,
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.ctx.cwd().join(name)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.path(name), text).unwrap();
        }

        fn read(&self, name: &str) -> Option<String> {
            std::fs::read_to_string(self.path(name)).ok()
        }

        fn state(&self, text: &str) -> PathState {
            PathState::File {
                hash: self.store.put_blob(text.as_bytes()).unwrap(),
                size: text.len() as u64,
                mode: 0o644,
                saved: true,
            }
        }

        fn item(&self, name: &str, before: PathState, after: PathState) -> ChangeItem {
            ChangeItem {
                path: self.path(name),
                before,
                after,
            }
        }

        /// Records a change that never reached its end.
        fn interrupted(&mut self, items: Vec<ChangeItem>) -> i64 {
            self.store
                .begin_change(&NewChange {
                    operation: "apply".into(),
                    summary: "apply".into(),
                    items,
                    undoes: None,
                })
                .unwrap()
        }

        fn undo(&self, id: i64) -> Result<ChangeResponse> {
            let request = UndoRequest {
                id: Some(id),
                ..UndoRequest::default()
            };
            undo(&self.ctx, &request)
        }
    }

    /// Two edits of `a`, then `b` moves to `c`, then `d` is created. The change
    /// is stopped after every possible number of steps.
    #[test]
    fn an_interrupted_change_is_undone_as_far_as_it_got() {
        for steps in 0..=4 {
            let mut f = Fixture::new();
            let (one, two, three) = (f.state("1"), f.state("2"), f.state("3"));
            let b = f.state("b");
            let items = vec![
                f.item("a", one, two.clone()),
                f.item("a", two, three),
                f.item("b", b.clone(), PathState::Absent),
                f.item("c", PathState::Absent, b),
                f.item("d", PathState::Absent, f.state("d")),
            ];
            f.write("a", ["1", "2", "3", "3", "3"][steps]);
            f.write(if steps >= 3 { "c" } else { "b" }, "b");
            if steps >= 4 {
                f.write("d", "d");
            }
            let id = f.interrupted(items);
            let response = f.undo(id).unwrap_or_else(|e| panic!("{steps}: {e}"));
            assert!(response.notes[0].contains("interrupted"));
            assert_eq!(f.read("a").as_deref(), Some("1"), "{steps}");
            assert_eq!(f.read("b").as_deref(), Some("b"), "{steps}");
            assert_eq!((f.read("c"), f.read("d")), (None, None), "{steps}");
            assert!(f.store.change(id).unwrap().undone_by.is_some());
        }
    }

    #[test]
    fn an_interrupted_change_still_protects_later_work() {
        let mut f = Fixture::new();
        let items = vec![f.item("a", f.state("1"), f.state("2"))];
        f.write("a", "mine");
        let id = f.interrupted(items);
        assert_eq!(f.undo(id).unwrap_err().code, ErrorCode::StaleFile);
        assert_eq!(f.read("a").as_deref(), Some("mine"));
        let changes = history(&f.ctx, &HistoryRequest::default()).unwrap().changes;
        assert!(changes[0].summary.ends_with("(interrupted)"));
    }

    #[test]
    fn a_removed_file_comes_back_even_when_the_trash_was_emptied() {
        let mut f = Fixture::new();
        let after = PathState::Trashed {
            location: "/.vol/1/2".into(),
        };
        let items = vec![f.item("a", f.state("old"), after)];
        let id = f.interrupted(items);
        let response = f.undo(id).unwrap();
        assert_eq!(f.read("a").as_deref(), Some("old"));
        assert!(
            response
                .notes
                .iter()
                .any(|n| n.contains("no longer in the Trash"))
        );
    }
}
