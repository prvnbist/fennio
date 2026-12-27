//! What the MCP server relies on: root folders and read-only sessions.

use std::{fs, path::PathBuf};

use fennio_core::{
    Context, ErrorCode,
    contract::{
        CheckpointCreateRequest, CheckpointDiffRequest, CheckpointListRequest,
        CheckpointRestoreRequest, JobListRequest, JobLogsRequest, JobStatus, JobStopRequest,
        RunRequest,
    },
    ops::{checkpoint, jobs, run},
};

struct Fixture {
    _dir: tempfile::TempDir,
    inside: PathBuf,
    outside: PathBuf,
    data: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let (inside, outside) = (base.join("inside"), base.join("outside"));
    for folder in [&inside, &outside] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("a.txt"), "a").unwrap();
    }
    Fixture {
        inside,
        outside,
        data: base.join("data"),
        _dir: dir,
    }
}

fn command(words: &[&str]) -> RunRequest {
    RunRequest {
        command: words.iter().map(|w| (*w).to_owned()).collect(),
        ..Default::default()
    }
}

#[test]
fn a_limited_session_cannot_reach_other_checkpoints_and_jobs() {
    let f = fixture();
    let free = Context::new(&f.outside, &f.data).unwrap();
    let id = checkpoint::create(&free, &CheckpointCreateRequest::default())
        .unwrap()
        .id;
    let job = run::run(&free, &command(&["echo", "secret"]))
        .unwrap()
        .job
        .id;

    let limited = Context::new(&f.inside, &f.data)
        .unwrap()
        .with_roots(std::slice::from_ref(&f.inside))
        .unwrap();
    let list = checkpoint::list(&limited, &CheckpointListRequest::default()).unwrap();
    assert!(list.checkpoints.is_empty());
    let request = JobListRequest {
        all: true,
        ..Default::default()
    };
    assert!(jobs::list(&limited, &request).unwrap().jobs.is_empty());

    let refused = [
        checkpoint::diff(
            &limited,
            &CheckpointDiffRequest {
                id,
                ..Default::default()
            },
        )
        .map(|_| ()),
        checkpoint::restore(
            &limited,
            &CheckpointRestoreRequest {
                id,
                apply: true,
                ..Default::default()
            },
        )
        .map(|_| ()),
        checkpoint::create(
            &limited,
            &CheckpointCreateRequest {
                path: Some(f.outside.clone()),
                ..Default::default()
            },
        )
        .map(|_| ()),
        jobs::logs(
            &limited,
            &JobLogsRequest {
                id: job,
                ..Default::default()
            },
        )
        .map(|_| ()),
        jobs::stop(&limited, &JobStopRequest { id: job }).map(|_| ()),
        run::run(
            &limited,
            &RunRequest {
                cwd: Some(f.outside.clone()),
                ..command(&["pwd"])
            },
        )
        .map(|_| ()),
    ];
    for result in refused {
        assert_eq!(result.unwrap_err().code, ErrorCode::OutsideRoot);
    }
}

#[test]
fn a_read_only_session_changes_nothing() {
    let f = fixture();
    let ctx = Context::new(&f.inside, &f.data).unwrap();
    let id = checkpoint::create(&ctx, &CheckpointCreateRequest::default())
        .unwrap()
        .id;
    fs::write(f.inside.join("a.txt"), "b").unwrap();
    let ctx = ctx.with_read_only(true);
    let mut request = CheckpointRestoreRequest {
        id,
        ..Default::default()
    };
    assert_eq!(
        checkpoint::restore(&ctx, &request).unwrap().changes.len(),
        1
    );
    request.apply = true;
    let results = [
        checkpoint::restore(&ctx, &request).map(|_| ()),
        checkpoint::create(&ctx, &CheckpointCreateRequest::default()).map(|_| ()),
        run::run(&ctx, &command(&["true"])).map(|_| ()),
        jobs::stop(&ctx, &JobStopRequest { id: 1 }).map(|_| ()),
    ];
    for result in results {
        assert_eq!(result.unwrap_err().code, ErrorCode::ReadOnly);
    }
    assert_eq!(fs::read(f.inside.join("a.txt")).unwrap(), b"b");
}

#[test]
fn a_job_whose_process_id_was_reused_is_lost() {
    let f = fixture();
    let ctx = Context::new(&f.inside, &f.data).unwrap();
    let store = ctx.store().unwrap();
    let job = store.add_job(&["server".into()], &f.inside).unwrap();
    // Always alive, always the leader of its group, and started long ago.
    store.set_job_pid(job.id, 1).unwrap();
    let list = jobs::list(&ctx, &JobListRequest::default()).unwrap();
    assert_eq!(list.jobs[0].status, JobStatus::Lost);
    let stopped = jobs::stop(&ctx, &JobStopRequest { id: job.id }).unwrap();
    assert!(!stopped.stopped);
}

/// Runs itself again as a small server, which exits while a command runs.
#[test]
fn a_command_is_stopped_when_its_server_exits() {
    const FOLDER: &str = "FENNIO_TEST_EXITING_SERVER";
    let folders = |base: PathBuf| (base.join("inside"), base.join("data"));
    if let Some(base) = std::env::var_os(FOLDER) {
        let (inside, data) = folders(base.into());
        let started = inside.join("started");
        std::thread::spawn(move || {
            let ctx = Context::new(&inside, &data).unwrap();
            run::run(
                &ctx,
                &command(&["sh", "-c", "sleep 300 & touch started; wait"]),
            )
        });
        while !started.exists() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::process::exit(0);
    }

    let f = fixture();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_command_is_stopped_when_its_server_exits"])
        .env(FOLDER, f.inside.parent().unwrap())
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let ctx = Context::new(&f.inside, &f.data).unwrap();
    let request = JobListRequest {
        all: true,
        ..Default::default()
    };
    let job = jobs::list(&ctx, &request).unwrap().jobs.remove(0);
    assert_eq!(job.status, JobStatus::Stopped);
    let group = std::process::Command::new("pgrep")
        .args(["-g", &job.pid.unwrap().to_string()])
        .output()
        .unwrap();
    assert!(group.stdout.is_empty(), "something still runs");
}

#[test]
fn background_jobs_need_the_program() {
    let f = fixture();
    let ctx = Context::new(&f.inside, &f.data).unwrap();
    let request = RunRequest {
        background: true,
        ..command(&["true"])
    };
    let error = run::run(&ctx, &request).unwrap_err();
    assert_eq!(error.code, ErrorCode::Unsupported);
}
