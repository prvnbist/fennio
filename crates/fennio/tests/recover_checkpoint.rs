mod common;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
};

use common::{Outcome, Sandbox};
use serde_json::Value;

/// Runs a real shell, as an agent would, outside fennio's control.
fn shell(s: &Sandbox, script: &str) {
    let status = Command::new("sh")
        .args(["-ec", script])
        .current_dir(&s.work)
        .status()
        .unwrap();
    assert!(status.success(), "{script}");
}

fn create(s: &Sandbox) -> String {
    create_with(s, &[])
}

fn create_with(s: &Sandbox, args: &[&str]) -> String {
    let args = [&["--json", "checkpoint", "create"], args].concat();
    s.run(&args).ok().json()["id"].to_string()
}

fn restore(s: &Sandbox, id: &str) -> Value {
    s.run(&["--json", "checkpoint", "restore", id, "--apply"])
        .ok()
        .json()
}

/// Differences as `status path`.
fn diff(s: &Sandbox, id: &str) -> Vec<String> {
    changes(&s.run(&["--json", "checkpoint", "diff", id]).ok())
}

fn changes(outcome: &Outcome) -> Vec<String> {
    outcome.json()["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| format!("{} {}", c["status"], c["path"]).replace('"', ""))
        .collect()
}

/// Everything in a folder: kind, permissions and contents.
fn state(folder: &Path) -> BTreeMap<String, String> {
    fn visit(root: &Path, folder: &Path, all: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let mode = meta.permissions().mode() & 0o777;
            let what = if meta.is_dir() {
                visit(root, &path, all);
                format!("dir {mode:o}")
            } else if meta.is_symlink() {
                format!("link {}", fs::read_link(&path).unwrap().display())
            } else {
                format!("file {mode:o} {}", fs::read_to_string(&path).unwrap())
            };
            all.insert(name, what);
        }
    }
    let mut all = BTreeMap::new();
    visit(folder, folder, &mut all);
    all
}

/// Enough entries to be copied by several threads.
#[test]
fn a_large_folder_comes_back_exactly() {
    let s = Sandbox::new();
    for n in 0..200 {
        s.file(&format!("d{}/f{n}.txt", n % 7), &format!("text {n}\n"));
    }
    shell(
        &s,
        "mkdir empty; ln -s d1/f1.txt link; ln -s ../d4 d3/folder; chmod 755 d2/f2.txt",
    );
    let before = state(&s.work);
    let id = create(&s);
    assert_eq!(diff(&s, &id), Vec::<String>::new());

    shell(
        &s,
        "rm -r d0 d5 empty link; for f in d1/*; do echo changed > $f; done; chmod 644 d2/f2.txt",
    );
    assert_ne!(state(&s.work), before);
    restore(&s, &id);
    assert_eq!(state(&s.work), before);
}

#[test]
fn a_restore_undoes_what_a_shell_did_and_can_be_undone() {
    let s = Sandbox::new();
    s.file("src/a.txt", "one\n");
    s.file("src/deep/b.txt", "two\n");
    s.file(".hidden", "secret\n");
    s.file("run.sh", "#!/bin/sh\n");
    shell(&s, "chmod 755 run.sh; mkdir empty; ln -s src/a.txt link");
    let before = state(&s.work);
    let id = create(&s);
    assert_eq!(diff(&s, &id), Vec::<String>::new());

    shell(
        &s,
        "echo changed > src/a.txt; rm -r src/deep empty; rm .hidden link
         ln -s /nowhere link; chmod 644 run.sh; mkdir -p new/sub; echo x > new/sub/c.txt",
    );
    let after = state(&s.work);
    let expected = [
        "deleted .hidden",
        "deleted empty",
        "modified link",
        "added new/sub/c.txt",
        "modified run.sh",
        "modified src/a.txt",
        "deleted src/deep/b.txt",
    ];
    assert_eq!(diff(&s, &id), expected);

    let preview = s.run(&["checkpoint", "restore", &id]).ok();
    assert!(
        preview
            .stdout
            .contains(&format!("fennio checkpoint restore {id} --apply")),
        "{preview:?}"
    );
    assert_eq!(state(&s.work), after, "a preview changes nothing");

    let restored = restore(&s, &id);
    assert_eq!(restored["restored"], true);
    assert_eq!(state(&s.work), before);
    assert_eq!(diff(&s, &id), Vec::<String>::new());

    restore(&s, &restored["safety_id"].to_string());
    assert_eq!(state(&s.work), after);
}

#[test]
fn ignored_files_are_left_alone() {
    let s = Sandbox::new();
    s.file(".gitignore", "*.log\nbuild/\n");
    s.file("a.txt", "a");
    s.file("old.log", "log");
    s.file("build/out.o", "object");
    let id = create(&s);

    // Without the rules, everything looks new. It still is not covered.
    shell(
        &s,
        "rm .gitignore; echo more >> old.log; echo b > new.log; echo o > build/new.o
         mkdir fresh; echo c > fresh/c.txt; echo d > fresh/d.log",
    );
    assert_eq!(
        diff(&s, &id),
        ["deleted .gitignore", "added fresh/c.txt"],
        "ignored files are not differences"
    );
    restore(&s, &id);
    let left = state(&s.work);
    for name in [
        "old.log",
        "new.log",
        "build/out.o",
        "build/new.o",
        "fresh/d.log",
    ] {
        assert!(left.contains_key(name), "{name} is gone");
    }
    assert!(!left.contains_key("fresh/c.txt"));
    assert_eq!(s.read("old.log"), "logmore\n");
    assert_eq!(diff(&s, &id), Vec::<String>::new());
}

#[test]
fn covered_files_stay_covered_when_they_become_ignored() {
    let s = Sandbox::new();
    s.file("data.txt", "good");
    s.file("gone.txt", "gone");
    let id = create(&s);
    shell(
        &s,
        "echo '*.txt' > .gitignore; printf bad > data.txt; rm gone.txt; echo n > other.txt",
    );
    assert_eq!(
        diff(&s, &id),
        ["added .gitignore", "modified data.txt", "deleted gone.txt"]
    );
    let safety = restore(&s, &id)["safety_id"].to_string();
    assert_eq!(s.read("data.txt"), "good");
    assert_eq!(s.read("gone.txt"), "gone");
    assert_eq!(s.read("other.txt"), "n\n", "it was ignored, so not covered");

    restore(&s, &safety);
    assert_eq!(s.read("data.txt"), "bad");
    assert!(!s.work.join("gone.txt").exists());
}

#[test]
fn all_includes_ignored_files() {
    let s = Sandbox::new();
    s.file(".gitignore", "*.log\n");
    s.file("a.log", "one");
    let id = create_with(&s, &["--all"]);
    shell(&s, "printf two > a.log; echo b > b.log");
    assert_eq!(diff(&s, &id), ["modified a.log", "added b.log"]);
    restore(&s, &id);
    assert_eq!(s.read("a.log"), "one");
    assert!(!s.work.join("b.log").exists());
}

#[test]
fn a_same_size_edit_with_the_same_time_is_noticed() {
    let s = Sandbox::new();
    s.file("a.txt", "aaaa");
    let id = create(&s);
    shell(
        &s,
        "touch -r a.txt keep; printf bbbb > a.txt; touch -r keep a.txt; rm keep",
    );
    assert_eq!(diff(&s, &id), ["modified a.txt"]);
    shell(&s, "printf aaaa > a.txt");
    assert_eq!(diff(&s, &id), Vec::<String>::new(), "same contents again");
}

#[test]
fn files_and_folders_can_swap() {
    let s = Sandbox::new();
    s.file("thing", "file");
    s.file("folder/inside.txt", "inside");
    let before = state(&s.work);
    let id = create(&s);
    shell(
        &s,
        "rm thing; mkdir -p thing/sub; echo x > thing/sub/x; rm -r folder; echo f > folder",
    );
    let after = state(&s.work);
    let safety = restore(&s, &id)["safety_id"].to_string();
    assert_eq!(state(&s.work), before);
    restore(&s, &safety);
    assert_eq!(state(&s.work), after);
}

#[test]
fn a_folder_with_uncovered_files_is_not_replaced() {
    let s = Sandbox::new();
    s.file(".gitignore", "*.log\n");
    s.file("thing", "file");
    s.file("a.txt", "a");
    let id = create(&s);
    shell(
        &s,
        "rm thing; mkdir thing; echo precious > thing/x.log; echo b > a.txt",
    );
    let refused = s.run(&["checkpoint", "restore", &id, "--apply"]);
    assert_eq!(refused.code, 3);
    assert!(refused.stderr.contains("thing/x.log"), "{refused:?}");
    assert_eq!(s.read("thing/x.log"), "precious\n");
    assert_eq!(s.read("a.txt"), "b\n", "nothing was started");

    s.run(&["checkpoint", "restore", &id, "a.txt", "--apply"])
        .ok();
    assert_eq!(s.read("a.txt"), "a");
}

#[test]
fn links_are_never_followed_out_of_the_folder() {
    let s = Sandbox::new();
    s.file("src/a.txt", "mine");
    let id = create(&s);
    let outside = s.home.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("a.txt"), "theirs").unwrap();
    fs::write(outside.join("extra.txt"), "theirs").unwrap();
    fs::remove_dir_all(s.work.join("src")).unwrap();
    symlink(&outside, s.work.join("src")).unwrap();

    assert_eq!(diff(&s, &id), ["modified src", "deleted src/a.txt"]);
    // Naming only the file must bring its folder back too.
    s.run(&["checkpoint", "restore", &id, "src/a.txt", "--apply"])
        .ok();
    assert_eq!(s.read("src/a.txt"), "mine");
    assert!(fs::symlink_metadata(s.work.join("src")).unwrap().is_dir());
    assert_eq!(fs::read_to_string(outside.join("a.txt")).unwrap(), "theirs");
    assert!(outside.join("extra.txt").exists());
}

#[test]
fn only_the_named_paths_are_restored() {
    let s = Sandbox::new();
    for name in ["a/1.txt", "a/2.txt", "b/3.txt"] {
        s.file(name, "old");
    }
    let id = create(&s);
    shell(&s, "rm -r a; printf new > b/3.txt; echo x > b/4.txt");
    let args = ["--json", "checkpoint", "restore", &id, "a/1.txt", "--apply"];
    assert_eq!(changes(&s.run(&args).ok()), ["deleted a/1.txt"]);
    assert_eq!(s.read("a/1.txt"), "old");
    assert!(!s.work.join("a/2.txt").exists());
    assert_eq!(s.read("b/3.txt"), "new");
    assert!(s.work.join("b/4.txt").exists());

    let unknown = s.run(&["checkpoint", "restore", &id, "nope.txt"]);
    assert_eq!(unknown.code, 3);
    assert!(unknown.stderr.contains("does not cover nope.txt"));
}

#[test]
fn repositories_and_storage_are_never_included() {
    let mut s = Sandbox::new();
    s.data = s.work.join(".store");
    s.file("a.txt", "a");
    s.file(".git/HEAD", "ref");
    s.file("tree/.git", "gitdir: elsewhere");
    let id = create_with(&s, &["--all"]);
    assert_eq!(
        s.run(&["--json", "checkpoint", "list"]).ok().json()["checkpoints"][0]["files"],
        1
    );
    shell(
        &s,
        "echo new > .git/HEAD; echo x > .git/index; echo y > tree/.git; echo b > a.txt",
    );
    assert_eq!(diff(&s, &id), ["modified a.txt"]);
    restore(&s, &id);
    assert_eq!(s.read(".git/HEAD"), "new\n");
    assert_eq!(s.read(".git/index"), "x\n");
    assert_eq!(s.read("tree/.git"), "y\n");
    let inside = s.run(&["checkpoint", "create", ".store/logs"]);
    assert_eq!(inside.code, 3, "{inside:?}");
}

#[test]
fn a_deleted_folder_can_be_brought_back() {
    let s = Sandbox::new();
    s.file("project/a/b.txt", "text");
    let before = state(&s.work);
    let id = create_with(&s, &["project"]);
    shell(&s, "rm -r project");
    let safety = restore(&s, &id)["safety_id"].to_string();
    assert_eq!(state(&s.work), before);
    restore(&s, &safety);
    assert!(!s.work.join("project/a").exists());
}

#[test]
fn a_rename_that_only_changes_case_keeps_the_file() {
    let s = Sandbox::new();
    s.file("readme.md", "text");
    s.file("lib/x.rs", "x");
    let id = create(&s);
    shell(&s, "mv readme.md README.md; mv lib Lib");
    let safety = restore(&s, &id)["safety_id"].to_string();
    let names: Vec<_> = state(&s.work).into_keys().collect();
    assert_eq!(names, ["lib", "lib/x.rs", "readme.md"]);
    assert_eq!(s.read("readme.md"), "text");
    restore(&s, &safety);
    let names: Vec<_> = state(&s.work).into_keys().collect();
    assert_eq!(names, ["Lib", "Lib/x.rs", "README.md"]);
}

#[test]
fn read_only_folders_can_be_restored() {
    let s = Sandbox::new();
    s.file("locked/a.txt", "a");
    s.file("locked/b.txt", "b");
    shell(&s, "chmod 444 locked/a.txt; chmod 555 locked");
    let before = state(&s.work);
    let id = create(&s);
    shell(
        &s,
        "chmod 755 locked; rm -f locked/a.txt; echo c > locked/b.txt; echo n > locked/n; chmod 555 locked",
    );
    restore(&s, &id);
    assert_eq!(state(&s.work), before);
    // Lets the temporary folder be deleted.
    shell(&s, "chmod 755 locked");
}

#[test]
fn restored_files_look_new_to_build_tools() {
    let s = Sandbox::new();
    s.file("main.c", "old");
    shell(&s, "touch -t 200001010000 main.c");
    let id = create(&s);
    shell(&s, "printf new > main.c; touch built");
    let built = fs::metadata(s.work.join("built")).unwrap();
    s.run(&["checkpoint", "restore", &id, "main.c", "--apply"])
        .ok();
    let restored = fs::metadata(s.work.join("main.c")).unwrap();
    assert_eq!(s.read("main.c"), "old");
    assert!(restored.modified().unwrap() >= built.modified().unwrap());
}

#[test]
fn a_failed_snapshot_leaves_nothing_behind() {
    let s = Sandbox::new();
    s.file("a.txt", "a");
    let locked = s.file("locked.txt", "l");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let failed = s.run(&["--json", "checkpoint", "create"]);
    assert_eq!(failed.code, 3);
    assert_eq!(failed.json()["error"]["code"], "permission_denied");
    assert!(failed.stderr.contains("locked.txt"));
    assert_eq!(fs::read_dir(s.data.join("checkpoints")).unwrap().count(), 0);
}

#[test]
fn the_home_folder_is_refused() {
    let s = Sandbox::new();
    let home = s.home.to_str().unwrap();
    let refused = s.run(&["--json", "checkpoint", "create", home]);
    assert_eq!(refused.code, 3);
    assert_eq!(refused.json()["error"]["code"], "protected_path");
}

#[test]
fn many_files_are_listed_in_pages_and_restored_whole() {
    let s = Sandbox::new();
    for i in 0..300 {
        s.file(&format!("d{}/f{i:03}.txt", i % 7), &format!("text {i}"));
    }
    let before = state(&s.work);
    let id = create(&s);
    shell(&s, "for f in d*/*; do echo changed > $f; done");
    let page = s.run(&["checkpoint", "diff", &id]).ok();
    assert!(page.stdout.contains("[100 of 300 shown"), "{page:?}");
    assert!(page.stdout.contains("--offset 100"));
    let past = s.run(&["checkpoint", "diff", &id, "--offset", "300"]);
    assert_eq!(past.code, 2, "not the same as no differences");
    restore(&s, &id);
    assert_eq!(state(&s.work), before);
}

#[test]
fn the_list_shows_labels_and_size() {
    let s = Sandbox::new();
    assert!(
        s.run(&["checkpoint", "list"])
            .ok()
            .stdout
            .contains("no checkpoints")
    );
    s.file("a.txt", "12345");
    create_with(&s, &["--label", "before upgrade"]);
    create(&s);
    let list = s.run(&["checkpoint", "list"]).ok().stdout;
    assert_eq!(list.lines().count(), 2);
    assert!(list.contains("\"before upgrade\": 1 file, 5 B"), "{list}");
}

#[test]
fn a_snapshot_shares_storage_with_the_folder() {
    let s = Sandbox::new();
    s.file("a.txt", "text");
    let made = s.run(&["--json", "checkpoint", "create"]).ok().json();
    assert_eq!(made["bytes"], 4);
    assert_eq!(made["copied_bytes"], 0);
    let private = fs::metadata(s.data.join("checkpoints")).unwrap();
    assert_eq!(private.permissions().mode() & 0o777, 0o700);
}
