//! Short instructions for agents. They say when to use fennio, because agents
//! ignore a tool that is only described. Keep them short: they are read in
//! every session.

use std::fmt::Write;

use fennio_core::Result;
use serde_json::json;

use crate::output::print;

const INTRO: &str = "`fennio` is a command for working with files. Use it when:";

/// When, and what to do.
const SITUATIONS: &[(&str, &str)] = &[
    (
        "The same change is needed in several files",
        "`fennio replace OLD NEW PATH` previews it. Repeat with `--apply` to make it.",
    ),
    (
        "Files must be removed, moved or copied",
        "`fennio rm`, `fennio mv`, `fennio cp`. Never plain `rm`: `fennio rm` uses the Trash.",
    ),
    (
        "The work is risky, such as a large refactor or an unfamiliar script",
        "`fennio checkpoint create` first. `fennio checkpoint restore ID --apply` goes back.",
    ),
    (
        "A command is slow, may hang or prints a lot",
        "`fennio run --timeout 120 -- COMMAND`. For a server, `fennio run --bg -- COMMAND`, then \
         `fennio jobs logs ID`.",
    ),
    (
        "You need a function or type by name",
        "`fennio grep NAME PATH --block` shows the whole function around each match, and \
         `fennio view FILE#NAME` shows one.",
    ),
    (
        "A change made with fennio was wrong",
        "`fennio undo ID`. Every change prints its ID, and `fennio history` lists them.",
    ),
];

const OTHERWISE: &str =
    "To read one file or make one edit, use your own tools. `fennio COMMAND --help` has the rest.";

const EXAMPLE_TASK: &str = "Rename `getUser` everywhere";

const EXAMPLE: &[(&str, &str)] = &[
    ("fennio checkpoint create", ""),
    ("fennio grep getUser src --block", ""),
    ("fennio replace getUser fetchUser src", "preview"),
    (
        "fennio replace getUser fetchUser src --apply",
        "prints an ID",
    ),
    ("fennio run --timeout 120 -- npm test", ""),
    ("fennio undo ID", "only if it went wrong"),
];

pub fn run(json: bool) -> Result<i32> {
    if json {
        let situations: Vec<_> = SITUATIONS
            .iter()
            .map(|(when, then)| json!({"when": when, "do": then}))
            .collect();
        let commands: Vec<_> = EXAMPLE.iter().map(|(command, _)| command).collect();
        let guide = json!({
            "intro": INTRO,
            "situations": situations,
            "otherwise": OTHERWISE,
            "example": {"task": EXAMPLE_TASK, "commands": commands},
        });
        print(&guide.to_string());
    } else {
        print(&text());
    }
    Ok(0)
}

/// The guide as Markdown, for an agent's instruction file.
pub fn text() -> String {
    let mut out = format!("## fennio\n\n{INTRO}\n\n");
    for (when, then) in SITUATIONS {
        let _ = writeln!(out, "- **{when}:** {then}");
    }
    let _ = write!(out, "\n{OTHERWISE}\n\n{EXAMPLE_TASK}:\n\n```sh\n");
    for (command, note) in EXAMPLE {
        if note.is_empty() {
            let _ = writeln!(out, "{command}");
        } else {
            let _ = writeln!(out, "{command}  # {note}");
        }
    }
    out.push_str("```\n");
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::Cli;

    #[test]
    fn the_example_uses_real_commands() {
        for (command, _) in EXAMPLE {
            let words = command.replace("ID", "1");
            let parsed = Cli::try_parse_from(words.split(' '));
            assert!(parsed.is_ok(), "{command}: {parsed:?}");
        }
    }

    #[test]
    fn stays_short() {
        assert!(text().len() < 2000, "{} bytes", text().len());
    }
}
