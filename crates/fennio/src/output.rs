//! Results go to standard output, everything else to standard error.

use std::{
    ffi::OsString,
    io::{self, Write},
};

use fennio_core::{Error, Render, Result, contract::Truncation};
use serde::Serialize;
use serde_json::json;

pub struct Output<'a> {
    pub json: bool,
    pub argv: &'a [OsString],
}

impl Output<'_> {
    /// Prints a response and returns the exit code. `command` is the name of
    /// the command, such as `["jobs", "list"]`.
    pub fn show<T: Render + Serialize>(&self, command: &[&str], response: &T) -> Result<i32> {
        if self.json {
            let text = serde_json::to_string(response)
                .map_err(|e| Error::invalid(format!("the result is not valid JSON: {e}")))?;
            print(&text);
        } else {
            print(&response.render());
            if let Some(truncation) = response.truncation() {
                print(&more(self.argv, command, truncation));
            }
        }
        Ok(i32::from(response.is_empty()))
    }
}

/// Prints with exactly one newline at the end. A reader that stops early, such
/// as `head`, is not an error.
pub fn print(text: &str) {
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        return;
    }
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// Prints an error and returns the exit code.
pub fn error(error: &Error, json: bool) -> i32 {
    let text = if json {
        json!({ "error": error }).to_string()
    } else {
        match &error.hint {
            Some(hint) => format!("error: {error}\nhint: {hint}"),
            None => format!("error: {error}"),
        }
    };
    let _ = writeln!(io::stderr(), "{text}");
    error.code.exit_code()
}

/// Says what was left out, and the exact command that shows the rest.
fn more(argv: &[OsString], command: &[&str], truncation: &Truncation) -> String {
    let shown = truncation.shown;
    let count = match truncation.total {
        Some(total) => format!("[{shown} of {total} shown"),
        None => format!("[{shown} shown, there are more"),
    };
    match truncation.next_offset {
        Some(offset) => format!("{count}. Next: {}]", with_offset(argv, command, offset)),
        None => format!("{count}]"),
    }
}

/// The same command line with another offset. The option goes right after the
/// command name, because the arguments may end with `--`.
fn with_offset(argv: &[OsString], command: &[&str], offset: usize) -> String {
    let mut words = vec!["fennio".to_owned()];
    let mut names = command.iter().peekable();
    let mut options = true;
    let mut args = argv.iter().skip(1).map(|a| a.to_string_lossy());
    while let Some(arg) = args.next() {
        if let Some(name) = names.peek() {
            let is_name = arg == **name;
            words.push(quote(&arg));
            if is_name {
                names.next();
                if names.peek().is_none() {
                    words.push(format!("--offset {offset}"));
                }
            }
            continue;
        }
        options &= arg != "--";
        if options && arg == "--offset" {
            args.next();
        } else if !(options && arg.starts_with("--offset=")) {
            words.push(quote(&arg));
        }
    }
    words.join(" ")
}

fn quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(args: &[&str], command: &[&str]) -> String {
        let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
        with_offset(&argv, command, 50)
    }

    #[test]
    fn continues_with_the_same_arguments() {
        assert_eq!(
            next(&["x/fennio", "find", "*.rs", "my dir"], &["find"]),
            "fennio find --offset 50 '*.rs' 'my dir'"
        );
        assert_eq!(
            next(
                &["fennio", "grep", "--offset", "9", "--", "--offset"],
                &["grep"]
            ),
            "fennio grep --offset 50 -- --offset"
        );
        assert_eq!(
            next(
                &["fennio", "--json", "jobs", "list", "--offset=3", "--all"],
                &["jobs", "list"]
            ),
            "fennio --json jobs list --offset 50 --all"
        );
    }

    #[test]
    fn quotes_what_a_shell_would_change() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("src/a.rs#main"), "'src/a.rs#main'");
    }
}
