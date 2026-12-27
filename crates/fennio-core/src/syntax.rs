//! What fennio knows about code. The signatures are fixed; phase A fills them
//! in with tree-sitter. Until then every function says "not available", and
//! callers must cope with that.

use std::path::Path;

use crate::{
    Error, Result,
    contract::{Symbol, SyntaxReport, SyntaxStatus},
};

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
}

/// Every symbol in source order.
pub fn outline(_language: Language, _source: &str) -> Result<Vec<Symbol>> {
    Err(Error::not_built("outline"))
}

/// Symbols called `name`, or `Parent.name`.
pub fn find_symbol(language: Language, source: &str, name: &str) -> Result<Vec<Symbol>> {
    let mut found = outline(language, source)?;
    found.retain(|s| {
        s.name == name
            || s.parent
                .as_ref()
                .is_some_and(|parent| format!("{parent}.{}", s.name) == name)
    });
    Ok(found)
}

/// The smallest symbol that contains a line.
pub fn enclosing(language: Language, source: &str, line: usize) -> Result<Option<Symbol>> {
    Ok(outline(language, source)?
        .into_iter()
        .filter(|s| s.start <= line && line <= s.end)
        .min_by_key(|s| s.end - s.start))
}

/// Compares syntax errors before and after a change. Only errors that the
/// change introduced count. `before` is `None` for a new file.
pub fn check(path: &Path, _before: Option<&str>, _after: &str) -> SyntaxReport {
    let status = match Language::detect(path) {
        Some(_) => SyntaxStatus::NotAvailable,
        None => SyntaxStatus::Unsupported,
    };
    SyntaxReport {
        status,
        errors: Vec::new(),
    }
}
