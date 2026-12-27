//! Reading never leaves the folders that a session may use.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use fennio_core::{
    Context, ErrorCode, Render,
    contract::{FindRequest, GrepRequest, InfoRequest, OutlineRequest, TreeRequest, ViewRequest},
    ops,
};

struct Fixture {
    _dir: tempfile::TempDir,
    ctx: Context,
    outside: PathBuf,
}

/// `root` is allowed. It has links that lead to `outside`, which is not.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (root, outside) = (base.join("root"), base.join("outside"));
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("sub/mine.rs"), "fn mine() {} // needle\n").unwrap();
    fs::write(outside.join("secret.rs"), "fn secret() {} // needle\n").unwrap();
    symlink(&outside, root.join("dir-link")).unwrap();
    symlink(outside.join("secret.rs"), root.join("file-link.rs")).unwrap();
    let ctx = Context::new(&root, &base.join("data"))
        .unwrap()
        .with_roots(std::slice::from_ref(&root))
        .unwrap();
    Fixture {
        _dir: dir,
        ctx,
        outside,
    }
}

#[test]
fn walking_does_not_follow_links_out() {
    let f = fixture();
    let find = ops::find::find(
        &f.ctx,
        &FindRequest {
            hidden: true,
            no_ignore: true,
            ..Default::default()
        },
    )
    .unwrap();
    let paths: Vec<_> = find.entries.iter().map(|e| e.path.as_path()).collect();
    assert_eq!(
        paths,
        ["dir-link", "file-link.rs", "sub", "sub/mine.rs"].map(Path::new)
    );
    let grep = ops::grep::grep(
        &f.ctx,
        &GrepRequest {
            pattern: "needle".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(grep.files.len(), 1);
    assert_eq!(grep.files[0].path, Path::new("sub/mine.rs"));
    let tree = ops::tree::tree(&f.ctx, &TreeRequest::default()).unwrap();
    assert!(!tree.render().contains("secret"));
}

#[test]
fn naming_something_outside_is_refused() {
    let f = fixture();
    let secret = f.outside.join("secret.rs");
    for path in [
        Path::new("dir-link"),
        Path::new("dir-link/secret.rs"),
        Path::new("file-link.rs"),
        Path::new("../outside/secret.rs"),
        Path::new("../outside/nothing"),
        &secret,
    ] {
        let some = Some(path.to_owned());
        let find = ops::find::find(
            &f.ctx,
            &FindRequest {
                path: some.clone(),
                ..Default::default()
            },
        );
        let grep = ops::grep::grep(
            &f.ctx,
            &GrepRequest {
                pattern: "needle".into(),
                path: some.clone(),
                ..Default::default()
            },
        );
        let tree = ops::tree::tree(
            &f.ctx,
            &TreeRequest {
                path: some,
                ..Default::default()
            },
        );
        let outline = ops::outline::outline(
            &f.ctx,
            &OutlineRequest {
                paths: vec![path.to_owned()],
            },
        );
        let codes = [
            find.unwrap_err().code,
            grep.unwrap_err().code,
            tree.unwrap_err().code,
            outline.unwrap_err().code,
        ];
        assert_eq!(codes, [ErrorCode::OutsideRoot; 4], "{path:?}");

        for suffix in ["", ":1", ":1-2", "#secret"] {
            let target = format!("{}{suffix}", path.display());
            let request = ViewRequest {
                targets: vec![target.clone()],
                ..Default::default()
            };
            let error = ops::view::view(&f.ctx, &request).unwrap_err();
            assert_eq!(error.code, ErrorCode::OutsideRoot, "{target}");
        }
    }
    let info = |path: &str| {
        let paths = vec![path.into()];
        ops::info::info(&f.ctx, &InfoRequest { paths })
    };
    assert_eq!(
        info("dir-link/secret.rs").unwrap_err().code,
        ErrorCode::OutsideRoot
    );
    // The link itself is inside, and nothing behind it is read.
    let link = info("file-link.rs").unwrap();
    assert_eq!(link.items[0].hash, None);
}
