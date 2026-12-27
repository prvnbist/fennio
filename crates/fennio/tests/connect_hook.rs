//! The hook as Claude Code calls it. The many forms of `rm` are tested next to
//! the code that finds them.

mod common;

use common::{Outcome, Sandbox};
use serde_json::json;

/// The input from the Claude Code documentation, with another command.
fn ask(command: &str) -> Outcome {
    let input = json!({
        "session_id": "abc123",
        "transcript_path": "/home/user/.claude/projects/x/transcript.jsonl",
        "cwd": "/home/user/my-project",
        "permission_mode": "default",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": command, "description": "Test", "timeout": 120_000},
        "tool_use_id": "toolu_01ABC123"
    });
    Sandbox::new().run_with(&["hook"], &input.to_string())
}

#[test]
fn rm_is_refused_with_a_way_forward() {
    for command in ["rm -rf build", "cd a && sudo /bin/rm b", "ls | xargs rm"] {
        let answer = ask(command).ok().json();
        let decision = &answer["hookSpecificOutput"];
        assert_eq!(decision["hookEventName"], "PreToolUse");
        assert_eq!(decision["permissionDecision"], "deny");
        let reason = decision["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains("fennio rm"));
    }
}

#[test]
fn everything_else_passes_in_silence() {
    for command in [
        "git rm a",
        "npm rm a",
        "docker rm a",
        "echo \"rm\"",
        "rmdir a",
        "grep rm a",
    ] {
        let out = ask(command).ok();
        assert_eq!((out.stdout.as_str(), out.stderr.as_str()), ("", ""));
    }
}

#[test]
fn a_problem_allows_the_command() {
    for input in ["", "{", "{}", "\u{0}", "{\"tool_name\": \"Bash\"}"] {
        let out = Sandbox::new().run_with(&["hook"], input).ok();
        assert_eq!(out.stdout, "", "{input}");
    }
}
