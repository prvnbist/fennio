//! Runs commands with a time limit.
//!
//! The command writes straight into the job's log file. There is no pipe, so
//! output stays in order, and a process that keeps its output open cannot hold
//! fennio up. Whoever watches a command, this process or `supervise`, keeps a
//! lock on the log. When the lock is free, nobody is watching any more.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    os::unix::process::{CommandExt, ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr,
    sync::{
        Mutex, Once, PoisonError,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use libc::{SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGTERM, c_int, pid_t};

use super::{checkpoint, jobs};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{CheckpointCreateRequest, Job, JobStatus, RunRequest, RunResponse},
    store::{JobEnd, Store},
};

const DEFAULT_TIMEOUT_SECS: u64 = 120;
const DEFAULT_HEAD: usize = 20;
const DEFAULT_TAIL: usize = 40;
/// How long a command may take to clean up after SIGTERM.
const GRACE: Duration = Duration::from_secs(2);
/// What a shell reports for a command that could not be started.
const COULD_NOT_START: i32 = 127;

/// Background jobs outlive the caller, so they are watched by a separate
/// process: [`Context::helper`] started with
/// `supervise JOB_ID [--timeout SECS]`, which calls [`supervise`].
pub fn run(ctx: &Context, request: &RunRequest) -> Result<RunResponse> {
    ctx.ensure_writable()?;
    if request.timeout_secs == Some(0) {
        return Err(Error::invalid("the time limit must be at least 1 second"));
    }
    if request.command.iter().any(|word| word.contains('\0')) {
        return Err(Error::invalid("a command cannot contain a NUL byte"));
    }
    let cwd = ctx.resolve(request.cwd.as_deref().unwrap_or(ctx.cwd()))?;
    if !cwd.is_dir() {
        return Err(Error::new(
            ErrorCode::WrongKind,
            format!("{} is not a folder", cwd.display()),
        ));
    }
    find_program(&request.command, &cwd)?;
    if request.background {
        ctx.helper()?;
    }

    let checkpoint_id = if request.checkpoint {
        let words: Vec<_> = request.command.iter().map(String::as_str).collect();
        let request = CheckpointCreateRequest {
            path: Some(cwd.clone()),
            label: Some(format!("before run: {}", jobs::clip(&words.join(" "), 60))),
            all: false,
        };
        Some(checkpoint::create(ctx, &request)?.id)
    } else {
        None
    };

    let store = ctx.store()?;
    let job = store.add_job(&request.command, &cwd)?;
    let _watching = watch_lock(&job.log)?;
    if request.background {
        return Ok(RunResponse {
            job: start_supervisor(ctx, &store, &job, request.timeout_secs)?,
            head: Vec::new(),
            omitted_lines: 0,
            tail: Vec::new(),
            checkpoint_id,
        });
    }
    let limit = request.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    execute(&store, &job, Some(limit))?;
    let output = jobs::both_ends(
        &job.log,
        request.head.unwrap_or(DEFAULT_HEAD),
        request.tail.unwrap_or(DEFAULT_TAIL),
    )?;
    Ok(RunResponse {
        job: store.job(job.id)?,
        head: output.head,
        omitted_lines: output.omitted,
        tail: output.tail,
        checkpoint_id,
    })
}

/// Runs the command recorded for a job and records how it ended.
pub fn supervise(ctx: &Context, id: i64, timeout_secs: Option<u64>) -> Result<()> {
    let store = ctx.store()?;
    let job = store.job(id)?;
    if job.status != JobStatus::Running || job.pid.is_some() {
        return Err(Error::invalid(format!("job {id} was already started")));
    }
    let _watching = watch_lock(&job.log)?;
    execute(&store, &job, timeout_secs)
}

// -------------------------------------------------------------- background

/// Returns once the command has started.
fn start_supervisor(
    ctx: &Context,
    store: &Store,
    job: &Job,
    timeout_secs: Option<u64>,
) -> Result<Job> {
    let mut command = Command::new(ctx.helper()?);
    command.arg("supervise").arg(job.id.to_string());
    if let Some(limit) = timeout_secs {
        command.arg("--timeout").arg(limit.to_string());
    }
    command
        .current_dir(&job.cwd)
        .env("FENNIO_DATA_DIR", store.dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: only `setsid` runs between fork and exec, and it is
    // async-signal-safe. Its own session keeps the job alive when the
    // caller's terminal closes.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let failed = |why: &str| {
        Error::new(
            ErrorCode::Io,
            format!("the background job could not be started: {why}"),
        )
    };
    let mut supervisor = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            store.end_job(job.id, &not_started())?;
            return Err(failed(&e.to_string()));
        }
    };
    let mut pause = Pause::new();
    loop {
        // Checked before reading the record, so that nothing is missed.
        let gone = !matches!(supervisor.try_wait(), Ok(None));
        let now = store.job(job.id)?;
        if now.pid.is_some() {
            // Collects the exit status in callers that live on.
            thread::spawn(move || supervisor.wait());
            return Ok(now);
        }
        if gone {
            store.end_job(job.id, &not_started())?;
            let output = jobs::both_ends(&job.log, 0, 1)?.tail;
            return Err(failed(output.first().map_or("no reason given", |l| l)));
        }
        pause.sleep();
    }
}

fn not_started() -> JobEnd {
    JobEnd {
        status: JobStatus::Exited,
        duration_ms: 0,
        exit_code: Some(COULD_NOT_START),
        signal: None,
    }
}

// --------------------------------------------------------------- execution

/// Starts the command, waits for its end and records it.
fn execute(store: &Store, job: &Job, timeout_secs: Option<u64>) -> Result<()> {
    // Put back last, after the result is recorded.
    let interrupts = Interrupts::catch();
    let started = Instant::now();
    let mut child = match spawn(job) {
        Ok(child) => child,
        Err(e) => {
            if let Ok(mut log) = OpenOptions::new().append(true).open(&job.log) {
                let _ = writeln!(log, "{e}");
            }
            store.end_job(job.id, &not_started())?;
            return Err(e);
        }
    };
    // The command leads its own group, so this is the group's ID as well. It
    // cannot be reused before `child.wait()`.
    let group = child.id().cast_signed();
    if let Err(e) = store.set_job_pid(job.id, child.id()) {
        stop_group(group);
        let _ = child.wait();
        return Err(e);
    }

    let limit = timeout_secs.map(Duration::from_secs);
    let mut pause = Pause::new();
    let cut_short = loop {
        if has_exited(group) {
            break None;
        }
        if interrupts.pending() {
            stop_group(group);
            break Some(JobStatus::Stopped);
        }
        if limit.is_some_and(|limit| started.elapsed() >= limit) {
            stop_group(group);
            break Some(JobStatus::TimedOut);
        }
        pause.sleep();
    };
    let status = child
        .wait()
        .map_err(|e| Error::new(ErrorCode::Io, format!("waiting for the command: {e}")))?;
    let natural = if status.signal().is_some() {
        JobStatus::Signaled
    } else {
        JobStatus::Exited
    };
    store.end_job(
        job.id,
        &JobEnd {
            status: cut_short.unwrap_or(natural),
            duration_ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            exit_code: status.code(),
            signal: status.signal(),
        },
    )?;
    Ok(())
}

fn spawn(job: &Job) -> Result<Child> {
    let program = find_program(&job.command, &job.cwd)?;
    let log = OpenOptions::new()
        .append(true)
        .open(&job.log)
        .map_err(|e| Error::io(&job.log, &e))?;
    let same_log = log.try_clone().map_err(|e| Error::io(&job.log, &e))?;
    Command::new(&program)
        .arg0(&job.command[0])
        .args(&job.command[1..])
        .current_dir(&job.cwd)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(same_log)
        .process_group(0)
        .spawn()
        .map_err(|e| {
            Error::new(
                ErrorCode::Io,
                format!("{} could not be started: {e}", program.display()),
            )
            .hint("If it is a script, check that the program in its first line exists.")
        })
}

/// Finds the program as a shell would, to give a clear error early.
fn find_program(command: &[String], cwd: &Path) -> Result<PathBuf> {
    let Some(name) = command.first().filter(|name| !name.is_empty()) else {
        return Err(Error::invalid("no command was given")
            .hint("Pass the program and its arguments, such as `fennio run -- npm test`."));
    };
    let candidates: Vec<PathBuf> = if name.contains('/') {
        vec![cwd.join(name)]
    } else {
        let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        std::env::split_paths(&path)
            .map(|folder| cwd.join(folder).join(name))
            .collect()
    };
    let files: Vec<_> = candidates.into_iter().filter(|p| p.is_file()).collect();
    if let Some(found) = files.iter().find(|p| executable(p)) {
        return Ok(found.clone());
    }
    if let Some(file) = files.first() {
        return Err(Error::new(
            ErrorCode::PermissionDenied,
            format!("{} is not executable", file.display()),
        )
        .hint("Run it through its interpreter, such as `sh FILE`, or make it executable."));
    }
    let hint = if name.contains(|c: char| c.is_whitespace() || "|&;<>$*".contains(c)) {
        "There is no shell. Pass each argument separately, or use `sh -c 'COMMAND'`."
    } else {
        "Check the name and PATH. Shell built-ins and aliases need `sh -c 'COMMAND'`."
    };
    Err(Error::new(
        ErrorCode::NotFound,
        format!("there is no program called `{name}`"),
    )
    .hint(hint))
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

// --------------------------------------------------------------- processes

/// Waits a little longer each time, so that short commands return quickly and
/// long ones cost nothing.
pub(super) struct Pause(Duration);

impl Pause {
    pub(super) fn new() -> Self {
        Self(Duration::from_millis(1))
    }

    pub(super) fn sleep(&mut self) {
        thread::sleep(self.0);
        self.0 = (self.0 * 2).min(Duration::from_millis(50));
    }
}

/// Whether our child has ended. Leaves it in place, so that its ID stays taken.
fn has_exited(pid: pid_t) -> bool {
    // SAFETY: all zeros is a valid `siginfo_t`, and it outlives the call.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let result = libc::waitid(libc::P_PID, pid.cast_unsigned(), &raw mut info, flags);
        // An error means that there is nothing left to wait for.
        result == 0 && info.si_pid != 0
            || result != 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
    }
}

/// Facts about a process, or nothing if it ended or belongs to someone else.
pub(super) fn process_info(pid: pid_t) -> Option<libc::proc_bsdinfo> {
    // Without this, a process that is still closing its files is not found.
    const INCLUDE_ENDED: u64 = 1;
    let size = c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: all zeros is a valid `proc_bsdinfo`, and `size` is its size.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let info_ptr = (&raw mut info).cast();
        let flavor = libc::PROC_PIDTBSDINFO;
        let written = libc::proc_pidinfo(pid, flavor, INCLUDE_ENDED, info_ptr, size);
        (written == size && info.pbi_status != libc::SZOMB).then_some(info)
    }
}

/// Whether anything in the group still runs. A killed process counts until it
/// has let go of its files and ports, which `killpg` would not tell. Ended
/// processes that nobody has collected do not count.
pub(super) fn group_alive(group: pid_t) -> bool {
    let mut members: [pid_t; 1024] = [0; 1024];
    let size = c_int::try_from(size_of_val(&members)).unwrap_or(0);
    // SAFETY: `size` is the size of the buffer.
    let found = unsafe { libc::proc_listpgrppids(group, members.as_mut_ptr().cast(), size) };
    let found = usize::try_from(found).unwrap_or(0).min(members.len());
    group > 1
        && members[..found]
            .iter()
            .any(|pid| process_info(*pid).is_some())
}

fn signal_group(group: pid_t, signal: c_int) {
    // 0 and 1 would mean our own group and every process.
    if group > 1 {
        // SAFETY: `killpg` has no memory requirements.
        unsafe { libc::killpg(group, signal) };
    }
}

/// Asks a whole group to end, then forces it. Returns whether all of it is
/// gone.
pub(super) fn stop_group(group: pid_t) -> bool {
    signal_group(group, SIGTERM);
    // A paused process would not see the first signal.
    signal_group(group, SIGCONT);
    if gone_within(group, GRACE) {
        return true;
    }
    signal_group(group, SIGKILL);
    gone_within(group, GRACE)
}

fn gone_within(group: pid_t, limit: Duration) -> bool {
    let started = Instant::now();
    let mut pause = Pause::new();
    while group_alive(group) {
        if started.elapsed() >= limit {
            return false;
        }
        pause.sleep();
    }
    true
}

/// Held for as long as this process watches the job.
fn watch_lock(log: &Path) -> Result<File> {
    let file = File::open(log).map_err(|e| Error::io(log, &e))?;
    file.lock_shared().map_err(|e| Error::io(log, &e))?;
    Ok(file)
}

/// Whether some fennio process watches the job that writes this log.
pub(super) fn is_watched(log: &Path) -> bool {
    File::open(log).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

// -------------------------------------------------------------- interrupts

const CAUGHT: [c_int; 3] = [SIGINT, SIGTERM, SIGHUP];
static PENDING: AtomicI32 = AtomicI32::new(0);
static CATCHING: Mutex<Catching> = Mutex::new(Catching {
    users: 0,
    old: Vec::new(),
});

struct Catching {
    users: usize,
    old: Vec<(c_int, libc::sigaction)>,
}

/// While this exists, a signal that would end this process is only noted, so
/// that the command can be stopped first. The last one to go puts everything
/// back and delivers the signal. The MCP server may run several at once.
struct Interrupts;

extern "C" fn note(signal: c_int) {
    PENDING.store(signal, Ordering::SeqCst);
}

/// Set when this process exits normally, as the MCP server does when its
/// client leaves.
static EXITING: AtomicBool = AtomicBool::new(false);
static AT_EXIT: Once = Once::new();

/// Lets the threads that watch commands stop them and record it. Without this,
/// the commands would run on without their time limit.
extern "C" fn stop_before_exit() {
    EXITING.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let busy = || {
        CATCHING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .users
            > 0
    };
    // Longer than `stop_group` takes at worst.
    while busy() && started.elapsed() < GRACE * 3 {
        thread::sleep(Duration::from_millis(5));
    }
}

impl Interrupts {
    fn catch() -> Self {
        AT_EXIT.call_once(|| {
            // SAFETY: the handler is a plain function that never unwinds.
            unsafe { libc::atexit(stop_before_exit) };
        });
        let mut state = CATCHING.lock().unwrap_or_else(PoisonError::into_inner);
        if state.users == 0 {
            for signal in CAUGHT {
                // SAFETY: all zeros is a valid `sigaction`, both structs
                // outlive the calls, and `note` only stores to an atomic.
                unsafe {
                    let mut new: libc::sigaction = std::mem::zeroed();
                    let mut old: libc::sigaction = std::mem::zeroed();
                    if libc::sigaction(signal, ptr::null(), &raw mut old) != 0
                        || old.sa_sigaction == libc::SIG_IGN
                    {
                        // Ignored on purpose, as `nohup` does.
                        continue;
                    }
                    new.sa_sigaction = note as extern "C" fn(c_int) as libc::sighandler_t;
                    new.sa_flags = libc::SA_RESTART;
                    libc::sigemptyset(&raw mut new.sa_mask);
                    if libc::sigaction(signal, &raw const new, ptr::null_mut()) == 0 {
                        state.old.push((signal, old));
                    }
                }
            }
        }
        state.users += 1;
        Self
    }

    fn pending(&self) -> bool {
        PENDING.load(Ordering::SeqCst) != 0 || EXITING.load(Ordering::SeqCst)
    }
}

impl Drop for Interrupts {
    fn drop(&mut self) {
        let mut state = CATCHING.lock().unwrap_or_else(PoisonError::into_inner);
        state.users -= 1;
        if state.users > 0 {
            return;
        }
        for (signal, old) in state.old.drain(..) {
            // SAFETY: `old` came from `sigaction` for the same signal.
            unsafe { libc::sigaction(signal, &raw const old, ptr::null_mut()) };
        }
        let signal = PENDING.swap(0, Ordering::SeqCst);
        if signal != 0 {
            // SAFETY: `raise` has no memory requirements.
            unsafe { libc::raise(signal) };
        }
    }
}

// ------------------------------------------------------------------ output

impl Render for RunResponse {
    fn render(&self) -> String {
        let id = self.job.id;
        let mut lines = self.head.clone();
        if self.omitted_lines > 0 {
            lines.push(format!(
                "[{} left out. See more: `fennio jobs logs {id} --offset {}`. Full log: {}]",
                checkpoint::count(self.omitted_lines, "line"),
                self.head.len(),
                self.job.log.display()
            ));
        }
        lines.extend(self.tail.iter().cloned());
        lines.push(format!("[{}]", jobs::describe(&self.job)));
        match self.job.status {
            JobStatus::Running => {
                lines.push(format!("Output: fennio jobs logs {id}"));
                lines.push(format!("Wait: fennio jobs wait {id}"));
                lines.push(format!("Stop: fennio jobs stop {id}"));
            }
            JobStatus::TimedOut => lines.push(
                "Give it longer with `--timeout SECS`, or keep it in the background with `--bg`"
                    .into(),
            ),
            _ => {}
        }
        if let Some(id) = self.checkpoint_id {
            lines.push(format!(
                "Undo its changes: fennio checkpoint restore {id} --apply"
            ));
        }
        lines.join("\n")
    }
}
