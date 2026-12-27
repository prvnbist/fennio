use crate::{
    Context, Error, ErrorCode, Render, Result,
    contract::{OutlineFile, OutlineRequest, OutlineResponse, Symbol},
    fsio, limits,
    syntax::{self, Language},
};

pub fn outline(ctx: &Context, request: &OutlineRequest) -> Result<OutlineResponse> {
    if request.paths.is_empty() {
        return Err(Error::invalid("give at least one file"));
    }
    let files = request
        .paths
        .iter()
        .map(|asked| {
            let path = ctx.resolve(asked)?;
            if path.is_dir() {
                return Err(Error::new(
                    ErrorCode::WrongKind,
                    format!("{} is a folder", asked.display()),
                )
                .hint("Give files. Use `find` or `tree` to see what is in a folder."));
            }
            let language = Language::detect(&path).ok_or_else(|| {
                Error::new(
                    ErrorCode::Unsupported,
                    format!("{} is not in a supported language", asked.display()),
                )
                .hint(
                    "Rust, Go, Python, JavaScript, TypeScript and Swift have outlines. \
                     Use `view` or `grep` for other files.",
                )
            })?;
            let file = fsio::read_text(&path)?;
            Ok(OutlineFile {
                path: ctx.show(&path),
                language: language.name().to_owned(),
                total_lines: file.text.lines().count(),
                symbols: syntax::outline(language, &file.text)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(OutlineResponse { files })
}

/// `40-90 method Store.open`. The name can be passed to `view` after a `#`.
pub(crate) fn symbol_line(symbol: &Symbol) -> String {
    let Symbol { start, end, .. } = symbol;
    let lines = if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    };
    format!(
        "{lines} {} {}",
        syntax::kind_name(symbol.kind),
        syntax::full_name(symbol)
    )
}

impl Render for OutlineResponse {
    fn render(&self) -> String {
        let mut out = String::new();
        let mut left_out = 0;
        for file in &self.files {
            if left_out == 0 {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "{} ({}, {} lines)\n",
                    file.path.display(),
                    file.language,
                    file.total_lines
                ));
                if file.symbols.is_empty() {
                    out.push_str("  no symbols\n");
                }
            }
            for symbol in &file.symbols {
                let line = symbol_line(symbol);
                if left_out > 0 || out.len() + line.len() > limits::MAX_OUTPUT_BYTES {
                    left_out += 1;
                    continue;
                }
                out.push_str("  ");
                out.push_str(&line);
                out.push('\n');
            }
        }
        if left_out > 0 {
            out.push_str(&format!(
                "note: {left_out} more symbols are not shown. Use `grep` to look for one.\n"
            ));
        }
        out
    }
}
