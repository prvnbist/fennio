//! A client that talks to `fennio mcp` over real standard input and output.

mod common;

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};

use common::Sandbox;
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(20);

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: i64,
}

#[derive(Debug)]
struct Reply {
    failed: bool,
    text: String,
}

impl Client {
    fn start(sandbox: &Sandbox, args: &[&str]) -> Self {
        let mut client = Self::connect(sandbox, args);
        let hello = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"},
            }),
        );
        assert_eq!(hello["serverInfo"]["name"], "fennio");
        assert!(hello["instructions"].as_str().unwrap().contains("fennio"));
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn connect(sandbox: &Sandbox, args: &[&str]) -> Self {
        let mut child = sandbox
            .command()
            .arg("mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            input: child.stdin.take(),
            child,
            lines,
            next_id: 0,
        }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn ask(&mut self, method: &str, params: Value) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    /// The next message. Anything else on standard output fails the test.
    fn receive(&self) -> Value {
        let line = self.lines.recv_timeout(PATIENCE).expect("no answer");
        let message: Value = serde_json::from_str(&line)
            .unwrap_or_else(|_| panic!("not the protocol on standard output: {line}"));
        assert_eq!(message["jsonrpc"], "2.0");
        message
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.ask(method, params);
        let mut answer = self.receive();
        assert_eq!(answer["id"], id);
        assert!(answer.get("error").is_none(), "protocol error: {answer}");
        answer["result"].take()
    }

    fn tools(&mut self) -> Vec<Value> {
        let result = self.request("tools/list", json!({}));
        result["tools"].as_array().unwrap().clone()
    }

    fn tool_names(&mut self) -> Vec<String> {
        let name = |t: &Value| t["name"].as_str().unwrap().to_owned();
        self.tools().iter().map(name).collect()
    }

    fn call(&mut self, tool: &str, args: Value) -> Reply {
        let result = self.request("tools/call", json!({"name": tool, "arguments": args}));
        Reply {
            failed: result["isError"].as_bool().unwrap(),
            text: result["content"][0]["text"].as_str().unwrap().to_owned(),
        }
    }

    /// Hangs up and returns the exit code.
    fn leave(mut self) -> i32 {
        drop(self.input.take());
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            assert!(start.elapsed() < PATIENCE, "the server did not stop");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const PLAIN: [&str; 7] = [
    "find", "grep", "view", "overview", "edit", "files", "history",
];

#[test]
fn lists_and_calls_every_tool() {
    let s = Sandbox::new();
    s.file("a.txt", "one\n");
    let mut client = Client::start(&s, &["--allow-run"]);

    let tools = client.tools();
    for tool in &tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    let calls = [
        ("find", json!({"pattern": "*.txt"})),
        ("grep", json!({"pattern": "one"})),
        ("view", json!({"targets": ["a.txt"]})),
        ("overview", json!({"action": "tree"})),
        ("overview", json!({"action": "info", "paths": ["a.txt"]})),
        ("overview", json!({"action": "outline", "paths": ["a.rs"]})),
        (
            "edit",
            json!({"action": "edit", "path": "a.txt", "edits": [{"old": "one", "new": "two"}]}),
        ),
        (
            "edit",
            json!({"action": "write", "path": "b.txt", "content": "b\n"}),
        ),
        (
            "edit",
            json!({"action": "replace", "old": "two", "new": "six"}),
        ),
        (
            "edit",
            json!({"action": "apply", "steps": [{"op": "mkdir", "path": "made"}]}),
        ),
        ("files", json!({"action": "mkdir", "path": "dir"})),
        (
            "files",
            json!({"action": "copy", "from": "a.txt", "to": "c.txt"}),
        ),
        (
            "files",
            json!({"action": "move", "from": "a.txt", "to": "d.txt"}),
        ),
        (
            "files",
            json!({"action": "remove", "paths": ["d.txt"], "dry_run": true}),
        ),
        ("history", json!({"action": "list"})),
        ("history", json!({"action": "undo", "dry_run": true})),
        ("history", json!({"action": "checkpoint_create"})),
        ("history", json!({"action": "checkpoint_list"})),
        ("history", json!({"action": "checkpoint_diff", "id": 1})),
        ("history", json!({"action": "checkpoint_restore", "id": 1})),
        ("run", json!({"command": ["echo", "hi"]})),
        ("jobs", json!({"action": "list"})),
        ("jobs", json!({"action": "logs", "id": 1})),
        (
            "jobs",
            json!({"action": "wait", "id": 1, "timeout_secs": 1}),
        ),
        ("jobs", json!({"action": "stop", "id": 1})),
    ];
    for (tool, args) in &calls {
        let reply = client.call(tool, args.clone());
        assert!(!reply.text.is_empty(), "{tool} {args}");
        // The call reached the operation: nothing was wrong with its form.
        assert!(
            !reply.text.contains("(invalid_input)"),
            "{tool} {args}: {reply:?}"
        );
    }
    let mut called: Vec<_> = calls.iter().map(|(tool, _)| *tool).collect();
    called.dedup();
    let offered: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(called, offered);
    assert_eq!(client.leave(), 0);
}

#[test]
fn escapes_are_refused() {
    let s = Sandbox::new();
    s.file("a.txt", "a\n");
    let outside = s.home.join("secret.txt");
    fs::write(&outside, "hidden words\n").unwrap();
    symlink(&outside, s.work.join("link.txt")).unwrap();
    symlink(&s.home, s.work.join("linkdir")).unwrap();
    let mut client = Client::start(&s, &[]);

    let absolute = outside.to_str().unwrap();
    for path in [
        "../home/secret.txt",
        absolute,
        "link.txt",
        "linkdir/secret.txt",
    ] {
        for (tool, args) in [
            ("view", json!({"targets": [path]})),
            ("grep", json!({"pattern": "hidden", "path": path})),
            (
                "edit",
                json!({"action": "edit", "path": path, "edits": [{"old": "hidden", "new": "x"}]}),
            ),
            (
                "edit",
                json!({"action": "write", "path": path, "content": "x", "overwrite": true}),
            ),
        ] {
            let reply = client.call(tool, args);
            assert!(
                !reply.text.contains("hidden words"),
                "{tool} {path}: {reply:?}"
            );
            assert!(
                reply.text.starts_with("error (outside_root)"),
                "{tool} {path}: {reply:?}"
            );
        }
    }
    let reply = client.call(
        "files",
        json!({"action": "move", "from": "a.txt", "to": "../home/a.txt"}),
    );
    assert!(reply.text.starts_with("error (outside_root)"), "{reply:?}");
    let reply = client.call("find", json!({"path": "../home"}));
    assert!(reply.text.starts_with("error (outside_root)"), "{reply:?}");

    assert_eq!(fs::read_to_string(&outside).unwrap(), "hidden words\n");
    assert!(!s.home.join("a.txt").exists());
}

#[test]
fn run_is_offered_only_when_allowed() {
    let s = Sandbox::new();
    let mut client = Client::start(&s, &[]);
    assert_eq!(client.tool_names(), PLAIN);
    for (tool, args) in [
        ("run", json!({"command": ["touch", "made"]})),
        ("jobs", json!({"action": "list"})),
    ] {
        let reply = client.call(tool, args);
        assert!(
            reply.failed && reply.text.contains("not offered"),
            "{reply:?}"
        );
    }
    assert!(!s.work.join("made").exists());

    let mut client = Client::start(&s, &["--allow-run"]);
    assert_eq!(client.tool_names()[7..], ["run", "jobs"]);
}

#[test]
fn read_only_refuses_changes() {
    let s = Sandbox::new();
    s.file("a.txt", "a\n");
    let mut client = Client::start(&s, &["--read-only"]);
    let tools = client.tools();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["find", "grep", "view", "overview", "history"]);
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );

    for (tool, args) in [
        (
            "edit",
            json!({"action": "write", "path": "b.txt", "content": "b"}),
        ),
        ("files", json!({"action": "remove", "paths": ["a.txt"]})),
        ("history", json!({"action": "undo"})),
        ("history", json!({"action": "checkpoint_create"})),
        ("run", json!({"command": ["touch", "b.txt"]})),
    ] {
        let reply = client.call(tool, args);
        assert!(
            reply.failed && reply.text.contains("not offered"),
            "{reply:?}"
        );
    }
    assert!(s.work.join("a.txt").exists() && !s.work.join("b.txt").exists());
}

#[test]
fn mistakes_are_tool_errors_with_a_way_forward() {
    let s = Sandbox::new();
    let mut client = Client::start(&s, &[]);
    for (tool, args, expected) in [
        ("history", json!({}), "Actions: list, undo"),
        ("grep", json!({}), "`pattern` is missing"),
        (
            "grep",
            json!({"pattern": "a", "colour": 1}),
            "`colour` is not a field",
        ),
        ("eat", json!({}), "there is no tool `eat`"),
    ] {
        let reply = client.call(tool, args);
        assert!(reply.failed && reply.text.contains(expected), "{reply:?}");
    }
}

#[test]
fn parallel_calls_are_all_answered() {
    let s = Sandbox::new();
    s.file("a.txt", "a\n");
    let mut client = Client::start(&s, &[]);
    let mut waiting: Vec<i64> = (0..40)
        .map(|i| {
            let (tool, args) = if i % 2 == 0 {
                ("find", json!({}))
            } else {
                (
                    "files",
                    json!({"action": "mkdir", "path": format!("dir{i}")}),
                )
            };
            client.ask("tools/call", json!({"name": tool, "arguments": args}))
        })
        .collect();
    while !waiting.is_empty() {
        let id = client.receive()["id"].as_i64().unwrap();
        let before = waiting.len();
        waiting.retain(|w| *w != id);
        assert_eq!(waiting.len(), before - 1);
    }
}

#[test]
fn stops_when_the_client_leaves() {
    let s = Sandbox::new();
    // Before the first message, and after it.
    assert_eq!(Client::connect(&s, &[]).leave(), 0);
    let mut client = Client::start(&s, &[]);
    client.ask("tools/call", json!({"name": "find", "arguments": {}}));
    assert_eq!(client.leave(), 0);
}

#[test]
fn the_first_root_is_the_starting_folder() {
    let s = Sandbox::new();
    let project = s.home.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("inside.txt"), "x\n").unwrap();
    s.file("outside.txt", "x\n");
    let mut client = Client::start(&s, &["--root", project.to_str().unwrap()]);
    let reply = client.call("find", json!({}));
    assert!(reply.text.contains("inside.txt"), "{reply:?}");
    assert!(!reply.text.contains("outside.txt"));
}

#[test]
fn a_whole_task_works_over_mcp() {
    let s = Sandbox::new();
    let api = "export function getUser(id) {\n  return id;\n}\n";
    let app = "import { getUser } from './api.js';\ngetUser(1);\n";
    s.file("src/api.js", api);
    s.file("src/app.js", app);
    let mut client = Client::start(&s, &["--allow-run"]);

    let reply = client.call("grep", json!({"pattern": "return id", "block": true}));
    assert!(reply.text.contains("function getUser"), "{reply:?}");

    let rename = |apply: bool| json!({"action": "replace", "old": "getUser", "new": "fetchUser", "apply": apply});
    client.call("edit", rename(false));
    assert_eq!(s.read("src/app.js"), app);
    let reply = client.call("edit", rename(true));
    assert!(!reply.failed, "{reply:?}");
    assert!(!s.read("src/api.js").contains("getUser"));
    assert!(!s.read("src/app.js").contains("getUser"));

    // A client has no command line, so it is told about tools.
    assert!(!reply.text.contains("fennio undo"), "{reply:?}");
    let reply = client.call("history", json!({"action": "undo"}));
    assert!(!reply.failed, "{reply:?}");
    assert_eq!(s.read("src/api.js"), api);
    assert_eq!(s.read("src/app.js"), app);

    let reply = client.call(
        "run",
        json!({"command": ["sh", "-c", "rm src/api.js; echo gone"], "checkpoint": true}),
    );
    assert!(reply.text.contains("gone"), "{reply:?}");
    assert!(!s.work.join("src/api.js").exists());
    let reply = client.call(
        "history",
        json!({"action": "checkpoint_restore", "id": 1, "apply": true}),
    );
    assert!(!reply.failed, "{reply:?}");
    assert_eq!(s.read("src/api.js"), api);
}

#[test]
fn a_command_stops_when_the_client_leaves() {
    let s = Sandbox::new();
    let mut client = Client::start(&s, &["--allow-run"]);
    let script = "sleep 300 & echo $! > pid.tmp; mv pid.tmp pid; wait";
    client.ask(
        "tools/call",
        json!({"name": "run", "arguments": {"command": ["sh", "-c", script]}}),
    );
    let pid_file = s.work.join("pid");
    let start = Instant::now();
    while !pid_file.exists() {
        assert!(start.elapsed() < PATIENCE, "the command did not start");
        thread::sleep(Duration::from_millis(20));
    }
    let pid = s.read("pid").trim().to_owned();
    client.leave();
    let alive = || {
        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap()
            .stdout;
        !state.is_empty() && !state.starts_with(b"Z")
    };
    let start = Instant::now();
    while alive() {
        assert!(start.elapsed() < PATIENCE, "the command is still running");
        thread::sleep(Duration::from_millis(20));
    }
}
