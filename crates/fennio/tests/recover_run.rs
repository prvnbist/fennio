mod common;

use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use common::{Outcome, Sandbox};
use serde_json::Value;

/// Far longer than anything here takes, even on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// Stops everything a test started, even when the test fails.
struct Jobs(Sandbox);

impl std::ops::Deref for Jobs {
    type Target = Sandbox;
    fn deref(&self) -> &Sandbox {
        &self.0
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        let list = self.run(&["--json", "jobs", "list"]);
        let Ok(list) = serde_json::from_str::<Value>(&list.stdout) else {
            return;
        };
        for job in list["jobs"].as_array().into_iter().flatten() {
            self.run(&["jobs", "stop", &job["id"].to_string()]);
        }
    }
}

fn sandbox() -> Jobs {
    Jobs(Sandbox::new())
}

fn sh(s: &Sandbox, options: &[&str], script: &str) -> Outcome {
    s.run(&[&["--json", "run"], options, &["--", "sh", "-c", script]].concat())
}

/// Starts a background job and returns its number.
fn background(s: &Sandbox, script: &str) -> String {
    let started = sh(s, &["--bg"], script).ok().json();
    assert_eq!(started["job"]["status"], "running");
    started["job"]["id"].to_string()
}

fn job(s: &Sandbox, id: &str) -> Value {
    let list = s.run(&["--json", "jobs", "list", "--all"]).ok().json();
    let id: i64 = id.parse().unwrap();
    let jobs = list["jobs"].as_array().unwrap();
    jobs.iter().find(|j| j["id"] == id).unwrap().clone()
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "gave up waiting: {what}");
        sleep(Duration::from_millis(20));
    }
}

fn running(pid: &str) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout);
    !state.trim().is_empty() && !state.starts_with('Z')
}

fn kill(signal: &str, target: &str) {
    Command::new("kill")
        .args([signal, "--", target.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap();
}

/// Waits for a file with a complete line, and returns it.
fn line_in(path: &Path) -> String {
    wait_until("a line in a file", || {
        fs::read_to_string(path).is_ok_and(|t| t.ends_with('\n'))
    });
    fs::read_to_string(path).unwrap().trim().to_owned()
}

#[test]
fn output_is_combined_in_order_and_shortened() {
    let s = sandbox();
    let out = sh(
        &s,
        &["--head", "2", "--tail", "3"],
        "i=0; while [ $i -lt 10 ]; do echo out$i; echo err$i >&2; i=$((i+1)); done",
    )
    .ok()
    .json();
    assert_eq!(out["head"], serde_json::json!(["out0", "err0"]));
    assert_eq!(out["omitted_lines"], 15);
    assert_eq!(out["tail"], serde_json::json!(["err8", "out9", "err9"]));
    let log = fs::read_to_string(out["job"]["log"].as_str().unwrap()).unwrap();
    assert_eq!(log.lines().count(), 20);

    let text = s
        .run(&["run", "--head", "1", "--tail", "1", "--", "seq", "9"])
        .ok()
        .stdout;
    assert!(text.contains("7 lines left out"), "{text}");
    assert!(text.contains("fennio jobs logs 2 --offset 1"), "{text}");
}

#[test]
fn colours_are_removed_from_the_answer_but_not_the_log() {
    let s = sandbox();
    let out = sh(&s, &[], r"printf '\033[31mred\033[0m\n'").ok().json();
    assert_eq!(out["head"][0], "red");
    let log = fs::read_to_string(out["job"]["log"].as_str().unwrap()).unwrap();
    assert_eq!(log, "\u{1b}[31mred\u{1b}[0m\n");
}

#[test]
fn exit_codes_are_passed_through() {
    let s = sandbox();
    assert_eq!(sh(&s, &[], "exit 0").code, 0);
    assert_eq!(sh(&s, &[], "exit 7").code, 7);
    let killed = sh(&s, &[], "kill -9 $$");
    assert_eq!(killed.code, 137);
    assert_eq!(killed.json()["job"]["status"], "signaled");
}

#[test]
fn a_timeout_kills_everything_that_was_started() {
    for ignore in ["", "trap '' TERM; "] {
        let s = sandbox();
        // On a very busy machine the limit may pass before the script starts.
        for limit in ["2", "20"] {
            let script = format!("{ignore}sleep 300 & echo $! > child; wait; sleep 300");
            let out = sh(&s, &["--timeout", limit], &script);
            assert_eq!(out.code, 124, "{out:?}");
            assert_eq!(out.json()["job"]["status"], "timed_out");
            if let Ok(child) = fs::read_to_string(s.work.join("child"))
                && !child.is_empty()
            {
                assert!(!running(&child), "the grandchild survived");
                break;
            }
        }
        assert!(s.work.join("child").exists());
    }
}

#[test]
fn open_or_closed_output_does_not_matter() {
    let s = sandbox();
    // Closes its output but keeps running.
    assert_eq!(sh(&s, &[], "exec >&- 2>&-; sleep 0.5; exit 7").code, 7);
    // Ends while a grandchild keeps the output open.
    let out = sh(&s, &[], "sleep 300 & echo $!").ok().json();
    kill("-9", out["head"][0].as_str().unwrap());
}

#[test]
fn standard_input_is_closed() {
    let s = sandbox();
    let out = s.run_with(&["--json", "run", "--", "cat"], "not for the command");
    assert_eq!(out.ok().json()["head"], serde_json::json!([]));
}

#[test]
fn an_interrupted_fennio_stops_the_command() {
    let s = sandbox();
    let mut fennio = s
        .command()
        .args(["run", "--", "sh", "-c"])
        .arg("sleep 300 & echo $! > child; wait")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let child = line_in(&s.work.join("child"));
    kill("-TERM", &fennio.id().to_string());
    assert_eq!(fennio.wait().unwrap().signal(), Some(15));
    assert!(!running(&child));
    assert_eq!(job(&s, "1")["status"], "stopped");
}

#[test]
fn a_missing_command_is_explained() {
    let s = sandbox();
    let missing = s.run(&["run", "--", "no-such-program-here"]);
    assert_eq!(missing.code, 3);
    assert!(missing.stderr.contains("no-such-program-here"));
    assert!(missing.stderr.contains("hint:"));
    let line = s.run(&["run", "--bg", "--", "echo a | cat"]);
    assert!(line.stderr.contains("There is no shell"), "{line:?}");
    s.file("script", "echo hi");
    let plain = s.run(&["run", "--", "./script"]);
    assert!(plain.stderr.contains("not executable"), "{plain:?}");
    let none = s.run(&["--json", "jobs", "list", "--all"]).ok().json();
    assert_eq!(none["jobs"], serde_json::json!([]));
    assert_eq!(s.run(&["run", "--timeout", "0", "--", "ls"]).code, 2);
}

#[test]
fn runs_in_another_folder() {
    let s = sandbox();
    s.file("sub/tool.sh", "#!/bin/sh\npwd\n");
    Command::new("chmod")
        .arg("755")
        .arg(s.work.join("sub/tool.sh"))
        .status()
        .unwrap();
    let out = s
        .run(&["--json", "run", "--cwd", "sub", "--", "./tool.sh"])
        .ok()
        .json();
    assert_eq!(out["head"][0], s.work.join("sub").to_str().unwrap());
}

#[test]
fn a_checkpoint_can_be_taken_first() {
    let s = sandbox();
    s.file("a.txt", "good");
    let out = sh(&s, &["--checkpoint"], "echo bad > a.txt").ok().json();
    let id = out["checkpoint_id"].to_string();
    s.run(&["checkpoint", "restore", &id, "--apply"]).ok();
    assert_eq!(s.read("a.txt"), "good");
}

#[test]
fn a_background_job_outlives_its_caller() {
    let s = sandbox();
    let id = background(
        &s,
        "echo started; while [ ! -e go ]; do sleep 0.1; done; echo finished; exit 5",
    );
    // The program that started it has ended by now.
    assert_eq!(job(&s, &id)["status"], "running");
    s.file("go", "");
    let ended = s.run(&["--json", "jobs", "wait", &id]).ok().json();
    assert_eq!(ended["outcome"], "ended");
    assert_eq!(ended["job"]["exit_code"], 5);
    let logs = s.run(&["jobs", "logs", &id]).ok().stdout;
    assert!(logs.ends_with("started\nfinished\n"), "{logs}");
}

#[test]
fn a_background_job_can_have_a_time_limit() {
    let s = sandbox();
    let started = sh(&s, &["--bg", "--timeout", "1"], "sleep 300").ok();
    let id = started.json()["job"]["id"].to_string();
    let ended = s.run(&["--json", "jobs", "wait", &id]).ok().json();
    assert_eq!(ended["job"]["status"], "timed_out");
}

#[test]
fn waiting_for_a_line() {
    let s = sandbox();
    let id = background(
        &s,
        "echo listening on 3000; while [ ! -e go ]; do sleep 0.1; done
         printf 'password: '; sleep 300",
    );
    let wait = |pattern: &str, limit: &str| {
        s.run(&[
            "--json",
            "jobs",
            "wait",
            &id,
            "--for",
            pattern,
            "--timeout",
            limit,
        ])
    };
    let early = wait("listening on \\d+", "60").ok().json();
    assert_eq!(early["matched"]["number"], 1);
    let again = wait("^listening", "60").ok().json();
    assert_eq!(again["outcome"], "matched", "printed before the wait began");

    let never = wait("password", "0");
    assert_eq!(never.code, 124);
    assert_eq!(never.json()["outcome"], "timed_out");
    s.file("go", "");
    let unfinished = wait("password: $", "60").ok().json();
    assert_eq!(unfinished["matched"]["number"], 2);
    assert_eq!(wait("(", "1").code, 2);
}

#[test]
fn stopping_ends_the_whole_group() {
    let s = sandbox();
    let id = background(&s, "sleep 300 & echo $! > child; wait");
    let child = line_in(&s.work.join("child"));
    let stopped = s.run(&["--json", "jobs", "stop", &id]).ok().json();
    assert_eq!(stopped["stopped"], true);
    assert!(!running(&child));
    assert_eq!(job(&s, &id)["status"], "stopped");
    let again = s.run(&["--json", "jobs", "stop", &id]).ok().json();
    assert_eq!(again["stopped"], false);
}

#[test]
fn a_job_without_its_watcher_is_still_managed() {
    let s = sandbox();
    let id = background(&s, "sleep 300 & sleep 300");
    let pid = job(&s, &id)["pid"].to_string();
    let parent = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid])
        .output()
        .unwrap();
    let parent = String::from_utf8(parent.stdout).unwrap();
    kill("-9", &parent);
    wait_until("the watcher to end", || !running(&parent));
    assert_eq!(job(&s, &id)["status"], "running", "the command goes on");
    assert_eq!(
        s.run(&["--json", "jobs", "stop", &id]).ok().json()["stopped"],
        true
    );

    let id = background(&s, "sleep 300");
    let pid = job(&s, &id)["pid"].to_string();
    let parent = Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid])
        .output()
        .unwrap();
    kill("-9", &String::from_utf8(parent.stdout).unwrap());
    kill("-9", &format!("-{pid}"));
    wait_until("the job to be lost", || job(&s, &id)["status"] == "lost");
}

#[test]
fn logs_can_be_searched_and_paged() {
    let s = sandbox();
    sh(&s, &[], "seq 1 500").ok();
    let get = |args: &[&str]| s.run(&[&["--json", "jobs", "logs", "1"], args].concat());
    let numbers = |v: &Value| -> Vec<u64> {
        let lines = v["lines"].as_array().unwrap().iter();
        lines.map(|l| l["number"].as_u64().unwrap()).collect()
    };
    let end = get(&["--tail", "2"]).ok().json();
    assert_eq!(numbers(&end), [499, 500]);
    assert_eq!(end["total_lines"], 500);
    let page = get(&["--offset", "10", "--limit", "2"]).ok().json();
    assert_eq!(numbers(&page), [11, 12]);
    assert_eq!(page["truncation"]["next_offset"], 12);
    let found = get(&["--grep", "^4.0$", "--offset", "8", "--limit", "5"])
        .ok()
        .json();
    assert_eq!(numbers(&found), [480, 490]);
    assert!(found.get("truncation").is_none());
    assert_eq!(get(&["--grep", "nothing"]).code, 1);
}

#[test]
fn a_huge_log_needs_little_memory() {
    let s = sandbox();
    // 1,000,000 lines of 100 bytes.
    let line = "x".repeat(99);
    let out = sh(&s, &[], &format!("yes {line} | head -n 1000000"))
        .ok()
        .json();
    assert_eq!(out["omitted_lines"], 1_000_000 - 60);
    let log = out["job"]["log"].as_str().unwrap();
    assert_eq!(fs::metadata(log).unwrap().len(), 100_000_000);

    let read = Command::new("/usr/bin/time")
        .arg("-l")
        .arg(common::program())
        .args(["jobs", "logs", "1"])
        .current_dir(&s.work)
        .env("FENNIO_DATA_DIR", &s.data)
        .env("HOME", &s.home)
        .output()
        .unwrap();
    assert!(read.status.success());
    assert!(read.stdout.len() < 50_000);
    let report = String::from_utf8(read.stderr).unwrap();
    let line = report
        .lines()
        .find(|l| l.contains("maximum resident set size"))
        .unwrap();
    let peak: u64 = line.split_whitespace().next().unwrap().parse().unwrap();
    assert!(peak < 50_000_000, "{peak} bytes");
}
