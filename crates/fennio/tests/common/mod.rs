//! Runs the real program in a throwaway folder with its own storage.
#![allow(dead_code)]

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Sandbox {
    _temp: tempfile::TempDir,
    pub work: PathBuf,
    pub data: PathBuf,
    /// Stands in for the home folder.
    pub home: PathBuf,
    /// Stands in for the Trash.
    pub trash: PathBuf,
}

#[derive(Debug)]
pub struct Outcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Outcome {
    pub fn json(&self) -> serde_json::Value {
        let text = if self.stdout.is_empty() {
            &self.stderr
        } else {
            &self.stdout
        };
        serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {self:?}"))
    }

    #[track_caller]
    pub fn ok(self) -> Self {
        assert_eq!(self.code, 0, "{self:?}");
        self
    }
}

impl Sandbox {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        let (work, data, home) = (base.join("work"), base.join("data"), base.join("home"));
        let trash = base.join("trash");
        for dir in [&work, &home, &trash] {
            fs::create_dir(dir).unwrap();
        }
        Self {
            _temp: temp,
            work,
            data,
            home,
            trash,
        }
    }

    /// Writes a file inside the working folder, with its parents.
    pub fn file(&self, path: &str, content: &str) -> PathBuf {
        let full = self.work.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, content).unwrap();
        full
    }

    pub fn read(&self, path: &str) -> String {
        fs::read_to_string(self.work.join(path)).unwrap()
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(program());
        command
            .current_dir(&self.work)
            .env("FENNIO_DATA_DIR", &self.data)
            .env("FENNIO_TRASH_DIR", &self.trash)
            .env("HOME", &self.home);
        command
    }

    pub fn run(&self, args: &[&str]) -> Outcome {
        self.run_with(args, "")
    }

    /// Like `run`, with text on standard input.
    pub fn run_with(&self, args: &[&str], input: &str) -> Outcome {
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Fails when the program exits without reading, which is fine.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        Outcome {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }
}

pub fn program() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_fennio"))
}
