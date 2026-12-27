use std::{
    collections::VecDeque,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    time::{Duration, Instant},
};

use libc::SIGTERM;
use regex::Regex;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    checkpoint::{allowed, count, quote},
    run::{Pause, group_alive, is_watched, process_info, stop_group},
};
use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{
        Job, JobListRequest, JobListResponse, JobLogsRequest, JobLogsResponse, JobStatus,
        JobStopRequest, JobStopResponse, JobWaitRequest, JobWaitResponse, Line, Truncation,
        WaitOutcome,
    },
    limits::{DEFAULT_LINES, DEFAULT_RESULTS, MAX_OUTPUT_BYTES, clip_line, paginate},
    store::{JobEnd, Store},
    timefmt,
};

const DEFAULT_WAIT_SECS: u64 = 60;
/// A job without a process ID is still starting for this long.
const START_SECS: i64 = 10;
/// A command starts this soon after its job is recorded. A process with the
/// same ID that started later is another one.
const SAME_PROCESS_SECS: i64 = 60;
/// Most bytes looked at in one line of a log.
const MAX_RAW_LINE: usize = 64 * 1024;
/// Most bytes of log held in memory while looking for the last lines.
const MAX_RAW_TAIL: usize = 4 * 1024 * 1024;

// -------------------------------------------------------------- operations

pub fn list(ctx: &Context, request: &JobListRequest) -> Result<JobListResponse> {
    let store = ctx.store()?;
    let mut jobs = Vec::new();
    for job in store.jobs()? {
        if !allowed(ctx, &job.cwd) {
            continue;
        }
        // Also show a job that was believed to run and turns out to be lost.
        let was_running = job.status == JobStatus::Running;
        if was_running || request.all {
            jobs.push(refresh(&store, job)?);
        }
    }
    if !request.all {
        jobs.retain(|j| matches!(j.status, JobStatus::Running | JobStatus::Lost));
    }
    let (jobs, truncation) = paginate(jobs, &request.page, DEFAULT_RESULTS);
    Ok(JobListResponse { jobs, truncation })
}

pub fn logs(ctx: &Context, request: &JobLogsRequest) -> Result<JobLogsResponse> {
    if request.tail.is_some() && request.page.is_some() {
        return Err(Error::invalid("use either `tail` or `page`, not both"));
    }
    let grep = request.grep.as_deref().map(regex).transpose()?;
    let store = ctx.store()?;
    let job = find(ctx, &store, request.id)?;

    let mut log = LogReader::open(&job.log)?;
    let mut last = Tail::new(request.tail.unwrap_or(DEFAULT_LINES));
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut matches = 0;
    let first = request.page.as_ref().map_or(0, |p| p.offset);
    let limit = request.page.as_ref().and_then(|p| p.limit);
    let limit = limit.unwrap_or(DEFAULT_LINES).max(1);
    let mut full = false;
    while let Some(number) = log.next_line()? {
        if let Some(grep) = &grep
            && !grep.is_match(&clean(&log.line))
        {
            continue;
        }
        matches += 1;
        if request.page.is_none() {
            last.push(number, &log.line);
        } else if matches > first && !full {
            let line = show(number, &log.line, grep.is_some());
            bytes += line.text.len() + 1;
            full = !lines.is_empty() && bytes > MAX_OUTPUT_BYTES;
            if !full {
                lines.push(line);
                full = lines.len() == limit;
            }
        }
    }
    if request.page.is_none() {
        lines = last.into_lines(MAX_OUTPUT_BYTES, grep.is_some());
    }

    let end = first.saturating_add(lines.len());
    let cut = if request.page.is_some() {
        !lines.is_empty() && end < matches
    } else {
        lines.len() < matches
    };
    Ok(JobLogsResponse {
        job,
        total_lines: log.number,
        truncation: cut.then_some(Truncation {
            shown: lines.len(),
            total: Some(matches),
            next_offset: request.page.as_ref().map(|_| end),
        }),
        lines,
    })
}

pub fn wait(ctx: &Context, request: &JobWaitRequest) -> Result<JobWaitResponse> {
    let pattern = request.pattern.as_deref().map(regex).transpose()?;
    let store = ctx.store()?;
    let limit = Duration::from_secs(request.timeout_secs.unwrap_or(DEFAULT_WAIT_SECS));
    let started = Instant::now();
    let mut log = None;
    let mut pause = Pause::new();
    loop {
        // Before the log, so that the last lines of a job are not missed.
        let job = find(ctx, &store, request.id)?;
        let mut matched = None;
        if let Some(pattern) = &pattern {
            let log = match &mut log {
                Some(log) => log,
                none => none.insert(LogReader::open(&job.log)?),
            };
            while matched.is_none() && log.advance()? {
                matched = matching(pattern, log.number, &log.line);
            }
            // A prompt may wait on a line that has not ended.
            if matched.is_none() && !log.line_done {
                matched = matching(pattern, log.number + 1, &log.line);
            }
        }
        let outcome = if matched.is_some() {
            WaitOutcome::Matched
        } else if job.status != JobStatus::Running {
            WaitOutcome::Ended
        } else if started.elapsed() >= limit {
            WaitOutcome::TimedOut
        } else {
            pause.sleep();
            continue;
        };
        return Ok(JobWaitResponse {
            job,
            outcome,
            matched,
        });
    }
}

pub fn stop(ctx: &Context, request: &JobStopRequest) -> Result<JobStopResponse> {
    ctx.ensure_writable()?;
    let store = ctx.store()?;
    let started = Instant::now();
    let mut pause = Pause::new();
    let (job, group) = loop {
        let job = find(ctx, &store, request.id)?;
        if job.status != JobStatus::Running {
            return Ok(JobStopResponse {
                job,
                stopped: false,
            });
        }
        // Otherwise it is just starting, or its end is about to be recorded.
        if let Some(group) = job.pid.and_then(|pid| i32::try_from(pid).ok())
            && group_alive(group)
        {
            break (job, group);
        }
        if started.elapsed() > Duration::from_secs(2 * START_SECS.unsigned_abs()) {
            return Err(Error::new(
                ErrorCode::PermissionDenied,
                format!("job {} cannot be stopped by this user", job.id),
            ));
        }
        pause.sleep();
    };
    // Recorded first, or the job's watcher would call it a plain signal.
    let seconds = timefmt::now().saturating_sub(started_at(&job).unwrap_or(0));
    let stopped = store.end_job(
        job.id,
        &JobEnd {
            status: JobStatus::Stopped,
            duration_ms: u64::try_from(seconds).unwrap_or(0).saturating_mul(1000),
            exit_code: None,
            signal: Some(SIGTERM),
        },
    )?;
    if stopped && !stop_group(group) {
        return Err(Error::new(
            ErrorCode::Io,
            format!(
                "part of job {} (process group {group}) is still running",
                job.id
            ),
        ));
    }
    Ok(JobStopResponse {
        job: store.job(job.id)?,
        stopped,
    })
}

// -------------------------------------------------------------- job status

/// A job this session may see, with its current status.
fn find(ctx: &Context, store: &Store, id: i64) -> Result<Job> {
    let job = store.job(id)?;
    if !allowed(ctx, &job.cwd) {
        return Err(Error::new(
            ErrorCode::OutsideRoot,
            format!("job {id} runs outside the allowed folders"),
        ));
    }
    refresh(store, job)
}

/// Notices a job that ended without anyone recording it.
fn refresh(store: &Store, job: Job) -> Result<Job> {
    if job.status != JobStatus::Running || is_watched(&job.log) {
        return Ok(job);
    }
    // The watcher may have recorded the end and left just now.
    let job = store.job(job.id)?;
    if job.status != JobStatus::Running {
        return Ok(job);
    }
    let started = started_at(&job).unwrap_or(0);
    let alive = match job.pid {
        Some(pid) => is_command(pid, started),
        None => timefmt::now() - started < START_SECS,
    };
    if alive {
        return Ok(job);
    }
    store.end_job(
        job.id,
        &JobEnd {
            status: JobStatus::Lost,
            duration_ms: 0,
            exit_code: None,
            signal: None,
        },
    )?;
    store.job(job.id)
}

fn started_at(job: &Job) -> Option<i64> {
    OffsetDateTime::parse(&job.started, &Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}

/// Whether the process with this ID is the command of a job recorded at
/// `recorded`. Process IDs are reused, so its start time and group must fit.
fn is_command(pid: u32, recorded: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    let Some(info) = process_info(pid) else {
        return false;
    };
    let started = i64::try_from(info.pbi_start_tvsec).unwrap_or(i64::MAX);
    // One second early allows for rounding.
    info.pbi_pgid == pid.cast_unsigned()
        && (recorded - 1..=recorded + SAME_PROCESS_SECS).contains(&started)
}

// ------------------------------------------------------------ reading logs

/// Reads a log line by line in little memory, even if it is huge or still
/// growing.
struct LogReader {
    input: BufReader<File>,
    /// The current line, without its end.
    line: Vec<u8>,
    /// False while more of `line` may follow.
    line_done: bool,
    /// Complete lines so far.
    number: usize,
}

impl LogReader {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| Error::io(path, &e))?;
        Ok(Self {
            input: BufReader::with_capacity(256 * 1024, file),
            line: Vec::new(),
            line_done: true,
            number: 0,
        })
    }

    /// Moves to the next complete line. False at the end of the file, where
    /// `line` holds the part that is there so far. Can be called again later.
    fn advance(&mut self) -> Result<bool> {
        if self.line_done {
            self.line.clear();
            self.line_done = false;
        }
        loop {
            let chunk = self
                .input
                .fill_buf()
                .map_err(|e| Error::new(ErrorCode::Io, format!("reading the log: {e}")))?;
            if chunk.is_empty() {
                return Ok(false);
            }
            let end = chunk.iter().position(|b| *b == b'\n');
            append(&mut self.line, &chunk[..end.unwrap_or(chunk.len())]);
            let used = end.map_or(chunk.len(), |end| end + 1);
            self.input.consume(used);
            if end.is_some() {
                self.number += 1;
                self.line_done = true;
                return Ok(true);
            }
        }
    }

    /// The number of the next line, counting an unfinished last one.
    fn next_line(&mut self) -> Result<Option<usize>> {
        if self.advance()? {
            return Ok(Some(self.number));
        }
        if self.line.is_empty() {
            return Ok(None);
        }
        self.number += 1;
        self.line_done = true;
        Ok(Some(self.number))
    }
}

/// Adds to a line up to the limit. Progress bars redraw one endless line, so
/// what they overwrote is dropped first.
fn append(line: &mut Vec<u8>, mut part: &[u8]) {
    if line.len() + part.len() > MAX_RAW_LINE {
        if let Some(at) = part.iter().rposition(|b| *b == b'\r') {
            line.clear();
            part = &part[at + 1..];
        } else if let Some(at) = line.iter().rposition(|b| *b == b'\r') {
            line.drain(..=at);
        }
    }
    let room = MAX_RAW_LINE - line.len();
    line.extend_from_slice(&part[..part.len().min(room)]);
}

/// The last lines, within limits on their number and size.
struct Tail {
    limit: usize,
    lines: VecDeque<(usize, Vec<u8>)>,
    bytes: usize,
}

impl Tail {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            lines: VecDeque::new(),
            bytes: 0,
        }
    }

    fn push(&mut self, number: usize, line: &[u8]) {
        if self.limit == 0 {
            return;
        }
        let mut spare = Vec::new();
        while self.lines.len() >= self.limit
            || self.bytes + line.len() > MAX_RAW_TAIL && !self.lines.is_empty()
        {
            if let Some((_, old)) = self.lines.pop_front() {
                self.bytes -= old.len();
                spare = old;
            }
        }
        spare.clear();
        spare.extend_from_slice(line);
        self.bytes += line.len();
        self.lines.push_back((number, spare));
    }

    /// Drops the oldest lines if the text would be longer than `max_bytes`.
    fn into_lines(self, max_bytes: usize, matched: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut bytes = 0;
        for (number, raw) in self.lines.iter().rev() {
            let line = show(*number, raw, matched);
            bytes += line.text.len() + 1;
            if bytes > max_bytes && !lines.is_empty() {
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        lines
    }
}

pub(super) struct BothEnds {
    pub head: Vec<String>,
    pub omitted: usize,
    pub tail: Vec<String>,
}

/// The first and last lines of a log.
pub(super) fn both_ends(path: &Path, head: usize, tail: usize) -> Result<BothEnds> {
    let mut log = LogReader::open(path)?;
    let mut first = Vec::new();
    let mut bytes = 0;
    let mut last = Tail::new(tail);
    while let Some(number) = log.next_line()? {
        // Only while nothing was sent to the tail, so that no gap goes unseen.
        if number == first.len() + 1 && first.len() < head && bytes < MAX_OUTPUT_BYTES / 2 {
            let text = show(number, &log.line, false).text;
            bytes += text.len() + 1;
            first.push(text);
        } else {
            last.push(number, &log.line);
        }
    }
    let tail: Vec<String> = last
        .into_lines(MAX_OUTPUT_BYTES.saturating_sub(bytes), false)
        .into_iter()
        .map(|line| line.text)
        .collect();
    Ok(BothEnds {
        omitted: log.number - first.len() - tail.len(),
        head: first,
        tail,
    })
}

fn show(number: usize, raw: &[u8], matched: bool) -> Line {
    let (text, clipped) = clip_line(&clean(raw));
    Line {
        number,
        text,
        matched,
        clipped,
    }
}

fn matching(pattern: &Regex, number: usize, raw: &[u8]) -> Option<Line> {
    pattern
        .is_match(&clean(raw))
        .then(|| show(number, raw, true))
}

/// A line as a terminal would show it, without colours.
fn clean(raw: &[u8]) -> String {
    let end = raw.iter().rposition(|b| *b != b'\r').map_or(0, |at| at + 1);
    let raw = &raw[..end];
    let start = raw.iter().rposition(|b| *b == b'\r').map_or(0, |at| at + 1);
    let text = String::from_utf8_lossy(&raw[start..]);
    if !text.contains(|c: char| c.is_control() && c != '\t') {
        return text.into_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c == '\t' || !c.is_control() {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            // Colours and cursor movement.
            Some('[') => {
                chars.find(|c| ('@'..='~').contains(c));
            }
            // Titles and links, which end with a bell or `ESC \`.
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || c == '\u{1b}' && chars.next().is_some() {
                        break;
                    }
                }
            }
            // Character sets, such as `ESC ( B`.
            Some(' '..='/') => {
                chars.find(|c| !(' '..='/').contains(c));
            }
            _ => {}
        }
    }
    out
}

fn regex(pattern: &str) -> Result<Regex> {
    Regex::new(pattern).map_err(|e| {
        Error::invalid(format!(
            "`{pattern}` is not a valid regular expression: {e}"
        ))
        .hint(r"Escape special characters with a backslash, such as `\(`.")
    })
}

// ------------------------------------------------------------------ output

pub(super) fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn command_line(job: &Job) -> String {
    let words: Vec<_> = job
        .command
        .iter()
        .map(|word| quote(word).replace('\n', " "))
        .collect();
    clip(&words.join(" "), 100)
}

/// Such as `job 3 exited with 1 after 5.1 s`.
pub(super) fn describe(job: &Job) -> String {
    let how = match job.status {
        JobStatus::Running => match job.pid {
            Some(pid) => format!("is running (process {pid})"),
            None => "is starting".into(),
        },
        JobStatus::Exited => format!("exited with {}", job.exit_code.unwrap_or(0)),
        JobStatus::Signaled => format!("was ended by signal {}", job.signal.unwrap_or(0)),
        JobStatus::TimedOut => "ran out of time and was stopped".into(),
        JobStatus::Stopped => "was stopped".into(),
        JobStatus::Lost => "is gone, and its result is not known".into(),
    };
    let duration = match job.duration_ms {
        Some(ms) if job.status != JobStatus::Lost => format!(" after {}", human_duration(ms)),
        _ => String::new(),
    };
    format!("job {} {how}{duration}", job.id)
}

fn human_duration(ms: u64) -> String {
    match ms / 1000 {
        0..60 => format!("{}.{} s", ms / 1000, ms % 1000 / 100),
        s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

impl Render for JobListResponse {
    fn render(&self) -> String {
        if self.jobs.is_empty() {
            return "no jobs to show. Finished ones: fennio jobs list --all".into();
        }
        let lines: Vec<_> = self
            .jobs
            .iter()
            .map(|job| {
                format!(
                    "{}: {}  [started {} in {}]",
                    describe(job),
                    command_line(job),
                    job.started,
                    job.cwd.display()
                )
            })
            .collect();
        lines.join("\n")
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }
}

impl Render for JobLogsResponse {
    fn render(&self) -> String {
        let mut out = format!(
            "[{}: {}, {}]",
            describe(&self.job),
            command_line(&self.job),
            count(self.total_lines, "line")
        );
        if self.lines.is_empty() && self.total_lines > 0 {
            out += "\nno lines to show";
        }
        for line in &self.lines {
            out.push('\n');
            if line.matched {
                out += &format!("{}: ", line.number);
            }
            out += &line.text;
        }
        out
    }

    fn truncation(&self) -> Option<&Truncation> {
        self.truncation.as_ref()
    }

    fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.total_lines > 0
    }
}

impl Render for JobWaitResponse {
    fn render(&self) -> String {
        let id = self.job.id;
        let state = describe(&self.job);
        let logs = format!("Output: fennio jobs logs {id}");
        match (self.outcome, &self.matched) {
            (WaitOutcome::Matched, Some(line)) => {
                format!("{}: {}\n[{state}]", line.number, line.text)
            }
            (WaitOutcome::TimedOut, _) => format!(
                "[{state}] The wait ran out of time.\n{logs}\nWait longer: fennio jobs wait {id} --timeout SECS"
            ),
            _ => format!("[{state}]\n{logs}"),
        }
    }
}

impl Render for JobStopResponse {
    fn render(&self) -> String {
        let id = self.job.id;
        if self.stopped {
            format!("stopped job {id}\nOutput: fennio jobs logs {id}")
        } else {
            format!("{}. There was nothing to stop", describe(&self.job))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn lines_look_as_in_a_terminal() {
        for (raw, shown) in [
            ("plain\ttext", "plain\ttext"),
            ("\x1b[1;31merror\x1b[0m: x", "error: x"),
            ("windows\r", "windows"),
            (" 10%\r 50%\r100%\r", "100%"),
            ("\x1b]8;;http://a\x1b\\link\x1b]8;;\x07!", "link!"),
            ("\x1b(Bset\x08", "set"),
            ("cut\x1b[3", "cut"),
            ("", ""),
        ] {
            assert_eq!(clean(raw.as_bytes()), shown, "{raw:?}");
        }
        assert_eq!(clean(b"bad \xff byte"), "bad \u{fffd} byte");
    }

    #[test]
    fn a_growing_log_is_read_without_losing_parts() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut log = LogReader::open(file.path()).unwrap();
        assert!(!log.advance().unwrap());
        write!(file, "on").unwrap();
        assert!(!log.advance().unwrap());
        assert_eq!(log.line, b"on");
        write!(file, "e\ntwo\nthr").unwrap();
        assert!(log.advance().unwrap());
        assert_eq!((log.line.as_slice(), log.number), (&b"one"[..], 1));
        assert!(log.advance().unwrap());
        assert!(!log.advance().unwrap());
        assert_eq!(log.line, b"thr");
        assert_eq!(log.next_line().unwrap(), Some(3));
        assert_eq!(log.next_line().unwrap(), None);
    }

    #[test]
    fn endless_lines_stay_small() {
        let mut line = Vec::new();
        for i in 0..100_000 {
            append(&mut line, format!("step {i}\r").as_bytes());
        }
        append(&mut line, b"done");
        assert!(line.len() <= MAX_RAW_LINE);
        assert_eq!(clean(&line), "done");

        let mut line = Vec::new();
        for _ in 0..100 {
            append(&mut line, &[b'x'; 10_000]);
        }
        assert_eq!(line.len(), MAX_RAW_LINE);
    }

    #[test]
    fn both_ends_never_overlap() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for i in 1..=10 {
            writeln!(file, "{i}").unwrap();
        }
        let ends = |head, tail| {
            let e = both_ends(file.path(), head, tail).unwrap();
            (e.head.len(), e.omitted, e.tail.len())
        };
        assert_eq!(ends(3, 3), (3, 4, 3));
        assert_eq!(ends(5, 5), (5, 0, 5));
        assert_eq!(ends(8, 8), (8, 0, 2));
        assert_eq!(ends(20, 40), (10, 0, 0));
        assert_eq!(ends(0, 0), (0, 10, 0));
        assert_eq!(ends(0, 1), (0, 9, 1));
    }

    #[test]
    fn a_reused_process_id_is_not_the_command() {
        let now = timefmt::now();
        // Started by the system long ago.
        assert!(!is_command(1, now));
        // This test did start recently, but does not lead its own group or
        // started before the job was recorded.
        assert!(!is_command(std::process::id(), now + 3600));
        assert!(!is_command(u32::MAX, now));
    }
}
