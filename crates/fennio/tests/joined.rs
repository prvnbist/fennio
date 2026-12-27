//! Things that need several parts of fennio to work together.

mod common;

use common::Sandbox;
use serde_json::json;

const BEFORE: &str = "fn one() {\n    two();\n}\n";

#[test]
fn an_edit_that_breaks_the_syntax_says_so_and_can_be_undone() {
    let s = Sandbox::new();
    s.file("a.rs", BEFORE);
    let args = ["edit", "a.rs", "--old", "two();", "--new", "two(;"];
    let out = s.run(&args).ok();
    assert!(out.stdout.contains("syntax"), "{out:?}");
    assert_eq!(s.read("a.rs"), BEFORE.replace("two();", "two(;"));
    s.run(&["undo"]).ok();
    assert_eq!(s.read("a.rs"), BEFORE);

    let args = ["--json", "edit", "a.rs", "--old", "two", "--new", "three"];
    let out = s.run(&args).ok().json();
    assert_eq!(out["files"][0]["syntax"]["status"], "clean", "{out}");
}

#[test]
fn a_plan_is_undone_as_one_change() {
    let s = Sandbox::new();
    s.file("a.rs", BEFORE);
    s.file("old.rs", "// old\n");
    s.file("gone.rs", "// gone\n");
    let plan = json!({"steps": [
        {"op": "edit", "path": "a.rs", "edits": [{"old": "one", "new": "first"}]},
        {"op": "move", "from": "old.rs", "to": "new.rs"},
        {"op": "remove", "path": "gone.rs"},
        {"op": "write", "path": "made.rs", "content": "fn made() {}\n"},
    ]});
    s.run_with(&["apply"], &plan.to_string()).ok();
    let found = s.run(&["find", "*.rs"]).ok().stdout;
    assert!(found.contains("new.rs") && !found.contains("gone.rs"));
    let outline = s.run(&["outline", "a.rs"]).ok().stdout;
    assert!(outline.contains("first"), "{outline}");

    s.run(&["undo"]).ok();
    assert_eq!(s.read("a.rs"), BEFORE);
    assert_eq!(s.read("old.rs"), "// old\n");
    assert_eq!(s.read("gone.rs"), "// gone\n");
    assert!(!s.work.join("new.rs").exists() && !s.work.join("made.rs").exists());
}

#[test]
fn a_command_is_reverted_and_the_revert_too() {
    let s = Sandbox::new();
    s.file("a.txt", "good\n");
    s.file("dir/b.txt", "b\n");
    let script = "echo bad > a.txt; rm -r dir; echo new > c.txt";
    s.run(&["run", "--checkpoint", "--", "sh", "-c", script])
        .ok();
    assert_eq!(s.read("a.txt"), "bad\n");

    s.run(&["checkpoint", "restore", "1"]).ok();
    assert_eq!(s.read("a.txt"), "bad\n", "a preview changes nothing");
    let args = ["--json", "checkpoint", "restore", "1", "--apply"];
    let out = s.run(&args).ok().json();
    assert_eq!(s.read("a.txt"), "good\n");
    assert_eq!(s.read("dir/b.txt"), "b\n");
    assert!(!s.work.join("c.txt").exists());

    let safety = out["safety_id"].to_string();
    s.run(&["checkpoint", "restore", &safety, "--apply"]).ok();
    assert_eq!(s.read("a.txt"), "bad\n");
    assert_eq!(s.read("c.txt"), "new\n");
    assert!(!s.work.join("dir").exists());
}
