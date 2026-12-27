//! Turns parsed commands into requests, and responses into output.

use std::{
    ffi::OsString,
    fs,
    io::{IsTerminal, Read},
};

use fennio_core::{
    Context, Error, Result,
    contract::{
        ApplyRequest, CheckpointCreateRequest, CheckpointDiffRequest, CheckpointListRequest,
        CheckpointRestoreRequest, ClearRequest, CopyRequest, EditRequest, FindRequest, GrepRequest,
        HistoryRequest, InfoRequest, JobListRequest, JobLogsRequest, JobStatus, JobStopRequest,
        JobWaitRequest, MkdirRequest, MoveRequest, OutlineRequest, Page, RemoveRequest,
        ReplaceRequest, RunRequest, TextEdit, TreeRequest, UndoRequest, ViewRequest, WaitOutcome,
        WriteRequest,
    },
    ops,
};

use crate::{
    cli::{CheckpointCommand, Cli, Command, HistoryCommand, JobsCommand, McpArgs},
    guide, hook,
    output::Output,
    setup,
};

pub fn run(cli: Cli, argv: &[OsString]) -> Result<i32> {
    let out = Output {
        json: cli.json,
        argv,
    };
    // These must work even when there is no usable working folder or storage.
    match &cli.command {
        Command::Guide => return guide::run(cli.json),
        Command::Hook => return Ok(hook::run()),
        _ => {}
    }

    let cwd = std::env::current_dir()
        .map_err(|e| Error::invalid(format!("the working folder is not usable: {e}")))?;
    let mut ctx = Context::new(&cwd, &Context::default_data_dir()?)?;
    if let Ok(program) = std::env::current_exe() {
        ctx = ctx.with_helper(&program);
    }
    let ctx = &ctx;

    match cli.command {
        Command::Find(a) => out.show(
            &["find"],
            &ops::find::find(
                ctx,
                &FindRequest {
                    pattern: a.pattern,
                    path: a.path,
                    regex: a.regex,
                    kind: a.kind.map(Into::into),
                    ext: a.ext,
                    depth: a.depth,
                    newer: a.newer,
                    sort: a.sort.into(),
                    hidden: a.ignore.hidden,
                    no_ignore: a.ignore.no_ignore,
                    page: a.page.into(),
                },
            )?,
        ),
        Command::Grep(a) => out.show(
            &["grep"],
            &ops::grep::grep(
                ctx,
                &GrepRequest {
                    pattern: a.pattern,
                    path: a.path,
                    globs: a.glob,
                    ignore_case: a.ignore_case,
                    fixed: a.fixed,
                    context: a.context,
                    multiline: a.multiline,
                    mode: a.mode.into(),
                    block: a.block,
                    hidden: a.ignore.hidden,
                    no_ignore: a.ignore.no_ignore,
                    page: a.page.into(),
                },
            )?,
        ),
        Command::View(a) => out.show(
            &["view"],
            &ops::view::view(
                ctx,
                &ViewRequest {
                    targets: a.targets,
                    around: a.around,
                    page: a.page.into(),
                },
            )?,
        ),
        Command::Outline(a) => out.show(
            &["outline"],
            &ops::outline::outline(ctx, &OutlineRequest { paths: a.paths })?,
        ),
        Command::Tree(a) => out.show(
            &["tree"],
            &ops::tree::tree(
                ctx,
                &TreeRequest {
                    path: a.path,
                    depth: a.depth,
                    entries: a.entries,
                    hidden: a.ignore.hidden,
                    no_ignore: a.ignore.no_ignore,
                },
            )?,
        ),
        Command::Info(a) => out.show(
            &["info"],
            &ops::info::info(ctx, &InfoRequest { paths: a.paths })?,
        ),

        Command::Edit(a) => {
            let edits = if a.stdin_json {
                parse_json::<Vec<TextEdit>>("the edits", &read_stdin()?)?
            } else {
                vec![TextEdit {
                    old: a.old.unwrap_or_default(),
                    new: a.new.unwrap_or_default(),
                    all: a.all,
                }]
            };
            let request = EditRequest {
                path: a.file,
                edits,
                expect_hash: a.expect_hash,
                dry_run: a.dry_run,
            };
            out.show(&["edit"], &ops::edit::edit(ctx, &request)?)
        }
        Command::Write(a) => {
            let request = WriteRequest {
                path: a.file,
                content: read_stdin()?,
                overwrite: a.overwrite,
                parents: a.parents,
                expect_hash: a.expect_hash,
                dry_run: a.dry_run,
            };
            out.show(&["write"], &ops::write::write(ctx, &request)?)
        }
        Command::Replace(a) => out.show(
            &["replace"],
            &ops::replace::replace(
                ctx,
                &ReplaceRequest {
                    old: a.old,
                    new: a.new,
                    path: a.path,
                    regex: a.regex,
                    ignore_case: a.ignore_case,
                    globs: a.glob,
                    hidden: a.ignore.hidden,
                    no_ignore: a.ignore.no_ignore,
                    apply: a.apply,
                },
            )?,
        ),
        Command::Apply(a) => {
            let text = match &a.plan {
                Some(path) => {
                    let path = ctx.resolve(path)?;
                    fs::read_to_string(&path).map_err(|e| Error::io(&path, &e))?
                }
                None => read_stdin()?,
            };
            let mut request: ApplyRequest = parse_json("the plan", &text)?;
            request.dry_run |= a.dry_run;
            out.show(&["apply"], &ops::apply::apply(ctx, &request)?)
        }
        Command::Mkdir(a) => out.show(
            &["mkdir"],
            &ops::files::mkdir(
                ctx,
                &MkdirRequest {
                    path: a.path,
                    parents: a.parents,
                    dry_run: a.dry_run,
                },
            )?,
        ),
        Command::Cp(a) => out.show(
            &["cp"],
            &ops::files::copy(
                ctx,
                &CopyRequest {
                    from: a.from,
                    to: a.to,
                    overwrite: a.overwrite,
                    dry_run: a.dry_run,
                },
            )?,
        ),
        Command::Mv(a) => out.show(
            &["mv"],
            &ops::files::rename(
                ctx,
                &MoveRequest {
                    from: a.from,
                    to: a.to,
                    overwrite: a.overwrite,
                    dry_run: a.dry_run,
                },
            )?,
        ),
        Command::Rm(a) => out.show(
            &["rm"],
            &ops::files::remove(
                ctx,
                &RemoveRequest {
                    paths: a.paths,
                    max_items: a.max_items,
                    dry_run: a.dry_run,
                },
            )?,
        ),

        Command::History(a) => match a.command {
            Some(HistoryCommand::Clear { yes }) => out.show(
                &["history", "clear"],
                &ops::undo::clear(ctx, &ClearRequest { confirm: yes })?,
            ),
            None => out.show(
                &["history"],
                &ops::undo::history(
                    ctx,
                    &HistoryRequest {
                        page: a.page.into(),
                    },
                )?,
            ),
        },
        Command::Undo(a) => out.show(
            &["undo"],
            &ops::undo::undo(
                ctx,
                &UndoRequest {
                    id: a.id,
                    force: a.force,
                    dry_run: a.dry_run,
                },
            )?,
        ),
        Command::Checkpoint { command } => checkpoint(ctx, &out, command),
        Command::Run(a) => {
            let response = ops::run::run(
                ctx,
                &RunRequest {
                    command: a.command,
                    cwd: a.cwd,
                    timeout_secs: a.timeout,
                    background: a.bg,
                    checkpoint: a.checkpoint,
                    head: a.head,
                    tail: a.tail,
                },
            )?;
            out.show(&["run"], &response)?;
            Ok(match response.job.status {
                JobStatus::Running => 0,
                JobStatus::TimedOut => 124,
                _ => match (response.job.exit_code, response.job.signal) {
                    (Some(code), _) => code,
                    (None, Some(signal)) => 128 + signal,
                    (None, None) => 3,
                },
            })
        }
        Command::Jobs { command } => jobs(ctx, &out, command),

        Command::Setup(a) => setup::run(ctx, &a, cli.json),
        Command::Mcp(a) => mcp(ctx, a),
        Command::Supervise(a) => ops::run::supervise(ctx, a.id, a.timeout).map(|()| 0),
        Command::Guide | Command::Hook => unreachable!("handled above"),
    }
}

fn checkpoint(ctx: &Context, out: &Output<'_>, command: CheckpointCommand) -> Result<i32> {
    match command {
        CheckpointCommand::Create { path, label, all } => out.show(
            &["checkpoint", "create"],
            &ops::checkpoint::create(ctx, &CheckpointCreateRequest { path, label, all })?,
        ),
        CheckpointCommand::List { page } => out.show(
            &["checkpoint", "list"],
            &ops::checkpoint::list(ctx, &CheckpointListRequest { page: page.into() })?,
        ),
        CheckpointCommand::Diff { id, page } => out.show(
            &["checkpoint", "diff"],
            &ops::checkpoint::diff(
                ctx,
                &CheckpointDiffRequest {
                    id,
                    page: page.into(),
                },
            )?,
        ),
        CheckpointCommand::Restore {
            id,
            paths,
            apply,
            page,
        } => out.show(
            &["checkpoint", "restore"],
            &ops::checkpoint::restore(
                ctx,
                &CheckpointRestoreRequest {
                    id,
                    paths,
                    apply,
                    page: page.into(),
                },
            )?,
        ),
    }
}

fn jobs(ctx: &Context, out: &Output<'_>, command: JobsCommand) -> Result<i32> {
    match command {
        JobsCommand::List { all, page } => out.show(
            &["jobs", "list"],
            &ops::jobs::list(
                ctx,
                &JobListRequest {
                    all,
                    page: page.into(),
                },
            )?,
        ),
        JobsCommand::Logs {
            id,
            grep,
            tail,
            limit,
            offset,
        } => {
            let page = (limit.is_some() || offset.is_some()).then(|| Page {
                limit,
                offset: offset.unwrap_or(0),
            });
            let request = JobLogsRequest {
                id,
                grep,
                tail,
                page,
            };
            out.show(&["jobs", "logs"], &ops::jobs::logs(ctx, &request)?)
        }
        JobsCommand::Wait {
            id,
            pattern,
            timeout,
        } => {
            let response = ops::jobs::wait(
                ctx,
                &JobWaitRequest {
                    id,
                    pattern,
                    timeout_secs: timeout,
                },
            )?;
            out.show(&["jobs", "wait"], &response)?;
            Ok(if response.outcome == WaitOutcome::TimedOut {
                124
            } else {
                0
            })
        }
        JobsCommand::Stop { id } => out.show(
            &["jobs", "stop"],
            &ops::jobs::stop(ctx, &JobStopRequest { id })?,
        ),
    }
}

fn mcp(ctx: &Context, args: McpArgs) -> Result<i32> {
    let roots = if args.root.is_empty() {
        vec![ctx.cwd().to_owned()]
    } else {
        args.root
    };
    let ctx = ctx
        .clone()
        .with_roots(&roots)?
        .with_read_only(args.read_only);
    fennio_mcp::serve(
        ctx,
        fennio_mcp::Options {
            allow_run: args.allow_run,
        },
    )?;
    Ok(0)
}

fn read_stdin() -> Result<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Error::invalid("this command reads from standard input")
            .hint("Pipe the text in, for example with a heredoc."));
    }
    let mut text = String::new();
    stdin
        .lock()
        .read_to_string(&mut text)
        .map_err(|e| Error::invalid(format!("standard input is not usable text: {e}")))?;
    Ok(text)
}

fn parse_json<T: serde::de::DeserializeOwned>(what: &str, text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|e| Error::invalid(format!("{what} could not be read: {e}")))
}
