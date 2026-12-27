//! Answers Claude Code's hook before a shell command runs. Phase D builds it.

/// Reads the hook's JSON from standard input and returns the exit code. A
/// problem in here must never block the agent, so the default is to allow.
pub fn run() -> i32 {
    0
}
