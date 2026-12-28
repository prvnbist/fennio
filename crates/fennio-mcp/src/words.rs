//! Hints and notes are written for the command line. This rewrites the commands
//! and options they mention as tool calls: `fennio undo 42` becomes
//! `history {"action":"undo","id":42}`, and `--apply` becomes `apply: true`.
//!
//! Anything not understood is left as it is.

use serde_json::{Map, Value};

struct Command {
    /// The words after `fennio`.
    words: &'static [&'static str],
    tool: &'static str,
    action: Option<&'static str>,
    /// Fields that plain arguments fill, in order.
    fields: &'static [&'static str],
    /// The last field is a list that takes every remaining argument.
    list: bool,
}

const fn command(
    words: &'static [&'static str],
    tool: &'static str,
    action: Option<&'static str>,
    fields: &'static [&'static str],
    list: bool,
) -> Command {
    Command {
        words,
        tool,
        action,
        fields,
        list,
    }
}

const COMMANDS: &[Command] = &[
    command(&["find"], "find", None, &["pattern", "path"], false),
    command(&["grep"], "grep", None, &["pattern", "path"], false),
    command(&["view"], "view", None, &["targets"], true),
    command(&["tree"], "overview", Some("tree"), &["path"], false),
    command(&["info"], "overview", Some("info"), &["paths"], true),
    command(&["outline"], "overview", Some("outline"), &["paths"], true),
    command(&["edit"], "edit", Some("edit"), &["path"], false),
    command(&["write"], "edit", Some("write"), &["path"], false),
    command(
        &["replace"],
        "edit",
        Some("replace"),
        &["old", "new", "path"],
        false,
    ),
    command(&["apply"], "edit", Some("apply"), &[], false),
    command(&["mkdir"], "files", Some("mkdir"), &["path"], false),
    command(&["cp"], "files", Some("copy"), &["from", "to"], false),
    command(&["mv"], "files", Some("move"), &["from", "to"], false),
    command(&["rm"], "files", Some("remove"), &["paths"], true),
    command(&["history"], "history", Some("list"), &[], false),
    command(&["undo"], "history", Some("undo"), &["id"], false),
    command(
        &["checkpoint", "create"],
        "history",
        Some("checkpoint_create"),
        &["path"],
        false,
    ),
    command(
        &["checkpoint", "list"],
        "history",
        Some("checkpoint_list"),
        &[],
        false,
    ),
    command(
        &["checkpoint", "diff"],
        "history",
        Some("checkpoint_diff"),
        &["id"],
        false,
    ),
    command(
        &["checkpoint", "restore"],
        "history",
        Some("checkpoint_restore"),
        &["id", "paths"],
        true,
    ),
    command(&["run"], "run", None, &["command"], true),
    command(&["jobs", "list"], "jobs", Some("list"), &[], false),
    command(&["jobs", "logs"], "jobs", Some("logs"), &["id"], false),
    command(&["jobs", "wait"], "jobs", Some("wait"), &["id"], false),
    command(&["jobs", "stop"], "jobs", Some("stop"), &["id"], false),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Switch,
    Value,
    List,
}

/// Options and the fields they set.
const OPTIONS: &[(&str, &str, Kind)] = &[
    ("--all", "all", Kind::Switch),
    ("--apply", "apply", Kind::Switch),
    ("--around", "around", Kind::Value),
    ("--bg", "background", Kind::Switch),
    ("--block", "block", Kind::Switch),
    ("--checkpoint", "checkpoint", Kind::Switch),
    ("--context", "context", Kind::Value),
    ("--cwd", "cwd", Kind::Value),
    ("--depth", "depth", Kind::Value),
    ("--dry-run", "dry_run", Kind::Switch),
    ("--entries", "entries", Kind::Value),
    ("--expect-hash", "expect_hash", Kind::Value),
    ("--ext", "ext", Kind::List),
    ("--fixed", "fixed", Kind::Switch),
    ("--for", "pattern", Kind::Value),
    ("--force", "force", Kind::Switch),
    ("--glob", "globs", Kind::List),
    ("--grep", "grep", Kind::Value),
    ("--head", "head", Kind::Value),
    ("--hidden", "hidden", Kind::Switch),
    ("--ignore-case", "ignore_case", Kind::Switch),
    ("--label", "label", Kind::Value),
    ("--limit", "limit", Kind::Value),
    ("--max-items", "max_items", Kind::Value),
    ("--mode", "mode", Kind::Value),
    ("--multiline", "multiline", Kind::Switch),
    ("--new", "new", Kind::Value),
    ("--newer", "newer", Kind::Value),
    ("--no-ignore", "no_ignore", Kind::Switch),
    ("--offset", "offset", Kind::Value),
    ("--old", "old", Kind::Value),
    ("--overwrite", "overwrite", Kind::Switch),
    ("--parents", "parents", Kind::Switch),
    ("--regex", "regex", Kind::Switch),
    ("--sort", "sort", Kind::Value),
    ("--tail", "tail", Kind::Value),
    ("--timeout", "timeout_secs", Kind::Value),
    ("--type", "kind", Kind::Value),
];

const NUMBERS: &[&str] = &[
    "around",
    "context",
    "depth",
    "entries",
    "head",
    "id",
    "limit",
    "max_items",
    "offset",
    "tail",
    "timeout_secs",
];

pub fn translate(text: &str) -> String {
    text.split('\n')
        .map(translate_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn translate_line(line: &str) -> String {
    let parts: Vec<&str> = line.split('`').collect();
    // An odd number of backticks: do not guess which parts are code.
    if parts.len().is_multiple_of(2) {
        return prose(line);
    }
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 0 {
                prose(part)
            } else {
                format!("`{}`", code(part).unwrap_or_else(|| (*part).to_owned()))
            }
        })
        .collect()
}

/// Text in backticks is translated only when all of it is understood.
fn code(text: &str) -> Option<String> {
    let words = split(text);
    let all = |(done, used): (String, usize)| (used == words.len()).then_some(done);
    match words.first()?.text.as_str() {
        "fennio" => {
            let (done, used) = call(&words[1..], true)?;
            all((done, used + 1))
        }
        option if option.starts_with("--") => {
            let mut done = Vec::new();
            let mut used = 0;
            while used < words.len() {
                let (text, count) = setting(&words[used..])?;
                done.push(text);
                used += count;
            }
            Some(done.join(", "))
        }
        // Alone, this is more likely the field than the command.
        "apply" if words.len() == 1 => None,
        _ => all(call(&words, true)?),
    }
}

/// Finds commands and options in a sentence.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = next_mention(rest) {
        let (before, mention) = rest.split_at(start);
        out.push_str(before);
        let words = split(mention);
        let done = if mention.starts_with("fennio ") {
            // Free text is an argument only when the command stands apart.
            let apart = before.trim_end().ends_with(':');
            call(&words[1..], apart).map(|(done, used)| (done, used + 1))
        } else {
            setting(&words)
        };
        match done {
            Some((done, used)) => {
                out.push_str(&done);
                rest = &mention[words[used - 1].end..];
            }
            None => {
                let skip = words.first().map_or(mention.len(), |w| w.end);
                out.push_str(&mention[..skip]);
                rest = &mention[skip..];
            }
        }
    }
    out + rest
}

fn next_mention(text: &str) -> Option<usize> {
    text.char_indices()
        .filter(|(i, _)| {
            text[..*i]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || "([:'\"".contains(c))
        })
        .map(|(i, _)| i)
        .find(|i| {
            let rest = &text[*i..];
            rest.starts_with("fennio ") || rest.starts_with("--")
        })
}

/// Reads a command's words and returns the call and how many words it used.
fn call(words: &[Word], free_text: bool) -> Option<(String, usize)> {
    let command = COMMANDS.iter().find(|c| {
        words.len() >= c.words.len() && c.words.iter().zip(words).all(|(a, b)| *a == b.text)
    })?;
    let mut used = command.words.len();
    // Clearing is not offered over MCP.
    if command.words == ["history"] && words.get(used).is_some_and(|w| w.text == "clear") {
        return None;
    }
    let mut args = Map::new();
    if let Some(action) = command.action {
        args.insert("action".into(), action.into());
    }
    let mut fields = command.fields.iter().peekable();
    let mut options = true;
    while !words[used - 1].last
        && let Some(word) = words.get(used)
    {
        if options && word.text == "--" {
            options = false;
            used += 1;
            continue;
        }
        if options && word.text.starts_with("--") {
            let Some((field, value, count)) = option(&words[used..]) else {
                break;
            };
            args.insert(field.into(), value);
            used += count;
            continue;
        }
        let Some(field) = fields.peek().copied().copied() else {
            break;
        };
        let value = value_for(field, &word.text);
        if !free_text && !(NUMBERS.contains(&field) && stands_for_number(&word.text)) {
            break;
        }
        if command.list && fields.len() == 1 {
            match args.get_mut(field) {
                Some(Value::Array(list)) => list.push(value),
                _ => {
                    args.insert(field.into(), Value::Array(vec![value]));
                }
            }
        } else {
            args.insert(field.into(), value);
            fields.next();
        }
        used += 1;
    }
    if args.is_empty() {
        return Some((command.tool.to_owned(), used));
    }
    let args = Value::Object(args);
    Some((format!("{} {args}", command.tool), used))
}

/// An option on its own, such as `--max-items 500`.
fn setting(words: &[Word]) -> Option<(String, usize)> {
    let (field, value, used) = option(words)?;
    Some((format!("{field}: {value}"), used))
}

fn option(words: &[Word]) -> Option<(&'static str, Value, usize)> {
    let first = words.first()?;
    let (name, joined) = match first.text.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (first.text.as_str(), None),
    };
    let (_, field, kind) = OPTIONS.iter().find(|(option, ..)| *option == name)?;
    if *kind == Kind::Switch {
        return Some((field, Value::Bool(true), 1));
    }
    let (text, used) = match joined {
        Some(value) => (value, 1),
        None if first.last => return None,
        None => (words.get(1)?.text.as_str(), 2),
    };
    if NUMBERS.contains(field) && !stands_for_number(text) {
        return None;
    }
    let value = match kind {
        Kind::List => Value::Array(text.split(',').map(Value::from).collect()),
        _ => value_for(field, text),
    };
    Some((field, value, used))
}

/// A number, or a placeholder such as `ID` or `<id>`.
fn stands_for_number(text: &str) -> bool {
    text.parse::<i64>().is_ok()
        || text.starts_with('<')
        || (!text.is_empty() && text.chars().all(|c| c.is_ascii_uppercase()))
}

fn value_for(field: &str, text: &str) -> Value {
    match text.parse::<i64>() {
        Ok(number) if NUMBERS.contains(&field) => number.into(),
        _ => text.into(),
    }
}

struct Word {
    text: String,
    /// Where it ends in the text it came from, without punctuation.
    end: usize,
    /// Punctuation followed, so a sentence or bracket ends here.
    last: bool,
}

/// Splits like a shell, as far as quotes go.
fn split(text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut chars = text.char_indices().peekable();
    loop {
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return words;
        }
        let mut word = String::new();
        let mut quote = None;
        let mut quoted = false;
        let mut end = 0;
        while let Some((i, c)) = chars.next_if(|(_, c)| quote.is_some() || !c.is_whitespace()) {
            end = i + c.len_utf8();
            match quote {
                Some(q) if c == q => quote = None,
                None if c == '\'' || c == '"' => (quote, quoted) = (Some(c), true),
                _ => word.push(c),
            }
        }
        let mut last = false;
        // `.` alone is a folder, not the end of a sentence.
        if !quoted && word.len() > 1 {
            let bare = word.trim_end_matches(['.', ',', ';', ':', ')', ']']).len();
            if bare > 0 && bare < word.len() {
                end -= word.len() - bare;
                word.truncate(bare);
                last = true;
            }
        }
        words.push(Word {
            text: word,
            end,
            last,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_become_calls() {
        for (text, expected) in [
            (
                "Undo: fennio undo 42",
                r#"Undo: history {"action":"undo","id":42}"#,
            ),
            (
                "Run `fennio undo 42` to go back.",
                r#"Run `history {"action":"undo","id":42}` to go back."#,
            ),
            ("[fennio undo 42]", r#"[history {"action":"undo","id":42}]"#),
            (
                "Use fennio undo to revert it.",
                r#"Use history {"action":"undo"} to revert it."#,
            ),
            (
                "Use fennio undo 7 to revert it.",
                r#"Use history {"action":"undo","id":7} to revert it."#,
            ),
            (
                "`fennio checkpoint restore 3 src --apply`",
                r#"`history {"action":"checkpoint_restore","id":3,"paths":["src"],"apply":true}`"#,
            ),
            (
                "Next: fennio jobs logs 7 --tail 100",
                r#"Next: jobs {"action":"logs","id":7,"tail":100}"#,
            ),
            (
                "`fennio run --timeout 5 -- npm test --all`",
                r#"`run {"timeout_secs":5,"command":["npm","test","--all"]}`"#,
            ),
            (
                "`fennio find '*.rs' --ext a,b .`",
                r#"`find {"pattern":"*.rs","ext":["a","b"],"path":"."}`"#,
            ),
            (
                "`fennio rm a b`",
                r#"`files {"action":"remove","paths":["a","b"]}`"#,
            ),
            ("`undo ID`", r#"`history {"action":"undo","id":"ID"}`"#),
        ] {
            assert_eq!(translate(text), expected);
        }
    }

    #[test]
    fn options_become_fields() {
        for (text, expected) in [
            (
                "Pass `--overwrite` to replace it.",
                "Pass `overwrite: true` to replace it.",
            ),
            (
                "Allow more with --max-items 500.",
                "Allow more with max_items: 500.",
            ),
            (
                "Preview only. Use --apply, then test.",
                "Preview only. Use apply: true, then test.",
            ),
            (
                "Include them with `--hidden --no-ignore`.",
                "Include them with `hidden: true, no_ignore: true`.",
            ),
        ] {
            assert_eq!(translate(text), expected);
        }
    }

    #[test]
    fn everything_else_is_left_alone() {
        for text in [
            "fennio storage: disk full",
            "Restart fennio without `--read-only` to make changes.",
            "`expect_hash` needs at least 8 characters",
            "`~` is not expanded. Use the full path.",
            "`fennio history clear --yes`",
            "`fennio undo 1 2 3`",
            "set `apply` first",
            "it's one ` backtick",
            "a -- b",
            "Set --limit higher",
            "use `find` to locate it\n",
            "",
        ] {
            assert_eq!(translate(text), text);
        }
    }
}
