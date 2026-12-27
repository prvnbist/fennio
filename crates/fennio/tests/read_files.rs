//! `view`, `outline`, `tree` and `info`.

mod common;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

use common::Sandbox;
use serde_json::Value;

fn numbers(part: &Value) -> Vec<u64> {
    part["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["number"].as_u64().unwrap())
        .collect()
}

fn numbered(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

#[test]
fn view_shows_files_ranges_and_lines() {
    let s = Sandbox::new();
    s.file("a.txt", &numbered(50));
    s.file("b.txt", "one\r\ntwo\r\n");
    let json = s
        .run(&[
            "--json",
            "view",
            "b.txt",
            "a.txt:10-12",
            "a.txt:40",
            "a.txt:49-99",
        ])
        .ok()
        .json();
    let parts = json["parts"].as_array().unwrap();
    assert_eq!(parts[0]["lines"][1]["text"], "two");
    assert_eq!(numbers(&parts[1]), [10, 11, 12]);
    assert_eq!(numbers(&parts[2]), [40]);
    assert_eq!(numbers(&parts[3]), [49, 50]);
    assert_eq!(parts[3]["total_lines"], 50);
    assert_eq!(parts[0]["hash"].as_str().unwrap().len(), 16);
    assert_eq!(json.get("truncation"), None);
    assert!(
        s.run(&["view", "a.txt:2"])
            .ok()
            .stdout
            .ends_with("\n2\tline 2\n")
    );
}

#[test]
fn view_centres_on_a_line() {
    let s = Sandbox::new();
    s.file("a.txt", &numbered(100));
    let lines = |args: &[&str]| {
        let mut all = vec!["--json", "view", "a.txt"];
        all.extend(args);
        numbers(&s.run(&all).ok().json()["parts"][0])
    };
    assert_eq!(lines(&["--around", "50"]), (30..=70).collect::<Vec<_>>());
    assert_eq!(
        lines(&["--around", "50", "--limit", "5"]),
        [48, 49, 50, 51, 52]
    );
    assert_eq!(lines(&["--around", "50", "--limit", "1"]), [50]);
    assert_eq!(lines(&["--around", "1", "--limit", "5"]), [1, 2, 3]);
    assert_eq!(s.run(&["view", "a.txt:3", "--around", "5"]).code, 2);
    assert_eq!(s.run(&["view", "a.txt", "a.txt", "--around", "5"]).code, 2);
}

#[test]
fn view_finds_symbols() {
    let s = Sandbox::new();
    s.file(
        "a.rs",
        "struct A;\nimpl A {\n    fn open(&self) {}\n}\nstruct B;\nimpl B {\n    #[inline]\n    fn open(&self) {\n    }\n}\n",
    );
    let view = |target: &str| s.run(&["--json", "view", target]);
    let one = view("a.rs#B.open").ok().json();
    assert_eq!(numbers(&one["parts"][0]), [7, 8, 9]);
    assert_eq!(one["parts"][0]["symbol"]["parent"], "B");
    // A name that fits twice shows both.
    let both = view("a.rs#open").ok().json();
    assert_eq!(both["parts"].as_array().unwrap().len(), 2);

    let missing = view("a.rs#opne");
    assert_eq!(missing.code, 3);
    let error = &missing.json()["error"];
    assert_eq!(error["code"], "no_match");
    assert_eq!(error["hint"], "Closest: `A.open`, `B.open`.");
    s.file("a.txt", "x\n");
    assert_eq!(view("a.txt#x").json()["error"]["code"], "unsupported");
}

#[test]
fn names_with_colons_and_hashes_work() {
    let s = Sandbox::new();
    s.file("a:5", &numbered(9));
    s.file("a", "plain\n");
    s.file("c#d.rs", "fn one() {}\nfn two() {}\n");
    s.file("e.js", "class K {\n  #secret() {}\n}\n");
    let first = |target: &str| {
        let json = s.run(&["--json", "view", target]).ok().json();
        let part = &json["parts"][0];
        (part["path"].as_str().unwrap().to_owned(), numbers(part))
    };
    assert_eq!(first("a:5"), ("a:5".into(), (1..=9).collect()));
    assert_eq!(first("a:5:2-3"), ("a:5".into(), vec![2, 3]));
    assert_eq!(first("c#d.rs"), ("c#d.rs".into(), vec![1, 2]));
    assert_eq!(first("c#d.rs#two"), ("c#d.rs".into(), vec![2]));
    assert_eq!(first("c#d.rs:1"), ("c#d.rs".into(), vec![1]));
    assert_eq!(first("e.js#K.#secret"), ("e.js".into(), vec![2]));
}

#[test]
fn a_long_file_starts_with_its_outline() {
    let s = Sandbox::new();
    let code: String = (0..300).map(|n| format!("fn f{n}() {{\n}}\n")).collect();
    s.file("a.rs", &code);
    let json = s.run(&["--json", "view", "a.rs"]).ok().json();
    let part = &json["parts"][0];
    assert_eq!(part["outline"].as_array().unwrap().len(), 300);
    assert_eq!(numbers(part), (1..=200).collect::<Vec<_>>());
    assert_eq!(json["truncation"]["total"], 600);
    assert_eq!(json["truncation"]["next_offset"], 200);
    // Not repeated on later pages.
    let next = s.run(&["--json", "view", "a.rs", "--offset", "200"]).json();
    assert_eq!(next["parts"][0].get("outline"), None);
    assert_eq!(numbers(&next["parts"][0])[0], 201);
}

#[test]
fn paging_view_shows_every_line_once() {
    let s = Sandbox::new();
    let long = "z".repeat(390);
    let text: String = (0..700).map(|n| format!("{n} {long}\n")).collect();
    s.file("a.txt", &text);
    s.file(
        "b.rs",
        "struct A;\nimpl A {\n    fn open() {\n        1;\n    }\n}\nfn open() {\n    2;\n}\n",
    );
    for (target, limit, expected) in [
        ("a.txt", "1000", (1..=700).collect::<Vec<_>>()),
        ("a.txt", "33", (1..=700).collect()),
        ("a.txt:100-450", "1000", (100..=450).collect()),
        ("b.rs#open", "2", vec![3, 4, 5, 7, 8, 9]),
    ] {
        let mut seen = Vec::new();
        let mut offset = 0;
        loop {
            let at = offset.to_string();
            let args = ["--json", "view", target, "--limit", limit, "--offset", &at];
            let json = s.run(&args).ok().json();
            for part in json["parts"].as_array().unwrap() {
                seen.extend(numbers(part));
            }
            match json["truncation"]["next_offset"].as_u64() {
                Some(next) => offset = next,
                None => break,
            }
        }
        assert_eq!(seen, expected, "{target} {limit}");
    }
    let text = s.run(&["view", "a.txt", "--limit", "1000"]).ok().stdout;
    assert!(text.len() < 45_000, "{}", text.len());
}

#[test]
fn many_targets_share_the_output() {
    let s = Sandbox::new();
    let big = format!("{}\n", "z".repeat(390)).repeat(500);
    s.file("a.txt", &big);
    s.file("b.txt", "short\n");
    let json = s.run(&["--json", "view", "a.txt", "b.txt"]).ok().json();
    let parts = json["parts"].as_array().unwrap();
    assert!(!numbers(&parts[0]).is_empty());
    assert_eq!(numbers(&parts[1]), [1]);
    assert_eq!(json["truncation"]["total"], 501);
    assert_eq!(json["truncation"].get("next_offset"), None);
}

#[test]
fn view_explains_what_it_cannot_show() {
    let s = Sandbox::new();
    s.file("a.txt", "one\n");
    s.file("empty.txt", "");
    fs::write(s.work.join("b.bin"), b"\0\0").unwrap();
    fs::create_dir(s.work.join("dir")).unwrap();
    for (target, code) in [
        ("a.txt:5", "invalid_input"),
        ("a.txt:0", "invalid_input"),
        ("a.txt:3-1", "invalid_input"),
        ("a.txt#", "invalid_input"),
        ("gone.txt", "not_found"),
        ("gone.txt:3", "not_found"),
        ("gone.rs#x", "not_found"),
        ("b.bin", "not_text"),
        ("dir", "wrong_kind"),
    ] {
        let json = s.run(&["--json", "view", target]).json();
        assert_eq!(json["error"]["code"], code, "{target}");
    }
    let message = s.run(&["view", "gone.rs#x"]).stderr;
    assert!(
        message.starts_with("error: gone.rs does not exist"),
        "{message}"
    );
    assert!(
        s.run(&["view", "empty.txt"])
            .ok()
            .stdout
            .contains("(empty,")
    );
}

#[test]
fn outline_lists_symbols() {
    let s = Sandbox::new();
    s.file(
        "a.go",
        "package a\n\ntype T struct{}\n\nfunc (t T) Run() {\n}\n",
    );
    s.file("b.txt", "x\n");
    assert_eq!(
        s.run(&["outline", "a.go"]).ok().stdout,
        "a.go (Go, 6 lines)\n  3 struct T\n  5-6 method T.Run\n"
    );
    let error = s.run(&["--json", "outline", "b.txt"]).json();
    assert_eq!(error["error"]["code"], "unsupported");
    let code: String = (0..5000)
        .map(|n| format!("func function{n}() {{}}\n"))
        .collect();
    s.file("big.go", &format!("package a\n{code}"));
    let text = s.run(&["outline", "big.go"]).ok().stdout;
    assert!(text.len() < 45_000);
    assert!(text.contains("more symbols are not shown"));
}

#[test]
fn tree_shows_folders_first_and_counts_the_rest() {
    let s = Sandbox::new();
    fs::create_dir(s.work.join(".git")).unwrap();
    s.file(".gitignore", "skip\n");
    s.file("skip/x", "");
    s.file("a.txt", "");
    s.file("src/deep/er/file.rs", "");
    s.file("src/main.rs", "");
    for n in 0..5 {
        s.file(&format!("many/{n}"), "");
    }
    symlink("src", s.work.join("link")).unwrap();
    assert_eq!(
        s.run(&["tree", "--depth", "2", "--entries", "3"])
            .ok()
            .stdout,
        "./\n  many/\n    0\n    1\n    2\n    … 2 more\n  src/\n    deep/ (1 inside)\n    main.rs\n  a.txt\n  … 1 more\n3 folders, 5 files\n"
    );
    let json = s
        .run(&["--json", "tree", "src", "--depth", "1"])
        .ok()
        .json();
    assert_eq!(json["root"]["name"], "src");
    assert_eq!(json["root"]["children"][0]["omitted"], 1);
    assert_eq!(s.run(&["tree", "a.txt"]).code, 3);
}

#[test]
fn a_big_tree_stays_short_and_keeps_its_top() {
    let s = Sandbox::new();
    for a in 0..15 {
        for b in 0..15 {
            for c in 0..15 {
                s.file(
                    &format!("folder-{a:02}/folder-{b:02}/{c:02}-some-name.txt"),
                    "",
                );
            }
        }
    }
    let text = s.run(&["tree"]).ok().stdout;
    assert!(text.len() < 45_000, "{}", text.len());
    assert_eq!(text.matches("\n  folder-").count(), 15);
    assert_eq!(text.matches("\n    folder-").count(), 15 * 15);
}

#[test]
fn info_describes_entries() {
    let s = Sandbox::new();
    let file = s.file("a.rs", "fn a() {}\r\nfn b() {}");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    symlink("a.rs", s.work.join("link")).unwrap();
    fs::write(s.work.join("b.bin"), b"\0\n").unwrap();
    let json = s
        .run(&["--json", "info", "a.rs", "link", ".", "b.bin"])
        .ok()
        .json();
    let items = json["items"].as_array().unwrap();
    assert_eq!(items[0]["mode"], "640");
    assert_eq!(items[0]["lines"], 2);
    assert_eq!(items[0]["line_ending"], "crlf");
    assert_eq!(items[0]["language"], "Rust");
    let viewed = s.run(&["--json", "view", "a.rs"]).json();
    assert_eq!(items[0]["hash"], viewed["parts"][0]["hash"]);
    assert_eq!(items[1]["kind"], "symlink");
    assert_eq!(items[1]["link_target"], "a.rs");
    assert_eq!(items[2]["kind"], "dir");
    assert_eq!(items[3]["binary"], true);
    assert_eq!(items[3].get("lines"), None);
    assert_eq!(s.run(&["info", "gone"]).code, 3);
}
