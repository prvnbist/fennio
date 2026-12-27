//! Connects agents to fennio: the guide in the agent's instruction file, or the
//! MCP server in its configuration. Agents with a shell get the server only when
//! asked for, because its tools cost context and repeat what the shell can do.
//!
//! Only fennio's own entry or marked block is ever changed. Every file is
//! checked before the first one is written.

use std::{
    env, fs,
    ops::Range,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use fennio_core::{
    Context, Error, ErrorCode, Result,
    contract::LineEnding,
    fsio::{self, TextFile},
    store::{ChangeItem, NewChange, PathState},
};
use serde::Serialize;
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, Item, Table};

use crate::{
    cli::{Agent, SetupArgs},
    guide,
    output::print,
};

const BLOCK_START: &str = "<!-- fennio:start (written by `fennio setup`) -->";
const BLOCK_END: &str = "<!-- fennio:end -->";
/// Marks are found by these, so that the text around them can change.
const START_MARK: &str = "<!-- fennio:start";
const CURSOR_RULE: &str =
    "---\ndescription: When to use the fennio command\nalwaysApply: true\n---\n";

pub fn run(ctx: &Context, args: &SetupArgs, json: bool) -> Result<i32> {
    if args.hook && args.agent != Agent::Claude {
        return Err(Error::invalid("`--hook` works with Claude Code only")
            .hint("Use `fennio setup claude --hook`."));
    }
    let mut report = Report::default();
    let program = program(ctx, &mut report.notes)?;
    let plans = plan(ctx, args, &program, &mut report.notes)?;
    for plan in &plans {
        let change_id = if args.apply && plan.changed() {
            Some(
                plan.write(ctx)
                    .map_err(|e| after_others(e, &report.files))?,
            )
        } else {
            None
        };
        report.files.push(plan.entry(change_id));
    }
    report.applied = args.apply;
    if json {
        print(&serde_json::to_string(&report).unwrap_or_default());
    } else {
        print(&report.text());
    }
    Ok(0)
}

fn after_others(error: Error, done: &[Entry]) -> Error {
    let ids: Vec<_> = done
        .iter()
        .filter_map(|e| e.change_id)
        .map(|id| format!("`fennio undo {id}`"))
        .collect();
    if ids.is_empty() {
        return error;
    }
    let hint = format!(
        "Other files were already written. To revert them: {}.",
        ids.join(", ")
    );
    error.hint(hint)
}

// ------------------------------------------------------------------ report

#[derive(Default, Serialize)]
struct Report {
    applied: bool,
    files: Vec<Entry>,
    notes: Vec<String>,
}

#[derive(Serialize)]
struct Entry {
    path: PathBuf,
    /// `create`, `update` or `unchanged`.
    action: &'static str,
    /// What fennio adds to the file.
    content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    change_id: Option<i64>,
}

impl Report {
    fn text(&self) -> String {
        let mut out = Vec::new();
        for file in &self.files {
            let path = file.path.display();
            match (file.action, file.change_id) {
                ("unchanged", _) => out.push(format!("Already set up: {path}")),
                (_, Some(id)) => out.push(format!("Written: {path} (undo: fennio undo {id})")),
                (action, None) => out.push(format!(
                    "Would {action} {path}:\n\n{}\n",
                    file.content.trim_end()
                )),
            }
        }
        out.extend(self.notes.iter().map(|n| format!("note: {n}")));
        if !self.applied && self.files.iter().any(|f| f.action != "unchanged") {
            out.push("Nothing was written. Repeat with --apply to write it.".into());
        }
        out.join("\n")
    }
}

// -------------------------------------------------------------------- plans

/// One file to write.
struct Plan {
    path: PathBuf,
    /// Missing when the file does not exist yet.
    before: Option<TextFile>,
    after: String,
    content: String,
    /// Permissions of a new file.
    mode: Option<u32>,
}

impl Plan {
    /// Reads the file and works out its new contents with `change`, which gets
    /// the current text and returns the new one with the part that is ours.
    fn new(
        ctx: &Context,
        path: &Path,
        mode: Option<u32>,
        change: impl FnOnce(&str) -> Result<(String, String)>,
    ) -> Result<Self> {
        let path = ctx.resolve_new(path)?;
        let before = path.exists().then(|| fsio::read_text(&path)).transpose()?;
        let text = before.as_ref().map_or("", |f| f.text.as_str());
        // Work with plain newlines, then go back to the file's own.
        let crlf = before
            .as_ref()
            .is_some_and(|f| f.line_ending == LineEnding::Crlf);
        let plain = if crlf {
            text.replace("\r\n", "\n")
        } else {
            text.to_owned()
        };
        let (after, content) = change(&plain).map_err(|mut e| {
            e.message = format!("{}: {}", path.display(), e.message);
            e
        })?;
        let after = match &before {
            Some(file) => file.adapt(&after),
            None => after,
        };
        Ok(Self {
            path,
            before,
            after,
            content,
            mode,
        })
    }

    fn changed(&self) -> bool {
        self.before.as_ref().is_none_or(|f| f.text != self.after)
    }

    fn entry(&self, change_id: Option<i64>) -> Entry {
        Entry {
            path: self.path.clone(),
            action: match &self.before {
                _ if !self.changed() => "unchanged",
                None => "create",
                Some(_) => "update",
            },
            content: self.content.clone(),
            change_id,
        }
    }

    /// Records the change and makes it. Each file is a change of its own:
    /// agents rewrite some of these files all the time, which must not stand
    /// in the way of undoing the others.
    fn write(&self, ctx: &Context) -> Result<i64> {
        ctx.ensure_writable()?;
        let mut store = ctx.store()?;
        let before = store.capture(&self.path)?;
        let expected = self.before.as_ref().map(|f| f.hash.as_str());
        let found = match &before {
            PathState::File { hash, .. } => Some(hash.as_str()),
            _ => None,
        };
        if expected != found {
            return Err(Error::new(
                ErrorCode::StaleFile,
                format!("{} changed in the meantime", self.path.display()),
            )
            .hint("Run the command again.")
            .retryable());
        }
        let bytes = match &self.before {
            Some(file) => file.encode(&self.after),
            None => self.after.clone().into_bytes(),
        };

        let folders = missing_folders(&self.path);
        let mut items: Vec<ChangeItem> = folders
            .iter()
            .map(|folder| ChangeItem {
                path: folder.clone(),
                before: PathState::Absent,
                after: PathState::Dir { mode: 0o755 },
            })
            .collect();
        items.push(ChangeItem {
            path: self.path.clone(),
            after: PathState::File {
                hash: store.put_blob(&bytes)?,
                size: bytes.len() as u64,
                mode: match &before {
                    PathState::File { mode, .. } => *mode,
                    _ => self.mode.unwrap_or(0o644),
                },
                saved: true,
            },
            before,
        });
        let id = store.begin_change(&NewChange {
            operation: "setup".into(),
            summary: format!("connect an agent in {}", ctx.show(&self.path).display()),
            items: items.clone(),
            undoes: None,
        })?;

        let made = folders
            .iter()
            .try_for_each(|folder| fs::create_dir(folder).map_err(|e| Error::io(folder, &e)))
            .and_then(|()| fsio::write_atomic(&self.path, &bytes, self.mode));
        if let Err(error) = made {
            // Only folders that are empty, so only the new ones.
            for folder in folders.iter().rev() {
                let _ = fs::remove_dir(folder);
            }
            store.abandon_change(id)?;
            return Err(error);
        }
        for item in &mut items {
            if let Ok(meta) = fs::metadata(&item.path) {
                match &mut item.after {
                    PathState::File { mode, .. } | PathState::Dir { mode } => {
                        *mode = meta.permissions().mode() & 0o7777;
                    }
                    _ => {}
                }
            }
        }
        store.finish_change(id, Some(&items))?;
        Ok(id)
    }
}

/// Outermost first.
fn missing_folders(path: &Path) -> Vec<PathBuf> {
    let mut missing: Vec<_> = path
        .ancestors()
        .skip(1)
        .take_while(|p| !p.exists())
        .map(Path::to_owned)
        .collect();
    missing.reverse();
    missing
}

// ------------------------------------------------------------------ agents

fn plan(
    ctx: &Context,
    args: &SetupArgs,
    program: &Path,
    notes: &mut Vec<String>,
) -> Result<Vec<Plan>> {
    let home = ctx
        .home()
        .ok_or_else(|| Error::invalid("the home folder is not known").hint("Set HOME."))?;
    let private = Some(0o600);
    match args.agent {
        Agent::Claude => {
            // With this set, everything is inside it, `.claude.json` too.
            let custom = folder_from_env("CLAUDE_CONFIG_DIR");
            let state = custom.as_deref().unwrap_or(home).join(".claude.json");
            let dir = custom.unwrap_or_else(|| home.join(".claude"));
            let mut plans = Vec::new();
            if args.mcp {
                plans.push(Plan::new(ctx, &state, private, |text| {
                    json_server(text, program, None, true)
                })?);
            }
            plans.push(Plan::new(ctx, &dir.join("CLAUDE.md"), None, |text| {
                block(text, "")
            })?);
            if args.hook {
                plans.push(Plan::new(
                    ctx,
                    &dir.join("settings.json"),
                    private,
                    |text| hook(text, program),
                )?);
            }
            notes.push("Restart Claude Code to load it.".into());
            if args.mcp {
                notes.push("To remove the server: claude mcp remove fennio --scope user".into());
            }
            Ok(plans)
        }
        Agent::Codex => {
            let dir = folder_from_env("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
            let replaced = fs::read_to_string(dir.join("AGENTS.override.md"));
            if replaced.is_ok_and(|text| !text.trim().is_empty()) {
                notes.push(
                    "Codex reads AGENTS.override.md instead of AGENTS.md while it exists, so it \
                     will not see the instructions."
                        .into(),
                );
            }
            notes.push("Restart Codex to load it.".into());
            let mut plans = Vec::new();
            if args.mcp {
                plans.push(Plan::new(ctx, &dir.join("config.toml"), private, |text| {
                    toml_server(text, program)
                })?);
            }
            plans.push(Plan::new(ctx, &dir.join("AGENTS.md"), None, |text| {
                block(text, "")
            })?);
            Ok(plans)
        }
        Agent::Cursor => {
            // Cursor has no documented instruction file for all projects, and
            // only a project's file knows its folder.
            let project = project_folder(ctx, home)?;
            notes.push(format!(
                "This connects Cursor in {} only.",
                project.display()
            ));
            let dir = project.join(".cursor");
            let mut plans = Vec::new();
            if args.mcp {
                notes.push(
                    "mcp.json holds the full path of fennio on this Mac, so think twice before \
                     committing it."
                        .into(),
                );
                plans.push(Plan::new(ctx, &dir.join("mcp.json"), None, |text| {
                    json_server(text, program, Some("${workspaceFolder}"), true)
                })?);
            }
            plans.push(Plan::new(
                ctx,
                &dir.join("rules/fennio.mdc"),
                None,
                |text| block(text, CURSOR_RULE),
            )?);
            Ok(plans)
        }
        Agent::ClaudeDesktop => {
            let project = project_folder(ctx, home)?;
            let folder = project.to_str().ok_or_else(|| {
                Error::invalid(format!("{} is not valid UTF-8", project.display()))
            })?;
            notes.push(format!(
                "Claude Desktop may use {folder}. Run this in another folder to add that one."
            ));
            notes.push("Quit and reopen Claude Desktop to load it.".into());
            let path = home.join("Library/Application Support/Claude/claude_desktop_config.json");
            Ok(vec![Plan::new(ctx, &path, private, |text| {
                json_server(text, program, Some(folder), false)
            })?])
        }
    }
}

fn folder_from_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// The working folder, unless that would hand over everything.
fn project_folder<'a>(ctx: &'a Context, home: &Path) -> Result<&'a Path> {
    let folder = ctx.cwd();
    if home.starts_with(folder) {
        return Err(Error::invalid(format!(
            "{} is too wide a folder to give to an agent",
            folder.display()
        ))
        .hint("Run this inside the project folder that the agent should work in."));
    }
    Ok(folder)
}

/// The full path to write into configurations. Prefers the one on PATH, which
/// for Homebrew stays the same between versions.
fn program(ctx: &Context, notes: &mut Vec<String>) -> Result<PathBuf> {
    let program = ctx.helper()?;
    let real = fs::canonicalize(program).map_err(|e| Error::io(program, &e))?;
    let on_path = env::var_os("PATH")
        .iter()
        .flat_map(env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("fennio"))
        .find(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
    match on_path {
        Some(found) if fs::canonicalize(&found).is_ok_and(|p| p == real) => return Ok(found),
        Some(found) => notes.push(format!(
            "`fennio` on your PATH is another copy: {}",
            found.display()
        )),
        None => notes.push(format!(
            "`fennio` is not on your PATH, so agents cannot run the commands in the \
             instructions. Add {} to PATH.",
            real.parent().unwrap_or(&real).display()
        )),
    }
    Ok(real)
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::invalid(format!("{} is not valid UTF-8", path.display())))
}

/// Arguments for the server. Options that someone added are kept.
fn server_args(existing: Option<Vec<String>>, root: Option<&str>) -> Vec<String> {
    let mut args = existing
        .filter(|args| args.first().is_some_and(|a| a == "mcp"))
        .unwrap_or_else(|| vec!["mcp".into()]);
    if let Some(root) = root {
        let known = args.windows(2).any(|w| w[0] == "--root" && w[1] == root)
            || args.contains(&format!("--root={root}"));
        if !known {
            args.extend(["--root".into(), root.to_owned()]);
        }
    }
    args
}

// ------------------------------------------------------- the marked block

/// Adds or replaces the marked block. `header` starts a new file.
fn block(text: &str, header: &str) -> Result<(String, String)> {
    let block = format!("{BLOCK_START}\n{}{BLOCK_END}", guide::text());
    let marks = (
        text.matches(START_MARK).count(),
        text.matches(BLOCK_END).count(),
    );
    let after = match marks {
        (0, 0) if text.trim().is_empty() => format!("{header}{block}\n"),
        (0, 0) => {
            let gap = if text.ends_with('\n') { "\n" } else { "\n\n" };
            format!("{text}{gap}{block}\n")
        }
        (1, 1) if text.find(START_MARK) < text.find(BLOCK_END) => {
            let start = text.find(START_MARK).unwrap_or_default();
            let end = text.find(BLOCK_END).unwrap_or_default() + BLOCK_END.len();
            format!("{}{block}{}", &text[..start], &text[end..])
        }
        _ => {
            return Err(Error::invalid("the marks around fennio's block are damaged")
                .hint(format!(
                    "Remove the old block, with every `{START_MARK}` and `{BLOCK_END}`, and try again."
                )));
        }
    };
    let content = if text.trim().is_empty() {
        format!("{header}{block}")
    } else {
        block
    };
    Ok((after, content))
}

// ------------------------------------------------------------------- Codex

fn toml_server(text: &str, program: &Path) -> Result<(String, String)> {
    let mut doc: DocumentMut = text.parse().map_err(|e| {
        Error::invalid(format!("not valid TOML, so it was left alone: {e}"))
            .hint("Fix the file and try again.")
    })?;
    let unusable = |what: &str| Error::invalid(format!("`{what}` is not a table"));

    let servers = doc.entry("mcp_servers").or_insert_with(|| {
        let mut table = Table::new();
        // No `[mcp_servers]` line of its own.
        table.set_implicit(true);
        Item::Table(table)
    });
    let servers = servers
        .as_table_like_mut()
        .ok_or_else(|| unusable("mcp_servers"))?;
    let entry = servers
        .entry("fennio")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| unusable("mcp_servers.fennio"))?;

    let program = utf8(program)?;
    let old: Option<Vec<String>> = entry.get("args").and_then(Item::as_array).map(|args| {
        args.iter()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect()
    });
    let args = server_args(old.clone(), None);
    // Setting a value again would lose a comment beside it.
    if entry.get("command").and_then(Item::as_str) != Some(program) {
        entry.insert("command", toml_edit::value(program));
    }
    if old.as_ref() != Some(&args) {
        entry.insert("args", toml_edit::value(args.iter().collect::<Array>()));
    }

    let mut shown = DocumentMut::new();
    let mut table = Table::new();
    table.set_implicit(true);
    table["fennio"]["command"] = toml_edit::value(program);
    table["fennio"]["args"] = toml_edit::value(args.iter().collect::<Array>());
    if let Some(inline) = table["fennio"].as_inline_table().cloned() {
        table["fennio"] = Item::Table(inline.into_table());
    }
    shown["mcp_servers"] = Item::Table(table);
    Ok((doc.to_string(), shown.to_string()))
}

// -------------------------------------------------------------------- JSON

fn parse_json(text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(text).map_err(|e| {
        Error::invalid(format!("not valid JSON, so it was left alone: {e}"))
            .hint("Fix the file and try again.")
    })?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(Error::invalid("not a JSON object, so it was left alone"))
    }
}

fn json_server(
    text: &str,
    program: &Path,
    root: Option<&str>,
    typed: bool,
) -> Result<(String, String)> {
    let config = parse_json(text)?;
    let old = &config["mcpServers"]["fennio"];
    // Settings that someone added, such as `env`, are kept.
    let mut server = old.as_object().cloned().unwrap_or_default();
    if typed {
        server.insert("type".into(), "stdio".into());
    }
    server.insert("command".into(), utf8(program)?.into());
    let args = old["args"].as_array().map(|args| {
        args.iter()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect()
    });
    server.insert("args".into(), server_args(args, root).into());
    let server = Value::Object(server);
    let after = set_json(text, &config, &["mcpServers", "fennio"], &server)?;
    Ok((
        after,
        pretty(&json!({"mcpServers": {"fennio": server}}), "  "),
    ))
}

/// Adds the hook that sends plain `rm` to [`crate::hook`].
fn hook(text: &str, program: &Path) -> Result<(String, String)> {
    let config = parse_json(text)?;
    // Run by a shell on purpose: a version of Claude Code without `args` would
    // otherwise start fennio with none, whose exit code 2 blocks every command.
    let command = format!("{} hook", shell_quote(utf8(program)?));
    let ours = |command: &str| command.replace('\'', "").ends_with("fennio hook");

    let mut groups = match &config["hooks"]["PreToolUse"] {
        Value::Null => Vec::new(),
        Value::Array(groups) => groups.clone(),
        _ => return Err(Error::invalid("`hooks.PreToolUse` is not a list")),
    };
    let group = json!({
        "matcher": "Bash",
        "hooks": [{"type": "command", "command": command, "timeout": 10}],
    });
    let known = groups
        .iter_mut()
        .filter_map(|group| group.get_mut("hooks")?.as_array_mut())
        .flatten()
        .find(|hook| hook["command"].as_str().is_some_and(ours));
    match known {
        Some(hook) => hook["command"] = command.into(),
        None => groups.push(group.clone()),
    }
    let after = set_json(text, &config, &["hooks", "PreToolUse"], &groups.into())?;
    Ok((
        after,
        pretty(&json!({"hooks": {"PreToolUse": [group]}}), "  "),
    ))
}

fn shell_quote(word: &str) -> String {
    if word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

fn pretty(value: &Value, indent: &str) -> String {
    let mut out = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut writer = serde_json::Serializer::with_formatter(&mut out, format);
    // Writing a value to memory cannot fail.
    let _ = value.serialize(&mut writer);
    String::from_utf8(out).unwrap_or_default()
}

/// Sets one value and leaves every other byte of the text alone. `config` is
/// the parsed text.
fn set_json(text: &str, config: &Value, path: &[&str], value: &Value) -> Result<String> {
    let (first, rest) = (path[0], &path[1..]);
    let old = config.get(first);
    if rest
        .iter()
        .try_fold(old, |v, k| v.map(|v| v.get(k)))
        .flatten()
        == Some(value)
    {
        return Ok(text.to_owned());
    }
    let start = text.len() - text.trim_start().len();
    if text.trim().is_empty() {
        let nested = nest(path, value.clone());
        return Ok(pretty(&nested, "  ") + "\n");
    }

    let object = scan_object(text, start);
    let mut unit = "  ".to_owned();
    let mut spread = true;
    if let Some(member) = object.members.first() {
        let gap = &text[start + 1..member.key_start];
        spread = gap.contains('\n');
        if spread {
            unit = gap.rsplit('\n').next().unwrap_or_default().to_owned();
        }
    }
    set_in_object(text, &object, path, value, &unit, "", spread)
}

struct ObjectText {
    members: Vec<Member>,
    /// Where the closing brace is.
    close: usize,
}

struct Member {
    key: String,
    key_start: usize,
    value: Range<usize>,
}

/// `unit` is one step of indentation and `indent` that of this object's
/// closing brace. Without `spread` everything is on one line.
fn set_in_object(
    text: &str,
    object: &ObjectText,
    path: &[&str],
    value: &Value,
    unit: &str,
    indent: &str,
    spread: bool,
) -> Result<String> {
    let inner = format!("{indent}{unit}");
    let write = |value: &Value| {
        if spread {
            pretty(value, unit).replace('\n', &format!("\n{inner}"))
        } else {
            value.to_string()
        }
    };
    let splice = |range: Range<usize>, new: &str| {
        format!("{}{new}{}", &text[..range.start], &text[range.end..])
    };
    // Readers take the last one when a key is repeated.
    if let Some(member) = object.members.iter().rev().find(|m| m.key == path[0]) {
        if path.len() == 1 {
            return Ok(splice(member.value.clone(), &write(value)));
        }
        if !text[member.value.clone()].starts_with('{') {
            return Err(Error::invalid(format!("`{}` is not an object", path[0])));
        }
        let child = scan_object(text, member.value.start);
        return set_in_object(text, &child, &path[1..], value, unit, &inner, spread);
    }

    let value = match path.len() {
        1 => value.clone(),
        _ => nest(&path[1..], value.clone()),
    };
    let key = Value::from(path[0]);
    let member = if spread {
        format!("\n{inner}{key}: {}", write(&value))
    } else {
        format!("{key}:{}", write(&value))
    };
    Ok(match object.members.last() {
        Some(last) => splice(last.value.end..last.value.end, &format!(",{member}")),
        None => {
            let end = if spread {
                format!("\n{indent}")
            } else {
                String::new()
            };
            // Whatever space was between the braces goes.
            let open = text[..object.close].rfind('{').unwrap_or_default() + 1;
            splice(open..object.close, &format!("{member}{end}"))
        }
    })
}

fn nest(path: &[&str], value: Value) -> Value {
    path.iter().rev().fold(value, |v, key| json!({ *key: v }))
}

/// Finds the members of the object that starts at `start`. The text is known
/// to be valid JSON.
fn scan_object(text: &str, start: usize) -> ObjectText {
    let bytes = text.as_bytes();
    let blank = |mut at: usize| {
        while bytes[at].is_ascii_whitespace() || bytes[at] == b',' || bytes[at] == b':' {
            at += 1;
        }
        at
    };
    let mut members = Vec::new();
    let mut at = blank(start + 1);
    while bytes[at] != b'}' {
        let key_start = at;
        let key_end = skip_value(bytes, at);
        let value_start = blank(key_end);
        let value_end = skip_value(bytes, value_start);
        members.push(Member {
            key: serde_json::from_str(&text[key_start..key_end]).unwrap_or_default(),
            key_start,
            value: value_start..value_end,
        });
        at = blank(value_end);
    }
    ObjectText { members, close: at }
}

/// The end of the value that starts at `at`.
fn skip_value(bytes: &[u8], mut at: usize) -> usize {
    let mut depth = 0;
    loop {
        match bytes[at] {
            b'"' => {
                at += 1;
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        at += 1;
        let ends = bytes
            .get(at)
            .is_none_or(|b| b.is_ascii_whitespace() || b",:}]".contains(b));
        if depth == 0 && ends {
            return at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str, path: &[&str], value: Value) -> String {
        let config = parse_json(text).unwrap();
        let after = set_json(text, &config, path, &value).unwrap();
        // The result is what a plain edit of the parsed value gives.
        let mut expected = config;
        let mut spot = &mut expected;
        for key in path {
            spot = &mut spot[*key];
        }
        *spot = value;
        assert_eq!(parse_json(&after).unwrap(), expected, "{after}");
        after
    }

    #[test]
    fn json_changes_touch_nothing_else() {
        assert_eq!(
            set("", &["a", "b"], json!(1)),
            "{\n  \"a\": {\n    \"b\": 1\n  }\n}\n"
        );
        assert_eq!(set("{}", &["a"], json!(1)), "{\n  \"a\": 1\n}");
        assert_eq!(
            set("{\"z\":1,\"a\":{ }}", &["a", "b"], json!([1])),
            "{\"z\":1,\"a\":{\"b\":[1]}}"
        );
        assert_eq!(
            set(
                "{\n\t\"n\": 1.50,\n\t\"a\": {\n\t\t\"x\": [1,2]\n\t}\n}\n",
                &["a", "b"],
                json!({"c": 1})
            ),
            "{\n\t\"n\": 1.50,\n\t\"a\": {\n\t\t\"x\": [1,2],\n\t\t\"b\": {\n\t\t\t\"c\": 1\n\t\t}\n\t}\n}\n"
        );
        assert_eq!(
            set("{\n  \"a\": {\"b\": 1, \"c\": 2}\n}", &["a", "b"], json!(3)),
            "{\n  \"a\": {\"b\": 3, \"c\": 2}\n}"
        );
        // Braces, commas and quotes inside strings.
        set(r#"{"a\"}": "{,\\", "b": "é]"}"#, &["c", "d"], json!(true));
    }

    #[test]
    fn json_that_cannot_hold_the_value_is_refused() {
        for text in ["{", "[]", "{} x", "{\"a\": 1,}", "// note\n{}"] {
            assert!(parse_json(text).is_err(), "{text}");
        }
        let text = r#"{"a": 1}"#;
        let config = parse_json(text).unwrap();
        assert!(set_json(text, &config, &["a", "b"], &json!(1)).is_err());
    }

    #[test]
    fn a_block_is_added_once_and_replaced_in_place() {
        let (first, _) = block("# Mine\n", "").unwrap();
        assert!(first.starts_with("# Mine\n\n<!-- fennio:start"));
        assert_eq!(block(&first, "").unwrap().0, first);

        let old = "a\n<!-- fennio:start v0 -->\nold\n<!-- fennio:end -->\nb\n";
        let (new, _) = block(old, "").unwrap();
        assert!(new.starts_with("a\n<!--") && new.ends_with("-->\nb\n"));
        assert!(!new.contains("old\n"));

        for damaged in [
            "<!-- fennio:start -->\n",
            "<!-- fennio:end -->\n<!-- fennio:start -->",
        ] {
            assert!(block(damaged, "").is_err());
        }
    }

    #[test]
    fn options_added_to_the_server_are_kept() {
        let args = |list: &[&str]| Some(list.iter().map(|a| (*a).to_owned()).collect());
        assert_eq!(server_args(None, None), ["mcp"]);
        assert_eq!(
            server_args(args(&["mcp", "--allow-run"]), Some("/a")),
            ["mcp", "--allow-run", "--root", "/a"]
        );
        let known = args(&["mcp", "--root", "/a"]);
        assert_eq!(server_args(known.clone(), Some("/a")), known.unwrap());
        assert_eq!(server_args(args(&["serve"]), None), ["mcp"]);
    }
}
