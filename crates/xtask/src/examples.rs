//! Finds the shell examples in the docs, so that they can be checked and run.
//!
//! An example is a block marked `sh` in a Markdown file, or a whole file in
//! `apps/website/src/examples`. Blocks marked `text` hold commands that cannot
//! be run as they are, for example because they need a real number. Those are
//! only checked.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{Result, read, reference, root};

struct Block {
    /// Such as `README.md:12`.
    place: String,
    text: String,
    runnable: bool,
}

/// Prints the blocks as one shell script, with a comment naming each source.
pub fn print() -> Result {
    println!("# Shell examples from the docs. Read before running: some change files.");
    for block in blocks()?.iter().filter(|b| b.runnable) {
        println!("\n# {}\n{}", block.place, block.text.trim_end());
    }
    Ok(())
}

fn blocks() -> Result<Vec<Block>> {
    let root = root();
    let mut files = vec![root.join("README.md")];
    collect(&root.join("apps/website/src/content/docs"), &mut files)?;
    collect(&root.join("apps/website/src/examples"), &mut files)?;
    let mut found = Vec::new();
    for file in files {
        let text = read(&file)?;
        let name = file.strip_prefix(&root)?.display().to_string();
        if file.extension().is_some_and(|e| e == "sh") {
            found.push(Block {
                place: format!("{name}:1"),
                text,
                runnable: true,
            });
        } else if !text.contains(reference::GENERATED) {
            found.extend(fenced(&name, &text));
        }
    }
    Ok(found)
}

fn collect(folder: &Path, files: &mut Vec<PathBuf>) -> Result {
    let mut entries: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "md" || e == "sh") {
            files.push(path);
        }
    }
    Ok(())
}

fn fenced(name: &str, text: &str) -> Vec<Block> {
    let mut found = Vec::new();
    let mut open: Option<Block> = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        match &mut open {
            Some(_) if trimmed == "```" => found.extend(open.take()),
            Some(block) => {
                block.text.push_str(line);
                block.text.push('\n');
            }
            None if trimmed == "```sh" || trimmed == "```text" => {
                open = Some(Block {
                    place: format!("{name}:{}", index + 2),
                    text: String::new(),
                    runnable: trimmed == "```sh",
                });
            }
            None => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    /// Every `fennio` command in a block, as separate words. Knows quotes,
    /// comments, pipes and here-documents, which is all the docs use.
    fn commands(block: &str) -> Vec<Vec<String>> {
        let mut commands = vec![Vec::new()];
        let mut word: Option<String> = None;
        let mut rest = block.chars().peekable();
        let mut end_marker: Option<String> = None;
        while let Some(c) = rest.next() {
            match c {
                '\'' | '"' => {
                    let quoted: String = rest.by_ref().take_while(|n| *n != c).collect();
                    word.get_or_insert_default().push_str(&quoted);
                }
                '\\' if rest.peek() == Some(&'\n') => {
                    rest.next();
                }
                '#' if word.is_none() => while rest.next_if(|n| *n != '\n').is_some() {},
                '<' if rest.peek() == Some(&'<') => {
                    rest.next();
                    let marker: String =
                        std::iter::from_fn(|| rest.next_if(|n| !n.is_whitespace())).collect();
                    end_marker = Some(marker.trim_matches('\'').to_owned());
                }
                ' ' | '\n' | '|' | ';' | '&' | '<' | '>' => {
                    commands.last_mut().unwrap().extend(word.take());
                    if c != ' ' {
                        commands.push(Vec::new());
                    }
                    if c == '\n'
                        && let Some(marker) = end_marker.take()
                    {
                        loop {
                            let line: String = rest.by_ref().take_while(|n| *n != '\n').collect();
                            assert!(rest.peek().is_some() || line == marker, "no {marker}");
                            if line == marker {
                                break;
                            }
                        }
                    }
                }
                other => word.get_or_insert_default().push(other),
            }
        }
        commands.last_mut().unwrap().extend(word);
        commands.retain(|c| c.first().is_some_and(|w| w == "fennio"));
        commands
    }

    #[test]
    fn splits_a_block_like_a_shell() {
        let block = "npm test # fennio no\ncat x | fennio edit a --old 'b c' \\\n  --new \"\"\n\
                     fennio apply <<'EOF'\nfennio not this\nEOF\nfennio guide";
        assert_eq!(
            commands(block),
            [
                vec!["fennio", "edit", "a", "--old", "b c", "--new", ""],
                vec!["fennio", "apply"],
                vec!["fennio", "guide"],
            ]
        );
    }

    #[test]
    fn every_example_uses_real_commands_and_options() {
        let mut checked = 0;
        for block in blocks().unwrap() {
            for command in commands(&block.text) {
                if let Err(e) = fennio::cli::Cli::try_parse_from(&command) {
                    let fine = [
                        clap::error::ErrorKind::DisplayHelp,
                        clap::error::ErrorKind::DisplayVersion,
                    ];
                    assert!(
                        fine.contains(&e.kind()),
                        "{}: {command:?}\n{e}",
                        block.place
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 20, "only {checked} examples found");
    }
}
