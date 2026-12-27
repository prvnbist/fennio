//! What fennio knows about code, built on tree-sitter.

use std::{collections::HashMap, path::Path};

use tree_sitter::{Node, Parser, Tree};

use crate::{
    Error, ErrorCode, Result,
    contract::{Symbol, SymbolKind, SyntaxIssue, SyntaxReport, SyntaxStatus},
};

/// Larger sources are not parsed, because it takes too long.
pub const MAX_PARSE_BYTES: usize = 4 * 1024 * 1024;
/// Most errors in one report.
const MAX_ISSUES: usize = 10;
/// Longest piece of code quoted in an error, in characters.
const MAX_SNIPPET: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    Go,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Swift,
}

impl Language {
    pub fn detect(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Self::Rust,
            "go" => Self::Go,
            "py" | "pyi" => Self::Python,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "swift" => Self::Swift,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Go => "Go",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Tsx => "TSX",
            Self::Swift => "Swift",
        }
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Swift => tree_sitter_swift::LANGUAGE.into(),
        }
    }
}

/// Every symbol in source order. Values inside functions are left out, but
/// functions and types inside functions are included.
pub fn outline(language: Language, source: &str) -> Result<Vec<Symbol>> {
    let tree = parse(language, source)?;
    let mut walker = Walker {
        language,
        source,
        scopes: Vec::new(),
        symbols: Vec::new(),
    };
    walker.walk(&tree);
    let mut symbols = walker.symbols;
    symbols.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    Ok(symbols)
}

/// Symbols called `name`, or `Parent.name`. The parent may be the nearest one
/// only: `Store.open` also finds `open` in `disk.Store`.
pub fn find_symbol(language: Language, source: &str, name: &str) -> Result<Vec<Symbol>> {
    let mut found = outline(language, source)?;
    found.retain(|s| is_called(s, name));
    Ok(found)
}

pub fn is_called(symbol: &Symbol, name: &str) -> bool {
    if symbol.name == name {
        return true;
    }
    let full = full_name(symbol);
    full == name
        || full
            .strip_suffix(name)
            .is_some_and(|before| before.ends_with('.') && name.contains('.'))
}

/// The name with its parents, such as `Store.open`.
pub fn full_name(symbol: &Symbol) -> String {
    match &symbol.parent {
        Some(parent) => format!("{parent}.{}", symbol.name),
        None => symbol.name.clone(),
    }
}

/// The word used for a kind in text output.
pub fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Method => "method",
        SymbolKind::Class => "class",
        SymbolKind::Struct => "struct",
        SymbolKind::Enum => "enum",
        SymbolKind::Interface => "interface",
        SymbolKind::Trait => "trait",
        SymbolKind::Type => "type",
        SymbolKind::Module => "module",
        SymbolKind::Constant => "constant",
    }
}

/// The smallest symbol that contains a line.
pub fn enclosing(language: Language, source: &str, line: usize) -> Result<Option<Symbol>> {
    Ok(enclosing_in(&outline(language, source)?, line).cloned())
}

/// Like [`enclosing`], for an outline that is already at hand.
pub fn enclosing_in(symbols: &[Symbol], line: usize) -> Option<&Symbol> {
    symbols
        .iter()
        // The inner one of two that share their lines.
        .rev()
        .filter(|s| s.start <= line && line <= s.end)
        .min_by_key(|s| s.end - s.start)
}

/// Compares syntax errors before and after a change. Only errors that the
/// change introduced count. `before` is `None` for a new file.
pub fn check(path: &Path, before: Option<&str>, after: &str) -> SyntaxReport {
    let report = |status, errors| SyntaxReport { status, errors };
    let Some(language) = Language::detect(path) else {
        return report(SyntaxStatus::Unsupported, Vec::new());
    };
    let Ok(now) = issues(language, after) else {
        return report(SyntaxStatus::Unsupported, Vec::new());
    };
    if now.is_empty() {
        return report(SyntaxStatus::Clean, Vec::new());
    }
    let mut errors = match before {
        // If the old text cannot be parsed, nothing can be blamed on the change.
        Some(before) => match issues(language, before) {
            Ok(old) => introduced(before, &old, after, now),
            Err(_) => return report(SyntaxStatus::Unsupported, Vec::new()),
        },
        None => now,
    };
    errors.truncate(MAX_ISSUES);
    let status = if errors.is_empty() {
        SyntaxStatus::Clean
    } else {
        SyntaxStatus::NewErrors
    };
    report(status, errors)
}

/// Removes the errors that were there before. An old error either sits on a
/// line with the same text, or says the same inside the part that changed.
fn introduced(
    before: &str,
    old: &[SyntaxIssue],
    after: &str,
    now: Vec<SyntaxIssue>,
) -> Vec<SyntaxIssue> {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let text = |lines: &[&str], line: usize| {
        lines
            .get(line - 1)
            .map_or(String::new(), |l| l.trim().to_owned())
    };

    let mut known: HashMap<(String, String), usize> = HashMap::new();
    for issue in old {
        let key = (issue.message.clone(), text(&old_lines, issue.line));
        *known.entry(key).or_default() += 1;
    }
    let mut left: Vec<SyntaxIssue> = Vec::new();
    for issue in now {
        let key = (issue.message.clone(), text(&new_lines, issue.line));
        match known.get_mut(&key) {
            Some(count) if *count > 0 => *count -= 1,
            _ => left.push(issue),
        }
    }

    let same = |pair: &(&&str, &&str)| pair.0 == pair.1;
    let head = old_lines.iter().zip(&new_lines).take_while(same).count();
    let tail = old_lines[head..]
        .iter()
        .rev()
        .zip(new_lines[head..].iter().rev())
        .take_while(same)
        .count();
    let changed_in = |lines: &[&str], line: usize| line > head && line <= lines.len() - tail;
    let mut inside: HashMap<String, usize> = HashMap::new();
    for issue in old.iter().filter(|i| changed_in(&old_lines, i.line)) {
        let key = (issue.message.clone(), text(&old_lines, issue.line));
        // Not already used to explain an error on an equal line.
        if let Some(count) = known.get_mut(&key).filter(|c| **c > 0) {
            *count -= 1;
            *inside.entry(issue.message.clone()).or_default() += 1;
        }
    }
    left.retain(|issue| {
        let explained = changed_in(&new_lines, issue.line)
            && inside.get(&issue.message).is_some_and(|count| *count > 0);
        if explained && let Some(count) = inside.get_mut(&issue.message) {
            *count -= 1;
        }
        !explained
    });
    left
}

/// Syntax errors in source order, at most one for each line.
fn issues(language: Language, source: &str) -> Result<Vec<SyntaxIssue>> {
    let tree = parse(language, source)?;
    let total = source.lines().count().max(1);
    let mut found: Vec<SyntaxIssue> = Vec::new();
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        let message = if node.is_missing() {
            Some(format!("missing `{}`", node.kind()))
        } else if node.is_error() {
            Some(match snippet(node, source) {
                Some(code) => format!("syntax error near `{code}`"),
                None => "syntax error".to_owned(),
            })
        } else {
            None
        };
        if let Some(message) = message {
            let line = (node.start_position().row + 1).min(total);
            if found.last().is_none_or(|last| last.line != line) {
                found.push(SyntaxIssue { line, message });
            }
        }
        if node.has_error() && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    Ok(found)
}

fn snippet(node: Node<'_>, source: &str) -> Option<String> {
    let line = text_of(node, source).trim_start().lines().next()?.trim();
    match line.char_indices().nth(MAX_SNIPPET) {
        Some((end, _)) => Some(format!("{}…", &line[..end])),
        None => (!line.is_empty()).then(|| line.to_owned()),
    }
}

fn parse(language: Language, source: &str) -> Result<Tree> {
    if source.len() > MAX_PARSE_BYTES {
        return Err(Error::new(
            ErrorCode::TooLarge,
            "the file is too large for symbols (over 4 MB)",
        )
        .hint("Use `grep`, or `view` with a line range."));
    }
    let failed = || {
        Error::new(
            ErrorCode::Unsupported,
            format!("the {} parser failed", language.name()),
        )
    };
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar())
        .map_err(|_| failed())?;
    parser.parse(source, None).ok_or_else(failed)
}

fn text_of<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    /// Holds methods: a class, an implementation, an object.
    Type,
    Module,
    Function,
}

struct Scope {
    depth: usize,
    name: Option<String>,
    kind: ScopeKind,
}

/// A node on the way down to the current one.
struct Ancestor<'t> {
    node: Node<'t>,
    /// First row of the attributes just before the next child.
    attributes: Option<usize>,
}

struct Walker<'s> {
    language: Language,
    source: &'s str,
    scopes: Vec<Scope>,
    symbols: Vec<Symbol>,
}

impl Walker<'_> {
    /// Visits every node without recursion: source can nest very deeply.
    fn walk(&mut self, tree: &Tree) {
        let mut cursor = tree.walk();
        let mut above: Vec<Ancestor<'_>> = Vec::new();
        loop {
            let node = cursor.node();
            if node.is_named() {
                self.visit(node, &above);
                if let Some(parent) = above.last_mut() {
                    match node.kind() {
                        "attribute_item" | "decorator" => {
                            parent.attributes.get_or_insert(node.start_position().row);
                        }
                        "line_comment" | "block_comment" | "comment" => {}
                        _ => parent.attributes = None,
                    }
                }
            }
            if cursor.goto_first_child() {
                above.push(Ancestor {
                    node,
                    attributes: None,
                });
                continue;
            }
            loop {
                while self.scopes.last().is_some_and(|s| s.depth >= above.len()) {
                    self.scopes.pop();
                }
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    return;
                }
                above.pop();
            }
        }
    }

    fn visit(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        match self.language {
            Language::Rust => self.rust(node, above),
            Language::Go => self.go(node, above),
            Language::Python => self.python(node, above),
            Language::JavaScript | Language::TypeScript | Language::Tsx => {
                self.javascript(node, above);
            }
            Language::Swift => self.swift(node, above),
        }
        // Values inside a function without a name are local too.
        if matches!(
            node.kind(),
            "arrow_function" | "function_expression" | "func_literal" | "lambda_literal"
        ) {
            self.scope(None, ScopeKind::Function, above);
        }
    }

    fn rust(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        let kind = match node.kind() {
            "function_item" | "function_signature_item" => self.function_kind(),
            "struct_item" | "union_item" => SymbolKind::Struct,
            "enum_item" => SymbolKind::Enum,
            "trait_item" => SymbolKind::Trait,
            "type_item" if !self.in_type() => SymbolKind::Type,
            "macro_definition" => SymbolKind::Function,
            "const_item" | "static_item" if !self.in_function() => SymbolKind::Constant,
            "mod_item" if field(node, "body").is_some() => SymbolKind::Module,
            "impl_item" => {
                let name = field(node, "type").map(|t| base_type(t, self.source));
                self.scope(name, ScopeKind::Type, above);
                return;
            }
            _ => return,
        };
        self.named(node, kind, above);
    }

    fn go(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        match node.kind() {
            "function_declaration" => self.named(node, SymbolKind::Function, above),
            "method_elem" if self.in_type() => self.named(node, SymbolKind::Method, above),
            "method_declaration" => {
                let receiver = field(node, "receiver").and_then(|list| {
                    let mut cursor = list.walk();
                    list.named_children(&mut cursor)
                        .find(|p| p.kind() == "parameter_declaration")
                        .and_then(|p| field(p, "type"))
                });
                let Some(name) = field(node, "name") else {
                    return;
                };
                let name = text_of(name, self.source).to_owned();
                let parent = receiver.map(|t| base_type(t, self.source));
                self.push(node, name, SymbolKind::Method, parent, above);
            }
            "type_spec" => {
                let kind = match field(node, "type").map(|t| t.kind()) {
                    Some("struct_type") => SymbolKind::Struct,
                    Some("interface_type") => SymbolKind::Interface,
                    _ => SymbolKind::Type,
                };
                self.named(node, kind, above);
            }
            "type_alias" => self.named(node, SymbolKind::Type, above),
            "const_spec" | "var_spec" if !self.in_function() => {
                let mut cursor = node.walk();
                let names: Vec<_> = node
                    .children_by_field_name("name", &mut cursor)
                    .filter(|n| n.kind() == "identifier")
                    .map(|n| text_of(n, self.source).to_owned())
                    .collect();
                let depth = self.scopes.len();
                for name in names {
                    self.push(node, name, SymbolKind::Constant, None, above);
                    // One name is not the parent of the next.
                    self.scopes.truncate(depth);
                }
            }
            _ => {}
        }
    }

    fn python(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        match node.kind() {
            "class_definition" => self.named(node, SymbolKind::Class, above),
            "function_definition" => self.named(node, self.function_kind(), above),
            // Only names written as constants, because every other top-level
            // variable would be noise.
            "assignment" if !self.in_function() => {
                let Some(left) = field(node, "left").filter(|l| l.kind() == "identifier") else {
                    return;
                };
                let name = text_of(left, self.source);
                if name.chars().any(char::is_uppercase) && !name.chars().any(char::is_lowercase) {
                    self.push(node, name.to_owned(), SymbolKind::Constant, None, above);
                }
            }
            _ => {}
        }
    }

    fn javascript(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        match node.kind() {
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                self.named_or_default(node, SymbolKind::Function, above);
            }
            "class_declaration" | "abstract_class_declaration" => {
                self.named_or_default(node, SymbolKind::Class, above);
            }
            // `export default` in front of something without a name.
            "function_expression" | "arrow_function" | "class"
                if above
                    .last()
                    .is_some_and(|a| a.node.kind() == "export_statement") =>
            {
                let kind = value_kind(node).unwrap_or(SymbolKind::Function);
                self.named_or_default(node, kind, above);
            }
            "interface_declaration" => self.named(node, SymbolKind::Interface, above),
            "enum_declaration" => self.named(node, SymbolKind::Enum, above),
            "type_alias_declaration" => self.named(node, SymbolKind::Type, above),
            "internal_module" | "module" => self.named(node, SymbolKind::Module, above),
            "method_definition" => self.named(node, SymbolKind::Method, above),
            "method_signature" | "abstract_method_signature" if self.in_type() => {
                self.named(node, SymbolKind::Method, above);
            }
            "variable_declarator" => {
                let Some(name) = field(node, "name").filter(|n| n.kind() == "identifier") else {
                    return;
                };
                let name = text_of(name, self.source).to_owned();
                let value = field(node, "value");
                let is_const = above
                    .last()
                    .and_then(|a| field(a.node, "kind"))
                    .is_some_and(|k| text_of(k, self.source) == "const");
                if let Some(kind) = value.and_then(value_kind) {
                    self.push(node, name, kind, None, above);
                } else if is_const && !self.in_function() {
                    self.push(node, name, SymbolKind::Constant, None, above);
                }
            }
            // `handler = () => {}` in a class, and `handler: () => {}` in an
            // object that has a name.
            "field_definition" | "public_field_definition" | "pair" if self.in_type() => {
                let name = ["property", "name", "key"]
                    .iter()
                    .find_map(|f| field(node, f));
                let is_function = field(node, "value").and_then(value_kind).is_some();
                if let Some(name) = name.filter(|_| is_function) {
                    let name = unquote(text_of(name, self.source));
                    self.push(node, name, SymbolKind::Method, None, above);
                }
            }
            // `exports.run = function () {}`
            "assignment_expression" if !self.in_function() => {
                let name = field(node, "left").and_then(|l| field(l, "property"));
                let kind = field(node, "right").and_then(value_kind);
                if let (Some(name), Some(kind)) = (name, kind) {
                    let name = text_of(name, self.source).to_owned();
                    self.push(node, name, kind, None, above);
                }
            }
            _ => {}
        }
    }

    fn swift(&mut self, node: Node<'_>, above: &[Ancestor<'_>]) {
        match node.kind() {
            "class_declaration" => {
                let kind = match field(node, "declaration_kind").map(|k| k.kind()) {
                    Some("struct") => SymbolKind::Struct,
                    Some("enum") => SymbolKind::Enum,
                    Some("extension") => {
                        let name = field(node, "name").map(|n| base_type(n, self.source));
                        self.scope(name, ScopeKind::Type, above);
                        return;
                    }
                    _ => SymbolKind::Class,
                };
                self.named(node, kind, above);
            }
            "protocol_declaration" => self.named(node, SymbolKind::Interface, above),
            "function_declaration" | "protocol_function_declaration" => {
                self.named(node, self.function_kind(), above);
            }
            "init_declaration" => self.fixed(node, "init", above),
            "deinit_declaration" => self.fixed(node, "deinit", above),
            "subscript_declaration" => self.fixed(node, "subscript", above),
            "typealias_declaration" if !self.in_function() => {
                self.named(node, SymbolKind::Type, above);
            }
            "property_declaration" if !self.in_function() => {
                let Some(name) = field(node, "name") else {
                    return;
                };
                let name = text_of(name, self.source).trim().to_owned();
                let computed = field(node, "computed_value").is_some();
                if computed && self.in_type() {
                    self.push(node, name, SymbolKind::Method, None, above);
                } else if !self.in_type() || self.is_static(node) {
                    self.push(node, name, SymbolKind::Constant, None, above);
                }
            }
            _ => {}
        }
    }

    fn is_static(&self, node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .filter(|c| c.kind() == "modifiers")
            .any(|m| {
                text_of(m, self.source)
                    .split_whitespace()
                    .any(|word| word == "static")
            })
    }

    fn in_type(&self) -> bool {
        self.scopes
            .last()
            .is_some_and(|s| s.kind == ScopeKind::Type)
    }

    fn in_function(&self) -> bool {
        self.scopes.iter().any(|s| s.kind == ScopeKind::Function)
    }

    fn function_kind(&self) -> SymbolKind {
        if self.in_type() {
            SymbolKind::Method
        } else {
            SymbolKind::Function
        }
    }

    fn scope(&mut self, name: Option<String>, kind: ScopeKind, above: &[Ancestor<'_>]) {
        self.scopes.push(Scope {
            depth: above.len(),
            name,
            kind,
        });
    }

    fn named(&mut self, node: Node<'_>, kind: SymbolKind, above: &[Ancestor<'_>]) {
        if let Some(name) = field(node, "name") {
            let name = unquote(text_of(name, self.source));
            self.push(node, name, kind, None, above);
        }
    }

    fn named_or_default(&mut self, node: Node<'_>, kind: SymbolKind, above: &[Ancestor<'_>]) {
        let name = field(node, "name").map_or("default", |n| text_of(n, self.source));
        self.push(node, name.to_owned(), kind, None, above);
    }

    fn fixed(&mut self, node: Node<'_>, name: &str, above: &[Ancestor<'_>]) {
        self.push(node, name.to_owned(), SymbolKind::Method, None, above);
    }

    /// Records a symbol and opens its scope. `parent` replaces the enclosing
    /// scopes, for languages that write methods outside their type.
    fn push(
        &mut self,
        node: Node<'_>,
        name: String,
        kind: SymbolKind,
        parent: Option<String>,
        above: &[Ancestor<'_>],
    ) {
        if name.is_empty() || name == "_" {
            return;
        }
        let parent = parent.or_else(|| {
            let names: Vec<_> = self
                .scopes
                .iter()
                .filter_map(|s| s.name.as_deref())
                .collect();
            (!names.is_empty()).then(|| names.join("."))
        });
        let (start, end) = extent(node, above);
        self.symbols.push(Symbol {
            name: name.clone(),
            kind,
            start,
            end,
            parent,
        });
        let scope = match kind {
            SymbolKind::Function | SymbolKind::Method => ScopeKind::Function,
            SymbolKind::Module => ScopeKind::Module,
            _ => ScopeKind::Type,
        };
        self.scope(Some(name), scope, above);
    }
}

/// The first and last line of a symbol, with its attributes, decorators and
/// keywords such as `export` that wrap it in the tree.
fn extent(node: Node<'_>, above: &[Ancestor<'_>]) -> (usize, usize) {
    let mut outer = node;
    let mut start = node.start_position().row;
    for ancestor in above.iter().rev() {
        start = start.min(outer.start_position().row);
        if let Some(row) = ancestor.attributes {
            start = start.min(row);
        }
        let parent = ancestor.node;
        let wraps = match parent.kind() {
            "export_statement" | "decorated_definition" | "ambient_declaration" => true,
            "lexical_declaration"
            | "variable_declaration"
            | "type_declaration"
            | "const_declaration"
            | "var_declaration"
            | "expression_statement" => parent.named_child_count() == 1,
            _ => false,
        };
        if !wraps {
            break;
        }
        outer = parent;
    }
    start = start.min(outer.start_position().row);
    let last = outer.end_position();
    // Some nodes end with their line break.
    let end = if last.column == 0 && last.row > start {
        last.row - 1
    } else {
        last.row
    };
    (start + 1, end + 1)
}

/// What a JavaScript value makes of the name it is given to.
fn value_kind(value: Node<'_>) -> Option<SymbolKind> {
    match value.kind() {
        "arrow_function" | "function_expression" | "generator_function" => {
            Some(SymbolKind::Function)
        }
        "class" => Some(SymbolKind::Class),
        _ => None,
    }
}

/// The plain name of a type: `Store` for `&mut disk::Store<T>` or `*Store[T]`.
fn base_type(node: Node<'_>, source: &str) -> String {
    let text = text_of(node, source).trim_start_matches(['&', '*', '(', ' ']);
    let text = text.strip_prefix("mut ").unwrap_or(text);
    let text = text.strip_prefix("dyn ").unwrap_or(text);
    let end = text
        .find(['<', '[', ' ', ')', '\n'])
        .filter(|end| *end > 0)
        .unwrap_or(text.len());
    let text = &text[..end];
    text.rsplit("::").next().unwrap_or(text).to_owned()
}

fn unquote(name: &str) -> String {
    name.trim_matches(['"', '\'']).to_owned()
}

#[cfg(test)]
mod tests;
