//! Searching happens in two passes. The first counts the matches in every
//! file, in parallel. The second reads only the files on the wanted page, in
//! order, so results are stable and memory use stays small.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, MmapChoice, Searcher, SearcherBuilder, Sink, SinkFinish, SinkMatch,
};
use ignore::{
    WalkState,
    overrides::{Override, OverrideBuilder},
};

use super::{
    find::{
        each_entry, entry_kind, left_out_note, lock, page_by_size, past_end_note, push_notes,
        regex_error, search_root, unreadable_note, walker,
    },
    outline::symbol_line,
};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{
        EntryKind, GrepFile, GrepHit, GrepMode, GrepRequest, GrepResponse, Line, Symbol, Truncation,
    },
    fsio, limits,
    syntax::{self, Language},
};

/// Longer functions and types are not shown whole by `block`.
const MAX_BLOCK_LINES: usize = limits::DEFAULT_LINES;
/// Matches looked at beyond the page, to finish a block that is on it.
const LOOKAHEAD: usize = 10_000;

pub fn grep(ctx: &Context, request: &GrepRequest) -> Result<GrepResponse> {
    if request.pattern.is_empty() {
        return Err(Error::invalid("the pattern is empty"));
    }
    let root = search_root(ctx, request.path.as_deref())?;
    if !root.is_dir() && !root.is_file() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a file or folder", ctx.show(&root).display()),
        ));
    }
    let search = Search {
        matcher: matcher(request)?,
        multiline: request.multiline,
        mode: request.mode,
        explicit: root.is_file(),
        idle: Mutex::default(),
    };
    let globs = overrides(ctx, &request.globs)?;

    let found = Mutex::new(Vec::new());
    let unreadable = AtomicUsize::new(0);
    let searched: Mutex<HashSet<PathBuf>> = Mutex::default();
    let walk = |hidden, no_ignore| {
        let mut builder = walker(ctx, &root, hidden, no_ignore);
        builder.overrides(globs.clone());
        builder
    };
    if search.explicit {
        let count = search
            .count(&root)
            .map_err(|e| Error::io(&ctx.show(&root), &e))?;
        if count.matches > 0 {
            lock(&found).push((root.clone(), count));
        }
    } else {
        let builder = walk(request.hidden, request.no_ignore);
        each_entry(&builder, &unreadable, |entry| {
            if entry_kind(entry) == EntryKind::File {
                // Only an empty result needs these.
                if lock(&found).is_empty() {
                    lock(&searched).insert(entry.path().to_owned());
                }
                match search.count(entry.path()) {
                    Ok(count) if count.matches > 0 => {
                        lock(&found).push((entry.path().to_owned(), count));
                    }
                    Ok(_) => {}
                    Err(_) => {
                        unreadable.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            WalkState::Continue
        });
    }
    let mut found = found.into_inner().unwrap_or_else(|e| e.into_inner());
    found.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let mut notes = unreadable_note(&unreadable);
    if found.is_empty() && !search.explicit {
        // Listing files again is quick, but reading them again is not.
        let searched = searched.into_inner().unwrap_or_else(|e| e.into_inner());
        notes.extend(left_out_note(
            &root,
            (request.hidden, request.no_ignore),
            walk,
            |entry| {
                entry_kind(entry) == EntryKind::File
                    && !searched.contains(entry.path())
                    && search
                        .count(entry.path())
                        .is_ok_and(|count| count.matches > 0)
            },
        ));
    }

    let (files, truncation) = if request.mode == GrepMode::Content {
        content_page(ctx, request, &search, &found, &mut notes)
    } else {
        notes.extend(past_end_note(request.page.offset, found.len()));
        let files = found
            .iter()
            .map(|(path, count)| GrepFile {
                path: ctx.show(path),
                matches: (request.mode == GrepMode::Count).then_some(count.matches),
                hits: Vec::new(),
            })
            .collect();
        page_by_size(files, &request.page, |f| {
            let digits = f.matches.map_or(0, |matches| matches.to_string().len());
            f.path.as_os_str().len() + digits + 2
        })
    };
    Ok(GrepResponse {
        mode: request.mode,
        files,
        truncation,
        notes,
    })
}

fn matcher(request: &GrepRequest) -> Result<RegexMatcher> {
    let mut builder = RegexMatcherBuilder::new();
    builder
        .multi_line(true)
        .case_insensitive(request.ignore_case)
        .fixed_strings(request.fixed);
    if !request.multiline {
        // Lets the searcher look at many lines at once, which is much faster.
        builder.line_terminator(Some(b'\n'));
    }
    builder.build(&request.pattern).map_err(|e| {
        if matches!(e.kind(), grep_regex::ErrorKind::NotAllowed(_)) {
            Error::invalid("the pattern contains a line break")
                .hint("Let matches span lines with `--multiline`.")
        } else {
            regex_error(&request.pattern, &e.to_string())
        }
    })
}

/// Globs are relative to the working folder, as with `rg -g`.
fn overrides(ctx: &Context, globs: &[String]) -> Result<Override> {
    let mut builder = OverrideBuilder::new(ctx.cwd());
    for glob in globs {
        builder
            .add(glob)
            .map_err(|e| Error::invalid(format!("`{glob}` is not a valid glob: {e}")))?;
    }
    builder
        .build()
        .map_err(|e| Error::invalid(format!("the globs could not be used: {e}")))
}

struct Search {
    matcher: RegexMatcher,
    multiline: bool,
    mode: GrepMode,
    /// The caller named this one file, so look inside even if it is binary.
    explicit: bool,
    /// Searchers and matchers to reuse. A matcher that several threads share
    /// is slow, so each thread borrows its own.
    idle: Mutex<Vec<(Searcher, RegexMatcher)>>,
}

#[derive(Default)]
struct Count {
    matches: usize,
    binary: bool,
}

impl Search {
    fn searcher(&self, line_number: bool) -> Searcher {
        SearcherBuilder::new()
            .multi_line(self.multiline)
            .line_number(line_number)
            .memory_map(MmapChoice::never())
            .binary_detection(if self.explicit {
                BinaryDetection::convert(0)
            } else {
                BinaryDetection::quit(0)
            })
            .build()
    }

    fn count(&self, path: &Path) -> io::Result<Count> {
        let mut sink = Counter {
            count: Count::default(),
            first_only: self.mode == GrepMode::Files,
        };
        let idle = lock(&self.idle).pop();
        let (mut searcher, matcher) =
            idle.unwrap_or_else(|| (self.searcher(false), self.matcher.clone()));
        let result = searcher.search_path(&matcher, path, &mut sink);
        lock(&self.idle).push((searcher, matcher));
        result?;
        let mut count = sink.count;
        // `rg` does not count what comes before the binary part either.
        if count.binary && !self.explicit && self.mode != GrepMode::Content {
            count.matches = 0;
        }
        Ok(count)
    }

    /// The first and last line of each match, skipping some.
    fn positions(&self, path: &Path, skip: usize, most: usize) -> io::Result<Vec<(usize, usize)>> {
        let mut sink = Positions {
            skip,
            most,
            found: Vec::new(),
        };
        self.searcher(true)
            .search_path(&self.matcher, path, &mut sink)?;
        Ok(sink.found)
    }
}

struct Counter {
    count: Count,
    first_only: bool,
}

impl Sink for Counter {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, _: &SinkMatch<'_>) -> io::Result<bool> {
        self.count.matches += 1;
        Ok(!self.first_only)
    }

    fn finish(&mut self, _: &Searcher, finish: &SinkFinish) -> io::Result<()> {
        self.count.binary = finish.binary_byte_offset().is_some();
        Ok(())
    }
}

struct Positions {
    skip: usize,
    most: usize,
    found: Vec<(usize, usize)>,
}

impl Sink for Positions {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> io::Result<bool> {
        if self.skip > 0 {
            self.skip -= 1;
            return Ok(true);
        }
        let start = usize::try_from(found.line_number().unwrap_or(1)).unwrap_or(usize::MAX);
        self.found
            .push((start, start + found.lines().count().max(1) - 1));
        Ok(self.found.len() < self.most)
    }
}

/// Lines shown together.
#[derive(Clone)]
struct Window {
    start: usize,
    end: usize,
    symbol: Option<Symbol>,
}

/// One page of matching lines. A match counts as shown when its lines are.
fn content_page(
    ctx: &Context,
    request: &GrepRequest,
    search: &Search,
    found: &[(PathBuf, Count)],
    notes: &mut Vec<String>,
) -> (Vec<GrepFile>, Option<Truncation>) {
    let total: usize = found.iter().map(|(_, count)| count.matches).sum();
    let offset = request.page.offset;
    let limit = request.page.limit.unwrap_or(limits::DEFAULT_RESULTS).max(1);
    notes.extend(past_end_note(offset, total));

    let mut files = Vec::new();
    let mut shown = 0;
    let mut bytes = 0;
    let mut before = 0;
    let mut no_blocks = Vec::new();
    for (path, count) in found {
        let skip = offset.saturating_sub(before);
        before += count.matches;
        if skip >= count.matches {
            continue;
        }
        if shown >= limit || bytes >= limits::MAX_OUTPUT_BYTES {
            break;
        }
        let name = ctx.show(path);
        let here = count.matches - skip;
        let mut file = GrepFile {
            path: name.clone(),
            matches: Some(count.matches),
            hits: Vec::new(),
        };
        bytes += name.as_os_str().len() + 2;
        if count.binary {
            let text = name.display();
            if search.explicit {
                notes.push(format!(
                    "{text} is a binary file, so its lines are not shown."
                ));
                shown += here;
                files.push(file);
                continue;
            }
            notes.push(format!(
                "{text} was only searched up to where it turns binary."
            ));
        }
        let mut page = FilePage {
            request,
            search,
            path,
            skip,
            limit: limit - shown,
            first: files.is_empty(),
            bytes: &mut bytes,
            no_block: None,
        };
        let taken = match page.fill(&mut file) {
            Ok(taken) => taken,
            // Changed or removed since it was counted. Its matches are gone,
            // and skipping them keeps the numbering of the others.
            Err(_) => {
                notes.push(format!(
                    "{} changed during the search and was skipped.",
                    name.display()
                ));
                here
            }
        };
        no_blocks.extend(page.no_block);
        if taken == 0 {
            break;
        }
        shown += taken;
        if !file.hits.is_empty() {
            files.push(file);
        }
        if taken < here {
            break;
        }
    }
    no_blocks.sort_unstable();
    no_blocks.dedup();
    notes.extend(no_blocks);

    let end = offset.saturating_add(shown);
    let truncation = (end < total && shown > 0).then_some(Truncation {
        shown,
        total: Some(total),
        next_offset: Some(end),
    });
    (files, truncation)
}

struct FilePage<'a> {
    request: &'a GrepRequest,
    search: &'a Search,
    path: &'a Path,
    /// Matches in this file that belong to earlier pages.
    skip: usize,
    limit: usize,
    /// Nothing is on the page yet, so something has to fit.
    first: bool,
    /// Size of the page so far.
    bytes: &'a mut usize,
    /// Why whole blocks could not be shown.
    no_block: Option<String>,
}

impl FilePage<'_> {
    /// Adds hits to the file and returns how many matches they cover.
    fn fill(&mut self, file: &mut GrepFile) -> io::Result<usize> {
        // The match before the page, to keep its lines out of the context.
        let extra = usize::from(self.skip > 0);
        let limit = self.limit.min(limits::MAX_OUTPUT_BYTES);
        let mut matches =
            self.search
                .positions(self.path, self.skip - extra, limit + extra + LOOKAHEAD)?;
        let after = match extra {
            1 if !matches.is_empty() => matches.remove(0).1 + 1,
            _ => 1,
        };
        if matches.is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let symbols = if self.request.block {
            self.outline()
        } else {
            None
        };
        let windows: Vec<Window> = matches
            .iter()
            .take(limit)
            .map(|&(start, end)| self.window(start, end, after, symbols.as_deref()))
            .collect();
        let lines = Lines::read(self.path, &windows)?;

        let mut hits: Vec<Window> = Vec::new();
        let mut taken = 0;
        for window in windows {
            // Already visible, as part of the block of an earlier match.
            let (start, end) = matches[taken];
            let covers = |h: &Window| h.symbol.is_some() && h.start <= start && end <= h.end;
            if hits.iter().any(covers) {
                taken += 1;
                continue;
            }
            let mut merged = window;
            let mut kept = hits.len();
            let mut freed = 0;
            while let Some(last) = hits[..kept].last() {
                if !merged.joins(last) {
                    break;
                }
                freed += lines.size(last);
                merged = merged.join(last);
                kept -= 1;
            }
            let size = lines.size(&merged);
            let total = (*self.bytes + size).saturating_sub(freed);
            if total > limits::MAX_OUTPUT_BYTES {
                if !(self.first && taken == 0) {
                    break;
                }
                // Not even one match fits. Show it without what comes before.
                merged.start = start;
                merged.end = lines.fitting(&merged, limits::MAX_OUTPUT_BYTES);
                self.no_block = Some(format!(
                    "The text around the match at line {start} is too long to show whole."
                ));
                *self.bytes = limits::MAX_OUTPUT_BYTES;
                hits.push(merged);
                taken += 1;
                break;
            }
            *self.bytes = total;
            hits.truncate(kept);
            hits.push(merged);
            taken += 1;
        }
        // Matches whose lines are on the page anyway belong to it. Otherwise
        // the next page would show them again.
        if let Some(last) = hits.last() {
            while matches.get(taken).is_some_and(|m| m.1 <= last.end) {
                taken += 1;
            }
        }

        let matched = &matches[..taken];
        file.hits = hits
            .into_iter()
            .map(|hit| GrepHit {
                lines: lines.take(&hit, matched),
                symbol: hit.symbol,
            })
            .collect();
        Ok(taken)
    }

    fn outline(&mut self) -> Option<Vec<Symbol>> {
        let Some(language) = Language::detect(self.path) else {
            let kind = match self.path.extension() {
                Some(ext) => format!(".{} files", ext.to_string_lossy()),
                None => "files without an extension".to_owned(),
            };
            self.no_block = Some(format!(
                "Whole blocks are not supported for {kind}, so only lines are shown."
            ));
            return None;
        };
        let symbols = fsio::read_text(self.path)
            .and_then(|file| syntax::outline(language, &file.text))
            .ok();
        if symbols.is_none() {
            self.no_block = Some("Some files could not be parsed, so only lines are shown.".into());
        }
        symbols
    }

    /// The lines to show for one match. `after` is the first line that no
    /// earlier page has shown as a match.
    fn window(&self, start: usize, end: usize, after: usize, symbols: Option<&[Symbol]>) -> Window {
        let symbol = symbols
            .and_then(|all| syntax::enclosing_in(all, start))
            .filter(|s| s.end >= end);
        if let Some(symbol) = symbol
            && symbol.end - symbol.start < MAX_BLOCK_LINES
        {
            return Window {
                start: symbol.start,
                end: symbol.end,
                symbol: Some(symbol.clone()),
            };
        }
        let context = self.request.context;
        Window {
            start: start.saturating_sub(context).max(after).min(start),
            end: end.saturating_add(context),
            symbol: symbol.cloned(),
        }
    }
}

impl Window {
    fn joins(&self, last: &Window) -> bool {
        let overlaps = self.start <= last.end;
        let same_symbol = self.symbol == last.symbol;
        overlaps || (same_symbol && self.start == last.end + 1)
    }

    fn join(self, last: &Window) -> Window {
        // The name of the wider of the two, which contains the other.
        let symbol = if last.end - last.start > self.end - self.start {
            last.symbol.clone()
        } else {
            self.symbol
        };
        Window {
            start: self.start.min(last.start),
            end: self.end.max(last.end),
            symbol,
        }
    }
}

/// The lines of one file that may be shown, already cut to length.
struct Lines {
    lines: Vec<Line>,
    /// `sizes[i]` is the length of all lines before `i` as text.
    sizes: Vec<usize>,
}

impl Lines {
    fn read(path: &Path, windows: &[Window]) -> io::Result<Self> {
        let mut wanted: Vec<(usize, usize)> = windows.iter().map(|w| (w.start, w.end)).collect();
        wanted.sort_unstable();
        let mut lines = Vec::new();
        let mut wanted = wanted.into_iter().peekable();
        let mut number = 0;
        let mut reader = decoded(path)?;
        let mut raw = Vec::new();
        while wanted.peek().is_some() {
            raw.clear();
            if reader.read_until(b'\n', &mut raw)? == 0 {
                break;
            }
            number += 1;
            while wanted.peek().is_some_and(|(_, end)| *end < number) {
                wanted.next();
            }
            if wanted.peek().is_some_and(|(start, _)| *start <= number) {
                let text = String::from_utf8_lossy(&raw);
                let text = text.trim_end_matches('\n').trim_end_matches('\r');
                let text = if number == 1 {
                    text.trim_start_matches('\u{feff}')
                } else {
                    text
                };
                let (text, clipped) = limits::clip_line(text);
                lines.push(Line {
                    number,
                    text,
                    matched: false,
                    clipped,
                });
            }
        }
        let mut sizes = vec![0];
        let mut sum = 0;
        for line in &lines {
            sum += line.text.len() + line.number.to_string().len() + 2;
            sizes.push(sum);
        }
        Ok(Self { lines, sizes })
    }

    fn range(&self, window: &Window) -> std::ops::Range<usize> {
        let start = self.lines.partition_point(|l| l.number < window.start);
        let end = self.lines.partition_point(|l| l.number <= window.end);
        start..end.max(start)
    }

    fn size(&self, window: &Window) -> usize {
        let range = self.range(window);
        let heading = window.symbol.as_ref().map_or(3, |s| 60 + s.name.len());
        self.sizes[range.end] - self.sizes[range.start] + heading
    }

    /// The last line of a window that is too long as a whole.
    fn fitting(&self, window: &Window, most: usize) -> usize {
        let range = self.range(window);
        let base = self.sizes[range.start];
        let count = self.sizes[range.clone()].partition_point(|size| size - base <= most);
        window.start + count.saturating_sub(2)
    }

    fn take(&self, window: &Window, matches: &[(usize, usize)]) -> Vec<Line> {
        self.lines[self.range(window)]
            .iter()
            .map(|line| {
                // The last match that starts at or before this line.
                let index = matches.partition_point(|(start, _)| *start <= line.number);
                let matched = index > 0 && matches[index - 1].1 >= line.number;
                Line {
                    matched,
                    ..line.clone()
                }
            })
            .collect()
    }
}

/// Opens a file as UTF-8. The searcher understands UTF-16 with a byte order
/// mark, so showing lines has to as well.
fn decoded(path: &Path) -> io::Result<Box<dyn BufRead>> {
    let mut reader = BufReader::new(File::open(path)?);
    let little = match reader.fill_buf()? {
        [0xff, 0xfe, ..] => true,
        [0xfe, 0xff, ..] => false,
        _ => return Ok(Box::new(reader)),
    };
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut reader, &mut bytes)?;
    let units: Vec<u16> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|&pair| {
            if little {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        })
        .collect();
    let text = String::from_utf16_lossy(&units);
    Ok(Box::new(io::Cursor::new(text.into_bytes())))
}

impl Render for GrepResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        if self.files.is_empty() {
            out.push_str("No matches.\n");
        }
        for (index, file) in self.files.iter().enumerate() {
            let path = file.path.display();
            match self.mode {
                GrepMode::Files => out.push_str(&format!("{path}\n")),
                GrepMode::Count => {
                    let matches = file.matches.unwrap_or_default();
                    out.push_str(&format!("{path}:{matches}\n"));
                }
                GrepMode::Content => {
                    if index > 0 {
                        out.push('\n');
                    }
                    out.push_str(&format!("{path}\n"));
                    render_hits(&file.hits, &mut out);
                }
            }
        }
        push_notes(&mut out, &self.notes);
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// `12:` is a match and `13-` is context, as in `rg`.
fn render_hits(hits: &[GrepHit], out: &mut String) {
    let with_context = hits
        .iter()
        .any(|hit| hit.symbol.is_none() && hit.lines.iter().any(|l| !l.matched));
    for (index, hit) in hits.iter().enumerate() {
        if let Some(symbol) = &hit.symbol {
            out.push_str(&format!("[{}]\n", symbol_line(symbol)));
        } else if index > 0 && with_context {
            out.push_str("--\n");
        }
        for line in &hit.lines {
            let mark = if line.matched { ':' } else { '-' };
            out.push_str(&format!("{}{mark}{}\n", line.number, line.text));
        }
    }
}
