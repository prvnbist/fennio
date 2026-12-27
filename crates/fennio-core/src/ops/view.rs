use std::path::{Path, PathBuf};

use super::outline::symbol_line;
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{Line, Symbol, SymbolKind, Truncation, ViewPart, ViewRequest, ViewResponse},
    fsio, limits,
    syntax::{self, Language},
};

/// Lines on each side of `around`.
const AROUND: usize = 20;
/// Rough length of the line above each part.
const HEADING_BYTES: usize = 100;
/// The outline of a long file may use this much of the output.
const MAX_OUTLINE_BYTES: usize = limits::MAX_OUTPUT_BYTES / 4;

pub fn view(ctx: &Context, request: &ViewRequest) -> Result<ViewResponse> {
    let single = match request.targets.len() {
        0 => return Err(Error::invalid("give at least one file")),
        1 => true,
        _ => false,
    };
    if !single && (request.around.is_some() || request.page.offset > 0) {
        return Err(
            Error::invalid("`around` and `offset` need a single target").hint("View one file.")
        );
    }

    let mut parts = Vec::new();
    let (mut shown, mut total) = (0, 0);
    let mut left = limits::MAX_OUTPUT_BYTES;
    for (index, target) in request.targets.iter().enumerate() {
        // What a short file does not need goes to the ones after it.
        let share = left / (request.targets.len() - index);
        let seen = one(ctx, request, target, share)?;
        left = left.saturating_sub(seen.bytes);
        shown += seen.shown;
        total += seen.total;
        parts.extend(seen.parts);
    }
    let end = request.page.offset.saturating_add(shown);
    let truncation = (end < total && shown > 0).then_some(Truncation {
        shown,
        total: Some(total),
        // With several targets there is no single place to continue.
        next_offset: single.then_some(end),
    });
    Ok(ViewResponse { parts, truncation })
}

/// What the caller wants to see of a file.
#[derive(Debug, PartialEq)]
enum Portion<'a> {
    Whole,
    Lines(usize, usize),
    Symbol(&'a str),
}

struct Seen {
    parts: Vec<ViewPart>,
    shown: usize,
    /// Lines that the target covers.
    total: usize,
    bytes: usize,
}

/// Consecutive lines to show, all of them or a page of them.
struct Range {
    start: usize,
    end: usize,
    symbol: Option<Symbol>,
}

fn one(ctx: &Context, request: &ViewRequest, target: &str, most: usize) -> Result<Seen> {
    let (path, portion) = locate(ctx, target)?;
    let file = fsio::read_text(&path).map_err(|e| {
        if e.code == ErrorCode::WrongKind {
            return e.hint("Use `tree` or `find` to see what is in a folder.");
        }
        e
    })?;
    let lines: Vec<&str> = file.text.lines().collect();
    let count = lines.len();
    let page = &request.page;

    let whole = portion == Portion::Whole && request.around.is_none();
    let ranges = match (portion, request.around) {
        (Portion::Whole, None) => vec![Range::new(1, count)],
        (Portion::Whole, Some(line)) => {
            within(target, line, count)?;
            let (before, after) = match page.limit {
                Some(limit) => (limit.saturating_sub(1) / 2, limit / 2),
                None => (AROUND, AROUND),
            };
            let start = line.saturating_sub(before).max(1);
            vec![Range::new(start, line.saturating_add(after).min(count))]
        }
        (_, Some(_)) => {
            return Err(Error::invalid("`around` needs a file without a range")
                .hint(format!("View `{}` instead.", ctx.show(&path).display())));
        }
        (Portion::Lines(start, end), None) => {
            within(target, start, count)?;
            vec![Range::new(start, end.min(count))]
        }
        (Portion::Symbol(name), None) => symbols(&path, &file.text, name)?,
    };

    // A range or a symbol was asked for on purpose, so only its size counts.
    let limit = match page.limit {
        Some(limit) => limit.max(1),
        None if whole => limits::DEFAULT_LINES,
        None => usize::MAX,
    };
    let total = ranges.iter().map(|r| r.end + 1 - r.start).sum();
    let mut bytes = HEADING_BYTES;
    let outline = if whole && page.offset == 0 && total > limit {
        short_outline(&path, &file.text, most / 4)
    } else {
        Vec::new()
    };
    bytes += outline.iter().map(outline_size).sum::<usize>();

    let hash = fsio::short_hash(&file.hash).to_owned();
    let shown_path = ctx.show(&path);
    let part = |lines, symbol, outline| ViewPart {
        path: shown_path.clone(),
        hash: hash.clone(),
        total_lines: count,
        lines,
        symbol,
        outline,
    };
    let mut parts = Vec::new();
    let mut skip = page.offset;
    let mut shown = 0;
    let mut full = false;
    for range in ranges {
        let length = range.end + 1 - range.start;
        if skip >= length {
            skip -= length;
            continue;
        }
        let mut taken = Vec::new();
        for number in range.start + skip..=range.end {
            let (text, clipped) = limits::clip_line(lines[number - 1]);
            let size = text.len() + number.to_string().len() + 2;
            if shown == limit || (bytes + size > most && shown > 0) {
                full = true;
                break;
            }
            bytes += size;
            shown += 1;
            taken.push(Line {
                number,
                text,
                matched: false,
                clipped,
            });
        }
        skip = 0;
        if !taken.is_empty() {
            parts.push(part(taken, range.symbol, Vec::new()));
        }
        if full {
            break;
        }
    }
    if parts.is_empty() {
        // An empty file, or a page after the end.
        parts.push(part(Vec::new(), None, Vec::new()));
    }
    parts[0].outline = outline;
    Ok(Seen {
        parts,
        shown,
        total,
        bytes,
    })
}

impl Range {
    fn new(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            symbol: None,
        }
    }
}

fn within(target: &str, line: usize, count: usize) -> Result<()> {
    if (1..=count).contains(&line) {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "line {line} of `{target}` does not exist: the file has {count} lines"
    )))
}

/// Splits a target into a file and a portion. A file with the whole target as
/// its name comes first, because names may contain `:` and `#`.
fn locate<'a>(ctx: &Context, target: &'a str) -> Result<(PathBuf, Portion<'a>)> {
    if target.is_empty() {
        return Err(Error::invalid("the target is empty"));
    }
    let whole = match ctx.resolve(Path::new(target)) {
        Ok(path) => return Ok((path, Portion::Whole)),
        Err(e) => e,
    };
    let mut readings = Vec::new();
    if let Some((file, range)) = target.rsplit_once(':')
        && let Some((start, end)) = line_range(range)
    {
        readings.push((file, Portion::Lines(start, end)));
    }
    // From the right, so that a `#` in the name of a file still works.
    for (at, _) in target.rmatch_indices('#') {
        readings.push((&target[..at], Portion::Symbol(&target[at + 1..])));
    }
    let mut error = whole;
    for (file, portion) in readings {
        if file.is_empty() {
            continue;
        }
        match ctx.resolve(Path::new(file)) {
            Ok(path) => {
                match portion {
                    Portion::Lines(start, end) if start == 0 || end < start => {
                        return Err(Error::invalid(format!(
                            "`{target}` is not a valid range of lines"
                        ))
                        .hint("Lines start at 1, and the first comes before the last."));
                    }
                    Portion::Symbol("") => {
                        return Err(Error::invalid(format!("`{target}` names no symbol")));
                    }
                    _ => {}
                }
                return Ok((path, portion));
            }
            // About the file alone, which is easier to understand.
            Err(e) => error = e,
        }
    }
    Err(error)
}

/// `40` or `40-90`.
fn line_range(text: &str) -> Option<(usize, usize)> {
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse().unwrap_or(usize::MAX))
    };
    match text.split_once('-') {
        Some((start, end)) => Some((number(start)?, number(end)?)),
        None => number(text).map(|line| (line, line)),
    }
}

/// The lines of every symbol with this name. Several can share one, such as
/// the methods of two types.
fn symbols(path: &Path, text: &str, name: &str) -> Result<Vec<Range>> {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let language = Language::detect(path).ok_or_else(|| {
        Error::new(
            ErrorCode::Unsupported,
            format!("{file} is not in a language with symbols"),
        )
        .hint("View a range such as `file:40-90`, or use `grep`.")
    })?;
    let all = syntax::outline(language, text)?;
    let mut ranges: Vec<Range> = Vec::new();
    for symbol in all.iter().filter(|s| syntax::is_called(s, name)) {
        // Inside one that is shown already, or on the same lines.
        if ranges.last().is_some_and(|r| symbol.start <= r.end) {
            continue;
        }
        ranges.push(Range {
            start: symbol.start,
            end: symbol.end,
            symbol: Some(symbol.clone()),
        });
    }
    if ranges.is_empty() {
        let error = Error::new(ErrorCode::NoMatch, format!("{file} has no symbol `{name}`"));
        let close = closest(&all, name);
        return Err(if close.is_empty() {
            error.hint("Use `outline` to list the symbols.")
        } else {
            error.hint(format!("Closest: {}.", close.join(", ")))
        });
    }
    Ok(ranges)
}

/// Up to five names that look like the wanted one, best first.
fn closest(all: &[Symbol], wanted: &str) -> Vec<String> {
    let last = |name: &str| {
        let name = name.rsplit(['.', ':']).next().unwrap_or(name);
        name.to_lowercase()
    };
    let wanted = last(wanted);
    let mut scored: Vec<(f32, String)> = all
        .iter()
        .filter_map(|symbol| {
            let name = last(&symbol.name);
            let alike = similar::TextDiff::from_chars(wanted.as_str(), name.as_str()).ratio();
            let score = if name == wanted {
                2.0
            } else if name.contains(&wanted) || (name.len() > 2 && wanted.contains(&name)) {
                1.0 + alike
            } else {
                alike
            };
            (score >= 0.6).then(|| (score, format!("`{}`", syntax::full_name(symbol))))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut names: Vec<String> = Vec::new();
    for (_, name) in scored {
        if names.len() < 5 && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn outline_size(symbol: &Symbol) -> usize {
    symbol_line(symbol).len() + 3
}

/// The outline of a long file. If it is too long itself, it loses constants,
/// then everything inside something else, then its end.
fn short_outline(path: &Path, text: &str, most: usize) -> Vec<Symbol> {
    let most = most.min(MAX_OUTLINE_BYTES);
    let Some(mut symbols) =
        Language::detect(path).and_then(|language| syntax::outline(language, text).ok())
    else {
        return Vec::new();
    };
    let too_long = |symbols: &[Symbol]| symbols.iter().map(outline_size).sum::<usize>() > most;
    if too_long(&symbols) {
        symbols.retain(|s| s.kind != SymbolKind::Constant);
    }
    if too_long(&symbols) {
        symbols.retain(|s| s.parent.is_none());
    }
    let mut left = most;
    symbols
        .into_iter()
        .take_while(|s| {
            let size = outline_size(s);
            let fits = size <= left;
            left = left.saturating_sub(size);
            fits
        })
        .collect()
}

impl Render for ViewResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        for (index, part) in self.parts.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            let path = part.path.display();
            out.push_str(&format!("{path} ("));
            match (part.lines.first(), part.lines.last()) {
                (Some(first), Some(last)) if part.lines.len() < part.total_lines => {
                    out.push_str(&format!(
                        "lines {}-{} of {}",
                        first.number, last.number, part.total_lines
                    ));
                }
                (None, _) if part.total_lines > 0 => {
                    out.push_str(&format!("no lines here, {} in total", part.total_lines));
                }
                (None, _) => out.push_str("empty"),
                _ => out.push_str(&format!("{} lines", part.total_lines)),
            }
            out.push_str(&format!(", hash {})\n", part.hash));
            if let Some(symbol) = &part.symbol {
                out.push_str(&format!("[{}]\n", symbol_line(symbol)));
            }
            if !part.outline.is_empty() {
                out.push_str("Outline of this long file:\n");
                for symbol in &part.outline {
                    out.push_str(&format!("  {}\n", symbol_line(symbol)));
                }
                out.push('\n');
            }
            for line in &part.lines {
                out.push_str(&format!("{}\t{}\n", line.number, line.text));
            }
        }
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_line_ranges() {
        assert_eq!(line_range("40"), Some((40, 40)));
        assert_eq!(line_range("40-90"), Some((40, 90)));
        for bad in ["", "-", "40-", "-3", "a", "4-b", "+4", "4-5-6"] {
            assert_eq!(line_range(bad), None, "{bad}");
        }
    }
}
