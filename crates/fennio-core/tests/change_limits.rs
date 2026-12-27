//! Changes in the limited sessions that the MCP server uses. Nothing here may
//! reach the Trash, because these tests run inside this process.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use fennio_core::{
    Context, ErrorCode, Result,
    contract::*,
    ops::{apply, edit, files, replace, undo, write},
};

struct Session {
    _dir: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
    /// No limits.
    free: Context,
    /// Limited to `root`.
    limited: Context,
}

fn session() -> Session {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (root, outside) = (base.join("root"), base.join("outside"));
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    fs::write(outside.join("secret.txt"), "one\n").unwrap();
    symlink(&outside, root.join("out")).unwrap();
    symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
    let free = Context::new(&root, &base.join("data")).unwrap();
    let limited = free
        .clone()
        .with_roots(std::slice::from_ref(&root))
        .unwrap();
    Session {
        _dir: dir,
        root,
        outside,
        free,
        limited,
    }
}

fn edit_request(path: &str) -> EditRequest {
    EditRequest {
        path: path.into(),
        edits: vec![TextEdit {
            old: "one".into(),
            new: "two".into(),
            all: false,
        }],
        expect_hash: None,
        dry_run: false,
    }
}

fn write_request(path: impl Into<PathBuf>) -> WriteRequest {
    WriteRequest {
        path: path.into(),
        content: "text\n".into(),
        overwrite: true,
        parents: true,
        expect_hash: None,
        dry_run: false,
    }
}

fn steps(steps: Vec<Step>) -> ApplyRequest {
    ApplyRequest {
        steps,
        dry_run: false,
    }
}

fn code<T: std::fmt::Debug>(result: Result<T>) -> ErrorCode {
    result.unwrap_err().code
}

#[test]
fn nothing_outside_the_roots_can_be_changed() {
    let s = session();
    let ctx = &s.limited;
    for path in ["link.txt", "out/secret.txt", "../outside/secret.txt"] {
        assert_eq!(
            code(edit::edit(ctx, &edit_request(path))),
            ErrorCode::OutsideRoot,
            "{path}"
        );
        assert_eq!(
            code(write::write(ctx, &write_request(path))),
            ErrorCode::OutsideRoot,
            "{path}"
        );
    }
    let mkdir = MkdirRequest {
        path: "out/new".into(),
        parents: true,
        dry_run: false,
    };
    assert_eq!(code(files::mkdir(ctx, &mkdir)), ErrorCode::OutsideRoot);
    for (from, to) in [("a.txt", "out/a.txt"), ("out/secret.txt", "b.txt")] {
        let copy = CopyRequest {
            from: from.into(),
            to: to.into(),
            overwrite: false,
            dry_run: false,
        };
        assert_eq!(code(files::copy(ctx, &copy)), ErrorCode::OutsideRoot);
        let rename = MoveRequest {
            from: from.into(),
            to: to.into(),
            overwrite: false,
            dry_run: false,
        };
        assert_eq!(code(files::rename(ctx, &rename)), ErrorCode::OutsideRoot);
    }
    let remove = RemoveRequest {
        paths: vec!["out/secret.txt".into()],
        max_items: None,
        dry_run: true,
    };
    assert_eq!(code(files::remove(ctx, &remove)), ErrorCode::OutsideRoot);
    let all = |path: Option<&str>| ReplaceRequest {
        old: "one".into(),
        new: "two".into(),
        path: path.map(Into::into),
        apply: true,
        ..ReplaceRequest::default()
    };
    assert_eq!(
        code(replace::replace(ctx, &all(Some("out")))),
        ErrorCode::OutsideRoot
    );
    // Links inside the root are not followed either.
    replace::replace(ctx, &all(None)).unwrap();
    assert_eq!(fs::read(s.root.join("a.txt")).unwrap(), b"two\n");
    assert_eq!(fs::read(s.outside.join("secret.txt")).unwrap(), b"one\n");
    assert_eq!(fs::read_dir(&s.outside).unwrap().count(), 1);
}

#[test]
fn a_plan_cannot_use_its_own_links_to_get_out() {
    let s = session();
    let request = steps(vec![
        Step::Move {
            from: "out".into(),
            to: "sub/way-out".into(),
            overwrite: false,
        },
        Step::Write {
            path: "sub/way-out/new.txt".into(),
            content: "x".into(),
            overwrite: false,
            parents: false,
        },
    ]);
    assert_eq!(
        code(apply::apply(&s.limited, &request)),
        ErrorCode::OutsideRoot
    );
    assert!(s.root.join("out").is_symlink());
    assert_eq!(fs::read_dir(&s.outside).unwrap().count(), 1);
}

#[test]
fn history_outside_the_roots_is_hidden() {
    let s = session();
    write::write(&s.free, &write_request(s.outside.join("private.txt"))).unwrap();
    write::write(&s.limited, &write_request("mine.txt")).unwrap();
    let list = |ctx| undo::history(ctx, &HistoryRequest::default()).unwrap();
    assert_eq!(list(&s.free).changes.len(), 2);
    let visible = list(&s.limited).changes;
    assert_eq!(visible.len(), 1);
    assert!(visible[0].summary.contains("mine.txt"));

    let request = |id| UndoRequest {
        id,
        ..UndoRequest::default()
    };
    assert_eq!(
        code(undo::undo(&s.limited, &request(Some(1)))),
        ErrorCode::OutsideRoot
    );
    undo::undo(&s.limited, &request(None)).unwrap();
    assert!(!s.root.join("mine.txt").exists());
    assert!(s.outside.join("private.txt").exists());
}

#[test]
fn a_read_only_session_changes_nothing() {
    let s = session();
    write::write(&s.free, &write_request("b.txt")).unwrap();
    let ctx = &s.free.clone().with_read_only(true);
    let refused = [
        code(edit::edit(ctx, &edit_request("a.txt"))),
        code(write::write(ctx, &write_request("c.txt"))),
        code(replace::replace(
            ctx,
            &ReplaceRequest {
                old: "one".into(),
                apply: true,
                ..ReplaceRequest::default()
            },
        )),
        code(apply::apply(
            ctx,
            &steps(vec![Step::Mkdir {
                path: "d".into(),
                parents: false,
            }]),
        )),
        code(files::mkdir(
            ctx,
            &MkdirRequest {
                path: "d".into(),
                parents: false,
                dry_run: false,
            },
        )),
        code(files::copy(
            ctx,
            &CopyRequest {
                from: "a.txt".into(),
                to: "c.txt".into(),
                overwrite: false,
                dry_run: false,
            },
        )),
        code(files::rename(
            ctx,
            &MoveRequest {
                from: "a.txt".into(),
                to: "c.txt".into(),
                overwrite: false,
                dry_run: false,
            },
        )),
        code(files::remove(
            ctx,
            &RemoveRequest {
                paths: vec!["a.txt".into()],
                ..RemoveRequest::default()
            },
        )),
        code(undo::undo(ctx, &UndoRequest::default())),
        code(undo::clear(ctx, &ClearRequest { confirm: true })),
    ];
    assert_eq!(refused, [ErrorCode::ReadOnly; 10]);
    assert_eq!(fs::read(s.root.join("a.txt")).unwrap(), b"one\n");
    let mut preview = edit_request("a.txt");
    preview.dry_run = true;
    assert!(!edit::edit(ctx, &preview).unwrap().applied);
    assert_eq!(fs::read(s.root.join("a.txt")).unwrap(), b"one\n");
}

#[test]
fn long_responses_are_shortened() {
    let s = session();
    for i in 0..250 {
        let text = "one\n".repeat(40);
        fs::write(s.root.join(format!("sub/{i:03}.txt")), text).unwrap();
    }
    let request = ReplaceRequest {
        old: "one".into(),
        new: "x".repeat(50),
        path: Some(Path::new("sub").into()),
        ..ReplaceRequest::default()
    };
    let response = replace::replace(&s.free, &request).unwrap();
    let truncation = response.truncation.clone().unwrap();
    assert_eq!((truncation.shown, truncation.total), (200, Some(250)));
    assert!(response.notes.iter().any(|n| n.contains("250 files")));
    let text = fennio_core::Render::render(&response);
    assert!(text.len() < fennio_core::limits::MAX_OUTPUT_BYTES * 3 / 2);
}
