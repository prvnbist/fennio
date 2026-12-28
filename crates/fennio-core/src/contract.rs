//! Requests and responses for every operation. Locked after the foundation:
//! the command line, the MCP server and the docs are all built from these.
//!
//! Paths in responses are relative to the working folder when they are inside
//! it, and absolute otherwise. Line numbers start at 1 and ranges include both
//! ends. Times are RFC 3339 in UTC.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! contract {
    ($($(#[$meta:meta])* $vis:vis $kind:ident $name:ident $body:tt)*) => {$(
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        $(#[$meta])*
        $vis $kind $name $body
    )*};
}

macro_rules! choice {
    ($($(#[$meta:meta])* $vis:vis enum $name:ident $body:tt)*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        $(#[$meta])*
        $vis enum $name $body
    )*};
}

// ---------------------------------------------------------------- shared

contract! {
    /// Which part of a long result to return.
    #[derive(Default)]
    pub struct Page {
        /// Most results to return.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub limit: Option<usize>,
        /// Results to skip first.
        #[serde(default)]
        pub offset: usize,
    }

    /// Present when a response was cut short.
    pub struct Truncation {
        pub shown: usize,
        /// Missing when counting everything would be too slow.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub total: Option<usize>,
        /// Pass this as `offset` to continue. Missing when paging cannot help.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub next_offset: Option<usize>,
    }

    /// One line of a file.
    pub struct Line {
        pub number: usize,
        pub text: String,
        /// True for lines that matched, false for context.
        #[serde(default, skip_serializing_if = "is_false")]
        pub matched: bool,
        /// True when the line was cut because it is very long.
        #[serde(default, skip_serializing_if = "is_false")]
        pub clipped: bool,
    }

    /// A function, type or similar, with the lines it covers.
    pub struct Symbol {
        pub name: String,
        pub kind: SymbolKind,
        pub start: usize,
        pub end: usize,
        /// Enclosing symbols, outermost first, joined with `.`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub parent: Option<String>,
    }

    pub struct SyntaxReport {
        pub status: SyntaxStatus,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub errors: Vec<SyntaxIssue>,
    }

    pub struct SyntaxIssue {
        pub line: usize,
        pub message: String,
    }
}

choice! {
    pub enum EntryKind { File, Dir, Symlink, Other }

    pub enum SymbolKind {
        Function, Method, Class, Struct, Enum, Interface, Trait, Type, Module, Constant,
    }

    pub enum SyntaxStatus {
        /// No errors, or none that this change introduced.
        Clean,
        /// The change introduced errors.
        NewErrors,
        /// The language is not one fennio understands.
        Unsupported,
        /// Syntax support is not built in.
        NotAvailable,
    }
}

// ---------------------------------------------------------------- reading

choice! {
    #[derive(Default)]
    pub enum SortKey { #[default] Path, Modified, Size }

    #[derive(Default)]
    pub enum GrepMode {
        /// Matching lines.
        #[default]
        Content,
        /// Only the names of matching files.
        Files,
        /// The number of matches in each file.
        Count,
    }
}

contract! {
    /// Find files and folders by name.
    #[derive(Default)]
    pub struct FindRequest {
        /// Glob such as `*.rs`, or a regular expression with `regex`. A
        /// pattern without `/` is matched against the name only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pattern: Option<String>,
        /// Folder to search. Defaults to the working folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub path: Option<PathBuf>,
        #[serde(default)]
        pub regex: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub kind: Option<EntryKind>,
        /// Extensions without the dot.
        #[serde(default)]
        pub ext: Vec<String>,
        /// Deepest level to look at. 1 is the folder's own entries.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub depth: Option<usize>,
        /// Changed within a period such as `2h` or `3d`, or since a date.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub newer: Option<String>,
        #[serde(default)]
        pub sort: SortKey,
        /// Include hidden entries.
        #[serde(default)]
        pub hidden: bool,
        /// Include entries that ignore files exclude.
        #[serde(default)]
        pub no_ignore: bool,
        #[serde(default)]
        pub page: Page,
    }

    pub struct FindResponse {
        pub entries: Vec<FoundEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
        /// For example, that ignored files may explain an empty result.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub notes: Vec<String>,
    }

    pub struct FoundEntry {
        pub path: PathBuf,
        pub kind: EntryKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub modified: Option<String>,
    }

    /// Search inside files.
    #[derive(Default)]
    pub struct GrepRequest {
        /// Regular expression, or plain text with `fixed`.
        pub pattern: String,
        /// File or folder to search. Defaults to the working folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub path: Option<PathBuf>,
        /// Only files matching these globs. Prefix with `!` to exclude.
        #[serde(default)]
        pub globs: Vec<String>,
        #[serde(default)]
        pub ignore_case: bool,
        /// Treat the pattern as plain text.
        #[serde(default)]
        pub fixed: bool,
        /// Lines to show around each match.
        #[serde(default)]
        pub context: usize,
        /// Let a match span lines.
        #[serde(default)]
        pub multiline: bool,
        #[serde(default)]
        pub mode: GrepMode,
        /// Show the whole function or type around each match.
        #[serde(default)]
        pub block: bool,
        #[serde(default)]
        pub hidden: bool,
        #[serde(default)]
        pub no_ignore: bool,
        /// Counts matches in `content` mode and files in the other modes.
        #[serde(default)]
        pub page: Page,
    }

    pub struct GrepResponse {
        pub mode: GrepMode,
        pub files: Vec<GrepFile>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub notes: Vec<String>,
    }

    pub struct GrepFile {
        pub path: PathBuf,
        /// Matches in the file, or those seen before a limit was reached.
        /// Missing in `files` mode, which stops at the first match.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub matches: Option<usize>,
        /// Empty unless the mode is `content`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub hits: Vec<GrepHit>,
    }

    /// A run of neighbouring lines holding one or more matches.
    pub struct GrepHit {
        pub lines: Vec<Line>,
        /// The enclosing symbol, when `block` found one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub symbol: Option<Symbol>,
    }

    /// Read parts of files.
    #[derive(Default)]
    pub struct ViewRequest {
        /// Each is `file`, `file:40-90`, `file:40` or `file#symbol`.
        pub targets: Vec<String>,
        /// Show the lines around this one, for a single plain target.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub around: Option<usize>,
        /// Counts lines, for a single target.
        #[serde(default)]
        pub page: Page,
    }

    pub struct ViewResponse {
        pub parts: Vec<ViewPart>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
    }

    pub struct ViewPart {
        pub path: PathBuf,
        /// Pass as `expect_hash` to be sure that the file has not changed.
        pub hash: String,
        pub total_lines: usize,
        pub lines: Vec<Line>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub symbol: Option<Symbol>,
        /// Given when the file is too long to show in full.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub outline: Vec<Symbol>,
    }

    /// Show a folder as a tree.
    #[derive(Default)]
    pub struct TreeRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub path: Option<PathBuf>,
        /// Defaults to 3.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub depth: Option<usize>,
        /// Most entries to show in one folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub entries: Option<usize>,
        #[serde(default)]
        pub hidden: bool,
        #[serde(default)]
        pub no_ignore: bool,
    }

    pub struct TreeResponse {
        pub root: TreeNode,
        /// Counts of what is shown.
        pub files: usize,
        pub dirs: usize,
    }

    pub struct TreeNode {
        pub name: String,
        pub kind: EntryKind,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub children: Vec<TreeNode>,
        /// Entries in this folder that are not shown.
        #[serde(default, skip_serializing_if = "is_zero")]
        pub omitted: usize,
    }

    /// Describe files and folders.
    #[derive(Default)]
    pub struct InfoRequest {
        pub paths: Vec<PathBuf>,
    }

    pub struct InfoResponse {
        pub items: Vec<FileInfo>,
    }

    pub struct FileInfo {
        pub path: PathBuf,
        pub kind: EntryKind,
        pub size: u64,
        pub modified: String,
        /// Permissions such as `644`.
        pub mode: String,
        /// The rest applies to files only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub lines: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub binary: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub line_ending: Option<LineEnding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub link_target: Option<PathBuf>,
    }

    /// List the functions and types in files.
    #[derive(Default)]
    pub struct OutlineRequest {
        pub paths: Vec<PathBuf>,
    }

    pub struct OutlineResponse {
        pub files: Vec<OutlineFile>,
    }

    pub struct OutlineFile {
        pub path: PathBuf,
        pub language: String,
        pub total_lines: usize,
        pub symbols: Vec<Symbol>,
    }
}

choice! {
    pub enum LineEnding { Lf, Crlf, Mixed, None }
}

// ---------------------------------------------------------------- changing

contract! {
    /// Replace one exact piece of text.
    pub struct TextEdit {
        pub old: String,
        pub new: String,
        /// Replace every match. Otherwise `old` must match exactly once.
        #[serde(default)]
        pub all: bool,
    }

    /// Edit one file. All edits apply, or none do.
    pub struct EditRequest {
        pub path: PathBuf,
        /// Applied in order, each to the result of the one before.
        pub edits: Vec<TextEdit>,
        /// Refuse unless the file still has this hash. A prefix of 8 or more
        /// characters is enough.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expect_hash: Option<String>,
        #[serde(default)]
        pub dry_run: bool,
    }

    /// Create a file, or replace one with `overwrite`.
    pub struct WriteRequest {
        pub path: PathBuf,
        pub content: String,
        #[serde(default)]
        pub overwrite: bool,
        /// Create missing parent folders.
        #[serde(default)]
        pub parents: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expect_hash: Option<String>,
        #[serde(default)]
        pub dry_run: bool,
    }

    /// Make the same replacement in many files. Previews unless `apply`.
    #[derive(Default)]
    pub struct ReplaceRequest {
        pub old: String,
        /// With `regex`, `$1` and `${name}` insert captured groups.
        pub new: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub path: Option<PathBuf>,
        #[serde(default)]
        pub regex: bool,
        #[serde(default)]
        pub ignore_case: bool,
        #[serde(default)]
        pub globs: Vec<String>,
        #[serde(default)]
        pub hidden: bool,
        #[serde(default)]
        pub no_ignore: bool,
        #[serde(default)]
        pub apply: bool,
    }

    /// Several changes that succeed or fail together.
    pub struct ApplyRequest {
        pub steps: Vec<Step>,
        #[serde(default)]
        pub dry_run: bool,
    }

    pub struct MkdirRequest {
        pub path: PathBuf,
        /// Create missing parents, and accept a folder that exists.
        #[serde(default)]
        pub parents: bool,
        #[serde(default)]
        pub dry_run: bool,
    }

    pub struct CopyRequest {
        pub from: PathBuf,
        pub to: PathBuf,
        #[serde(default)]
        pub overwrite: bool,
        #[serde(default)]
        pub dry_run: bool,
    }

    pub struct MoveRequest {
        pub from: PathBuf,
        pub to: PathBuf,
        #[serde(default)]
        pub overwrite: bool,
        #[serde(default)]
        pub dry_run: bool,
    }

    /// Move files or folders to the Trash.
    #[derive(Default)]
    pub struct RemoveRequest {
        pub paths: Vec<PathBuf>,
        /// Allow this many files and folders in total. Defaults to 100.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub max_items: Option<usize>,
        #[serde(default)]
        pub dry_run: bool,
    }

    /// What a change did, or would do.
    pub struct ChangeResponse {
        /// Pass to `undo`. Missing when nothing was changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub change_id: Option<i64>,
        /// False for a preview.
        pub applied: bool,
        pub files: Vec<FileChange>,
        /// Present when some files are left out of the list above. They were
        /// still changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub notes: Vec<String>,
    }

    pub struct FileChange {
        pub path: PathBuf,
        pub action: ChangeAction,
        /// Where a copied or moved item came from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub from: Option<PathBuf>,
        /// Unified diff, shortened when long.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub diff: Option<String>,
        #[serde(default, skip_serializing_if = "is_zero")]
        pub replacements: usize,
        /// Hash after the change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub syntax: Option<SyntaxReport>,
    }

    /// List changes made through fennio, newest first.
    #[derive(Default)]
    pub struct HistoryRequest {
        #[serde(default)]
        pub page: Page,
    }

    pub struct HistoryResponse {
        pub changes: Vec<ChangeSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
    }

    pub struct ChangeSummary {
        pub id: i64,
        pub time: String,
        /// The operation, such as `edit`.
        pub operation: String,
        pub summary: String,
        pub files: usize,
        /// The change that undid this one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub undone_by: Option<i64>,
    }

    /// Revert a change. Undoing an undo brings the change back.
    #[derive(Default)]
    pub struct UndoRequest {
        /// Defaults to the newest change in the working folder that is not
        /// undone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub id: Option<i64>,
        /// Undo even if the files changed since.
        #[serde(default)]
        pub force: bool,
        #[serde(default)]
        pub dry_run: bool,
    }

    /// Delete all stored history, checkpoints and logs of finished jobs.
    pub struct ClearRequest {
        /// Must be true.
        pub confirm: bool,
    }

    pub struct ClearResponse {
        pub changes: usize,
        pub checkpoints: usize,
        pub jobs: usize,
        pub bytes_freed: u64,
    }
}

choice! {
    pub enum ChangeAction { Created, Modified, Deleted, Moved, Copied, Trashed, Restored }
}

/// One step of an `apply` plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Edit {
        path: PathBuf,
        edits: Vec<TextEdit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_hash: Option<String>,
    },
    Write {
        path: PathBuf,
        content: String,
        #[serde(default)]
        overwrite: bool,
        #[serde(default)]
        parents: bool,
    },
    Mkdir {
        path: PathBuf,
        #[serde(default)]
        parents: bool,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
        #[serde(default)]
        overwrite: bool,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
        #[serde(default)]
        overwrite: bool,
    },
    Remove {
        path: PathBuf,
    },
}

// ---------------------------------------------------------------- recovering

contract! {
    /// Snapshot a folder.
    #[derive(Default)]
    pub struct CheckpointCreateRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub path: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub label: Option<String>,
        /// Include ignored files such as build output.
        #[serde(default)]
        pub all: bool,
    }

    pub struct Checkpoint {
        pub id: i64,
        pub time: String,
        pub root: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub label: Option<String>,
        pub files: usize,
        pub bytes: u64,
        /// Bytes that really had to be copied. 0 when everything was cloned.
        pub copied_bytes: u64,
        pub all: bool,
    }

    #[derive(Default)]
    pub struct CheckpointListRequest {
        #[serde(default)]
        pub page: Page,
    }

    pub struct CheckpointListResponse {
        pub checkpoints: Vec<Checkpoint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
    }

    /// Compare a folder with a checkpoint.
    #[derive(Default)]
    pub struct CheckpointDiffRequest {
        pub id: i64,
        #[serde(default)]
        pub page: Page,
    }

    /// Bring a folder back to a checkpoint. Previews unless `apply`.
    #[derive(Default)]
    pub struct CheckpointRestoreRequest {
        pub id: i64,
        /// Restore only these files or folders.
        #[serde(default)]
        pub paths: Vec<PathBuf>,
        #[serde(default)]
        pub apply: bool,
        #[serde(default)]
        pub page: Page,
    }

    pub struct CheckpointDiffResponse {
        pub id: i64,
        pub root: PathBuf,
        /// How the folder differs from the checkpoint. `added` means that the
        /// file is new since the checkpoint, so a restore removes it.
        pub changes: Vec<PathDifference>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
        /// True when a restore was carried out.
        pub restored: bool,
        /// Snapshot taken just before restoring. Restore it to go back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub safety_id: Option<i64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub notes: Vec<String>,
    }

    pub struct PathDifference {
        pub path: PathBuf,
        pub status: DifferenceKind,
    }

    /// Run a command with a time limit.
    #[derive(Default)]
    pub struct RunRequest {
        /// The program and its arguments. No shell is involved.
        pub command: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cwd: Option<PathBuf>,
        /// Defaults to 120 in the foreground, and to no limit in the
        /// background.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub timeout_secs: Option<u64>,
        #[serde(default)]
        pub background: bool,
        /// Take a checkpoint of the working folder first.
        #[serde(default)]
        pub checkpoint: bool,
        /// Lines to show from the start. Defaults to 20.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub head: Option<usize>,
        /// Lines to show from the end. Defaults to 40.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub tail: Option<usize>,
    }

    pub struct RunResponse {
        pub job: Job,
        pub head: Vec<String>,
        /// Lines left out between `head` and `tail`. They are in the log.
        pub omitted_lines: usize,
        pub tail: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub checkpoint_id: Option<i64>,
    }

    pub struct Job {
        pub id: i64,
        pub command: Vec<String>,
        pub cwd: PathBuf,
        pub status: JobStatus,
        pub started: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub signal: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pid: Option<u32>,
        /// The complete output, standard output and error combined.
        pub log: PathBuf,
    }

    #[derive(Default)]
    pub struct JobListRequest {
        /// Include finished jobs.
        #[serde(default)]
        pub all: bool,
        #[serde(default)]
        pub page: Page,
    }

    pub struct JobListResponse {
        pub jobs: Vec<Job>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
    }

    /// Read a job's output. Shows the end unless `page` is given.
    #[derive(Default)]
    pub struct JobLogsRequest {
        pub id: i64,
        /// Only lines matching this regular expression.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub grep: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub tail: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub page: Option<Page>,
    }

    pub struct JobLogsResponse {
        pub job: Job,
        pub lines: Vec<Line>,
        pub total_lines: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub truncation: Option<Truncation>,
    }

    /// Wait until a job ends, or until its output matches.
    #[derive(Default)]
    pub struct JobWaitRequest {
        pub id: i64,
        /// Return as soon as a line matches this regular expression.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub pattern: Option<String>,
        /// Defaults to 60.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub timeout_secs: Option<u64>,
    }

    pub struct JobWaitResponse {
        pub job: Job,
        /// Why the wait ended.
        pub outcome: WaitOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub matched: Option<Line>,
    }

    #[derive(Default)]
    pub struct JobStopRequest {
        pub id: i64,
    }

    pub struct JobStopResponse {
        pub job: Job,
        /// False when it had already ended.
        pub stopped: bool,
    }
}

choice! {
    pub enum DifferenceKind { Added, Modified, Deleted }
    pub enum JobStatus {
        Running,
        Exited,
        Signaled,
        TimedOut,
        Stopped,
        /// The process is gone and its result was never recorded.
        Lost,
    }
    pub enum WaitOutcome { Ended, Matched, TimedOut }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}
