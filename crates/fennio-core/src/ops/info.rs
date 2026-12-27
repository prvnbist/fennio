use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::Path,
};

use super::find::human_size;
use crate::{
    Context, Error, Render, Result,
    contract::{EntryKind, FileInfo, InfoRequest, InfoResponse, LineEnding},
    fsio,
    syntax::Language,
    timefmt,
};

pub fn info(ctx: &Context, request: &InfoRequest) -> Result<InfoResponse> {
    if request.paths.is_empty() {
        return Err(Error::invalid("give at least one path"));
    }
    let items = request
        .paths
        .iter()
        .map(|path| describe(ctx, path))
        .collect::<Result<_>>()?;
    Ok(InfoResponse { items })
}

fn describe(ctx: &Context, path: &Path) -> Result<FileInfo> {
    let entry = ctx.resolve_entry(path)?;
    let meta = fs::symlink_metadata(&entry).map_err(|e| Error::io(path, &e))?;
    let kind = if meta.is_file() {
        EntryKind::File
    } else if meta.is_dir() {
        EntryKind::Dir
    } else if meta.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    };
    let modified = meta.modified().map_err(|e| Error::io(path, &e))?;
    let mut info = FileInfo {
        path: ctx.show(&entry),
        kind,
        size: meta.len(),
        modified: timefmt::rfc3339(timefmt::to_unix(modified)),
        mode: format!("{:o}", meta.permissions().mode() & 0o7777),
        hash: None,
        lines: None,
        binary: None,
        line_ending: None,
        language: None,
        link_target: None,
    };
    match kind {
        EntryKind::Symlink => info.link_target = fs::read_link(&entry).ok(),
        EntryKind::File => {
            // A file that may not be read can still be described.
            if let Ok(contents) = scan(&entry) {
                info.hash = Some(fsio::short_hash(&contents.hash).to_owned());
                info.binary = Some(contents.binary);
                if !contents.binary {
                    info.lines = Some(contents.lines);
                    info.line_ending = Some(contents.line_ending);
                    info.language = Language::detect(&entry).map(|l| l.name().to_owned());
                }
            }
        }
        EntryKind::Dir | EntryKind::Other => {}
    }
    Ok(info)
}

struct Contents {
    hash: String,
    binary: bool,
    lines: usize,
    line_ending: LineEnding,
}

/// Reads the file once, in pieces, so that its size does not matter.
fn scan(path: &Path) -> io::Result<Contents> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0; 256 * 1024];
    let (mut breaks, mut crlf) = (0, 0);
    let mut last = None;
    let mut start = Vec::new();
    loop {
        let count = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let bytes = &buffer[..count];
        hasher.update(bytes);
        if start.len() < 8192 {
            start.extend_from_slice(&bytes[..count.min(8192 - start.len())]);
        }
        for &byte in bytes {
            if byte == b'\n' {
                breaks += 1;
                crlf += usize::from(last == Some(b'\r'));
            }
            last = Some(byte);
        }
    }
    let line_ending = match (breaks, crlf) {
        (0, _) => LineEnding::None,
        (_, 0) => LineEnding::Lf,
        (b, c) if b == c => LineEnding::Crlf,
        _ => LineEnding::Mixed,
    };
    Ok(Contents {
        hash: hasher.finalize().to_hex().to_string(),
        binary: fsio::looks_binary(&start),
        // A last line without a line break counts as well.
        lines: breaks + usize::from(last.is_some_and(|byte| byte != b'\n')),
        line_ending,
    })
}

impl Render for InfoResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        for item in &self.items {
            let mut parts = vec![match item.kind {
                EntryKind::File => "file".to_owned(),
                EntryKind::Dir => "folder".to_owned(),
                EntryKind::Symlink => "symlink".to_owned(),
                EntryKind::Other => "special file".to_owned(),
            }];
            if let Some(target) = &item.link_target {
                parts.push(format!("to {}", target.display()));
            }
            parts.extend(item.language.clone());
            if item.binary == Some(true) {
                parts.push("binary".to_owned());
            }
            if item.kind == EntryKind::File {
                parts.push(human_size(item.size));
            }
            if let Some(lines) = item.lines {
                parts.push(format!("{lines} lines"));
            }
            match item.line_ending {
                Some(LineEnding::Crlf) => parts.push("CRLF".to_owned()),
                Some(LineEnding::Mixed) => parts.push("mixed line endings".to_owned()),
                _ => {}
            }
            parts.push(format!("mode {}", item.mode));
            parts.push(format!("modified {}", item.modified));
            if let Some(hash) = &item.hash {
                parts.push(format!("hash {hash}"));
            }
            out.push_str(&format!("{}: {}\n", item.path.display(), parts.join(", ")));
        }
        out
    }
}
