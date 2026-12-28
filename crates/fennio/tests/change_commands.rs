//! `edit`, `write`, `replace`, `mkdir`, `cp`, `mv`, `rm`, `history` and `undo`
//! through the real program. A folder stands in for the Trash.

mod common;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Stdio,
};

use common::{Outcome, Sandbox};

struct Place {
    s: Sandbox,
    trash: PathBuf,
}

impl Place {
    fn new() -> Self {
        let s = Sandbox::new();
        let trash = s.home.join(".Trash");
        fs::create_dir(&trash).unwrap();
        Self { s, trash }
    }

    fn run_with(&self, args: &[&str], input: &str) -> Outcome {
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

    fn run(&self, args: &[&str]) -> Outcome {
        self.run_with(args, "")
    }

    /// Runs a command that must fail, and returns the error.
    #[track_caller]
    fn fails(&self, args: &[&str], input: &str, code: &str) -> String {
        let mut with_json = vec!["--json"];
        with_json.extend(args);
        let outcome = self.run_with(&with_json, input);
        assert!(outcome.code >= 2, "{outcome:?}");
        let json = outcome.json();
        assert_eq!(json["error"]["code"], code, "{json}");
        json["error"].to_string()
    }

    /// Every entry in the working folder with its contents.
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

    /// Makes a change, undoes it, and undoes the undo.
    #[track_caller]
    fn round_trip(&self, args: &[&str], input: &str) -> Outcome {
        let before = self.everything();
        let preview = {
            let flag = if args[0] == "replace" {
                None
            } else {
                Some("--dry-run")
            };
            let args: Vec<_> = args
                .iter()
                .copied()
                .filter(|a| *a != "--apply")
                .chain(flag)
                .collect();
            self.run_with(&args, input).ok()
        };
        assert!(
            preview.stdout.contains("Nothing was changed"),
            "{preview:?}"
        );
        assert_eq!(self.everything(), before, "a preview changes nothing");

        let outcome = self.run_with(args, input).ok();
        let after = self.everything();
        assert_ne!(after, before);
        assert!(outcome.stdout.contains("Undo: fennio undo "), "{outcome:?}");

        self.run(&["undo"]).ok();
        assert_eq!(self.everything(), before, "undo of {args:?}");
        let id = self.newest();
        self.run(&["undo", &id]).ok();
        assert_eq!(self.everything(), after, "redo of {args:?}");
        self.run(&["undo"]).ok();
        assert_eq!(self.everything(), before, "second undo of {args:?}");
        outcome
    }

    fn newest(&self) -> String {
        let history = self.run(&["--json", "history"]).ok().json();
        history["changes"][0]["id"].to_string()
    }

    fn trashed(&self) -> usize {
        fs::read_dir(&self.trash).unwrap().count()
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

// ----------------------------------------------------------------------- edit

#[test]
fn edit_needs_exactly_one_match() {
    let b = Place::new();
    b.s.file("a.txt", "one\ntwo\ntwo\n");
    let out = b.run(&["edit", "a.txt", "--old", "one", "--new", "1"]).ok();
    assert!(out.stdout.starts_with("Edited a.txt (1 replacement, hash "));
    assert!(out.stdout.contains("-one\n+1\n"), "{out:?}");
    assert!(!out.stdout.contains("syntax"), "{out:?}");

    let error = b.fails(
        &["edit", "a.txt", "--old", "two", "--new", "2"],
        "",
        "ambiguous_match",
    );
    assert!(error.contains("2 times") && error.contains("lines 2, 3"));
    b.fails(
        &["edit", "a.txt", "--old", "six", "--new", "6"],
        "",
        "no_match",
    );
    assert_eq!(b.s.read("a.txt"), "1\ntwo\ntwo\n");

    b.run(&["edit", "a.txt", "--old", "two", "--new", "2", "--all"])
        .ok();
    assert_eq!(b.s.read("a.txt"), "1\n2\n2\n");
}

#[test]
fn several_edits_apply_together_or_not_at_all() {
    let b = Place::new();
    b.s.file("a.txt", "one\ntwo\n");
    let bad = r#"[{"old": "one", "new": "1"}, {"old": "six", "new": "6"}]"#;
    let error = b.fails(&["edit", "a.txt", "--stdin-json"], bad, "no_match");
    assert!(error.contains("edit 2: "), "{error}");
    assert_eq!(b.s.read("a.txt"), "one\ntwo\n");
    // The second edit works on the result of the first.
    let good = r#"[{"old": "one", "new": "three"}, {"old": "three\ntwo", "new": "x"}]"#;
    b.round_trip(&["edit", "a.txt", "--stdin-json"], good);
}

#[test]
fn edit_keeps_line_endings_mark_and_permissions() {
    let b = Place::new();
    let path = b.s.file("a.sh", "\u{feff}one\r\ntwo\r\n");
    chmod(&path, 0o755);
    b.run(&["edit", "a.sh", "--old", "one\ntwo", "--new", "1\n2\n3"])
        .ok();
    assert_eq!(b.s.read("a.sh"), "\u{feff}1\r\n2\r\n3\r\n");
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn edit_explains_invisible_differences() {
    let b = Place::new();
    b.s.file("a.txt", "x\n\tcall(\u{a0}“a”)\n");
    let error = b.fails(
        &["edit", "a.txt", "--old", "    call( \"a\")", "--new", "y"],
        "",
        "no_match",
    );
    for part in ["Line 2", "tabs", "curly", "U+00A0"] {
        assert!(error.contains(part), "{part}: {error}");
    }
}

#[test]
fn a_stale_hash_is_refused() {
    let b = Place::new();
    let hash = |out: Outcome| out.json()["files"][0]["hash"].as_str().unwrap().to_owned();
    let first = hash(b.run_with(&["--json", "write", "a.txt"], "one\n").ok());
    let edit = |old: &str, new: &str, hash: &str| {
        b.run(&[
            "--json",
            "edit",
            "a.txt",
            "--old",
            old,
            "--new",
            new,
            "--expect-hash",
            hash,
        ])
    };
    let second = hash(edit("one", "two", &first).ok());
    let stale = edit("two", "three", &first);
    assert_eq!(stale.json()["error"]["code"], "stale_file");
    edit("two", "three", &second).ok();
    b.fails(
        &["write", "a.txt", "--overwrite", "--expect-hash", &first],
        "x",
        "stale_file",
    );
    assert_eq!(b.s.read("a.txt"), "three\n");
}

#[test]
fn edit_follows_links_and_refuses_what_is_not_text() {
    let b = Place::new();
    b.s.file("real.txt", "one\n");
    symlink("real.txt", b.s.work.join("link")).unwrap();
    b.round_trip(&["edit", "link", "--old", "one", "--new", "two"], "");
    b.run(&["edit", "link", "--old", "one", "--new", "two"])
        .ok();
    assert_eq!(b.s.read("real.txt"), "two\n");
    assert!(b.s.work.join("link").is_symlink());

    fs::write(b.s.work.join("bin"), [0, 1, 2]).unwrap();
    b.fails(&["edit", "bin", "--old", "a", "--new", "b"], "", "not_text");
    b.fails(&["edit", ".", "--old", "a", "--new", "b"], "", "wrong_kind");
    b.fails(&["edit", "no", "--old", "a", "--new", "b"], "", "not_found");
    b.fails(
        &["edit", "real.txt", "--old", "", "--new", "b"],
        "",
        "invalid_input",
    );
    b.fails(
        &["edit", "real.txt", "--old", "a", "--new", "a"],
        "",
        "invalid_input",
    );
}

// ---------------------------------------------------------------------- write

#[test]
fn write_replaces_only_when_told() {
    let b = Place::new();
    b.round_trip(&["write", "new.txt"], "hello\n");
    b.run_with(&["write", "a.txt"], "one\n").ok();
    let error = b.fails(&["write", "a.txt"], "two\n", "already_exists");
    assert!(error.contains("--overwrite"));
    b.round_trip(&["write", "a.txt", "--overwrite"], "two\n");
    let same = b.run_with(&["write", "a.txt", "--overwrite"], "one\n").ok();
    assert!(same.stdout.contains("already has exactly this content"));
    assert!(!same.stdout.contains("Undo"));
}

#[test]
fn write_creates_parents_only_when_told() {
    let b = Place::new();
    b.fails(&["write", "x/y/a.txt"], "a", "not_found");
    b.round_trip(&["write", "x/y/a.txt", "--parents"], "a");
    assert!(!b.s.work.join("x").exists());
    b.s.file("f", "");
    let under_a_file = b.run_with(&["write", "f/a.txt", "--parents"], "a");
    assert_eq!(under_a_file.code, 3, "{under_a_file:?}");
    assert_eq!(b.s.read("f"), "");
}

#[test]
fn fennios_own_history_cannot_be_changed() {
    let b = Place::new();
    b.run_with(&["write", "a"], "a").ok();
    let db = b.s.data.join("index.db");
    let db = db.to_str().unwrap();
    b.fails(&["write", db, "--overwrite"], "x", "protected_path");
    b.fails(&["mv", db, "here"], "", "protected_path");
    b.fails(&["rm", "--dry-run", db], "", "protected_path");
}

// -------------------------------------------------------------------- replace

#[test]
fn replace_previews_first() {
    let b = Place::new();
    b.s.file("a.txt", "cat cat\n");
    b.s.file("sub/b.txt", "cat\r\n");
    b.s.file(".git/config", "cat\n");
    b.s.file("ignored.log", "cat\n");
    b.s.file(".gitignore", "*.log\n");
    fs::write(b.s.work.join("bin"), b"cat\0").unwrap();

    let preview = b.run(&["replace", "cat", "dog"]).ok().stdout;
    assert!(
        preview.contains("Would edit a.txt (2 replacements"),
        "{preview}"
    );
    assert!(preview.contains("3 replacements in 2 files"), "{preview}");
    assert!(preview.contains("--apply"), "{preview}");
    assert_eq!(b.s.read("a.txt"), "cat cat\n");

    b.round_trip(&["replace", "cat", "dog", "--apply"], "");
    b.run(&["replace", "cat", "dog", "--apply"]).ok();
    assert_eq!(b.s.read("a.txt"), "dog dog\n");
    assert_eq!(b.s.read("sub/b.txt"), "dog\r\n");
    for untouched in [".git/config", "ignored.log"] {
        assert_eq!(b.s.read(untouched), "cat\n");
    }
    b.run(&[
        "replace",
        "cat",
        "dog",
        "--apply",
        "--no-ignore",
        "--hidden",
    ])
    .ok();
    assert_eq!(b.s.read("ignored.log"), "dog\n");
    assert_eq!(b.s.read(".git/config"), "cat\n", "never inside .git");
}

#[test]
fn only_a_replace_without_matches_exits_with_1() {
    let b = Place::new();
    b.s.file("a.txt", "cat\n");
    let none = b.run(&["replace", "bird", "dog", "--apply"]);
    assert_eq!((none.code, none.stdout.trim()), (1, "No matches."));
    b.run(&["mkdir", "d"]).ok();
    let again = b.run(&["mkdir", "-p", "d"]).ok();
    assert!(again.stdout.contains("already exists"), "{again:?}");
    b.run(&["mkdir", "-p", "d", "--dry-run"]).ok();
    b.fails(&["mkdir", "d"], "", "already_exists");
}

#[test]
fn replace_reports_matching_files_in_other_encodings() {
    let b = Place::new();
    let raw = |name: &str, bytes: &[u8]| fs::write(b.s.work.join(name), bytes).unwrap();
    let utf16 = |text: &str| -> Vec<u8> {
        let units = std::iter::once(0xfeff).chain(text.encode_utf16());
        units.flat_map(u16::to_le_bytes).collect()
    };
    b.s.file("a.txt", "foo\n");
    raw("latin1.txt", b"caf\xe9 foo\n");
    raw("other.txt", b"caf\xe9\n");
    raw("utf16.txt", &utf16("foo\n"));
    raw("binary", b"\xe9 foo\0");
    // The NUL byte comes after the part that is checked first.
    let mut late = b"\xe9 foo ".repeat(2000);
    late.push(0);
    raw("late", &late);

    let note = "Skipped 2 files whose text is not UTF-8: latin1.txt, utf16.txt";
    for args in [
        &["replace", "foo", "bar"][..],
        &["replace", "^foo|\\bfoo", "bar", "--regex"],
        &["replace", "foo", "bar", "--apply"],
        // Nothing else matches any more.
        &["replace", "foo", "bar"],
    ] {
        let out = b.run(args);
        assert!(out.stdout.contains(note), "{args:?}: {out:?}");
        for silent in ["other.txt", "binary", "late"] {
            assert!(!out.stdout.contains(silent), "{args:?}: {out:?}");
        }
    }
    let none = b.run(&["--json", "replace", "foo", "bar"]);
    assert_eq!(none.code, 1);
    let notes = &none.json()["notes"];
    assert_eq!(notes, &serde_json::json!(["No matches.", note]));

    // Which bytes stand for `é` depends on the encoding, so all are reported.
    let accent = b.run(&["replace", "é", "e"]).stdout;
    assert!(accent.contains("latin1.txt, other.txt"), "{accent}");
    b.fails(&["replace", "foo", "bar", "latin1.txt"], "", "not_text");
}

/// Enough files to be searched by several threads.
#[test]
fn replace_in_many_files_keeps_order_and_explains_what_it_skips() {
    let b = Place::new();
    let mut expected = Vec::new();
    for n in 0..150 {
        let name = format!("d{}/f{n:03}.txt", n % 3);
        let hit = n % 10 == 0;
        b.s.file(&name, if hit { "cat\n" } else { "bird\n" });
        if hit {
            expected.push(name);
        }
    }
    // Sorted by folder first, unlike `d0.txt` and `d0/f000.txt` as plain text.
    b.s.file("d0.txt", "cat\n");
    expected.push("d0.txt".to_owned());
    // The match starts the line only when the byte order mark does not count.
    b.s.file("marked.txt", "\u{feff}cat\n");
    expected.push("marked.txt".to_owned());
    expected.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    fs::write(b.s.work.join("binary"), b"cat\0").unwrap();
    fs::write(b.s.work.join("latin1.txt"), b"caf\xe9\ncat\n").unwrap();
    let locked = b.s.file("locked.txt", "cat\n");
    chmod(&locked, 0o000);

    let args = ["--json", "replace", "^cat", "dog", "--regex", "--apply"];
    let out = b.run(&args).ok().json();
    let names: Vec<&str> = out["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(names, expected);
    let notes = out["notes"].to_string();
    for note in [
        "over 50 MB: locked.txt\"",
        "Skipped 1 file whose text is not UTF-8: latin1.txt\"",
    ] {
        assert!(notes.contains(note), "{notes}");
    }
    assert!(!notes.contains("binary"), "{notes}");
    for name in &expected {
        assert!(b.s.read(name).ends_with("dog\n"), "{name}");
    }
    assert_eq!(b.s.read("marked.txt"), "\u{feff}dog\n");
    assert_eq!(b.s.read("d1/f001.txt"), "bird\n");
    chmod(&locked, 0o644);
    assert_eq!(b.s.read("locked.txt"), "cat\n");
}

/// Only the listed files are described, but all of them are changed.
#[test]
fn replace_changes_more_files_than_it_lists() {
    let b = Place::new();
    for n in 0..230 {
        b.s.file(&format!("f{n:03}.rs"), "fn cat() {}\n");
    }
    let before = b.everything();
    let out = b
        .run(&["--json", "replace", "cat()", "dog(", "--apply"])
        .ok()
        .json();
    assert_eq!(out["truncation"]["total"], 230);
    let files = out["files"].as_array().unwrap();
    assert_eq!(files.len(), 200);
    for file in files {
        assert_eq!(file["syntax"]["status"], "new_errors", "{file}");
        assert_eq!(file["replacements"], 1, "{file}");
    }
    assert!(files[0]["diff"].as_str().unwrap().contains("+fn dog( {}"));
    assert!(out["notes"].to_string().contains("230 replacements"));
    for n in 0..230 {
        assert_eq!(b.s.read(&format!("f{n:03}.rs")), "fn dog( {}\n");
    }
    b.run(&["undo"]).ok();
    assert_eq!(b.everything(), before);
}

#[test]
fn replace_understands_groups_globs_and_plain_text() {
    let b = Place::new();
    b.s.file("a.rs", "get(1) $x\r\nGET(2)\r\n");
    b.s.file("b.txt", "get(1)\n");
    b.run(&[
        "replace",
        r"get\((?<n>\d)\)$",
        "f(${n}, $1)\ng",
        "--regex",
        "-i",
        "-g",
        "*.rs",
        "--apply",
    ])
    .ok();
    assert_eq!(b.s.read("a.rs"), "get(1) $x\r\nf(2, 2)\r\ng\r\n");
    assert_eq!(b.s.read("b.txt"), "get(1)\n");
    b.run(&["replace", "$x\nf", "$1\n.", "a.rs", "--apply"])
        .ok();
    assert_eq!(b.s.read("a.rs"), "get(1) $1\r\n.(2, 2)\r\ng\r\n");

    let error = b.fails(&["replace", "(a)", "$1b", "--regex"], "", "invalid_input");
    assert!(error.contains("1b"), "{error}");
    b.fails(&["replace", "(", "x", "--regex"], "", "invalid_input");
    b.fails(&["replace", "", "x"], "", "invalid_input");
    let none = b.run(&["replace", "get", "x", "-g", "!b.txt", "-g", "!*.rs"]);
    assert_eq!(none.code, 1);
}

#[test]
fn replace_changes_all_files_or_none() {
    let b = Place::new();
    b.s.file("a.txt", "cat\n");
    let locked = b.s.file("z/b.txt", "cat\n");
    chmod(locked.parent().unwrap(), 0o555);
    let before = b.everything();
    b.fails(
        &["replace", "cat", "dog", "--apply"],
        "",
        "permission_denied",
    );
    assert_eq!(b.everything(), before);
    assert_eq!(
        b.run(&["history"]).ok().stdout,
        "No changes are recorded.\n"
    );
    chmod(locked.parent().unwrap(), 0o755);
}

// --------------------------------------------------------------- mkdir, cp, mv

#[test]
fn mkdir_round_trips() {
    let b = Place::new();
    b.round_trip(&["mkdir", "a"], "");
    b.fails(&["mkdir", "x/y"], "", "not_found");
    let out = b.round_trip(&["mkdir", "-p", "x/y/z"], "");
    assert!(out.stdout.contains("Created x/y/z\n"));
    assert_eq!(b.trashed(), 0, "empty folders do not need the Trash");
    b.run(&["mkdir", "-p", "x/y"]).ok();
    b.s.file("x/y/mine.txt", "keep");
    let error = b.fails(&["undo"], "", "stale_file");
    assert!(error.contains("x/y holds new files"), "{error}");
    assert_eq!(b.s.read("x/y/mine.txt"), "keep");
    b.run(&["undo", "--force"]).ok();
    assert!(!b.s.work.join("x").exists());
    assert_eq!(b.trashed(), 1, "but new files do");
}

fn folder(b: &Place, name: &str) {
    b.s.file(&format!("{name}/one.txt"), "1");
    let tool = b.s.file(&format!("{name}/sub/tool"), "2");
    chmod(&tool, 0o755);
    symlink("one.txt", b.s.work.join(name).join("link")).unwrap();
    fs::create_dir(b.s.work.join(name).join("empty")).unwrap();
}

#[test]
fn cp_round_trips_files_and_folders() {
    let b = Place::new();
    b.s.file("a.txt", "a");
    folder(&b, "dir");
    let out = b.round_trip(&["cp", "a.txt", "b.txt"], "");
    assert!(out.stdout.contains("Copied a.txt to b.txt"), "{out:?}");
    let out = b.round_trip(&["cp", "-r", "dir", "copy"], "");
    assert!(out.stdout.contains("copy holds 5 items"));

    b.s.file("old.txt", "old");
    let error = b.fails(&["cp", "a.txt", "old.txt"], "", "already_exists");
    assert!(error.contains("--overwrite"));
    let trashed = b.trashed();
    b.round_trip(&["cp", "a.txt", "old.txt", "--overwrite"], "");
    assert_eq!(b.trashed(), trashed, "small files are in the history");
    folder(&b, "other");
    b.s.file("other/extra", "x");
    b.round_trip(&["cp", "dir", "other", "--overwrite"], "");
}

#[test]
fn cp_copies_what_a_named_link_points_to() {
    let b = Place::new();
    b.s.file("a.txt", "a");
    symlink("a.txt", b.s.work.join("link")).unwrap();
    b.run(&["cp", "link", "b.txt"]).ok();
    assert!(!b.s.work.join("b.txt").is_symlink());
    // A link at the destination is replaced, not written through.
    b.s.file("c.txt", "c");
    b.round_trip(&["cp", "c.txt", "link", "--overwrite"], "");
    b.run(&["cp", "c.txt", "link", "--overwrite"]).ok();
    assert_eq!(b.s.read("a.txt"), "a");
    assert!(!b.s.work.join("link").is_symlink());
}

#[test]
fn mv_round_trips_files_folders_and_links() {
    let b = Place::new();
    b.s.file("a.txt", "a");
    b.s.file("old.txt", "old");
    folder(&b, "dir");
    folder(&b, "other");
    symlink("gone", b.s.work.join("broken")).unwrap();
    b.round_trip(&["mv", "a.txt", "b.txt"], "");
    b.round_trip(&["mv", "dir", "moved"], "");
    b.round_trip(&["mv", "broken", "other/broken"], "");
    b.round_trip(&["mv", "a.txt", "old.txt", "--overwrite"], "");
    b.round_trip(&["mv", "dir", "other", "--overwrite"], "");
    b.round_trip(&["mv", "a.txt", "A.TXT"], "");
}

#[test]
fn moving_back_keeps_later_work_in_a_folder() {
    let b = Place::new();
    folder(&b, "dir");
    b.run(&["mv", "dir", "moved"]).ok();
    b.s.file("moved/new.txt", "new");
    b.run(&["undo"]).ok();
    assert_eq!(b.s.read("dir/new.txt"), "new");
}

#[test]
fn a_folder_cannot_go_inside_itself() {
    let b = Place::new();
    folder(&b, "dir");
    b.s.file("a.txt", "a");
    let before = b.everything();
    for command in ["cp", "mv"] {
        b.fails(&[command, "dir", "dir/sub/x"], "", "invalid_input");
        b.fails(&[command, "dir", "dir", "--overwrite"], "", "invalid_input");
        b.fails(
            &[command, "dir/sub", "dir", "--overwrite"],
            "",
            "invalid_input",
        );
        b.fails(&[command, "a.txt", "dir", "--overwrite"], "", "wrong_kind");
        b.fails(&[command, "a.txt", "no/b.txt"], "", "not_found");
        let error = b.fails(&[command, "a.txt", "dir"], "", "already_exists");
        assert!(error.contains("dir/a.txt"), "{error}");
    }
    assert_eq!(b.everything(), before);
}

#[test]
fn protected_folders_are_refused_in_previews() {
    let b = Place::new();
    b.s.file("repo/.git/config", "x");
    b.s.file("a", "a");
    let home = b.s.home.join("Documents");
    fs::create_dir(&home).unwrap();
    let home = home.to_str().unwrap();
    let work = b.s.work.to_str().unwrap();
    for path in ["/", "/usr", home, work, "repo/.git", "repo/.git/config"] {
        b.fails(&["rm", "--dry-run", path], "", "protected_path");
    }
    for path in [home, "repo/.git", "repo/.git/config"] {
        b.fails(&["mv", "--dry-run", path, "x"], "", "protected_path");
    }
    for command in ["cp", "mv"] {
        let args = [command, "--dry-run", "--overwrite", "a", "repo/.git/config"];
        b.fails(&args, "", "protected_path");
    }
}

// ------------------------------------------------------------------------- rm

#[test]
fn rm_round_trips_and_counts() {
    let b = Place::new();
    b.s.file("a.txt", "a");
    folder(&b, "dir");
    let out = b.round_trip(&["rm", "-rf", "a.txt", "dir", "dir/sub", "a.txt"], "");
    assert!(
        out.stdout.contains("7 files and folders in total"),
        "{out:?}"
    );
    let error = b.fails(
        &["rm", "a.txt", "dir", "--max-items", "6"],
        "",
        "too_many_items",
    );
    assert!(error.contains("--max-items 7"), "{error}");
    b.fails(&["rm", "a.txt", "nothing"], "", "not_found");
    assert!(b.s.work.join("a.txt").exists());
}

#[test]
fn rm_removes_the_link_and_not_its_target() {
    let b = Place::new();
    folder(&b, "dir");
    symlink("dir", b.s.work.join("link")).unwrap();
    b.round_trip(&["rm", "link"], "");
    b.run(&["rm", "link"]).ok();
    assert_eq!(b.s.read("dir/one.txt"), "1");
    assert!(fs::symlink_metadata(b.s.work.join("link")).is_err());
}

#[test]
fn rm_can_be_undone_while_the_trash_has_it() {
    let b = Place::new();
    // The same name twice, so that the wrong one could be restored.
    folder(&b, "build");
    b.run(&["rm", "build"]).ok();
    let first = b.newest();
    b.s.file("build/second", "2");
    b.run(&["rm", "build"]).ok();
    b.run(&["undo", &first]).ok();
    assert_eq!(b.s.read("build/one.txt"), "1");

    b.s.file("a.txt", "a");
    b.run(&["rm", "a.txt"]).ok();
    fs::remove_file(b.trash.join("a.txt")).unwrap();
    let out = b.run(&["undo"]).ok();
    assert!(out.stdout.contains("restored from the history"), "{out:?}");
    assert_eq!(b.s.read("a.txt"), "a");

    b.run(&["rm", "build"]).ok();
    for entry in fs::read_dir(&b.trash).unwrap() {
        fs::remove_dir_all(entry.unwrap().path()).unwrap();
    }
    let error = b.fails(&["undo"], "", "not_found");
    assert!(error.contains("no longer in the Trash"), "{error}");
}

// ----------------------------------------------------------- history and undo

#[test]
fn undo_protects_later_changes() {
    let b = Place::new();
    b.s.file("a.txt", "one\n");
    b.run(&["edit", "a.txt", "--old", "one", "--new", "two"])
        .ok();
    b.s.file("a.txt", "mine\n");
    let error = b.fails(&["undo"], "", "stale_file");
    assert!(error.contains("a.txt changed") && error.contains("--force"));
    assert_eq!(b.s.read("a.txt"), "mine\n");
    b.run(&["undo", "--force"]).ok();
    assert_eq!(b.s.read("a.txt"), "one\n");
    // Even forced, nothing is lost.
    b.run(&["undo", &b.newest()]).ok();
    assert_eq!(b.s.read("a.txt"), "mine\n");
}

#[test]
fn undo_protects_later_work_in_a_copied_folder() {
    let b = Place::new();
    folder(&b, "dir");
    b.run(&["cp", "dir", "copy"]).ok();
    b.s.file("copy/new.txt", "new");
    b.s.file("copy/one.txt", "changed");
    fs::remove_file(b.s.work.join("copy/sub/tool")).unwrap();
    let error = b.fails(&["undo"], "", "stale_file");
    for part in ["new.txt is new", "one.txt changed", "tool is gone"] {
        assert!(error.contains(part), "{part}: {error}");
    }
    b.run(&["undo", "--force"]).ok();
    assert!(!b.s.work.join("copy").exists());
    assert_eq!(b.trashed(), 1);
}

#[test]
fn undo_goes_back_one_change_at_a_time() {
    let b = Place::new();
    b.run_with(&["write", "a"], "1").ok();
    b.run_with(&["write", "a", "--overwrite"], "2").ok();
    b.run(&["mv", "a", "b"]).ok();
    b.run(&["undo"]).ok();
    b.run(&["undo"]).ok();
    assert_eq!(b.s.read("a"), "1");
    let again = b.fails(&["undo", "2"], "", "invalid_input");
    assert!(again.contains("already undone"), "{again}");
    b.run(&["undo"]).ok();
    assert!(b.everything().is_empty());
    b.fails(&["undo"], "", "not_found");
    b.fails(&["undo", "99"], "", "not_found");

    let history = b.run(&["history"]).ok().stdout;
    assert_eq!(history.lines().count(), 6);
    assert!(history.lines().next().unwrap().contains("undo 1: write a"));
    assert!(history.contains("mv a to b (undone by 4)"), "{history}");
    let page = b.run(&["history", "--limit", "2"]).ok().stdout;
    assert!(page.contains("[2 of 6 shown. Next: fennio history --offset 2 --limit 2]"));
}

#[test]
fn undo_puts_back_a_folder_that_is_gone() {
    let b = Place::new();
    b.s.file("d/a.txt", "a");
    b.run(&["rm", "d/a.txt"]).ok();
    fs::remove_dir(b.s.work.join("d")).unwrap();
    let error = b.fails(&["undo"], "", "stale_file");
    assert!(error.contains("d is gone"), "{error}");
    b.run(&["undo", "--force"]).ok();
    assert_eq!(b.s.read("d/a.txt"), "a");
}

#[test]
fn undo_does_not_follow_a_new_link() {
    let b = Place::new();
    b.s.file("d/a.txt", "one\n");
    b.s.file("other/a.txt", "two\n");
    b.run(&["edit", "d/a.txt", "--old", "one", "--new", "two"])
        .ok();
    fs::rename(b.s.work.join("d"), b.s.work.join("e")).unwrap();
    symlink("other", b.s.work.join("d")).unwrap();
    for force in [&["undo"][..], &["undo", "--force"]] {
        let error = b.fails(force, "", "stale_file");
        assert!(error.contains("through a link"), "{error}");
    }
    assert_eq!(b.s.read("other/a.txt"), "two\n");
}

#[test]
fn history_clear_needs_confirmation() {
    let b = Place::new();
    b.run_with(&["write", "a"], "1").ok();
    b.fails(&["history", "clear"], "", "invalid_input");
    let out = b.run(&["history", "clear", "--yes"]).ok();
    assert!(
        out.stdout
            .starts_with("Deleted 1 change, 0 checkpoints and 0 jobs")
    );
    assert_eq!(
        b.run(&["history"]).ok().stdout,
        "No changes are recorded.\n"
    );
}

#[test]
fn a_file_too_large_for_the_history_goes_through_the_trash() {
    let b = Place::new();
    let big = b.s.work.join("big");
    fs::File::create(&big)
        .unwrap()
        .set_len(51 * 1024 * 1024)
        .unwrap();
    b.s.file("small", "s");
    let size = || fs::metadata(&big).unwrap().len();
    for args in [
        &["cp", "small", "big", "--overwrite"][..],
        &["mv", "small", "big", "--overwrite"],
        &["write", "big", "--overwrite"],
    ] {
        let out = b.run_with(args, "text").ok();
        assert!(out.stdout.contains("over 50 MB"), "{out:?}");
        assert!(size() < 10);
        b.run(&["undo"]).ok();
        assert_eq!(size(), 51 * 1024 * 1024, "{args:?}");
        assert_eq!(b.s.read("small"), "s");
    }
}

#[test]
fn agents_working_at_the_same_time_do_not_lose_edits() {
    let b = Place::new();
    let lines: String = (0..12).map(|i| format!("line{i:02}\n")).collect();
    b.s.file("a.txt", &lines);
    std::thread::scope(|scope| {
        for i in 0..12 {
            let b = &b;
            scope.spawn(move || {
                let (old, new) = (format!("line{i:02}"), format!("done{i:02}"));
                b.run(&["edit", "a.txt", "--old", &old, "--new", &new]).ok();
            });
        }
    });
    assert_eq!(b.s.read("a.txt"), lines.replace("line", "done"));
}

/// Uses the real Trash. Run it by hand:
/// `cargo test -p fennio --test change_commands -- --ignored`
#[test]
#[ignore = "sends one small file to the real Trash and takes it back"]
fn the_real_trash_gives_a_file_back() {
    let s = Sandbox::new();
    let name = format!("fennio-test-{}.txt", std::process::id());
    let path = s.file(&name, "throwaway");
    let run = |args: &[&str]| {
        let output = s
            .command()
            .env("HOME", std::env::var_os("HOME").unwrap())
            .env_remove("FENNIO_TRASH_DIR")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let out = run(&["rm", &name]);
    assert!(!out.contains("not known"), "{out}");
    assert!(!path.exists());
    let out = run(&["undo"]);
    assert!(!out.contains("from the history"), "{out}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "throwaway");
}
