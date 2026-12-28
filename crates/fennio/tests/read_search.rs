//! `find` and `grep`: the same results as `fd` and `rg`, and paging that
//! neither loses nor repeats anything.

mod common;

use std::{fs, os::unix::fs::symlink, process::Command};

use common::Sandbox;
use serde_json::Value;

/// A git repository with every kind of file that searches treat differently.
fn repository() -> Sandbox {
    let s = Sandbox::new();
    fs::create_dir_all(s.work.join(".git/info")).unwrap();
    s.file(".git/HEAD", "ref: refs/heads/main\n");
    s.file(".git/info/exclude", "excluded.txt\n");
    s.file(".gitignore", "*.log\n/build/\n!keep.log\nnode_modules\n");
    s.file(".ignore", "scratch\n");
    s.file("README.md", "needle in the readme\nplain\n");
    s.file("excluded.txt", "needle\n");
    s.file("app.log", "needle\n");
    s.file("keep.log", "needle kept\n");
    s.file("build/out.rs", "fn needle() {}\n");
    s.file("scratch/a.rs", "needle\n");
    s.file("src/main.rs", "fn main() {\n    needle();\n}\n");
    s.file("src/Upper.RS", "NEEDLE\n");
    s.file(
        "src/build/deep.rs",
        "// needle: only the top build is ignored\n",
    );
    s.file("src/.gitignore", "*.tmp\n!special.log\n");
    s.file("src/x.tmp", "needle\n");
    s.file("src/special.log", "needle special\n");
    s.file("src/.hidden.rs", "needle hidden\n");
    s.file(".config/settings.json", "{\"needle\": true}\n");
    s.file("node_modules/pkg/index.js", "needle\n");
    s.file("docs/日本語 ファイル.md", "针 needle ünïcode\n");
    s.file("docs/naïve.txt", "no match here\nNeedle capital\n");
    s.file("docs/crlf.txt", "first\r\nneedle crlf\r\nlast needle\r\n");
    s.file("docs/no-newline.txt", "ends with needle");
    s.file("docs/bom.txt", "\u{feff}needle after a mark\n");
    s.file("docs/empty.txt", "");
    fs::write(s.work.join("early.bin"), b"needle\n\0\x01needle\n").unwrap();
    // Binary only after the first buffer.
    let mut late = b"needle early\n".to_vec();
    late.extend(b"filler line\n".repeat(20_000));
    late.extend(b"\0\nneedle late\n");
    fs::write(s.work.join("late.bin"), late).unwrap();
    let utf16: Vec<u8> = std::iter::once(0xfeff)
        .chain("one\nneedle wide\n".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(s.work.join("docs/utf16.txt"), utf16).unwrap();
    symlink("src/main.rs", s.work.join("link.rs")).unwrap();
    symlink("src", s.work.join("linkdir")).unwrap();
    s
}

/// Runs a tool to compare with. `None` when it is not installed.
fn other(s: &Sandbox, program: &str, args: &[&str]) -> Option<Vec<String>> {
    let output = Command::new(program)
        .args(args)
        .current_dir(&s.work)
        .env("HOME", &s.home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("RIPGREP_CONFIG_PATH")
        .output();
    let Ok(output) = output else {
        eprintln!("skipped: {program} is not installed");
        return None;
    };
    let text = String::from_utf8(output.stdout).unwrap();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.contains("WARNING: stopped searching binary file"))
        .map(|l| l.trim_start_matches("./").trim_end_matches('/').to_owned())
        .collect();
    lines.sort();
    Some(lines)
}

fn found(s: &Sandbox, args: &[&str]) -> Vec<String> {
    let mut all = vec!["--json", "find", "--limit", "100000"];
    all.extend(args);
    let mut paths: Vec<String> = s.run(&all).json()["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{args:?}"))
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    paths
}

/// `path:line:text` for each matching line, as `rg` prints it.
fn matches(response: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for file in response["files"].as_array().unwrap() {
        let path = file["path"].as_str().unwrap();
        for hit in file["hits"].as_array().unwrap_or(&Vec::new()) {
            for line in hit["lines"].as_array().unwrap() {
                if line["matched"] == true {
                    let text = line["text"].as_str().unwrap();
                    lines.push(format!("{path}:{}:{text}", line["number"]));
                }
            }
        }
    }
    lines
}

#[test]
fn find_agrees_with_fd() {
    let s = repository();
    for (ours, theirs) in [
        (&[][..], &["."][..]),
        (&["--hidden"], &["-H", "."]),
        (&["--no-ignore"], &["-I", "."]),
        (&["--hidden", "--no-ignore"], &["-H", "-I", "."]),
        (&["*.rs"], &["-g", "*.rs"]),
        (&["*.RS"], &["-g", "*.RS"]),
        (&["*.{md,txt}"], &["-g", "*.{md,txt}"]),
        (&["[a-m]*"], &["-g", "[a-m]*"]),
        (&["*語*"], &["-g", "*語*"]),
        (&["^s.*c$", "--regex"], &["^s.*c$"]),
        (&["--type", "file"], &["-t", "f", "."]),
        (&["--type", "dir"], &["-t", "d", "."]),
        (&["--type", "symlink"], &["-t", "l", "."]),
        (&["--ext", "rs,md"], &["-e", "rs", "-e", "md", "."]),
        (&["--depth", "1"], &["-d", "1", "."]),
        (&["--depth", "2", "--hidden"], &["-d", "2", "-H", "."]),
        (&["*.rs", "src"], &["-g", "*.rs", "src"]),
        (&["*", "docs"], &["-g", "*", "docs"]),
        (&["--newer", "1h"], &["--changed-within", "1h", "."]),
    ] {
        let Some(expected) = other(&s, "fd", theirs) else {
            return;
        };
        assert_eq!(found(&s, ours), expected, "{ours:?}");
    }
}

#[test]
fn grep_agrees_with_rg() {
    let s = repository();
    for (ours, theirs) in [
        (&["needle"][..], &["needle"][..]),
        (&["needle", "-i"], &["needle", "-i"]),
        (&["needle", "--hidden"], &["needle", "--hidden"]),
        (&["needle", "--no-ignore"], &["needle", "--no-ignore"]),
        (
            &["needle", "--hidden", "--no-ignore"],
            &["needle", "--hidden", "--no-ignore"],
        ),
        (&["^needle"], &["^needle"]),
        (&["needle$"], &["needle$"]),
        (&[r"\bneedle\b.*[ü}]"], &[r"\bneedle\b.*[ü}]"]),
        (&["-F", "needle();"], &["-F", "needle();"]),
        (&["-F", "(needle"], &["-F", "(needle"]),
        (&["needle", "-g", "*.rs"], &["needle", "-g", "*.rs"]),
        (&["needle", "-g", "!docs"], &["needle", "-g", "!docs"]),
        (&["needle", "-g", "src/*.rs"], &["needle", "-g", "src/*.rs"]),
        (&["needle", "-g", "*.log"], &["needle", "-g", "*.log"]),
        (
            &["-U", r"\{\n\s+needle.*\n\}"],
            &["-U", r"\{\n\s+needle.*\n\}"],
        ),
        (&["-U", r"needle.*\r?\nlast"], &["-U", r"needle.*\r?\nlast"]),
    ] {
        let mut args = vec!["-n", "-H", "--no-heading", "--color=never"];
        args.extend(theirs);
        args.push("./");
        let Some(expected) = other(&s, "rg", &args) else {
            return;
        };
        let mut args = vec!["--json", "grep", "--limit", "100000"];
        args.extend(ours);
        let mut actual = matches(&s.run(&args).json());
        actual.sort();
        assert_eq!(actual, expected, "{ours:?}");
        assert!(!actual.is_empty() || ours.contains(&"(needle"), "{ours:?}");
    }
}

#[test]
fn grep_modes_agree_with_rg() {
    let s = repository();
    let text = |args: &[&str]| -> Vec<String> {
        let mut lines: Vec<_> = s.run(args).ok().stdout.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    let Some(files) = other(&s, "rg", &["-l", "needle", "./"]) else {
        return;
    };
    assert_eq!(text(&["grep", "needle", "--mode", "files"]), files);
    let counts = other(&s, "rg", &["-c", "needle", "./"]).unwrap();
    assert_eq!(text(&["grep", "needle", "--mode", "count"]), counts);
}

#[test]
fn only_files_mode_leaves_out_the_number_of_matches() {
    let s = Sandbox::new();
    s.file("a.txt", "needle\nneedle\nneedle\n");
    let file = |mode: &str| {
        let out = s.run(&["--json", "grep", "needle", "--mode", mode]).ok();
        out.json()["files"][0].clone()
    };
    assert_eq!(file("files"), serde_json::json!({ "path": "a.txt" }));
    assert_eq!(file("count")["matches"], 3);
    assert_eq!(file("content")["matches"], 3);
}

#[test]
fn an_empty_result_mentions_what_was_left_out() {
    let s = Sandbox::new();
    fs::create_dir(s.work.join(".git")).unwrap();
    s.file(".gitignore", "out\n");
    s.file("out/ignored.txt", "alpha\n");
    s.file("out/.both.txt", "gamma\n");
    s.file(".hidden.txt", "beta\n");
    for (args, option) in [
        (["find", "ignored.txt"], "`--no-ignore`"),
        (["find", ".hidden.txt"], "`--hidden`"),
        (["find", ".both.txt"], "`--hidden --no-ignore`"),
        (["grep", "alpha"], "`--no-ignore`"),
        (["grep", "beta"], "`--hidden`"),
        (["grep", "gamma"], "`--hidden --no-ignore`"),
    ] {
        let outcome = s.run(&args);
        assert_eq!(outcome.code, 1, "{args:?}");
        assert!(outcome.stdout.contains(option), "{args:?}: {outcome:?}");
    }
    let outcome = s.run(&["grep", "delta"]);
    assert_eq!(
        (outcome.code, outcome.stdout.as_str()),
        (1, "No matches.\n")
    );
}

#[test]
fn a_pattern_with_a_slash_matches_the_path() {
    let s = Sandbox::new();
    s.file("a/src/x.rs", "");
    s.file("a/src/deep/y.rs", "");
    s.file("src/z.rs", "");
    assert_eq!(found(&s, &["*/src/*.rs"]), ["a/src/x.rs"]);
    assert_eq!(
        found(&s, &["**/src/**/*.rs"]),
        ["a/src/deep/y.rs", "a/src/x.rs", "src/z.rs"]
    );
    assert_eq!(found(&s, &["./src/*"]), ["src/z.rs"]);
    // Relative to the folder that is searched.
    assert_eq!(found(&s, &["src/*.rs", "a"]), ["a/src/x.rs"]);
}

#[test]
fn find_sorts_largest_and_newest_first() {
    let s = Sandbox::new();
    for (name, size, age) in [("a", 1, 300), ("b", 3, 200), ("c", 2, 7200)] {
        let path = s.file(name, &"x".repeat(size));
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let order = |args: &[&str]| -> String {
        let mut all = vec!["--json", "find"];
        all.extend(args);
        let json = s.run(&all).ok().json();
        let entries = json["entries"].as_array().unwrap();
        entries
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect()
    };
    assert_eq!(order(&[]), "abc");
    assert_eq!(order(&["--sort", "size"]), "bca");
    assert_eq!(order(&["--sort", "modified"]), "bac");
    assert_eq!(order(&["--newer", "1h"]), "ab");
}

#[test]
fn bad_patterns_come_with_a_hint() {
    let s = Sandbox::new();
    for args in [
        &["grep", "foo("][..],
        &["grep", "(?=x)"],
        &["grep", r"a\nb"],
        &["grep", "x", "-g", "{a"],
        &["find", "(", "--regex"],
        &["find", "[a"],
        &["find", "--newer", "yesterday"],
        &["find", "--depth", "0"],
        &["grep", ""],
    ] {
        let outcome = s.run(args);
        assert_eq!(outcome.code, 2, "{args:?}: {outcome:?}");
    }
    let hint = |args: &[&str]| s.run(args).stderr;
    assert!(hint(&["grep", "foo("]).contains("unclosed group"));
    assert!(hint(&["grep", "(?=x)"]).contains("Look-around"));
    assert!(hint(&["grep", r"a\nb"]).contains("--multiline"));
}

/// Follows `next_offset` to the end and returns every page.
fn pages(s: &Sandbox, args: &[&str]) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut offset = 0;
    loop {
        let text = offset.to_string();
        let mut all = vec!["--json", args[0], "--offset", &text];
        all.extend(&args[1..]);
        let page = s.run(&all).ok().json();
        let next = page["truncation"]["next_offset"].as_u64();
        pages.push(page);
        assert!(pages.len() < 500, "paging does not end");
        match next {
            Some(next) => {
                assert!(next > offset, "paging does not move");
                offset = next;
            }
            None => return pages,
        }
    }
}

#[test]
fn paging_grep_shows_every_match_once() {
    let s = Sandbox::new();
    for file in 0..7 {
        let text: String = (0..40)
            .map(|line| match line % (file + 2) {
                0 | 1 => format!("needle {file} {line}\n"),
                _ => format!("other {line}\n"),
            })
            .collect();
        s.file(&format!("f{file}.txt"), &text);
    }
    let code: String = (0..30)
        .map(|n| format!("fn f{n}() {{\n    needle();\n    other();\n    needle();\n}}\n"))
        .collect();
    s.file("code.rs", &code);
    let everything = matches(
        &s.run(&["--json", "grep", "needle", "--limit", "100000"])
            .json(),
    );
    assert!(everything.len() > 100);
    for extra in [
        &["--limit", "7"][..],
        &["--limit", "1"],
        &["--limit", "5", "--context", "2"],
        &["--limit", "7", "--block"],
    ] {
        let mut args = vec!["grep", "needle"];
        args.extend(extra);
        let seen: Vec<String> = pages(&s, &args).iter().flat_map(matches).collect();
        assert_eq!(seen, everything, "{extra:?}");
    }
}

#[test]
fn a_page_cut_by_size_loses_nothing() {
    let s = Sandbox::new();
    let long = "x".repeat(350);
    for file in 0..5 {
        let text: String = (0..60).map(|n| format!("needle {n} {long}\n")).collect();
        s.file(&format!("f{file}.txt"), &text);
    }
    let pages = pages(&s, &["grep", "needle", "--limit", "1000"]);
    assert!(pages.len() > 2);
    let seen: Vec<String> = pages.iter().flat_map(matches).collect();
    assert_eq!(seen.len(), 300);
    let mut unique = seen.clone();
    unique.dedup();
    assert_eq!(unique, seen);
    let text = s.run(&["grep", "needle", "--limit", "1000"]).ok().stdout;
    assert!(text.len() < 45_000, "{}", text.len());
    assert!(text.contains("Next: fennio grep --offset"));

    for n in 0..400 {
        s.file(&format!("many/{n:03}-{}", "y".repeat(200)), "");
    }
    let names: Vec<String> = self::pages(&s, &["find", "*-*y", "--limit", "1000"])
        .iter()
        .flat_map(|p| p["entries"].as_array().unwrap().clone())
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 400);
    assert!(names.is_sorted());
}

#[test]
fn one_enormous_match_is_cut_and_explained() {
    let s = Sandbox::new();
    let text: String = (0..5000).map(|n| format!("line {n} of many\n")).collect();
    s.file("a.txt", &format!("{text}needle\n{text}"));
    let whole = s.run(&["grep", "-U", r"line 0(?s:.)*needle"]).ok().stdout;
    assert!(whole.len() < 45_000, "{}", whole.len());
    assert!(whole.contains("too long to show whole"));
    // The match itself is shown, not just what comes before it.
    let around = s.run(&["grep", "needle", "-C", "4000"]).ok().stdout;
    assert!(around.contains("5001:needle"), "{}", &around[..200]);
    assert!(around.len() < 45_000);
}

#[test]
fn long_lines_are_clipped() {
    let s = Sandbox::new();
    s.file("a.min.js", &format!("needle{}", "é".repeat(100_000)));
    let json = s.run(&["--json", "grep", "needle"]).ok().json();
    let line = &json["files"][0]["hits"][0]["lines"][0];
    assert_eq!(line["clipped"], true);
    assert!(line["text"].as_str().unwrap().chars().count() <= 401);
}

#[test]
fn block_shows_the_whole_symbol() {
    let s = Sandbox::new();
    s.file(
        "a.py",
        "import x\n\nclass A:\n    @cached\n    def run(self):\n        a = 1\n        needle()\n\n    def other(self):\n        pass\n",
    );
    s.file("b.txt", "one\nneedle\nthree\n");
    let json = s.run(&["--json", "grep", "needle", "--block"]).ok().json();
    let hit = &json["files"][0]["hits"][0];
    assert_eq!(hit["symbol"]["name"], "run");
    assert_eq!(hit["symbol"]["parent"], "A");
    let numbers: Vec<_> = hit["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["number"].as_u64().unwrap(), l["matched"] == true))
        .collect();
    assert_eq!(numbers, [(4, false), (5, false), (6, false), (7, true)]);
    // Other languages fall back to the line, and say so.
    assert_eq!(json["files"][1]["hits"][0]["lines"][0]["number"], 2);
    assert!(json["notes"][0].as_str().unwrap().contains(".txt"));
}

#[test]
fn a_named_binary_file_is_searched() {
    let s = Sandbox::new();
    fs::write(s.work.join("a.bin"), b"\0\0needle\n\0needle\n").unwrap();
    let outcome = s.run(&["grep", "needle", "a.bin"]).ok();
    assert!(outcome.stdout.contains("a.bin is a binary file"));
    assert_eq!(s.run(&["grep", "needle"]).code, 1);
}

#[test]
fn context_never_shows_a_match_from_the_page_before() {
    let s = Sandbox::new();
    s.file("a.txt", "needle 1\nplain\nneedle 3\nplain\n");
    let page = s.run(&["grep", "needle", "--limit", "1", "--offset", "1", "-C", "2"]);
    assert_eq!(page.ok().stdout, "a.txt\n2-plain\n3:needle 3\n4-plain\n");
}
