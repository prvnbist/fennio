//! `apply`: later steps see earlier ones, and a failure changes nothing.

mod common;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Stdio,
};

use common::{Outcome, Sandbox};
use serde_json::{Value, json};

struct Plans {
    s: Sandbox,
    trash: PathBuf,
}

impl Plans {
    fn new() -> Self {
        let s = Sandbox::new();
        let trash = s.home.join(".Trash");
        fs::create_dir(&trash).unwrap();
        s.file("a.txt", "one\n");
        s.file("b.txt", "b\n");
        s.file("dir/x.txt", "x\n");
        s.file("dir/sub/y.txt", "y\n");
        s.file("locked/z.txt", "z\n");
        symlink("a.txt", s.work.join("link")).unwrap();
        let tool = s.file("tool", "#!/bin/sh\n");
        chmod(&tool, 0o750);
        Self { s, trash }
    }

    fn run(&self, args: &[&str], input: &str) -> Outcome {
        use std::io::Write;
        let mut child = self
            .s
            .command()
            .env("FENNIO_TRASH_DIR", &self.trash)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        Outcome {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn apply(&self, steps: &Value) -> Outcome {
        let plan = json!({ "steps": steps }).to_string();
        self.run(&["--json", "apply"], &plan)
    }

    fn everything(&self) -> BTreeMap<PathBuf, String> {
        fn add(folder: &Path, found: &mut BTreeMap<PathBuf, String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                let mode = meta.permissions().mode() & 0o777;
                let what = if meta.is_symlink() {
                    format!("link {}", fs::read_link(&path).unwrap().display())
                } else if meta.is_dir() {
                    add(&path, found);
                    format!("dir {mode:o}")
                } else {
                    format!("file {mode:o} {:?}", fs::read(&path).unwrap())
                };
                found.insert(path, what);
            }
        }
        let mut found = BTreeMap::new();
        add(&self.s.work, &mut found);
        found
    }

    #[track_caller]
    fn round_trip(&self, steps: &Value) {
        let before = self.everything();
        self.apply(steps).ok();
        let after = self.everything();
        assert_ne!(before, after);
        self.run(&["undo"], "").ok();
        assert_eq!(self.everything(), before, "undo");
        let history = self.run(&["--json", "history"], "").ok().json();
        let id = history["changes"][0]["id"].to_string();
        self.run(&["undo", &id], "").ok();
        assert_eq!(self.everything(), after, "redo");
        self.run(&["undo"], "").ok();
        assert_eq!(self.everything(), before, "second undo");
    }

    /// The plan must fail with this code, change nothing and leave no record.
    #[track_caller]
    fn fails(&self, steps: &Value, code: &str) -> String {
        let before = self.everything();
        let outcome = self.apply(steps);
        let json = outcome.json();
        assert_eq!(json["error"]["code"], code, "{steps}: {json}");
        assert_eq!(self.everything(), before, "{steps}");
        let trashed: Vec<_> = fs::read_dir(&self.trash).unwrap().collect();
        assert!(trashed.is_empty(), "{steps}: {trashed:?}");
        let history = self.run(&["history"], "").ok().stdout;
        assert_eq!(history, "No changes are recorded.\n", "{steps}");
        json["error"].to_string()
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn edit(path: &str, old: &str, new: &str) -> Value {
    json!({ "op": "edit", "path": path, "edits": [{ "old": old, "new": new }] })
}

/// One step of every kind, touching most of the folder.
fn one_of_each() -> Vec<Value> {
    vec![
        edit("a.txt", "one", "two"),
        json!({ "op": "write", "path": "b.txt", "content": "new b\n", "overwrite": true }),
        json!({ "op": "write", "path": "deep/er/c.txt", "content": "c\n", "parents": true }),
        json!({ "op": "mkdir", "path": "m/n", "parents": true }),
        json!({ "op": "copy", "from": "dir", "to": "copy" }),
        json!({ "op": "copy", "from": "tool", "to": "b.txt", "overwrite": true }),
        json!({ "op": "move", "from": "dir", "to": "m/dir" }),
        json!({ "op": "move", "from": "tool", "to": "a.txt", "overwrite": true }),
        json!({ "op": "remove", "path": "link" }),
        json!({ "op": "remove", "path": "m/dir/sub" }),
        edit("copy/x.txt", "x", "changed"),
    ]
}

#[test]
fn every_kind_of_step_round_trips() {
    let p = Plans::new();
    p.round_trip(&Value::from(one_of_each()));
}

#[test]
fn later_steps_see_earlier_ones() {
    let p = Plans::new();
    p.round_trip(&json!([
        { "op": "write", "path": "new.txt", "content": "alpha\n" },
        edit("new.txt", "alpha", "beta"),
        { "op": "move", "from": "new.txt", "to": "dir/moved.txt" },
        edit("dir/moved.txt", "beta", "gamma"),
        { "op": "copy", "from": "dir", "to": "copy" },
        { "op": "move", "from": "dir", "to": "dir2" },
        edit("dir2/moved.txt", "gamma", "delta"),
        edit("copy/moved.txt", "gamma", "copied"),
        { "op": "remove", "path": "copy/sub" },
        { "op": "mkdir", "path": "copy/sub" },
        { "op": "write", "path": "dir", "content": "now a file\n" },
        { "op": "remove", "path": "a.txt" },
        { "op": "write", "path": "a.txt", "content": "fresh\n" },
    ]));
    p.apply(&json!([
        { "op": "copy", "from": "dir", "to": "copy" },
        { "op": "write", "path": "copy/only.txt", "content": "1\n" },
        { "op": "remove", "path": "copy/sub" },
        { "op": "copy", "from": "copy", "to": "again" },
    ]))
    .ok();
    let names: Vec<_> = p
        .everything()
        .into_keys()
        .filter_map(|k| {
            k.strip_prefix(p.s.work.join("again"))
                .ok()
                .map(PathBuf::from)
        })
        .collect();
    assert_eq!(names, ["", "only.txt", "x.txt"].map(PathBuf::from));
}

#[test]
fn a_dry_run_describes_the_plan_only() {
    let p = Plans::new();
    let before = p.everything();
    let plan = json!({ "steps": one_of_each(), "dry_run": true }).to_string();
    let out = p.run(&["apply"], &plan).ok().stdout;
    assert_eq!(p.everything(), before);
    assert!(out.contains("Would move dir to m/dir"), "{out}");
    assert!(out.contains("Nothing was changed"), "{out}");
}

/// Problems that show while the plan is worked out.
#[test]
fn a_plan_that_cannot_work_changes_nothing() {
    let p = Plans::new();
    for (step, code) in [
        (edit("a.txt", "one", "x"), "no_match"), // Step 1 already changed it.
        (edit("gone.txt", "one", "x"), "not_found"),
        (
            json!({ "op": "edit", "path": "locked/z.txt", "expect_hash": "0123456789",
                    "edits": [{ "old": "z", "new": "x" }] }),
            "stale_file",
        ),
        (
            json!({ "op": "write", "path": "b.txt", "content": "" }),
            "already_exists",
        ),
        (
            json!({ "op": "write", "path": "q/b.txt", "content": "" }),
            "not_found",
        ),
        (json!({ "op": "mkdir", "path": "copy" }), "already_exists"),
        (
            json!({ "op": "copy", "from": "dir", "to": "x" }),
            "not_found",
        ),
        (
            json!({ "op": "move", "from": "copy", "to": "copy/in" }),
            "invalid_input",
        ),
        (json!({ "op": "remove", "path": "tool" }), "not_found"),
        (json!({ "op": "remove", "path": "." }), "protected_path"),
    ] {
        let mut steps = one_of_each();
        steps.push(step);
        let error = p.fails(&steps.into(), code);
        assert!(error.contains("step 12 ("), "{error}");
    }
    p.fails(&json!([]), "invalid_input");
}

/// Problems that show only on disk, after other steps were carried out. The
/// folder `locked` cannot be changed, which the plan does not check.
#[test]
fn a_failure_part_way_is_rolled_back() {
    let p = Plans::new();
    chmod(&p.s.work.join("locked"), 0o555);
    for step in [
        edit("locked/z.txt", "z", "x"),
        json!({ "op": "write", "path": "locked/new", "content": "" }),
        json!({ "op": "write", "path": "locked/z.txt", "content": "", "overwrite": true }),
        json!({ "op": "mkdir", "path": "locked/new" }),
        json!({ "op": "copy", "from": "copy", "to": "locked/new" }),
        json!({ "op": "copy", "from": "a.txt", "to": "locked/z.txt", "overwrite": true }),
        json!({ "op": "move", "from": "copy", "to": "locked/new" }),
        json!({ "op": "move", "from": "locked/z.txt", "to": "z.txt" }),
        json!({ "op": "move", "from": "locked/z.txt", "to": "b.txt", "overwrite": true }),
        json!({ "op": "remove", "path": "locked/z.txt" }),
    ] {
        let mut steps = one_of_each();
        steps.push(step);
        p.fails(&steps.into(), "permission_denied");
    }
    chmod(&p.s.work.join("locked"), 0o755);
}

#[test]
fn links_are_judged_as_the_plan_leaves_them() {
    let p = Plans::new();
    // `link` pointed to a.txt, which must not be touched.
    p.apply(&json!([
        { "op": "remove", "path": "link" },
        { "op": "write", "path": "link", "content": "own file\n" },
    ]))
    .ok();
    assert_eq!(p.s.read("a.txt"), "one\n");
    assert_eq!(p.s.read("link"), "own file\n");

    symlink("dir", p.s.work.join("to-dir")).unwrap();
    p.apply(&json!([
        { "op": "move", "from": "to-dir", "to": "renamed" },
        edit("renamed/x.txt", "x", "through"),
    ]))
    .ok();
    assert_eq!(p.s.read("dir/x.txt"), "through\n");
}

#[test]
fn names_that_differ_only_in_case_are_one_file() {
    let p = Plans::new();
    if !p.s.work.join("A.TXT").exists() {
        return; // This volume tells them apart.
    }
    p.apply(&json!([
        edit("A.txt", "one", "two"),
        edit("a.TXT", "two", "three")
    ]))
    .ok();
    assert_eq!(p.s.read("a.txt"), "three\n");
}
