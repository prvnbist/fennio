//! The connection to the client.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fennio_core::{Context, Error, ErrorCode, Result};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
        ToolAnnotations,
    },
    service::{RequestContext, ServerInitializeError},
    transport::stdio,
};

use crate::{
    Options,
    tools::{Access, TOOLS, describe},
};

const INSTRUCTIONS: &str = "\
fennio: file tools with short output, safe edits and undo. Prefer them for changes across \
several files, removing or moving things, risky work, and looking up a function by name. \
Relative paths start at the working folder.";

pub fn serve(ctx: &Context, options: Options) -> Result<()> {
    let access = Access {
        read_only: ctx.ensure_writable().is_err(),
        allow_run: options.allow_run,
    };
    let server = Server {
        ctx: Arc::new(inside_roots(ctx)?),
        access,
        changing: Arc::default(),
    };
    let changing = server.changing.clone();
    let failed = |what: String| Error::new(ErrorCode::Io, format!("the MCP server failed: {what}"));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let result = runtime.block_on(async {
        match server.serve(stdio()).await {
            Ok(running) => running.waiting().await.map_err(|e| e.to_string()),
            // The client left before saying hello.
            Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
        .map(drop)
    });
    // Let a change that is under way finish, and start no other. Nobody is
    // waiting for the rest.
    *lock(&changing) = Gate::Closed;
    runtime.shutdown_background();
    result.map_err(failed)
}

/// Clients such as Claude Desktop start servers in a folder of their own.
/// Relative paths then start at the first root.
fn inside_roots(ctx: &Context) -> Result<Context> {
    match ctx.roots() {
        Some(roots) if !roots.iter().any(|root| ctx.cwd().starts_with(root)) => {
            let mut moved = Context::new(&roots[0], ctx.data_dir())?
                .with_roots(roots)?
                .with_read_only(ctx.ensure_writable().is_err());
            if let Ok(program) = ctx.helper() {
                moved = moved.with_helper(program);
            }
            Ok(moved)
        }
        _ => Ok(ctx.clone()),
    }
}

#[derive(Default)]
enum Gate {
    #[default]
    Open,
    Closed,
}

struct Server {
    ctx: Arc<Context>,
    access: Access,
    /// Clients send calls in parallel. Changes take turns, so that two edits
    /// of one file cannot overwrite each other.
    changing: Arc<Mutex<Gate>>,
}

fn lock(gate: &Mutex<Gate>) -> MutexGuard<'_, Gate> {
    gate.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Server {
    async fn answer(&self, request: CallToolRequestParams) -> Result<String> {
        let tool = TOOLS
            .iter()
            .find(|t| t.name == request.name)
            .ok_or_else(|| Error::invalid(format!("there is no tool `{}`", request.name)))?;
        let mut args = request.arguments.unwrap_or_default();
        let action = tool.choose(self.access, &mut args)?;
        let (ctx, changing) = (self.ctx.clone(), self.changing.clone());
        // Operations block, so they run away from the threads that talk.
        tokio::task::spawn_blocking(move || {
            if !action.changes {
                return action.call(&ctx, args);
            }
            let gate = lock(&changing);
            match *gate {
                Gate::Open => action.call(&ctx, args),
                Gate::Closed => Err(Error::invalid("the server is stopping")),
            }
        })
        .await
        .unwrap_or_else(|_| {
            Err(Error::new(
                ErrorCode::Io,
                "fennio failed unexpectedly. This is a bug in fennio",
            ))
        })
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("fennio", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = TOOLS
            .iter()
            .filter_map(|tool| {
                let (description, schema) = tool.define(self.access)?;
                let hints = ToolAnnotations::new()
                    .read_only(tool.only_reads(self.access))
                    .open_world(tool.name == "run");
                Some(Tool::new(tool.name, description, schema).with_annotations(hints))
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        Ok(match self.answer(request).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(describe(&error))]),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_start_inside_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        for name in ["a/sub", "b"] {
            std::fs::create_dir_all(base.join(name)).unwrap();
        }
        let ctx = |cwd: &str| {
            let ctx = Context::new(&base.join(cwd), &base.join("data"))
                .unwrap()
                .with_roots(&[base.join("a")])
                .unwrap()
                .with_read_only(true);
            inside_roots(&ctx).unwrap()
        };
        assert_eq!(ctx("a/sub").cwd(), base.join("a/sub"));
        let moved = ctx("b");
        assert_eq!(moved.cwd(), base.join("a"));
        assert!(moved.ensure_writable().is_err());
        assert_eq!(moved.roots().unwrap(), [base.join("a")]);
    }
}
