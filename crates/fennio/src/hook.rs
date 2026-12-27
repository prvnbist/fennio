//! Answers Claude Code's hook before a shell command runs: plain `rm` is
//! refused in favour of `fennio rm`, which can be undone.
//!
//! This is a reminder for the agent, not a security barrier. It reads the
//! command well enough to find a program called `rm`, and lets through
//! anything that it does not understand.

use std::{
    io::Read,
    panic::{AssertUnwindSafe, catch_unwind},
};

use serde_json::{Value, json};

use crate::output::print;

const REASON: &str = "Use `fennio rm PATH` instead of `rm`. It moves files and folders to the \
Trash, and `fennio undo` brings them back. Nothing was run, so repeat the rest of the command too.";

/// Deeper nesting than this is not looked at.
const MAX_DEPTH: usize = 40;

/// Reads the hook's JSON from standard input and returns the exit code. A
/// problem in here must never block the agent, so the default is to allow:
/// no output and exit code 0.
pub fn run() -> i32 {
    // A panic would print a message, which is harmless, and exit with 101.
    let blocked = catch_unwind(AssertUnwindSafe(|| {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).is_ok() && blocks(&input)
    }));
    if blocked.unwrap_or(false) {
        let answer = json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": REASON,
            }
        });
        print(&answer.to_string());
    }
    0
}

fn blocks(input: &str) -> bool {
    let Ok(input) = serde_json::from_str::<Value>(input) else {
        return false;
    };
    input["tool_name"] == "Bash"
        && input["tool_input"]["command"]
            .as_str()
            .is_some_and(|command| removes(command, 0))
}

/// True when a shell would run `rm` somewhere in this command.
fn removes(command: &str, depth: usize) -> bool {
    let mut shell = Shell {
        chars: command.chars().collect(),
        at: 0,
        depth,
        heredocs: Vec::new(),
        found: false,
    };
    shell.list(None);
    shell.found
}

/// Splits a command line into the commands that it runs.
struct Shell {
    chars: Vec<char>,
    at: usize,
    depth: usize,
    /// Ends of the here-documents that start after this line, and whether
    /// tabs before the end are allowed.
    heredocs: Vec<(String, bool)>,
    found: bool,
}

/// The words of one command so far.
#[derive(Default)]
struct Words {
    done: Vec<String>,
    current: Option<String>,
    /// The next word is a file for `>` or `<`.
    redirect: bool,
}

impl Words {
    fn push(&mut self, c: char) {
        self.current.get_or_insert_default().push(c);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.current.take()
            && !std::mem::take(&mut self.redirect)
        {
            self.done.push(word);
        }
    }
}

impl Shell {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let same = self.peek() == Some(c);
        self.at += usize::from(same);
        same
    }

    /// Reads commands until `end`, or to the end of the text.
    fn list(&mut self, end: Option<char>) {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.at = self.chars.len();
            return;
        }
        let mut words = Words::default();
        while let Some(c) = self.next() {
            if Some(c) == end {
                break;
            }
            match c {
                ' ' | '\t' | '\r' => words.end_word(),
                '\n' => {
                    self.finish(&mut words);
                    self.skip_heredocs();
                }
                // `&>` sends output to a file.
                '&' if self.peek() == Some('>') => words.end_word(),
                ';' | '|' | '&' => self.finish(&mut words),
                '(' => {
                    self.finish(&mut words);
                    self.list(Some(')'));
                }
                ')' => self.finish(&mut words),
                '<' | '>' => self.redirect(c, &mut words),
                '#' if words.current.is_none() => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                '\\' => match self.next() {
                    Some('\n') | None => {}
                    Some(c) => words.push(c),
                },
                '\'' => {
                    words.current.get_or_insert_default();
                    while let Some(c) = self.next().filter(|c| *c != '\'') {
                        words.push(c);
                    }
                }
                '"' => {
                    words.current.get_or_insert_default();
                    self.double_quoted(&mut words);
                }
                '$' | '`' => self.expansion(c, &mut words),
                c => words.push(c),
            }
        }
        self.finish(&mut words);
        self.depth -= 1;
    }

    fn double_quoted(&mut self, words: &mut Words) {
        while let Some(c) = self.next() {
            match c {
                '"' => return,
                '\\' => match self.next() {
                    Some(c @ ('"' | '\\' | '$' | '`')) => words.push(c),
                    Some('\n') | None => {}
                    Some(c) => {
                        words.push('\\');
                        words.push(c);
                    }
                },
                '$' | '`' => self.expansion(c, words),
                c => words.push(c),
            }
        }
    }

    /// `$(command)` and backticks run commands of their own.
    fn expansion(&mut self, c: char, words: &mut Words) {
        words.push(c);
        if c == '`' {
            self.list(Some('`'));
        } else if self.eat('(') {
            self.list(Some(')'));
        } else if self.eat('{') {
            while self.next().is_some_and(|c| c != '}') {}
        }
    }

    fn redirect(&mut self, c: char, words: &mut Words) {
        // The number in `2>` is not a word.
        let number = |w: &String| w.chars().all(|c| c.is_ascii_digit());
        if words.current.as_ref().is_some_and(number) {
            words.current = None;
        }
        words.end_word();
        if self.eat('(') {
            self.list(Some(')'));
            return;
        }
        if c == '<' && self.eat('<') {
            if !self.eat('<') {
                self.heredoc();
                return;
            }
        } else {
            while matches!(self.peek(), Some('>' | '&' | '|')) {
                self.at += 1;
            }
        }
        words.redirect = true;
    }

    fn heredoc(&mut self) {
        let tabs = self.eat('-');
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.at += 1;
        }
        let mut end = String::new();
        while let Some(c) = self.peek() {
            if c.is_whitespace() || ";|&<>()".contains(c) {
                break;
            }
            self.at += 1;
            if !matches!(c, '\'' | '"' | '\\') {
                end.push(c);
            }
        }
        self.heredocs.push((end, tabs));
    }

    fn skip_heredocs(&mut self) {
        for (end, tabs) in std::mem::take(&mut self.heredocs) {
            while self.at < self.chars.len() {
                let start = self.at;
                while self.next().is_some_and(|c| c != '\n') {}
                let line: String = self.chars[start..self.at].iter().collect();
                let line = line.trim_end_matches('\n');
                if end
                    == if tabs {
                        line.trim_start_matches('\t')
                    } else {
                        line
                    }
                {
                    break;
                }
            }
        }
    }

    fn finish(&mut self, words: &mut Words) {
        words.end_word();
        words.redirect = false;
        let done = std::mem::take(&mut words.done);
        self.found = self.found || runs_rm(&done, self.depth);
    }
}

/// Words that may stand before a command.
const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "do", "while", "until", "!", "{",
];

/// Looks through programs that run another one, such as `sudo`.
fn runs_rm(words: &[String], depth: usize) -> bool {
    let mut rest = words;
    // `rm` alone does nothing, and is how `rm)` in a `case` looks. After
    // `xargs`, its arguments come from elsewhere.
    let mut fed = false;
    loop {
        while rest
            .first()
            .is_some_and(|w| KEYWORDS.contains(&w.as_str()) || is_assignment(w))
        {
            rest = &rest[1..];
        }
        let Some((program, args)) = rest.split_first() else {
            return false;
        };
        rest = match program.rsplit('/').next().unwrap_or_default() {
            "rm" => return fed || !args.is_empty(),
            "command" if args.first().is_some_and(|a| a == "-v" || a == "-V") => return false,
            "command" | "builtin" | "nohup" | "time" => after_options(args, ""),
            "exec" => after_options(args, "a"),
            "sudo" => after_options(args, "CDghpRrTtUu"),
            "env" => after_options(args, "CPSu"),
            "nice" => after_options(args, "n"),
            "timeout" | "gtimeout" => after_options(args, "ks").get(1..).unwrap_or_default(),
            "xargs" => {
                fed = true;
                after_options(args, "adEIJLnPRSs")
            }
            "find" => match args
                .iter()
                .position(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
            {
                Some(i) => {
                    fed = true;
                    &args[i + 1..]
                }
                None => return false,
            },
            "sh" | "bash" | "zsh" | "dash" => {
                let is_c =
                    |a: &String| a.starts_with('-') && !a.starts_with("--") && a.ends_with('c');
                return args
                    .iter()
                    .position(is_c)
                    .and_then(|i| args.get(i + 1))
                    .is_some_and(|script| removes(script, depth));
            }
            "eval" => return removes(&args.join(" "), depth),
            _ => return false,
        };
    }
}

/// Skips options. Those in `with_value` take the next word too.
fn after_options<'a>(words: &'a [String], with_value: &str) -> &'a [String] {
    let mut rest = words;
    while let Some((word, more)) = rest.split_first() {
        if word == "--" {
            return more;
        }
        if !word.starts_with('-') || word.len() < 2 {
            break;
        }
        let mut letters = word[1..].chars();
        let takes_next =
            matches!((letters.next(), letters.next()), (Some(c), None) if with_value.contains(c));
        rest = if takes_next {
            more.get(1..).unwrap_or_default()
        } else {
            more
        };
    }
    rest
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_rm() {
        for command in [
            "rm a",
            "rm -rf build",
            "  rm a",
            "cd x && rm -rf y",
            "cd x&&rm y",
            "true; rm a",
            "false || rm a",
            "echo a | rm b",
            "sleep 1 & rm a",
            "echo a\nrm b",
            "(rm a)",
            "(cd x; rm a)",
            "{ rm a; }",
            "echo $(rm a)",
            "echo \"$(rm a)\"",
            "echo `rm a`",
            "diff <(rm a) b",
            "sudo rm a",
            "sudo -u root rm a",
            "sudo -n -- rm a",
            "command rm a",
            "\\rm a",
            "'rm' a",
            "/bin/rm a",
            "/usr/bin/env rm a",
            "env A=1 rm a",
            "A=1 rm a",
            "nohup rm a",
            "timeout 5 rm a",
            "xargs rm",
            "ls | xargs rm",
            "ls | xargs -0 -n 1 rm -f",
            "ls | xargs -I {} rm {}",
            "find . -name '*.o' -exec rm {} +",
            "bash -c 'rm a'",
            "sh -lc \"cd x && rm a\"",
            "eval 'rm a'",
            "if true; then rm a; fi",
            "for f in *; do rm \"$f\"; done",
            "! rm a",
            "> log rm a",
            "rm a 2>/dev/null",
            "cat <<EOF\ntext\nEOF\nrm a",
            "cat <<-'END' > x\n\ttext\n\tEND\nrm a",
            "echo hi # note\nrm a",
            "rm \\\n  a",
        ] {
            assert!(removes(command, 0), "{command}");
        }
    }

    #[test]
    fn ignores_what_only_looks_like_rm() {
        for command in [
            "",
            "git rm a",
            "git rm --cached a && git commit",
            "npm rm left-pad",
            "docker rm box",
            "docker run --rm image",
            "echo \"rm\"",
            "echo rm a",
            "echo 'a && rm b'",
            "echo \"a; rm b\"",
            "rmdir a",
            "grep rm a",
            "grep -r 'rm -rf' .",
            "rg rm | head",
            "fennio rm a",
            "sudo rmdir a",
            "command -v rm",
            "which rm",
            "man rm",
            "ls rm",
            "./rm.sh a",
            "farm a",
            "echo hi # rm a",
            "cat <<EOF\nrm a\nEOF",
            "cat > x.sh <<'EOF'\nrm -rf a\nEOF\nchmod +x x.sh",
            "cat <<< 'rm a'",
            "echo a > rm",
            "echo a 2>&1 &> rm",
            "case $x in a) echo;; rm) echo;; esac",
            "ssh host rm a",
            "ls | xargs grep rm",
            "find . -name rm",
            "x=rm",
            "echo ${x:-rm a}",
            "git commit -m \"rm old files\"",
            "bash rm.sh",
            "bash -c 'echo rm'",
        ] {
            assert!(!removes(command, 0), "{command}");
        }
    }

    #[test]
    fn odd_input_is_allowed() {
        for input in [
            "",
            "not json",
            "[]",
            "null",
            "{}",
            r#"{"tool_name": "Bash"}"#,
            r#"{"tool_name": "Bash", "tool_input": {"command": 5}}"#,
            r#"{"tool_name": "Write", "tool_input": {"command": "rm a"}}"#,
        ] {
            assert!(!blocks(input), "{input}");
        }
        for command in ["'", "\"", "`", "$(", "<<", "((((", "\\", "&>", "a <<X"] {
            assert!(!removes(command, 0), "{command}");
        }
        // Must return, whatever it decides.
        removes(&"(".repeat(100_000), 0);
        removes(&"eval ".repeat(1000), 0);
    }
}
