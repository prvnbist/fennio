use std::path::Path;

use similar::TextDiff;

use super::change::{Last, Plan, count};
use crate::{
    Context, Error, ErrorCode, Result,
    contract::{ChangeAction, ChangeResponse, EditRequest, TextEdit},
    fsio,
    limits::clip_line,
};

/// Most line numbers listed when a text matches several times.
const LISTED_LINES: usize = 20;
/// Limits on the search for a similar line.
const COMPARED_LINES: usize = 5_000;
const COMPARED_CHARS: usize = 300;

pub fn edit(ctx: &Context, request: &EditRequest) -> Result<ChangeResponse> {
    let mut plan = Plan::new(ctx, request.dry_run)?;
    plan_edit(
        &mut plan,
        &request.path,
        &request.edits,
        request.expect_hash.as_deref(),
    )?;
    let summary = plan.summary("edit");
    plan.finish("edit", summary, None)
}

pub(super) fn plan_edit(
    plan: &mut Plan<'_>,
    path: &Path,
    edits: &[TextEdit],
    expect_hash: Option<&str>,
) -> Result<()> {
    if edits.is_empty() {
        return Err(Error::invalid("there are no edits to make"));
    }
    let real = plan.resolve_existing(path, Last::Follow)?;
    let file = plan.read(&real)?;
    fsio::check_hash(path, &file.hash, expect_hash)?;

    let shown = plan.show(&real);
    let mut text = file.text.clone();
    let mut replacements = 0;
    for (index, edit) in edits.iter().enumerate() {
        let (old, new) = (file.adapt(&edit.old), file.adapt(&edit.new));
        let (next, made) = replace_text(&text, &old, &new, edit.all, &shown).map_err(|e| {
            let message = if edits.len() > 1 {
                format!("edit {}: {}", index + 1, e.message)
            } else {
                e.message
            };
            Error { message, ..e }
        })?;
        text = next;
        replacements += made;
    }
    if text == file.text {
        plan.note(format!(
            "The edits cancel each other out, so {shown} is as it was."
        ));
        return Ok(());
    }
    let mut change = plan.write(&real, file.encode(&text), None, ChangeAction::Modified)?;
    change.replacements = replacements;
    plan.files.push(change);
    Ok(())
}

fn replace_text(
    text: &str,
    old: &str,
    new: &str,
    all: bool,
    shown: &str,
) -> Result<(String, usize)> {
    if old.is_empty() {
        return Err(Error::invalid("`old` is empty")
            .hint("Give the text to replace. To fill an empty file, use `write --overwrite`."));
    }
    if old == new {
        return Err(Error::invalid("`old` and `new` are the same"));
    }
    if all {
        let made = text.matches(old).count();
        if made > 0 {
            return Ok((text.replace(old, new), made));
        }
    }
    let found = positions(text, old);
    match found[..] {
        [] => Err(not_found(text, old, shown)),
        [at] => {
            let after = &text[at + old.len()..];
            Ok((format!("{}{new}{after}", &text[..at]), 1))
        }
        _ => Err(ambiguous(text, &found, shown)),
    }
}

/// Every place where `old` matches, including overlapping ones: `aa` in `aaa`
/// is not a single match.
fn positions(text: &str, old: &str) -> Vec<usize> {
    let step = old.chars().next().map_or(1, char::len_utf8);
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(old) {
        found.push(from + at);
        from += at + step;
    }
    found
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn ambiguous(text: &str, found: &[usize], shown: &str) -> Error {
    let mut lines: Vec<String> = found
        .iter()
        .take(LISTED_LINES)
        .map(|at| line_of(text, *at).to_string())
        .collect();
    if found.len() > lines.len() {
        lines.push("…".into());
    }
    Error::new(
        ErrorCode::AmbiguousMatch,
        format!(
            "`old` matches {} in {shown}, on lines {}",
            count(found.len(), "time", "times"),
            lines.join(", ")
        ),
    )
    .hint("Add surrounding text so that it matches once, or pass `--all` to replace every match.")
}

// --------------------------------------------- explaining why nothing matched

/// Differences that are easy to miss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quirk {
    Spacing,
    LineEnding,
    Quotes,
    HardSpace,
    Invisible,
}

const QUIRKS: [Quirk; 5] = [
    Quirk::Spacing,
    Quirk::LineEnding,
    Quirk::Quotes,
    Quirk::HardSpace,
    Quirk::Invisible,
];

fn is_curly(c: char) -> bool {
    matches!(c, '\u{2018}'..='\u{201f}')
}

fn is_hard_space(c: char) -> bool {
    matches!(
        c,
        '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    ) || (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// Text without its quirks, except for one that may be kept. The second value
/// has the original position of every byte.
fn plain(text: &str, keep: Option<Quirk>) -> (String, Vec<usize>) {
    let drops = |quirk| keep != Some(quirk);
    let mut out = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len());
    let mut push = |c: char, at: usize| {
        out.push(c);
        from.resize(from.len() + c.len_utf8(), at);
    };
    let (mut line_start, mut space) = (true, None);
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends_line = c == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n');
        let c = match c {
            '\r' if ends_line && drops(Quirk::LineEnding) => continue,
            c if is_invisible(c) && drops(Quirk::Invisible) => continue,
            '\u{2018}'..='\u{201b}' if drops(Quirk::Quotes) => '\'',
            '\u{201c}'..='\u{201f}' if drops(Quirk::Quotes) => '"',
            c if is_hard_space(c) && drops(Quirk::HardSpace) => ' ',
            c => c,
        };
        if drops(Quirk::Spacing) && matches!(c, ' ' | '\t') {
            // Dropped at both ends of a line, and one space elsewhere.
            if !line_start {
                space = space.or(Some(at));
            }
            continue;
        }
        if let Some(at) = space.take()
            && c != '\n'
        {
            push(' ', at);
        }
        line_start = c == '\n';
        push(c, at);
    }
    (out, from)
}

fn not_found(text: &str, old: &str, shown: &str) -> Error {
    let error = |message: String| {
        Error::new(
            ErrorCode::NoMatch,
            format!("`old` was not found in {shown}. {message}"),
        )
    };
    if let Some((at, found)) = find_plain(text, old) {
        let reasons: Vec<_> = QUIRKS
            .into_iter()
            .filter(|q| plain(found, Some(*q)).0 != plain(old, Some(*q)).0)
            .map(|q| explain(q, found, old))
            .collect();
        let index = first_difference(found, old);
        let line = line_of(text, at) + index;
        let in_file = text.split('\n').nth(line - 1).unwrap_or_default();
        return error(format!(
            "Line {line} is almost the same, but {}",
            reasons.join(", and ")
        ))
        .hint(format!(
            "With special characters written out, line {line} is `{}`.",
            visible(in_file)
        ));
    }
    match find_similar(text, old) {
        Some((line, in_file, asked)) => error(format!(
            "The closest text is around line {line}, where the file has `{}` and `old` has `{}`",
            visible(in_file.trim()),
            visible(asked.trim())
        ))
        .hint("View those lines again and copy the text exactly."),
        None => error("Nothing in the file is close to it".into())
            .hint("Check the path, or view the file again: it may have changed."),
    }
}

/// Finds `old` when quirks are ignored. Returns the matching original text.
fn find_plain<'a>(text: &'a str, old: &str) -> Option<(usize, &'a str)> {
    let (wanted, _) = plain(old, None);
    if wanted.trim().is_empty() {
        return None;
    }
    let (searched, from) = plain(text, None);
    let at = searched.find(&wanted)?;
    let mut start = from[at];
    let last = from[at + wanted.len() - 1];
    let mut end = last + text[last..].chars().next().map_or(0, char::len_utf8);
    // Spaces at the ends of `old` were ignored, so take in those of the file.
    let blank = |c: char| matches!(c, ' ' | '\t') || is_hard_space(c) || is_invisible(c);
    if old.starts_with(blank) {
        start = text[..start].trim_end_matches(blank).len();
    }
    if old.ends_with(blank) {
        end = text.len() - text[end..].trim_start_matches(blank).len();
    }
    Some((start, &text[start..end]))
}

/// The number of the first line that differs, counted from 0.
fn first_difference(found: &str, old: &str) -> usize {
    found
        .split('\n')
        .zip(old.split('\n'))
        .position(|(a, b)| a != b)
        .unwrap_or(0)
}

fn explain(quirk: Quirk, found: &str, old: &str) -> String {
    let which = |test: fn(char) -> bool| {
        let in_file = found.chars().find(|c| test(*c));
        let in_old = old.chars().find(|c| test(*c));
        match (in_file, in_old) {
            (Some(c), None) => format!("the file has U+{:04X} there", c as u32),
            (None, Some(c)) => format!("`old` has U+{:04X} there", c as u32),
            _ => "they are in different places".into(),
        }
    };
    match quirk {
        Quirk::Spacing => match (found.contains('\t'), old.contains('\t')) {
            (true, false) => "the file has tabs where `old` has spaces".into(),
            (false, true) => "the file has spaces where `old` has tabs".into(),
            _ => "the number of spaces or tabs differs".into(),
        },
        Quirk::LineEnding => match (found.contains("\r\n"), old.contains("\r\n")) {
            (true, false) => "the line ending is CRLF in the file and LF in `old`".into(),
            (false, true) => "the line ending is LF in the file and CRLF in `old`".into(),
            _ => "the line endings differ".into(),
        },
        Quirk::Quotes => match (found.contains(is_curly), old.contains(is_curly)) {
            (true, false) => "the file has curly quotes where `old` has straight ones".into(),
            (false, true) => "the file has straight quotes where `old` has curly ones".into(),
            _ => "the quotes differ".into(),
        },
        Quirk::HardSpace => {
            format!(
                "a non-breaking or special space differs: {}",
                which(is_hard_space)
            )
        }
        Quirk::Invisible => format!("an invisible character differs: {}", which(is_invisible)),
    }
}

/// Finds the place that shares the most lines with `old`, or else the most
/// similar single line. Returns the first line that differs, as it is in the
/// file and in `old`.
fn find_similar<'a>(text: &'a str, old: &'a str) -> Option<(usize, &'a str, &'a str)> {
    let lines: Vec<&str> = text.lines().collect();
    let wanted: Vec<&str> = old
        .lines()
        .skip_while(|l| l.trim().is_empty())
        .take(50)
        .collect();
    let same = |a: &str, b: &str| a.trim() == b.trim();

    let mut best = (0, 0);
    for start in 0..lines.len() {
        let shared = lines[start..]
            .iter()
            .zip(&wanted)
            .filter(|(a, b)| !b.trim().is_empty() && same(a, b))
            .count();
        if shared > best.0 {
            best = (shared, start);
        }
    }
    if best.0 > 0 {
        let start = best.1;
        let index = lines[start..]
            .iter()
            .zip(&wanted)
            .position(|(a, b)| !same(a, b))?;
        return Some((start + index + 1, lines[start + index], wanted[index]));
    }

    let first = *wanted.first()?;
    let length = first.trim().len();
    lines
        .iter()
        .take(COMPARED_LINES)
        .enumerate()
        .filter(|(_, line)| {
            let other = line.trim().len();
            other.max(length) <= COMPARED_CHARS && other * 2 >= length && other <= length * 2
        })
        .map(|(index, line)| {
            let ratio = TextDiff::from_chars(line.trim(), first.trim()).ratio();
            (ratio, index, *line)
        })
        .filter(|(ratio, ..)| *ratio >= 0.6)
        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
        .map(|(_, index, line)| (index + 1, line, first))
}

/// Writes special characters as escapes, so that they can be seen.
fn visible(line: &str) -> String {
    let mut out = String::new();
    for c in clip_line(line).0.chars() {
        match c {
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if is_hard_space(c) || is_invisible(c) => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn explained(text: &str, old: &str) -> String {
        let error = replace_text(text, old, "new", false, "f").unwrap_err();
        assert_eq!(error.code, ErrorCode::NoMatch);
        format!("{} | {}", error.message, error.hint.unwrap())
    }

    #[test]
    fn names_what_differs_and_where() {
        for (text, old, expected) in [
            (
                "a\n\tif x:\n",
                "    if x:",
                "Line 2 is almost the same, but the file has tabs",
            ),
            (
                "a\n    if x:\n",
                "\tif x:",
                "the file has spaces where `old` has tabs",
            ),
            ("a = 1", "a  = 1", "the number of spaces or tabs differs"),
            (
                "x\na\r\nb\nc",
                "a\nb",
                "Line 2 is almost the same, but the line ending is CRLF",
            ),
            ("say “hi”", "say \"hi\"", "the file has curly quotes"),
            ("it's", "it’s", "the file has straight quotes"),
            ("a\u{a0}b", "a b", "the file has U+00A0 there"),
            ("a\u{200b}b", "ab", "the file has U+200B there"),
            ("ab", "a\u{200b}b", "`old` has U+200B there"),
        ] {
            let got = explained(text, old);
            assert!(got.contains(expected), "{text:?} {old:?}: {got}");
        }
        assert!(explained("a\u{200b}\tb", "a b").contains("`a\\u{200b}\\tb`"));
    }

    #[test]
    fn only_real_differences_are_named() {
        let got = explained("“a”\tb", "\"a\"\tb");
        assert!(!got.contains("tabs"), "{got}");
        let got = explained("one\n\ttwo “x”\n", "one\n  two \"x\"");
        assert!(got.contains("Line 2"), "{got}");
        assert!(got.contains("tabs") && got.contains("curly"), "{got}");
    }

    #[test]
    fn points_to_similar_text() {
        let text = "fn one() {}\n\nfn two() {\n    a();\n    b();\n}\n";
        let got = explained(text, "fn two() {\n    a();\n    c();\n}");
        assert!(got.contains("line 5"), "{got}");
        assert!(got.contains("`b();`") && got.contains("`c();`"), "{got}");
        let got = explained(text, "fn ones() {}");
        assert!(got.contains("line 1"), "{got}");
        assert!(explained(text, "nothing like that").contains("Nothing in the file"));
        assert!(explained("", "x").contains("Nothing in the file"));
    }

    #[test]
    fn overlapping_matches_are_ambiguous() {
        let error = replace_text("aaa", "aa", "b", false, "f").unwrap_err();
        assert_eq!(error.code, ErrorCode::AmbiguousMatch);
        assert_eq!(
            replace_text("aaa", "aa", "b", true, "f").unwrap(),
            ("ba".into(), 1)
        );
        assert_eq!(positions("ééé", "é"), [0, 2, 4]);
    }
}
