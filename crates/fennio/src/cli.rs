//! Every command and option. The docs reference is generated from the help
//! text here.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use fennio_core::contract::{EntryKind, GrepMode, Page, SortKey};

/// File tools for AI agents
///
/// Search, read and change files with short output, safe edits and undo.
/// Exit codes: 0 success, 1 nothing found, 2 bad usage, 3 failed.
#[derive(Debug, Parser)]
#[command(name = "fennio", version, max_term_width = 100)]
pub struct Cli {
    /// Print the result, or the error, as JSON
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Find files and folders by name
    Find(FindArgs),
    /// Search inside files
    Grep(GrepArgs),
    /// Read files, line ranges or symbols
    View(ViewArgs),
    /// List the functions and types in files
    Outline(OutlineArgs),
    /// Show a folder as a tree
    Tree(TreeArgs),
    /// Show size, type, line count and hash
    Info(InfoArgs),

    /// Replace exact text in one file
    Edit(EditArgs),
    /// Create a file from standard input
    Write(WriteArgs),
    /// Make the same replacement in many files (preview unless --apply)
    Replace(ReplaceArgs),
    /// Make several changes that succeed or fail together
    Apply(ApplyArgs),
    /// Create a folder
    Mkdir(MkdirArgs),
    /// Copy a file or folder
    Cp(CopyArgs),
    /// Move or rename a file or folder
    Mv(MoveArgs),
    /// Move files or folders to the Trash
    Rm(RemoveArgs),

    /// List changes made with fennio, newest first
    History(HistoryArgs),
    /// Revert a change
    Undo(UndoArgs),
    /// Snapshot a folder and restore it later
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCommand,
    },
    /// Run a command with a time limit and short output
    Run(RunArgs),
    /// Manage commands started with `run`
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },

    /// Print short instructions for agents
    Guide,
    /// Show how to connect an agent (changes nothing unless --apply)
    Setup(SetupArgs),
    /// Serve the tools over MCP on standard input and output
    Mcp(McpArgs),

    /// Watch a background job. Started by `run --bg`.
    #[command(hide = true)]
    Supervise(SuperviseArgs),
    /// Answer a Claude Code hook. Installed by `setup claude --hook`.
    #[command(hide = true)]
    Hook,
}

#[derive(Debug, Args)]
pub struct PageArgs {
    /// Most results to show
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Results to skip first
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub offset: usize,
}

impl From<PageArgs> for Page {
    fn from(args: PageArgs) -> Self {
        Self {
            limit: args.limit,
            offset: args.offset,
        }
    }
}

#[derive(Debug, Args)]
pub struct IgnoreArgs {
    /// Include hidden files
    #[arg(long)]
    pub hidden: bool,
    /// Include files that .gitignore excludes
    #[arg(long)]
    pub no_ignore: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum KindArg {
    #[value(alias = "f")]
    File,
    #[value(alias = "d")]
    Dir,
    #[value(alias = "l")]
    Symlink,
}

impl From<KindArg> for EntryKind {
    fn from(kind: KindArg) -> Self {
        match kind {
            KindArg::File => Self::File,
            KindArg::Dir => Self::Dir,
            KindArg::Symlink => Self::Symlink,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SortArg {
    Path,
    Modified,
    Size,
}

impl From<SortArg> for SortKey {
    fn from(sort: SortArg) -> Self {
        match sort {
            SortArg::Path => Self::Path,
            SortArg::Modified => Self::Modified,
            SortArg::Size => Self::Size,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Content,
    Files,
    Count,
}

impl From<ModeArg> for GrepMode {
    fn from(mode: ModeArg) -> Self {
        match mode {
            ModeArg::Content => Self::Content,
            ModeArg::Files => Self::Files,
            ModeArg::Count => Self::Count,
        }
    }
}

#[derive(Debug, Args)]
pub struct FindArgs {
    /// Glob such as '*.rs'. Without a slash it matches the name only, and
    /// without a capital letter it ignores case
    pub pattern: Option<String>,
    /// Folder to search [default: current folder]
    pub path: Option<PathBuf>,
    /// Treat the pattern as a regular expression
    #[arg(long)]
    pub regex: bool,
    /// Only this kind of entry
    #[arg(long = "type", value_enum, value_name = "KIND")]
    pub kind: Option<KindArg>,
    /// Only these extensions, separated by commas
    #[arg(long, value_delimiter = ',')]
    pub ext: Vec<String>,
    /// Deepest level to look at
    #[arg(long, value_name = "N")]
    pub depth: Option<usize>,
    /// Changed within a period such as 2h or 3d, or since a date
    #[arg(long, value_name = "WHEN")]
    pub newer: Option<String>,
    /// Order of the results. Size and time put the largest and newest first
    #[arg(long, value_enum, default_value = "path")]
    pub sort: SortArg,
    #[command(flatten)]
    pub ignore: IgnoreArgs,
    #[command(flatten)]
    pub page: PageArgs,
}

#[derive(Debug, Args)]
pub struct GrepArgs {
    /// Regular expression to look for
    pub pattern: String,
    /// File or folder to search [default: current folder]
    pub path: Option<PathBuf>,
    /// Only files matching this glob. Repeat for more; prefix with ! to exclude
    #[arg(long, short = 'g', value_name = "GLOB")]
    pub glob: Vec<String>,
    /// Ignore upper and lower case
    #[arg(long, short = 'i')]
    pub ignore_case: bool,
    /// Treat the pattern as plain text
    #[arg(long, short = 'F')]
    pub fixed: bool,
    /// Lines to show around each match
    #[arg(long, short = 'C', value_name = "N", default_value_t = 0)]
    pub context: usize,
    /// Let a match span lines
    #[arg(long, short = 'U')]
    pub multiline: bool,
    /// What to show
    #[arg(long, value_enum, default_value = "content")]
    pub mode: ModeArg,
    /// Show the whole function or type around each match
    #[arg(long)]
    pub block: bool,
    #[command(flatten)]
    pub ignore: IgnoreArgs,
    #[command(flatten)]
    pub page: PageArgs,
}

#[derive(Debug, Args)]
pub struct ViewArgs {
    /// file, file:40-90, file:40 or file#symbol
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,
    /// Show the lines around this one
    #[arg(long, value_name = "LINE")]
    pub around: Option<usize>,
    #[command(flatten)]
    pub page: PageArgs,
}

#[derive(Debug, Args)]
pub struct OutlineArgs {
    #[arg(required = true, value_name = "FILE")]
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Args)]
pub struct TreeArgs {
    /// Folder to show [default: current folder]
    pub path: Option<PathBuf>,
    /// Deepest level to show [default: 3]
    #[arg(long, value_name = "N")]
    pub depth: Option<usize>,
    /// Most entries to show in one folder [default: 40]
    #[arg(long, value_name = "N")]
    pub entries: Option<usize>,
    #[command(flatten)]
    pub ignore: IgnoreArgs,
}

#[derive(Debug, Args)]
pub struct InfoArgs {
    #[arg(required = true, value_name = "PATH")]
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub file: PathBuf,
    /// Text to replace. Must match exactly once unless --all
    #[arg(
        long,
        allow_hyphen_values = true,
        required_unless_present = "stdin_json"
    )]
    pub old: Option<String>,
    /// Text to put in its place
    #[arg(
        long,
        allow_hyphen_values = true,
        required_unless_present = "stdin_json"
    )]
    pub new: Option<String>,
    /// Replace every match
    #[arg(long)]
    pub all: bool,
    /// Read edits from standard input: [{"old": "a", "new": "b", "all": false}]
    #[arg(long, conflicts_with_all = ["old", "new", "all"])]
    pub stdin_json: bool,
    /// Refuse if the file no longer has this hash
    #[arg(long, value_name = "HASH")]
    pub expect_hash: Option<String>,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct WriteArgs {
    pub file: PathBuf,
    /// Replace the file if it exists
    #[arg(long)]
    pub overwrite: bool,
    /// Create missing parent folders
    #[arg(long, short = 'p')]
    pub parents: bool,
    /// Refuse if the file no longer has this hash
    #[arg(long, value_name = "HASH")]
    pub expect_hash: Option<String>,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct ReplaceArgs {
    /// Text to replace
    pub old: String,
    /// Text to put in its place. With --regex, $1 inserts a group
    pub new: String,
    /// File or folder to change [default: current folder]
    pub path: Option<PathBuf>,
    /// Treat OLD as a regular expression
    #[arg(long)]
    pub regex: bool,
    /// Ignore upper and lower case
    #[arg(long, short = 'i')]
    pub ignore_case: bool,
    /// Only files matching this glob. Repeat for more; prefix with ! to exclude
    #[arg(long, short = 'g', value_name = "GLOB")]
    pub glob: Vec<String>,
    #[command(flatten)]
    pub ignore: IgnoreArgs,
    /// Make the change
    #[arg(long)]
    pub apply: bool,
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// File holding the JSON plan [default: standard input]
    pub plan: Option<PathBuf>,
    /// Show the changes without making them
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct MkdirArgs {
    pub path: PathBuf,
    /// Create missing parents, and accept a folder that exists
    #[arg(long, short = 'p')]
    pub parents: bool,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct CopyArgs {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Replace the destination if it exists
    #[arg(long)]
    pub overwrite: bool,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
    /// Accepted out of habit. Folders are always copied whole
    #[arg(short = 'r', short_alias = 'R', hide = true)]
    pub recursive: bool,
}

#[derive(Debug, Args)]
pub struct MoveArgs {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Replace the destination if it exists
    #[arg(long)]
    pub overwrite: bool,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    #[arg(required = true, value_name = "PATH")]
    pub paths: Vec<PathBuf>,
    /// Allow this many files and folders in total [default: 100]
    #[arg(long, value_name = "N")]
    pub max_items: Option<usize>,
    /// Show what would be removed
    #[arg(long)]
    pub dry_run: bool,
    /// Accepted out of habit. Folders are always removed whole
    #[arg(short = 'r', short_alias = 'R', hide = true)]
    pub recursive: bool,
    /// Accepted out of habit. Changes nothing
    #[arg(short = 'f', hide = true)]
    pub force: bool,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct HistoryArgs {
    #[command(subcommand)]
    pub command: Option<HistoryCommand>,
    #[command(flatten)]
    pub page: PageArgs,
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Delete all stored history, checkpoints and logs
    Clear {
        /// Confirm. Nothing can be undone afterwards
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
pub struct UndoArgs {
    /// Change to revert [default: the newest one in this folder]
    pub id: Option<i64>,
    /// Undo even if the files changed since
    #[arg(long)]
    pub force: bool,
    /// Show the change without making it
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Subcommand)]
pub enum CheckpointCommand {
    /// Take a snapshot
    Create {
        /// Folder to snapshot [default: current folder]
        path: Option<PathBuf>,
        /// A name to recognise it by
        #[arg(long)]
        label: Option<String>,
        /// Include files that .gitignore excludes
        #[arg(long)]
        all: bool,
    },
    /// List snapshots, newest first
    List {
        #[command(flatten)]
        page: PageArgs,
    },
    /// Show what changed since a snapshot
    Diff {
        id: i64,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Bring a folder back to a snapshot (preview unless --apply)
    Restore {
        id: i64,
        /// Restore only these files or folders
        paths: Vec<PathBuf>,
        /// Make the change
        #[arg(long)]
        apply: bool,
        #[command(flatten)]
        page: PageArgs,
    },
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The program and its arguments, after --
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub command: Vec<String>,
    /// Stop after this many seconds [default: 120, or none with --bg]
    #[arg(long, value_name = "SECS")]
    pub timeout: Option<u64>,
    /// Folder to run in [default: current folder]
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Keep running in the background and return at once
    #[arg(long)]
    pub bg: bool,
    /// Take a checkpoint of the folder first
    #[arg(long)]
    pub checkpoint: bool,
    /// Lines to show from the start [default: 20]
    #[arg(long, value_name = "N")]
    pub head: Option<usize>,
    /// Lines to show from the end [default: 40]
    #[arg(long, value_name = "N")]
    pub tail: Option<usize>,
}

#[derive(Debug, Subcommand)]
pub enum JobsCommand {
    /// List running jobs
    List {
        /// Include finished jobs
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Read a job's output. Shows the end unless --offset or --limit is given
    Logs {
        id: i64,
        /// Only lines matching this regular expression
        #[arg(long, value_name = "REGEX")]
        grep: Option<String>,
        /// Lines to show from the end
        #[arg(long, value_name = "N", conflicts_with_all = ["limit", "offset"])]
        tail: Option<usize>,
        /// Most lines to show
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// Lines to skip first
        #[arg(long, value_name = "N")]
        offset: Option<usize>,
    },
    /// Wait until a job ends or its output matches
    Wait {
        id: i64,
        /// Return as soon as a line matches this regular expression
        #[arg(long = "for", value_name = "REGEX")]
        pattern: Option<String>,
        /// Give up waiting after this many seconds [default: 60]
        #[arg(long, value_name = "SECS")]
        timeout: Option<u64>,
    },
    /// Stop a job and everything it started
    Stop { id: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agent {
    Claude,
    Codex,
    Cursor,
    ClaudeDesktop,
}

#[derive(Debug, Args)]
pub struct SetupArgs {
    pub agent: Agent,
    /// Write the configuration. The old version is kept
    #[arg(long)]
    pub apply: bool,
    /// Also add the MCP server. Claude Desktop always gets it
    #[arg(long)]
    pub mcp: bool,
    /// Also block plain `rm` in favour of `fennio rm` (Claude Code only)
    #[arg(long)]
    pub hook: bool,
}

#[derive(Debug, Args)]
pub struct McpArgs {
    /// Folder the client may use. Repeat for more [default: current folder]
    #[arg(long, value_name = "DIR")]
    pub root: Vec<PathBuf>,
    /// Refuse every change
    #[arg(long, conflicts_with = "allow_run")]
    pub read_only: bool,
    /// Offer `run` and `jobs`. Commands can reach outside the root folders
    #[arg(long)]
    pub allow_run: bool,
}

#[derive(Debug, Args)]
pub struct SuperviseArgs {
    pub id: i64,
    #[arg(long)]
    pub timeout: Option<u64>,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn habits_from_rm_are_accepted() {
        let cli = Cli::try_parse_from(["fennio", "rm", "-rf", "a", "b"]).unwrap();
        assert!(matches!(cli.command, Command::Rm(a) if a.paths.len() == 2));
    }

    #[test]
    fn run_passes_everything_after_the_dashes() {
        let cli = Cli::try_parse_from([
            "fennio",
            "run",
            "--timeout",
            "5",
            "--",
            "ls",
            "--json",
            "-la",
        ])
        .unwrap();
        assert!(!cli.json);
        assert!(matches!(cli.command, Command::Run(a) if a.command == ["ls", "--json", "-la"]));
    }
}
