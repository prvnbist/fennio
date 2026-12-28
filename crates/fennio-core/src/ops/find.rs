//! `find`, and the folder walk that `grep` and `tree` share with it.

use std::{
    collections::HashSet,
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use globset::{GlobBuilder, GlobMatcher};
use ignore::{DirEntry, WalkBuilder, WalkState};
use regex::{Regex, RegexBuilder};
use time::{Date, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{EntryKind, FindRequest, FindResponse, FoundEntry, Page, SortKey, Truncation},
    limits, timefmt,
};

pub fn find(ctx: &Context, request: &FindRequest) -> Result<FindResponse> {
    let root = search_root(ctx, request.path.as_deref())?;
    if !root.is_dir() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a folder", ctx.show(&root).display()),
        )
        .hint("Give the folder to search. Use `info` to describe a file."));
    }
    if request.depth == Some(0) {
        return Err(Error::invalid("`depth` starts at 1"));
    }
    let filter = Filter::new(&root, request)?;

    let found = Mutex::new(Vec::new());
    let unreadable = AtomicUsize::new(0);
    let walk = |hidden, no_ignore| {
        let mut builder = walker(ctx, &root, hidden, no_ignore);
        builder.max_depth(request.depth);
        builder
    };
    each_entry(
        &walk(request.hidden, request.no_ignore),
        &unreadable,
        |entry| {
            if let Some(match_) = filter.check(entry) {
                lock(&found).push(match_);
            }
            WalkState::Continue
        },
    );
    let mut found = found.into_inner().unwrap_or_else(|e| e.into_inner());
    match request.sort {
        SortKey::Path => found.sort_unstable_by(|a, b| a.path.cmp(&b.path)),
        SortKey::Modified => found.sort_unstable_by(|a, b| {
            let time = |f: &Found| f.meta.as_ref().and_then(|m| m.modified().ok());
            time(b).cmp(&time(a)).then_with(|| a.path.cmp(&b.path))
        }),
        SortKey::Size => found.sort_unstable_by(|a, b| {
            let size = |f: &Found| f.meta.as_ref().map(Metadata::len);
            size(b).cmp(&size(a)).then_with(|| a.path.cmp(&b.path))
        }),
    }

    let mut notes = unreadable_note(&unreadable);
    if found.is_empty() {
        notes.extend(left_out_note(
            &root,
            (request.hidden, request.no_ignore),
            walk,
            |entry| filter.check(entry).is_some(),
        ));
        if let Some(pattern) = &request.pattern
            && !request.regex
            && !pattern.contains(['*', '?', '[', '{', '/'])
        {
            notes.push(format!(
                "A glob must match the whole name. Try `*{pattern}*`."
            ));
        }
    }

    notes.extend(past_end_note(request.page.offset, found.len()));

    let entries = found
        .into_iter()
        .map(|f| {
            let modified = f.meta.as_ref().and_then(|m| m.modified().ok());
            FoundEntry {
                path: ctx.show(&f.path),
                kind: f.kind,
                size: f.meta.as_ref().map(Metadata::len),
                modified: modified.map(|t| timefmt::rfc3339(timefmt::to_unix(t))),
            }
        })
        .collect();
    let (entries, truncation) = page_by_size(entries, &request.page, |e| line(e).len() + 1);
    Ok(FindResponse {
        entries,
        truncation,
        notes,
    })
}

struct Found {
    path: PathBuf,
    kind: EntryKind,
    /// Only read when something needs it.
    meta: Option<Metadata>,
}

struct Filter<'a> {
    root: &'a Path,
    name: Option<Pattern>,
    /// Match the path inside the folder, not just the name.
    whole_path: bool,
    kind: Option<EntryKind>,
    ext: Vec<String>,
    newer: Option<SystemTime>,
    needs_meta: bool,
}

enum Pattern {
    Glob(GlobMatcher),
    Regex(Regex),
}

impl<'a> Filter<'a> {
    fn new(root: &'a Path, request: &FindRequest) -> Result<Self> {
        let newer = request.newer.as_deref().map(parse_newer).transpose()?;
        let pattern = request.pattern.as_deref().filter(|p| !p.is_empty());
        Ok(Self {
            root,
            name: pattern.map(|p| compile(p, request.regex)).transpose()?,
            whole_path: pattern.is_some_and(|p| p.contains('/')),
            kind: request.kind,
            ext: request
                .ext
                .iter()
                .map(|e| format!(".{}", e.trim_start_matches('.').to_lowercase()))
                .collect(),
            newer,
            needs_meta: newer.is_some() || request.sort != SortKey::Path,
        })
    }

    fn check(&self, entry: &DirEntry) -> Option<Found> {
        let path = entry.path();
        let kind = kind_of(entry.file_type());
        if self.kind.is_some_and(|wanted| wanted != kind) {
            return None;
        }
        if !self.ext.is_empty() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            // `.rs` alone is a hidden file without an extension.
            let has = |ext: &String| name.len() > ext.len() && name.ends_with(ext.as_str());
            if !self.ext.iter().any(has) {
                return None;
            }
        }
        if let Some(pattern) = &self.name {
            let target = if self.whole_path {
                path.strip_prefix(self.root).unwrap_or(path)
            } else {
                Path::new(entry.file_name())
            };
            let matched = match pattern {
                Pattern::Glob(glob) => glob.is_match(target),
                Pattern::Regex(regex) => regex.is_match(&target.to_string_lossy()),
            };
            if !matched {
                return None;
            }
        }
        let meta = if self.needs_meta {
            entry.metadata().ok()
        } else {
            None
        };
        if let Some(newer) = self.newer {
            let modified = meta.as_ref().and_then(|m| m.modified().ok())?;
            if modified < newer {
                return None;
            }
        }
        Some(Found {
            path: path.to_owned(),
            kind,
            meta,
        })
    }
}

/// Upper and lower case matter only when the pattern has upper case, which is
/// what `fd` does.
fn compile(pattern: &str, regex: bool) -> Result<Pattern> {
    if regex {
        return RegexBuilder::new(pattern)
            .case_insensitive(!has_uppercase(pattern, true))
            .build()
            .map(Pattern::Regex)
            .map_err(|e| regex_error(pattern, &e.to_string()));
    }
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .case_insensitive(!has_uppercase(pattern, false))
        .build()
        .map(|glob| Pattern::Glob(glob.compile_matcher()))
        .map_err(|e| {
            Error::invalid(format!("`{pattern}` is not a valid glob: {}", e.kind()))
                .hint("Escape special characters with `\\`, or use a regular expression.")
        })
}

fn has_uppercase(pattern: &str, regex: bool) -> bool {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if regex && c == '\\' {
            // `\S` and similar are not letters to match.
            chars.next();
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// Turns the many-line message of the regex crate into one line with a hint.
pub(crate) fn regex_error(pattern: &str, message: &str) -> Error {
    let reason = message
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("error: "))
        .unwrap_or_else(|| message.lines().next().unwrap_or(message));
    let error = Error::invalid(format!(
        "`{pattern}` is not a valid regular expression: {reason}"
    ));
    if reason.contains("look-around") || reason.contains("backreference") {
        error.hint("Look-around and backreferences are not supported. Use a simpler pattern.")
    } else {
        error.hint("Escape special characters such as `(` with `\\`, or search for plain text.")
    }
}

/// A period such as `2h`, or a date.
fn parse_newer(text: &str) -> Result<SystemTime> {
    let text = text.trim();
    let invalid = || {
        Error::invalid(format!("`{text}` is not a period or a date"))
            .hint("Use a period such as 30m, 2h, 3d or 1w, or a date such as 2026-01-31.")
    };
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    if let (Ok(count), unit) = (text[..split].parse::<u64>(), &text[split..]) {
        let unit = match unit {
            "s" => Some(1),
            "m" | "min" => Some(60),
            "h" => Some(60 * 60),
            "d" => Some(24 * 60 * 60),
            "w" => Some(7 * 24 * 60 * 60),
            _ => None,
        };
        if let Some(unit) = unit {
            return count
                .checked_mul(unit)
                .and_then(|secs| SystemTime::now().checked_sub(Duration::from_secs(secs)))
                .ok_or_else(invalid);
        }
    }
    if let Ok(time) = OffsetDateTime::parse(text, &Rfc3339) {
        return Ok(time.into());
    }
    let format = time::macros::format_description!("[year]-[month]-[day]");
    let midnight = Date::parse(text, format).map_err(|_| invalid())?.midnight();
    let offset = UtcOffset::local_offset_at(midnight.assume_utc()).unwrap_or(UtcOffset::UTC);
    Ok(midnight.assume_offset(offset).into())
}

fn kind_of(file_type: Option<std::fs::FileType>) -> EntryKind {
    match file_type {
        Some(t) if t.is_dir() => EntryKind::Dir,
        Some(t) if t.is_symlink() => EntryKind::Symlink,
        Some(t) if t.is_file() => EntryKind::File,
        _ => EntryKind::Other,
    }
}

// ------------------------------------------------------ shared with others

pub(crate) fn entry_kind(entry: &DirEntry) -> EntryKind {
    kind_of(entry.file_type())
}

/// Where a search starts. Links are followed here, but never while walking, so
/// a walk cannot leave the allowed folders.
pub(crate) fn search_root(ctx: &Context, path: Option<&Path>) -> Result<PathBuf> {
    ctx.resolve(path.unwrap_or(Path::new(".")))
}

/// The same entries as `fd` and `rg` look at. Ignore files only count inside a
/// git repository, apart from `.ignore`.
pub(crate) fn walker(ctx: &Context, root: &Path, hidden: bool, no_ignore: bool) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .current_dir(ctx.cwd())
        .follow_links(false)
        .hidden(!hidden)
        .parents(!no_ignore)
        .ignore(!no_ignore)
        .git_ignore(!no_ignore)
        .git_global(!no_ignore)
        .git_exclude(!no_ignore)
        .threads(threads());
    builder
}

pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(12))
}

/// Calls `visit` for everything below the root, from several threads.
pub(crate) fn each_entry(
    builder: &WalkBuilder,
    unreadable: &AtomicUsize,
    visit: impl Fn(&DirEntry) -> WalkState + Sync,
) {
    builder.build_parallel().run(|| {
        Box::new(|entry| match entry {
            Ok(entry) if entry.depth() == 0 => WalkState::Continue,
            Ok(entry) => visit(&entry),
            Err(_) => {
                unreadable.fetch_add(1, Ordering::Relaxed);
                WalkState::Continue
            }
        })
    });
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn unreadable_note(count: &AtomicUsize) -> Vec<String> {
    match count.load(Ordering::Relaxed) {
        0 => Vec::new(),
        1 => vec!["1 file or folder could not be read.".to_owned()],
        n => vec![format!("{n} files or folders could not be read.")],
    }
}

/// Longest time spent on explaining an empty result. Folders such as `target`
/// can take many seconds, and the search itself is long done by then.
const PROBE_TIME: Duration = Duration::from_millis(75);

/// Explains an empty result: says whether hidden or ignored files match.
/// `hidden` and `no_ignore` are what the caller asked for, and `walk` makes a
/// walk for other values. `matches` is only called for what `walk` finds.
pub(crate) fn left_out_note(
    root: &Path,
    (hidden, no_ignore): (bool, bool),
    walk: impl Fn(bool, bool) -> WalkBuilder,
    matches: impl Fn(&DirEntry) -> bool + Sync,
) -> Option<String> {
    if hidden && no_ignore {
        return None;
    }
    let walk = |hidden, no_ignore| {
        let mut builder = walk(hidden, no_ignore);
        // Matches in git's own folder are never what the caller wants.
        builder.filter_entry(|entry| entry.file_name() != ".git");
        builder
    };
    // Everything that was left out is either ignored, or hidden, or both.
    let is_hidden = |path: &Path| {
        let inside = path.strip_prefix(root).unwrap_or(path);
        inside
            .components()
            .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
    };
    let deadline = Instant::now() + PROBE_TIME;
    let ignored = AtomicBool::new(false);
    let late = AtomicBool::new(false);
    let behind_hidden = Mutex::new(HashSet::new());
    let errors = AtomicUsize::new(0);
    each_entry(&walk(true, true), &errors, |entry| {
        if Instant::now() > deadline {
            late.store(true, Ordering::Relaxed);
            return WalkState::Quit;
        }
        if !matches(entry) {
            return WalkState::Continue;
        }
        if hidden || !is_hidden(entry.path()) {
            ignored.store(true, Ordering::Relaxed);
            return WalkState::Quit;
        }
        lock(&behind_hidden).insert(entry.path().to_owned());
        if no_ignore {
            WalkState::Quit
        } else {
            WalkState::Continue
        }
    });
    if ignored.into_inner() {
        return Some("Ignored files match. Include them with `--no-ignore`.".to_owned());
    }
    let behind_hidden = behind_hidden
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    if behind_hidden.is_empty() {
        return late.into_inner().then(|| {
            "Hidden and ignored files were not all checked, because there are many. \
             Include them with `--hidden --no-ignore`."
                .to_owned()
        });
    }
    let only_hidden = AtomicBool::new(no_ignore);
    if !no_ignore {
        each_entry(&walk(true, false), &errors, |entry| {
            if behind_hidden.contains(entry.path()) {
                only_hidden.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            WalkState::Continue
        });
    }
    Some(if only_hidden.into_inner() {
        "Hidden files match. Include them with `--hidden`.".to_owned()
    } else {
        "Files that are hidden and ignored match. Include them with `--hidden --no-ignore`."
            .to_owned()
    })
}

/// Takes one page out of a list, and ends it early when it gets too long. The
/// next page starts exactly where this one stopped.
pub(crate) fn page_by_size<T>(
    items: Vec<T>,
    page: &Page,
    size: impl Fn(&T) -> usize,
) -> (Vec<T>, Option<Truncation>) {
    let mut left = limits::MAX_OUTPUT_BYTES;
    let mut fits = 0;
    let wanted = page.limit.unwrap_or(limits::DEFAULT_RESULTS).max(1);
    for item in items.iter().skip(page.offset).take(wanted) {
        let size = size(item);
        if size > left && fits > 0 {
            break;
        }
        left = left.saturating_sub(size);
        fits += 1;
    }
    let page = Page {
        limit: Some(fits),
        offset: page.offset,
    };
    limits::paginate(items, &page, limits::DEFAULT_RESULTS)
}

pub(crate) fn past_end_note(offset: usize, total: usize) -> Option<String> {
    (total > 0 && offset >= total).then(|| format!("There are only {total} results."))
}

pub(crate) fn push_notes(out: &mut String, notes: &[String]) {
    for note in notes {
        out.push_str("note: ");
        out.push_str(note);
        out.push('\n');
    }
}

/// `1.5 KB` and similar.
pub(crate) fn human_size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "B" || value >= 100.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

fn line(entry: &FoundEntry) -> String {
    let mut out = entry.path.display().to_string();
    if entry.kind == EntryKind::Dir {
        out.push('/');
    }
    if let Some(size) = entry.size.filter(|_| entry.kind == EntryKind::File) {
        out.push_str("  ");
        out.push_str(&human_size(size));
    }
    if let Some(modified) = &entry.modified {
        out.push_str("  ");
        out.push_str(modified);
    }
    out
}

impl Render for FindResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        if self.entries.is_empty() {
            out.push_str("Nothing found.\n");
        }
        for entry in &self.entries {
            out.push_str(&line(entry));
            out.push('\n');
        }
        push_notes(&mut out, &self.notes);
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_cut_by_size_lose_nothing() {
        let items: Vec<usize> = (0..50).collect();
        let size = |_: &usize| limits::MAX_OUTPUT_BYTES / 7;
        let mut page = Page::default();
        let mut seen = Vec::new();
        loop {
            let (shown, more) = page_by_size(items.clone(), &page, size);
            assert!(shown.len() <= 7);
            seen.extend(shown);
            let Some(more) = more else { break };
            page.offset = more.next_offset.unwrap();
        }
        assert_eq!(seen, items);
    }

    #[test]
    fn one_huge_item_is_still_shown() {
        let (shown, more) = page_by_size(vec![1, 2], &Page::default(), |_| usize::MAX);
        assert_eq!(shown, [1]);
        assert_eq!(more.unwrap().next_offset, Some(1));
    }

    #[test]
    fn understands_periods_and_dates() {
        let since = parse_newer("2h").unwrap().elapsed().unwrap();
        assert_eq!(since.as_secs(), 2 * 60 * 60);
        let exact = parse_newer("2026-01-02T03:04:05Z").unwrap();
        assert_eq!(
            timefmt::rfc3339(timefmt::to_unix(exact)),
            "2026-01-02T03:04:05Z"
        );
        assert!(parse_newer("2026-01-31").is_ok());
        for bad in ["", "2", "h", "2 hours ago", "2026-13-01", "99999999999999w"] {
            let error = parse_newer(bad).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidInput, "{bad}");
        }
    }

    #[test]
    fn a_long_look_at_left_out_files_is_cut_short() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..200 {
            std::fs::write(dir.path().join(n.to_string()), "").unwrap();
        }
        let looked_at = AtomicUsize::new(0);
        let note = left_out_note(
            dir.path(),
            (false, false),
            |_, _| WalkBuilder::new(dir.path()),
            |_| {
                looked_at.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(PROBE_TIME);
                false
            },
        )
        .unwrap();
        assert!(looked_at.into_inner() < 200);
        assert!(note.contains("not all checked"), "{note}");
        assert!(note.contains("`--hidden --no-ignore`"), "{note}");
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(300 * 1024 * 1024), "300 MB");
    }
}
