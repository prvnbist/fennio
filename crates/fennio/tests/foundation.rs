mod common;

use common::Sandbox;

#[test]
fn help_lists_every_command() {
    let help = Sandbox::new().run(&["--help"]).ok().stdout;
    for name in [
        "find",
        "grep",
        "view",
        "outline",
        "tree",
        "info",
        "edit",
        "write",
        "replace",
        "apply",
        "mkdir",
        "cp",
        "mv",
        "rm",
        "history",
        "undo",
        "checkpoint",
        "run",
        "jobs",
        "guide",
        "setup",
        "mcp",
    ] {
        assert!(
            help.lines()
                .any(|l| l.trim_start().starts_with(&format!("{name} "))),
            "{name} is missing"
        );
    }
    assert!(!help.contains("supervise"));
}

#[test]
fn bad_usage_exits_with_2() {
    let s = Sandbox::new();
    let plain = s.run(&["grep"]);
    assert_eq!((plain.code, plain.stdout.as_str()), (2, ""));
    let json = s.run(&["--json", "grep"]);
    assert_eq!(json.code, 2);
    assert_eq!(json.json()["error"]["code"], "invalid_input");
}

#[test]
fn a_broken_plan_is_explained() {
    let outcome = Sandbox::new().run_with(&["--json", "apply"], r#"{"steps": [{"op": "eat"}]}"#);
    assert_eq!(outcome.code, 2);
    let message = outcome.json()["error"]["message"].to_string();
    assert!(message.contains("eat"), "{message}");
}
