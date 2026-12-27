//! The tools: their names, descriptions, inputs and what they call.
//!
//! Related operations share a tool, chosen with `action`, because every tool
//! definition is sent to the model in every session. Inputs come from the
//! contract types, flattened so that `limit` and `offset` are plain fields.

use fennio_core::{
    Context, Error, ErrorCode, Render, Result,
    contract::{
        ApplyRequest, ChangeResponse, Checkpoint, CheckpointCreateRequest, CheckpointDiffRequest,
        CheckpointDiffResponse, CheckpointListRequest, CheckpointListResponse,
        CheckpointRestoreRequest, CopyRequest, EditRequest, FindRequest, FindResponse, GrepRequest,
        GrepResponse, HistoryRequest, HistoryResponse, InfoRequest, InfoResponse, JobListRequest,
        JobListResponse, JobLogsRequest, JobLogsResponse, JobStopRequest, JobStopResponse,
        JobWaitRequest, JobWaitResponse, MkdirRequest, MoveRequest, OutlineRequest,
        OutlineResponse, RemoveRequest, ReplaceRequest, RunRequest, RunResponse, TreeRequest,
        TreeResponse, Truncation, UndoRequest, ViewRequest, ViewResponse, WriteRequest,
    },
    ops,
};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::words::translate;

type Object = Map<String, Value>;

/// What the server was started with.
#[derive(Debug, Clone, Copy, Default)]
pub struct Access {
    pub read_only: bool,
    pub allow_run: bool,
}

pub struct Tool {
    pub name: &'static str,
    about: &'static str,
    /// One action without a name, or several that `action` chooses from.
    actions: &'static [Action],
    /// `run` and `jobs`, which reach outside the root folders.
    runs: bool,
}

pub struct Action {
    name: &'static str,
    /// Changes files or stored history.
    pub changes: bool,
    schema: fn() -> Value,
    call: fn(&Context, Value) -> Result<String>,
}

macro_rules! action {
    ($name:literal, $request:ty, $op:path) => {
        Action {
            name: $name,
            changes: false,
            schema: schema_of::<$request>,
            call: |ctx, args| answer(&$op(ctx, &read::<$request>(args)?)?),
        }
    };
    (changes $name:literal, $request:ty, $op:path) => {
        Action {
            changes: true,
            ..action!($name, $request, $op)
        }
    };
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "find",
        about: "Find files and folders by name, type or age.",
        actions: &[action!("", FindRequest, ops::find::find)],
        runs: false,
    },
    Tool {
        name: "grep",
        about: "Search inside files. Set `block` to get the whole function around each match \
                instead of reading the files after.",
        actions: &[action!("", GrepRequest, ops::grep::grep)],
        runs: false,
    },
    Tool {
        name: "view",
        about: "Read files, line ranges, or a single function or type with `file#name`. Several \
                targets fit in one call.",
        actions: &[action!("", ViewRequest, ops::view::view)],
        runs: false,
    },
    Tool {
        name: "overview",
        about: "Get your bearings before reading: a folder's `tree`, a file's functions and types \
                with `outline`, or size, line count and hash with `info`.",
        actions: &[
            action!("tree", TreeRequest, ops::tree::tree),
            action!("outline", OutlineRequest, ops::outline::outline),
            action!("info", InfoRequest, ops::info::info),
        ],
        runs: false,
    },
    Tool {
        name: "edit",
        about: "Change text in files. Use `replace` for a rename across many files (it previews \
                unless `apply` is true) and `apply` for several changes that must succeed or fail \
                together. Every change returns an id that `history` can undo.",
        actions: &[
            action!(changes "edit", EditRequest, ops::edit::edit),
            action!(changes "write", WriteRequest, ops::write::write),
            action!(changes "replace", ReplaceRequest, ops::replace::replace),
            action!(changes "apply", ApplyRequest, ops::apply::apply),
        ],
        runs: false,
    },
    Tool {
        name: "files",
        about: "Create, copy, move or remove files and folders. Use it instead of shell rm, mv and \
                cp: removed items go to the Trash, nothing is overwritten unless asked, and \
                `history` can undo it.",
        actions: &[
            action!(changes "mkdir", MkdirRequest, ops::files::mkdir),
            action!(changes "copy", CopyRequest, ops::files::copy),
            action!(changes "move", MoveRequest, ops::files::rename),
            action!(changes "remove", RemoveRequest, ops::files::remove),
        ],
        runs: false,
    },
    Tool {
        name: "history",
        about: "Undo changes made with these tools. Before risky work of any kind, take a \
                `checkpoint_create` snapshot of the folder; `checkpoint_restore` brings it back \
                (it previews unless `apply` is true).",
        actions: &[
            action!("list", HistoryRequest, ops::undo::history),
            action!(changes "undo", UndoRequest, ops::undo::undo),
            action!(changes "checkpoint_create", CheckpointCreateRequest, ops::checkpoint::create),
            action!(
                "checkpoint_list",
                CheckpointListRequest,
                ops::checkpoint::list
            ),
            action!(
                "checkpoint_diff",
                CheckpointDiffRequest,
                ops::checkpoint::diff
            ),
            action!(changes "checkpoint_restore", CheckpointRestoreRequest, ops::checkpoint::restore),
        ],
        runs: false,
    },
    Tool {
        name: "run",
        about: "Run a command with a time limit and shortened output. Use it for tests, builds and \
                anything that may hang or print a lot. Start servers with `background`, then use \
                `jobs`.",
        actions: &[action!("", RunRequest, ops::run::run)],
        runs: true,
    },
    Tool {
        name: "jobs",
        about: "Follow commands started with `run`: read or search the full output, wait for a \
                line to appear, or stop them.",
        actions: &[
            action!("list", JobListRequest, ops::jobs::list),
            action!("logs", JobLogsRequest, ops::jobs::logs),
            action!("wait", JobWaitRequest, ops::jobs::wait),
            action!("stop", JobStopRequest, ops::jobs::stop),
        ],
        runs: true,
    },
];

/// Texts that are clearer here than the contract's, for a field of one tool.
const FIELD_NOTES: &[(&str, &str, &str)] = &[
    (
        "grep",
        "mode",
        "`content` shows lines, `files` only names, `count` matches per file.",
    ),
    (
        "history",
        "id",
        "The change to undo (default: the newest), or the checkpoint.",
    ),
    (
        "history",
        "all",
        "Include ignored files such as build output.",
    ),
    ("edit", "apply", "Make the replacement. Otherwise preview."),
    (
        "history",
        "apply",
        "Carry out the restore. Otherwise preview.",
    ),
    ("jobs", "all", "Include finished jobs."),
    ("jobs", "timeout_secs", "How long to wait. Defaults to 60."),
];

impl Tool {
    fn offered(&self, access: Access) -> impl Iterator<Item = &'static Action> {
        let hidden = self.runs && (access.read_only || !access.allow_run);
        self.actions
            .iter()
            .filter(move |a| !hidden && !(access.read_only && a.changes))
    }

    /// True when no action on offer changes anything.
    pub fn only_reads(&self, access: Access) -> bool {
        !self.runs && self.offered(access).all(|a| !a.changes)
    }

    fn has_actions(&self) -> bool {
        !self.actions[0].name.is_empty()
    }

    /// Description and input, or nothing when the tool is not offered.
    pub fn define(&self, access: Access) -> Option<(String, Object)> {
        let actions: Vec<_> = self.offered(access).collect();
        if actions.is_empty() {
            return None;
        }
        let mut description = self.about.to_owned();
        let mut properties = Object::new();
        if self.has_actions() {
            let names: Vec<_> = actions.iter().map(|a| a.name).collect();
            properties.insert("action".into(), json!({"type": "string", "enum": names}));
        }
        for action in &actions {
            let input = Input::new((action.schema)());
            if self.has_actions() {
                description.push_str(&format!("\n- {}: {}", action.name, input.signature()));
            }
            for (name, field) in input.fields {
                let known = properties.entry(name).or_insert_with(|| field.clone());
                if known.get("description").is_none()
                    && let Some(text) = field.get("description")
                {
                    known["description"] = text.clone();
                }
            }
        }
        for (tool, field, text) in FIELD_NOTES {
            if *tool == self.name
                && let Some(known) = properties.get_mut(*field)
            {
                known["description"] = (*text).into();
            }
        }
        let required = if self.has_actions() {
            vec!["action".to_owned()]
        } else {
            Input::new((actions[0].schema)()).required
        };
        let mut schema = Object::new();
        schema.insert("type".into(), "object".into());
        schema.insert("properties".into(), properties.into());
        if !required.is_empty() {
            schema.insert("required".into(), required.into());
        }
        Some((description, schema))
    }

    /// Finds the action that a call asks for, and removes its name.
    pub fn choose(&self, access: Access, args: &mut Object) -> Result<&'static Action> {
        let offered: Vec<_> = self.offered(access).collect();
        if offered.is_empty() {
            return Err(Error::new(
                ErrorCode::Unsupported,
                format!("`{}` is not offered in this session", self.name),
            ));
        }
        if !self.has_actions() {
            return Ok(offered[0]);
        }
        let name = args.shift_remove("action");
        let name = name.as_ref().and_then(Value::as_str).unwrap_or_default();
        if let Some(action) = offered.iter().find(|a| a.name == name) {
            return Ok(action);
        }
        if self.actions.iter().any(|a| a.name == name) {
            return Err(Error::new(
                ErrorCode::ReadOnly,
                format!("`{name}` is not offered, because this session is read-only"),
            ));
        }
        let names: Vec<_> = offered.iter().map(|a| a.name).collect();
        Err(Error::invalid(if name.is_empty() {
            "`action` is missing".to_owned()
        } else {
            format!("there is no action `{name}`")
        })
        .hint(format!("Actions: {}", names.join(", "))))
    }
}

impl Action {
    pub fn call(&self, ctx: &Context, mut args: Object) -> Result<String> {
        let input = Input::new((self.schema)());
        // Some clients send null for what they leave out.
        args.retain(|_, value| !value.is_null());
        let unknown = args.keys().find(|k| !input.fields.contains_key(*k));
        let missing = input.required.iter().find(|r| !args.contains_key(*r));
        let problem = match (unknown, missing) {
            (Some(name), _) => Some(format!("`{name}` is not a field here")),
            (_, Some(name)) => Some(format!("`{name}` is missing")),
            _ => None,
        };
        if let Some(problem) = problem {
            return Err(Error::invalid(problem).hint(format!("Fields: {}", input.signature())));
        }
        if input.paged {
            let page: Object = ["limit", "offset"]
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), args.shift_remove(name)?)))
                .collect();
            if !page.is_empty() {
                args.insert("page".into(), page.into());
            }
        }
        (self.call)(ctx, args.into())
    }
}

/// The fields of one action.
struct Input {
    fields: Object,
    required: Vec<String>,
    /// `limit` and `offset` belong in `page`.
    paged: bool,
}

impl Input {
    fn new(mut schema: Value) -> Self {
        let required: Vec<String> = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let mut fields = Object::new();
        let mut paged = false;
        if let Some(properties) = schema["properties"].as_object_mut() {
            for (name, field) in std::mem::take(properties) {
                let field = simplify(field);
                match name.as_str() {
                    "page" => {
                        paged = true;
                        if let Some(inner) = field["properties"].as_object() {
                            fields.extend(inner.clone());
                        }
                    }
                    "steps" => {
                        fields.insert(name, steps());
                    }
                    _ => {
                        fields.insert(name, field);
                    }
                }
            }
        }
        Self {
            fields,
            required,
            paged,
        }
    }

    /// The names of the fields, required ones first, such as `id, path?`.
    fn signature(&self) -> String {
        let optional = self
            .fields
            .keys()
            .filter(|name| !self.required.contains(name))
            .map(|name| format!("{name}?"));
        let all: Vec<_> = self.required.iter().cloned().chain(optional).collect();
        all.join(", ")
    }
}

/// The full schema of a step is a choice of six objects, which is long and
/// which some clients reject.
fn steps() -> Value {
    json!({
        "type": "array",
        "description": "For `apply`. Each has `op` and the fields of that operation: \
            edit (path, edits, expect_hash?), write (path, content, overwrite?, parents?), \
            mkdir (path, parents?), copy and move (from, to, overwrite?), remove (path).",
        "items": {
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["edit", "write", "mkdir", "copy", "move", "remove"],
                },
            },
            "required": ["op"],
        },
    })
}

fn schema_of<T: JsonSchema>() -> Value {
    SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// Reduces a generated schema to what a model needs: type, description,
/// choices and contents.
fn simplify(schema: Value) -> Value {
    let Value::Object(mut schema) = schema else {
        return json!({});
    };
    let own_text = schema.shift_remove("description");
    // `anyOf: [X, null]` is how an optional field with a type of its own looks.
    if let Some(Value::Array(choices)) = schema.shift_remove("anyOf") {
        let chosen = choices.into_iter().find(|c| c["type"] != "null");
        if let Some(Value::Object(chosen)) = chosen.map(simplify) {
            schema = chosen;
        }
    }
    // Choices with a text each.
    if let Some(Value::Array(choices)) = schema.shift_remove("oneOf") {
        let mut names = Vec::new();
        for choice in choices {
            match (choice.get("const"), choice["enum"].as_array()) {
                (Some(name), _) => names.push(name.clone()),
                (None, Some(more)) => names.extend(more.iter().cloned()),
                _ => {}
            }
        }
        schema.insert("type".into(), "string".into());
        schema.insert("enum".into(), names.into());
    }

    let mut out = Object::new();
    if let Some(kind) = schema.shift_remove("type") {
        let kind = match kind {
            Value::Array(kinds) => kinds.into_iter().find(|k| k != "null"),
            one => Some(one),
        };
        out.extend(kind.map(|k| ("type".to_owned(), k)));
    }
    if let Some(text) = own_text.as_ref().and_then(Value::as_str) {
        let text: Vec<_> = text.split_whitespace().collect();
        out.insert("description".into(), text.join(" ").into());
    }
    for key in ["enum", "required"] {
        if let Some(Value::Array(mut list)) = schema.shift_remove(key) {
            // An optional choice lists null too.
            list.retain(|v| !v.is_null());
            out.insert(key.into(), list.into());
        }
    }
    if let Some(items) = schema.shift_remove("items") {
        out.insert("items".into(), without_text(simplify(items)));
    }
    if let Some(Value::Object(properties)) = schema.shift_remove("properties") {
        let properties: Object = properties
            .into_iter()
            .map(|(name, field)| (name, simplify(field)))
            .collect();
        out.insert("properties".into(), properties.into());
    }
    out.into()
}

fn without_text(mut schema: Value) -> Value {
    if let Some(object) = schema.as_object_mut() {
        object.shift_remove("description");
    }
    schema
}

fn read<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args)
        .map_err(|e| Error::invalid(format!("the arguments could not be read: {e}")))
}

fn answer<T: Render + Speaks>(response: &T) -> Result<String> {
    let text = response.render();
    let mut lines: Vec<String> = text
        .trim_end_matches('\n')
        .split('\n')
        .map(|line| {
            let translated = translate(line);
            if translated != line && response.speaks(line) {
                translated
            } else {
                line.to_owned()
            }
        })
        .collect();
    if text.trim().is_empty() {
        lines = vec!["Nothing to show.".to_owned()];
    }
    lines.extend(response.truncation().map(more));
    Ok(lines.join("\n"))
}

fn more(truncation: &Truncation) -> String {
    let shown = truncation.shown;
    let count = match truncation.total {
        Some(total) => format!("{shown} of {total} shown"),
        None => format!("{shown} shown, there are more"),
    };
    match truncation.next_offset {
        Some(offset) => format!("[{count}. Next: the same call with offset: {offset}]"),
        None => format!("[{count}]"),
    }
}

/// Tells fennio's own sentences from what it quotes, such as file contents,
/// which must reach the client unchanged.
trait Speaks {
    fn speaks(&self, line: &str) -> bool;
}

fn quotes<'a>(line: &str, mut quoted: impl Iterator<Item = &'a str>) -> bool {
    quoted.any(|text| !text.trim().is_empty() && line.ends_with(text.trim_end()))
}

macro_rules! speaks {
    ($($name:ty: |$response:pat_param, $line:pat_param| $answer:expr;)*) => {$(
        impl Speaks for $name {
            fn speaks(&self, line: &str) -> bool {
                let ($response, $line) = (self, line);
                $answer
            }
        }
    )*};
}

speaks! {
    ViewResponse: |_, _| false;
    TreeResponse: |_, _| false;
    OutlineResponse: |_, _| false;
    InfoResponse: |_, _| false;
    HistoryResponse: |_, _| true;
    Checkpoint: |_, _| true;
    CheckpointListResponse: |_, _| true;
    CheckpointDiffResponse: |_, _| true;
    JobListResponse: |_, _| true;
    JobStopResponse: |_, _| true;
    FindResponse: |r, line| r.notes.iter().any(|n| line.contains(n.as_str()));
    GrepResponse: |r, line| r.notes.iter().any(|n| line.contains(n.as_str()));
    ChangeResponse: |r, line| {
        !quotes(line, r.files.iter().filter_map(|f| f.diff.as_deref()).flat_map(str::lines))
    };
    RunResponse: |r, line| !quotes(line, r.head.iter().chain(&r.tail).map(String::as_str));
    JobLogsResponse: |r, line| !quotes(line, r.lines.iter().map(|l| l.text.as_str()));
    JobWaitResponse: |r, line| !quotes(line, r.matched.iter().map(|l| l.text.as_str()));
}

pub fn describe(error: &Error) -> String {
    let code = serde_json::to_value(error.code).unwrap_or_default();
    let code = code.as_str().unwrap_or("error");
    let mut text = format!("error ({code}): {}", translate(&error.message));
    if let Some(hint) = &error.hint {
        text.push_str(&format!("\nhint: {}", translate(hint)));
    }
    if error.retryable {
        text.push_str("\nThe same call may work if repeated.");
    }
    text
}

#[cfg(test)]
mod tests {
    use fennio_core::contract::{ChangeAction, FileChange, FindResponse, Page, SortKey, Step};

    use super::*;

    const ALL: Access = Access {
        read_only: false,
        allow_run: true,
    };

    fn tool(name: &str) -> &'static Tool {
        TOOLS.iter().find(|t| t.name == name).unwrap()
    }

    /// Stands in for an operation: what the tool passes on is what it returns.
    fn passed<T: DeserializeOwned>(tool_name: &str, args: Value) -> T {
        let Value::Object(mut args) = args else {
            panic!("not an object")
        };
        let action = tool(tool_name).choose(ALL, &mut args).unwrap();
        let capture = Action {
            call: |_, args| {
                CAPTURE.set(Some(args));
                Ok(String::new())
            },
            ..*action
        };
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path(), &dir.path().join("data")).unwrap();
        capture.call(&ctx, args).unwrap();
        read(CAPTURE.take().unwrap()).unwrap()
    }

    thread_local! {
        static CAPTURE: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn inputs_are_flat_and_plain() {
        for tool in TOOLS {
            let (description, schema) = tool.define(ALL).unwrap();
            assert!(!description.is_empty());
            assert_eq!(schema["type"], "object");
            let text = Value::from(schema).to_string();
            for word in [
                "$ref", "$defs", "oneOf", "anyOf", "allOf", "null", "\"page\"",
            ] {
                assert!(!text.contains(word), "{}: {word} in {text}", tool.name);
            }
        }
        let (_, find) = tool("find").define(ALL).unwrap();
        assert_eq!(
            find["properties"]["kind"]["enum"],
            json!(["file", "dir", "symlink", "other"])
        );
        assert_eq!(find["properties"]["limit"]["type"], "integer");
        assert!(find.get("required").is_none());
        let (_, grep) = tool("grep").define(ALL).unwrap();
        assert_eq!(grep["required"], json!(["pattern"]));
        assert_eq!(
            grep["properties"]["mode"]["enum"],
            json!(["content", "files", "count"])
        );
        let (_, edit) = tool("edit").define(ALL).unwrap();
        assert_eq!(
            edit["properties"]["edits"]["items"]["required"],
            json!(["old", "new"])
        );
    }

    #[test]
    fn definitions_stay_small() {
        let total: usize = TOOLS
            .iter()
            .filter_map(|t| t.define(ALL))
            .map(|(text, schema)| text.len() + Value::from(schema).to_string().len())
            .sum();
        assert!(total < 10_000, "{total} bytes");
    }

    #[test]
    fn arguments_become_requests() {
        assert_eq!(
            passed::<FindRequest>(
                "find",
                json!({"pattern": "*.rs", "sort": "size", "offset": 5, "kind": null})
            ),
            FindRequest {
                pattern: Some("*.rs".into()),
                sort: SortKey::Size,
                page: Page {
                    limit: None,
                    offset: 5
                },
                ..Default::default()
            }
        );
        let logs = |args| passed::<JobLogsRequest>("jobs", args).page;
        assert_eq!(logs(json!({"action": "logs", "id": 1})), None);
        assert_eq!(
            logs(json!({"action": "logs", "id": 1, "limit": 2})),
            Some(Page {
                limit: Some(2),
                offset: 0
            })
        );
        let plan: ApplyRequest = passed(
            "edit",
            json!({"action": "apply", "steps": [{"op": "remove", "path": "a"}]}),
        );
        assert_eq!(plan.steps, [Step::Remove { path: "a".into() }]);
    }

    #[test]
    fn wrong_arguments_are_explained() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path(), &dir.path().join("data")).unwrap();
        let fail = |name: &str, args: Value| {
            let mut args = args.as_object().unwrap().clone();
            let error = tool(name)
                .choose(ALL, &mut args)
                .and_then(|a| a.call(&ctx, args))
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidInput);
            describe(&error)
        };
        assert_eq!(
            fail("history", json!({"action": "undo", "path": "a"})),
            "error (invalid_input): `path` is not a field here\nhint: Fields: id?, force?, dry_run?"
        );
        assert!(fail("files", json!({"action": "copy", "from": "a"})).contains("`to` is missing"));
        assert!(fail("files", json!({"action": "eat"})).contains("mkdir, copy, move, remove"));
        assert!(fail("files", json!({})).contains("`action` is missing"));
        assert!(fail("view", json!({"targets": "a"})).contains("expected a sequence"));
    }

    #[test]
    fn read_only_offers_nothing_that_changes() {
        let access = Access {
            read_only: true,
            allow_run: true,
        };
        let names: Vec<_> = TOOLS
            .iter()
            .filter(|t| t.define(access).is_some())
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["find", "grep", "view", "overview", "history"]);
        let (_, history) = tool("history").define(access).unwrap();
        assert_eq!(
            history["properties"]["action"]["enum"],
            json!(["list", "checkpoint_list", "checkpoint_diff"])
        );
        assert!(history["properties"].get("force").is_none());
        let mut args = json!({"action": "undo"}).as_object().unwrap().clone();
        let error = tool("history").choose(access, &mut args).err().unwrap();
        assert_eq!(error.code, ErrorCode::ReadOnly);
    }

    #[test]
    fn says_how_to_get_the_next_page() {
        let mut truncation = Truncation {
            shown: 50,
            total: Some(120),
            next_offset: Some(50),
        };
        assert_eq!(
            more(&truncation),
            "[50 of 120 shown. Next: the same call with offset: 50]"
        );
        truncation.next_offset = None;
        assert_eq!(more(&truncation), "[50 of 120 shown]");
    }

    #[test]
    fn quoted_text_is_not_translated() {
        let change = ChangeResponse {
            change_id: Some(4),
            applied: true,
            files: vec![FileChange {
                path: "README.md".into(),
                action: ChangeAction::Modified,
                from: None,
                diff: Some("@@ -1 +1 @@\n+Run `fennio undo 4`".into()),
                replacements: 0,
                hash: None,
                syntax: None,
            }],
            truncation: None,
            notes: vec![],
        };
        assert!(!change.speaks("  +Run `fennio undo 4`"));
        assert!(change.speaks("Undo: fennio undo 4"));

        let find = FindResponse {
            entries: vec![],
            truncation: None,
            notes: vec!["Try `--no-ignore`.".into()],
        };
        assert!(find.speaks("note: Try `--no-ignore`."));
        assert!(!find.speaks("docs/`--no-ignore`.md"));
        let text = answer(&find).unwrap();
        assert!(text.contains("no_ignore") && !text.contains("--"), "{text}");
    }
}
