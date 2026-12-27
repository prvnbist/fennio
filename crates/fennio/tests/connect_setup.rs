//! `setup` on realistic configurations, in a stand-in home folder.

mod common;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

use common::{Outcome, Sandbox, program};
use fennio_core::store::{PathState, Store};
use serde_json::{Value, json};

const CLAUDE_STATE: &str = r#"{
  "numStartups": 412,
  "bigNumber": 123456789012345678901234567890,
  "tipsHistory": {"new-user-warmup": 3, "plan-mode": 398},
  "mcpServers": {
    "github": {
      "type": "http",
      "url": "https://example.com/mcp"
    }
  },
  "projects": {
    "/Users/me/app": {"allowedTools": [], "history": [{"display": "say \"}\" and {"}]}
  },
  "userID": "abc"
}
"#;

const CLAUDE_SETTINGS: &str = r#"{
    "permissions": {
        "allow": ["Bash(npm test:*)"]
    },
    "hooks": {
        "PostToolUse": [
            {"matcher": "Write", "hooks": [{"type": "command", "command": "prettier"}]}
        ],
        "PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "~/bin/check"}]}
        ]
    },
    "model": "opus"
}
"#;

const CODEX_CONFIG: &str = r#"# My settings
model = "gpt-5"   # the good one
approval_policy = "on-request"

[projects."/Users/me/app"]
trust_level = "trusted"

# Docs lookup
[mcp_servers.context7]
command = "npx"
args = ["-y", "@upstash/context7-mcp"]

[tui]
notifications = true
"#;

const DESKTOP_CONFIG: &str = r#"{
  "globalShortcut": "Cmd+Shift+Space",
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/Users/me/Desktop"]
    }
  }
}"#;

fn setup_command(s: &Sandbox, args: &[&str]) -> Command {
    let mut command = s.command();
    command
        .arg("setup")
        .args(args)
        // These would point outside the stand-in home.
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env("PATH", program().parent().unwrap());
    command
}

fn finish(mut command: Command) -> Outcome {
    let output = command.output().unwrap();
    Outcome {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn setup(s: &Sandbox, args: &[&str]) -> Outcome {
    finish(setup_command(s, args))
}

fn put(path: &Path, text: &str) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    path.to_owned()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn json_file(path: &Path) -> Value {
    serde_json::from_str(&text(path)).unwrap()
}

/// `after` is `before` with lines added, and at most a comma on others.
#[track_caller]
fn only_added(before: &str, after: &str) {
    let bare = |l: &str| l.trim_end_matches(',').to_owned();
    let mut lines = after.lines().map(bare);
    for line in before.lines().map(bare) {
        assert!(
            lines.any(|l| l == line),
            "{line:?} was changed or moved in:\n{after}"
        );
    }
}

/// Runs twice: the second time must change nothing.
#[track_caller]
fn apply_twice(s: &Sandbox, args: &[&str], files: &[&Path]) -> Outcome {
    let args = [args, &["--apply"]].concat();
    let first = setup(s, &args).ok();
    let read = || files.iter().map(|f| text(f)).collect::<Vec<_>>();
    let before = read();
    let second = setup(s, &args).ok();
    assert_eq!(read(), before);
    assert_eq!(second.stdout.matches("Already set up").count(), files.len());
    assert!(!second.stdout.contains("Written"), "{second:?}");
    first
}

#[test]
fn nothing_is_written_without_apply() {
    let s = Sandbox::new();
    for agent in ["claude", "codex", "cursor", "claude-desktop"] {
        let out = setup(&s, &[agent, "--mcp"]).ok().stdout;
        assert!(out.contains("Would create"), "{out}");
        assert!(out.contains(program().to_str().unwrap()), "{out}");
        assert!(out.contains("--apply"), "{out}");
    }
    let out = setup(&s, &["claude", "--hook"]).ok().stdout;
    assert!(out.contains("settings.json") && out.contains("PreToolUse"));
    assert_eq!(fs::read_dir(&s.home).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&s.work).unwrap().count(), 0);
}

#[test]
fn agents_with_a_shell_get_the_instructions_only() {
    let s = Sandbox::new();
    for agent in ["claude", "codex", "cursor"] {
        let report = setup(&s, &[agent, "--apply", "--json"]).ok().json();
        let files = report["files"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{report}");
        assert!(
            files[0]["content"]
                .as_str()
                .unwrap()
                .contains("fennio:start")
        );
    }
    assert!(!s.home.join(".claude.json").exists());
    assert!(!s.home.join(".codex/config.toml").exists());
    assert!(!s.work.join(".cursor/mcp.json").exists());
}

#[test]
fn claude_keeps_what_is_there() {
    let s = Sandbox::new();
    let state = put(&s.home.join(".claude.json"), CLAUDE_STATE);
    let settings = put(&s.home.join(".claude/settings.json"), CLAUDE_SETTINGS);
    let memory = put(&s.home.join(".claude/CLAUDE.md"), "# Mine\n\nBe brief.");
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).unwrap();
    let args = ["claude", "--mcp", "--hook"];
    apply_twice(&s, &args, &[&state, &settings, &memory]);

    only_added(CLAUDE_STATE, &text(&state));
    let server = &json_file(&state)["mcpServers"]["fennio"];
    assert_eq!(
        *server,
        json!({"type": "stdio", "command": program(), "args": ["mcp"]})
    );
    let mode = fs::metadata(&state).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let after = json_file(&settings);
    let groups = after["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["hooks"][0]["command"], "~/bin/check");
    let command = groups[1]["hooks"][0]["command"].as_str().unwrap();
    assert!(command.ends_with("fennio hook"), "{command}");
    assert_eq!(after["hooks"]["PostToolUse"][0]["matcher"], "Write");
    assert_eq!(after["model"], "opus");
    assert!(text(&settings).contains("\n    \"permissions\": {\n        \"allow\": [\"Bash"));

    let after = text(&memory);
    assert!(after.starts_with("# Mine\n\nBe brief.\n\n<!-- fennio:start"));
    assert!(after.contains("fennio undo ID"));
}

#[test]
fn an_update_replaces_only_our_part() {
    let s = Sandbox::new();
    let state = put(
        &s.home.join(".claude.json"),
        r#"{"mcpServers":{"fennio":{"command":"/old/fennio","args":["mcp","--allow-run"],"env":{"A":"1"}},"b":{}}}"#,
    );
    let settings = put(
        &s.home.join(".claude/settings.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"'/old dir/fennio' hook","timeout":3}]}]}}"#,
    );
    let memory = put(
        &s.home.join(".claude/CLAUDE.md"),
        "before\n<!-- fennio:start -->\nold text\n<!-- fennio:end -->\nafter\n",
    );
    let args = ["claude", "--mcp", "--hook"];
    apply_twice(&s, &args, &[&state, &settings, &memory]);

    let server = &json_file(&state)["mcpServers"]["fennio"];
    assert_eq!(server["command"], json!(program()));
    assert_eq!(server["args"], json!(["mcp", "--allow-run"]));
    assert_eq!(server["env"]["A"], "1");
    let groups = &json_file(&settings)["hooks"]["PreToolUse"];
    assert_eq!(groups.as_array().unwrap().len(), 1);
    assert_eq!(groups[0]["hooks"][0]["timeout"], 3);
    let after = text(&memory);
    assert!(after.starts_with("before\n") && after.ends_with("-->\nafter\n"));
    assert!(!after.contains("old text"));
}

#[test]
fn codex_keeps_comments_and_order() {
    for crlf in [false, true] {
        let s = Sandbox::new();
        let before = if crlf {
            CODEX_CONFIG.replace('\n', "\r\n")
        } else {
            CODEX_CONFIG.to_owned()
        };
        let config = put(&s.home.join(".codex/config.toml"), &before);
        let memory = s.home.join(".codex/AGENTS.md");
        apply_twice(&s, &["codex", "--mcp"], &[&config, &memory]);

        let after = text(&config);
        only_added(&before, &after);
        let newline = if crlf { "\r\n" } else { "\n" };
        assert!(after.contains(&format!("[mcp_servers.fennio]{newline}command = ")));
        assert_eq!(crlf, !after.replace("\r\n", "").contains('\n'));
        assert!(after.contains("args = [\"mcp\"]"));
        assert!(text(&memory).starts_with("<!-- fennio:start"));
    }
}

#[test]
fn cursor_is_set_up_for_the_project() {
    let s = Sandbox::new();
    let config = s.file(
        ".cursor/mcp.json",
        "{\n  \"mcpServers\": {\n    \"db\": { \"command\": \"db-mcp\" }\n  }\n}\n",
    );
    let before = text(&config);
    let rule = s.work.join(".cursor/rules/fennio.mdc");
    apply_twice(&s, &["cursor", "--mcp"], &[&config, &rule]);

    only_added(&before, &text(&config));
    let server = &json_file(&config)["mcpServers"]["fennio"];
    assert_eq!(server["type"], "stdio");
    assert_eq!(
        server["args"],
        json!(["mcp", "--root", "${workspaceFolder}"])
    );
    let rule = text(&rule);
    assert!(rule.starts_with("---\ndescription: "));
    assert!(rule.contains("\nalwaysApply: true\n---\n<!-- fennio:start"));
    assert_eq!(fs::read_dir(&s.home).unwrap().count(), 0);
}

#[test]
fn claude_desktop_gets_the_folder() {
    let s = Sandbox::new();
    let config = put(
        &s.home
            .join("Library/Application Support/Claude/claude_desktop_config.json"),
        DESKTOP_CONFIG,
    );
    apply_twice(&s, &["claude-desktop"], &[&config]);
    only_added(DESKTOP_CONFIG, &text(&config));
    let args = |config: &Path| json_file(config)["mcpServers"]["fennio"]["args"].clone();
    assert_eq!(args(&config), json!(["mcp", "--root", s.work]));

    // From another folder, that one is added.
    let other = s.work.join("other");
    fs::create_dir(&other).unwrap();
    let mut again = setup_command(&s, &["claude-desktop", "--apply"]);
    again.current_dir(&other);
    finish(again).ok();
    assert_eq!(
        args(&config),
        json!(["mcp", "--root", s.work, "--root", other])
    );

    // The whole home folder is too much.
    let mut wide = setup_command(&s, &["claude-desktop"]);
    wide.current_dir(&s.home);
    assert_eq!(finish(wide).code, 2);
}

#[test]
fn a_broken_file_stops_everything() {
    let broken = [
        ("claude", ".claude.json", "{\"a\": 1,"),
        ("claude", ".claude.json", "[]"),
        ("claude", ".claude.json", "{\"mcpServers\": []}"),
        ("claude", ".claude/CLAUDE.md", "<!-- fennio:start -->\n"),
        ("claude", ".claude/settings.json", "{\"hooks\": }"),
        ("codex", ".codex/config.toml", "model = \n"),
        ("codex", ".codex/config.toml", "mcp_servers = 3\n"),
        (
            "claude-desktop",
            "Library/Application Support/Claude/claude_desktop_config.json",
            "// note\n{}",
        ),
    ];
    for (agent, file, content) in broken {
        let s = Sandbox::new();
        let path = put(&s.home.join(file), content);
        let mut args = vec![agent, "--mcp", "--apply"];
        if agent == "claude" {
            args.push("--hook");
        }
        let out = setup(&s, &args);
        assert_ne!(out.code, 0, "{file}: {out:?}");
        assert!(out.stderr.contains(file), "{out:?}");
        assert_eq!(text(&path), content);
        for other in [".claude.json", ".claude/CLAUDE.md", ".codex/AGENTS.md"] {
            assert!(other == file || !s.home.join(other).exists(), "{other}");
        }
    }
}

#[test]
fn changes_are_recorded_for_undo() {
    let s = Sandbox::new();
    let state = put(&s.home.join(".claude.json"), CLAUDE_STATE);
    let mut command = setup_command(&s, &["claude", "--mcp", "--apply", "--json"]);
    command.env("PATH", "/nowhere");
    let report = finish(command).ok().json();
    assert_eq!(report["applied"], true);
    assert_eq!(report["files"][0]["action"], "update");
    assert_eq!(report["files"][1]["action"], "create");
    // The build folder is not on this PATH.
    assert!(report["notes"].to_string().contains("not on your PATH"));

    let store = Store::open(&s.data).unwrap();
    let change = |i: usize| {
        let id = report["files"][i]["change_id"].as_i64().unwrap();
        store.change(id).unwrap()
    };
    let update = change(0);
    assert!(update.finished);
    assert_eq!(update.items[0].path, state);
    let PathState::File { hash, .. } = &update.items[0].before else {
        panic!("{update:?}")
    };
    assert_eq!(store.get_blob(hash).unwrap(), CLAUDE_STATE.as_bytes());
    assert_eq!(update.items[0].after, store.capture(&state).unwrap());
    // The new folder comes before the file in it.
    let create = change(1);
    assert_eq!(create.items[0].path, s.home.join(".claude"));
    assert_eq!(create.items[1].before, PathState::Absent);
    for item in &create.items {
        assert_eq!(item.after, store.capture(&item.path).unwrap());
    }
}

#[test]
fn links_and_custom_folders_are_followed() {
    let s = Sandbox::new();
    let real = put(&s.home.join("dotfiles/CLAUDE.md"), "# Mine\n");
    fs::create_dir(s.home.join(".claude")).unwrap();
    symlink(&real, s.home.join(".claude/CLAUDE.md")).unwrap();
    setup(&s, &["claude", "--apply"]).ok();
    assert!(text(&real).contains("fennio:start"));
    assert!(s.home.join(".claude/CLAUDE.md").is_symlink());

    let custom = s.home.join("custom");
    let mut command = setup_command(&s, &["claude", "--mcp", "--apply"]);
    command.env("CLAUDE_CONFIG_DIR", &custom);
    finish(command).ok();
    assert!(custom.join(".claude.json").exists() && custom.join("CLAUDE.md").exists());
    let mut command = setup_command(&s, &["codex", "--mcp", "--apply"]);
    command.env("CODEX_HOME", &custom);
    finish(command).ok();
    assert!(custom.join("config.toml").exists());
}

#[test]
fn undo_reverts_each_file() {
    let s = Sandbox::new();
    let state = put(&s.home.join(".claude.json"), CLAUDE_STATE);
    let args = ["claude", "--mcp", "--apply", "--json"];
    let report = setup(&s, &args).ok().json();
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        s.run(&["undo", &file["change_id"].to_string()]).ok();
    }
    assert_eq!(text(&state), CLAUDE_STATE);
    assert!(!s.home.join(".claude").exists());
}

#[test]
fn the_hook_is_for_claude_code_only() {
    let out = setup(&Sandbox::new(), &["codex", "--hook"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("Claude Code only"));
}

#[test]
fn the_guide_prints_text_and_json() {
    let s = Sandbox::new();
    let out = s.run(&["guide"]).ok().stdout;
    for step in [
        "fennio checkpoint create",
        "fennio grep getUser src --block",
        "fennio replace getUser fetchUser src\n",
        "fennio replace getUser fetchUser src --apply",
        "fennio run --timeout 120 -- npm test",
        "fennio undo ID",
    ] {
        assert!(out.replace("  # preview", "").contains(step), "{step}");
    }
    let json = s.run(&["guide", "--json"]).ok().json();
    assert_eq!(json["example"]["commands"][0], "fennio checkpoint create");
    assert!(json["situations"][0]["when"].is_string());
}
