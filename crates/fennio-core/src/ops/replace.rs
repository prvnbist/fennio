use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicUsize},
};

use ignore::{
    WalkBuilder, WalkState,
    overrides::{Override, OverrideBuilder},
};
use regex::{NoExpand, Regex, RegexBuilder};

use super::{
    change::{Last, NO_MATCHES, Plan, count},
    find::{each_entry, entry_kind, lock, threads},
    in_parallel,
};
use crate::{
    Context, Error, ErrorCode, Result,
    contract::{ChangeAction, ChangeResponse, EntryKind, ReplaceRequest},
    fsio::{self, TextFile},
};

pub fn replace(ctx: &Context, request: &ReplaceRequest) -> Result<ChangeResponse> {
    let pattern = pattern(request)?;
    let mut plan = Plan::new(ctx, !request.apply)?;
    plan.preview_note = "Preview only. Nothing was changed. Add `--apply` to make the change.";

    let start = request.path.as_deref().unwrap_or(Path::new("."));
    let root = plan.resolve_existing(start, Last::Follow)?;
    let single = plan.kind(&root)? != Some(EntryKind::Dir);
    let paths = if single {
        vec![root]
    } else {
        // Reading is the slow part, and most files have no match.
        let mut paths = text_files(ctx, &root, request)?;
        let wanted = in_parallel(&mut paths, threads(), |path| {
            Ok(worth_a_look(path, &pattern))
        })?;
        let mut wanted = wanted.into_iter();
        paths.retain(|_| wanted.next().unwrap_or(true));
        paths
    };

    let mut skipped = Vec::new();
    let mut not_utf8 = Vec::new();
    let mut total = 0;
    for path in paths {
        let file = match plan.read(&path) {
            Ok(file) => file,
            Err(e) if single => return Err(e),
            Err(e) if e.code == ErrorCode::NotText => {
                match plan.guess_text(&path) {
                    // Without knowing the encoding, a search for anything but
                    // ASCII could miss a match, so the file is always named.
                    Ok(Some(text)) if !request.old.is_ascii() || pattern.is_match(&text) => {
                        not_utf8.push(plan.show(&path));
                    }
                    // Binary files are left out without a word.
                    Ok(_) => {}
                    Err(_) => skipped.push(plan.show(&path)),
                }
                continue;
            }
            Err(_) => {
                skipped.push(plan.show(&path));
                continue;
            }
        };
        let (text, made) = replace_in(&file, &pattern, request);
        if made == 0 || text == file.text {
            continue;
        }
        let mut change = plan.write(&path, file.encode(&text), None, ChangeAction::Modified)?;
        change.replacements = made;
        total += made;
        plan.files.push(change);
    }

    if plan.files.is_empty() {
        plan.note(NO_MATCHES);
    } else if plan.files.len() > 1 {
        let made = count(total, "replacement", "replacements");
        let files = plan.files.len();
        plan.note(format!("{made} in {files} files."));
    }
    for (paths, why) in [
        (skipped, "that could not be read or are over 50 MB"),
        (not_utf8, "whose text is not UTF-8"),
    ] {
        if !paths.is_empty() {
            let first = paths[..paths.len().min(5)].join(", ");
            let files = count(paths.len(), "file", "files");
            plan.note(format!("Skipped {files} {why}: {first}"));
        }
    }
    let summary = format!("{} in {}", plan.summary("replace"), start.display());
    plan.finish("replace", summary, None)
}

/// False only for text that surely has no match. Anything unclear, such as a
/// file that cannot be read, is left to the loop that explains it.
fn worth_a_look(path: &Path, pattern: &Regex) -> bool {
    let Ok(bytes) = fsio::read_bytes(path) else {
        return true;
    };
    if fsio::looks_binary(&bytes) {
        return true;
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) => pattern.is_match(text.strip_prefix(fsio::BOM).unwrap_or(text)),
        Err(_) => true,
    }
}

fn pattern(request: &ReplaceRequest) -> Result<Regex> {
    if request.old.is_empty() {
        return Err(Error::invalid("the text to replace is empty"));
    }
    let source = if request.regex {
        Cow::Borrowed(request.old.as_str())
    } else {
        // `\n` also stands for the CRLF of files that use it.
        Cow::Owned(regex::escape(&request.old.replace("\r\n", "\n")).replace('\n', r"\r?\n"))
    };
    let pattern = RegexBuilder::new(&source)
        .case_insensitive(request.ignore_case)
        .multi_line(true)
        .crlf(true)
        .build()
        .map_err(|e| {
            Error::invalid(format!("the regular expression is not valid: {e}"))
                .hint("Leave out `--regex` to replace plain text.")
        })?;
    if request.regex {
        check_groups(&pattern, &request.new)?;
    }
    Ok(pattern)
}

/// Inserting a group that does not exist would silently insert nothing.
fn check_groups(pattern: &Regex, new: &str) -> Result<()> {
    let known = |name: &str| match name.parse::<usize>() {
        Ok(number) => number < pattern.captures_len(),
        Err(_) => pattern.capture_names().flatten().any(|n| n == name),
    };
    let mut rest = new;
    while let Some(at) = rest.find('$') {
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            rest = after;
            continue;
        }
        let name = match rest.strip_prefix('{') {
            Some(inner) => inner.split_once('}').map_or("", |(name, _)| name),
            None => {
                let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
                &rest[..rest.len() - rest.trim_start_matches(word).len()]
            }
        };
        if !name.is_empty() && !known(name) {
            return Err(
                Error::invalid(format!("the pattern has no group called `{name}`"))
                    .hint("Write `${1}` when text follows the number, and `$$` for a dollar sign."),
            );
        }
    }
    Ok(())
}

fn replace_in(file: &TextFile, pattern: &Regex, request: &ReplaceRequest) -> (String, usize) {
    let made = pattern.find_iter(&file.text).count();
    if made == 0 {
        return (String::new(), 0);
    }
    let new = file.adapt(&request.new);
    let text = if request.regex {
        pattern.replace_all(&file.text, new.as_str())
    } else {
        pattern.replace_all(&file.text, NoExpand(&new))
    };
    (text.into_owned(), made)
}

/// The files to look at, in a stable order. Links are not followed.
fn text_files(ctx: &Context, root: &Path, request: &ReplaceRequest) -> Result<Vec<PathBuf>> {
    let globs = globs(root, &request.globs)?;
    let storage = std::fs::canonicalize(ctx.data_dir()).ok();
    let use_ignore = !request.no_ignore;
    let mut walker = WalkBuilder::new(root);
    walker
        .follow_links(false)
        .hidden(!request.hidden)
        .ignore(use_ignore)
        .git_ignore(use_ignore)
        .git_global(use_ignore)
        .git_exclude(use_ignore)
        .parents(use_ignore)
        .threads(threads())
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            // Changing files in there would damage the repository.
            let is_git = entry.depth() > 0 && entry.file_name() == ".git";
            let ours = storage.as_deref() == Some(entry.path());
            let excluded = entry.depth() > 0 && globs.matched(entry.path(), is_dir).is_ignore();
            !(is_git || ours || excluded)
        });
    let files = Mutex::new(Vec::new());
    // A folder that cannot be read holds nothing that could be changed.
    let unreadable = AtomicUsize::new(0);
    each_entry(&walker, &unreadable, |entry| {
        if entry_kind(entry) == EntryKind::File {
            lock(&files).push(entry.path().to_owned());
        }
        WalkState::Continue
    });
    let mut files = files.into_inner().unwrap_or_else(|e| e.into_inner());
    files.sort_unstable();
    Ok(files)
}

fn globs(root: &Path, globs: &[String]) -> Result<Override> {
    let invalid = |e: ignore::Error| Error::invalid(format!("a glob is not valid: {e}"));
    let mut builder = OverrideBuilder::new(root);
    for glob in globs {
        builder.add(glob).map_err(invalid)?;
    }
    builder.build().map_err(invalid)
}
