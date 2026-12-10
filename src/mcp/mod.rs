//! MCP server over stdio (`abcop --mcp`).
//!
//! Uses the official [`rmcp`] SDK. Tool: `abcop_inspection` (ABC /
//! NeverUsed; UsedOnce via CLI `--with used-once`). Compact offense JSON for agents (not full LSP diagnostics).
//! No autocorrect — abcop is a gate, not a rewriter.

mod offense;
mod targets;
mod tools;

use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use serde::Deserialize;
use tokio::runtime::Runtime;

use tools::State;

/// MCP session: shared scan defaults + tool router.
#[derive(Clone)]
pub struct AbcopMcp {
    state: Arc<State>,
    #[allow(dead_code)] // read by `#[tool_handler]` macro glue
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct InspectionArgs {
    /// File/dir string, or array of paths (required unless `paths` or `source_code`).
    #[serde(default)]
    path: Option<targets::OneOrMany>,
    /// Multiple files or directories (same as an array in `path`).
    #[serde(default)]
    paths: Vec<String>,
    /// Inline source (skips filesystem discovery; `path` selects language).
    #[serde(default)]
    source_code: Option<String>,
}

#[tool_router]
impl AbcopMcp {
    pub fn new() -> Self {
        Self {
            state: Arc::new(State::default()),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        name = "abcop_inspection",
        description = "Inspect code for ABC complexity and NeverUsed findings. AbcSize reports a function only when its score rose against HEAD; a score that stayed the same or fell stays quiet, even when the function is still over the ceiling. ModuleAbcSize does the same for a whole module: an existing module may stay over the ceiling when its score did not rise, and a new module is held to the ceiling. ModuleAbcSize exempts test trees. Clear either finding by bringing the score back to the HEAD score when that score was already over the ceiling, otherwise back to the ceiling. NeverUsed reports only inside functions whose text changed against HEAD. UsedOnce is off here (CLI opt-in: `--with used-once`). Pass `path` (string or array), `paths`, and/or `source_code` (inline; `path` picks language). Always pass an explicit project path.",
        annotations(
            title = "abcop inspection",
            read_only_hint = true,
            idempotent_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn inspection(
        &self,
        Parameters(args): Parameters<InspectionArgs>,
    ) -> Result<CallToolResult, McpError> {
        Ok(tool_result(tools::inspect(
            &self.state,
            targets::merge(args.path, args.paths),
            args.source_code,
        )))
    }
}

fn tool_result(r: Result<String, String>) -> CallToolResult {
    match r {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
    }
}

#[tool_handler]
impl ServerHandler for AbcopMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "abcop_mcp_server",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_protocol_version(ProtocolVersion::V_2025_06_18)
            .with_instructions(
                "abcop complexity gate: abcop_inspection (ABC / NeverUsed; UsedOnce off by default). \
                 AbcSize reports a function only when its score rose against HEAD. \
                 ModuleAbcSize reports a module only when its whole-file score rose against HEAD; a new module is held to the ceiling; test trees are exempt. \
                 NeverUsed reports only inside edited functions. UsedOnce needs CLI `--with used-once`. \
                 Always pass `path` or `paths` (absolute preferred; `path` may be a string or array)."
                    .to_string(),
            )
    }
}

/// CLI entry: serve MCP over stdin/stdout until the client disconnects.
pub fn run() -> ExitCode {
    match run_inner() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::from(2)
        }
    }
}

fn run_inner() -> Result<ExitCode> {
    let rt = Runtime::new()?;
    rt.block_on(async {
        let service = AbcopMcp::new().serve(rmcp::transport::stdio()).await?;
        service.waiting().await?;
        Ok(ExitCode::SUCCESS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::CallToolRequestParams;
    use serde_json::Map;

    async fn with_client<F, Fut>(f: F)
    where
        F: FnOnce(rmcp::service::RunningService<rmcp::RoleClient, ()>) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let (server_side, client_side) = tokio::io::duplex(64 * 1024);
        let server = AbcopMcp::new();
        let server_task = tokio::spawn(async move {
            let _ = server
                .serve(server_side)
                .await
                .expect("serve")
                .waiting()
                .await;
        });
        f(().serve(client_side).await.expect("client")).await;
        server_task.abort();
    }

    fn args_map(v: serde_json::Value) -> Map<String, serde_json::Value> {
        v.as_object().expect("object").clone()
    }

    #[tokio::test]
    async fn list_tools() {
        with_client(|client| async move {
            let names: Vec<_> = client
                .list_all_tools()
                .await
                .expect("list")
                .iter()
                .map(|t| t.name.as_ref().to_string())
                .collect();
            assert!(names.iter().any(|n| n == "abcop_inspection"));
            assert_eq!(names.len(), 1);
            let _ = client.cancel().await;
        })
        .await;
    }

    #[tokio::test]
    async fn inspect_inline_never_used() {
        with_client(|client| async move {
            let text = client
                .call_tool(
                    CallToolRequestParams::new("abcop_inspection").with_arguments(args_map(
                        serde_json::json!({
                            "source_code": "def foo\n  x = 1\nend\n",
                            "path": "example.rb"
                        }),
                    )),
                )
                .await
                .expect("call")
                .content[0]
                .as_text()
                .unwrap()
                .text
                .clone();
            assert!(text.contains("\"code\":\"NeverUsed\""));
            assert!(text.contains("\"line\":") && text.contains("\"column\":"));
            assert!(!text.contains("\"source\"") && !text.contains("\"severity\""));
            assert!(!text.contains("\"range\""));
            let _ = client.cancel().await;
        })
        .await;
    }

    #[tokio::test]
    async fn inspect_without_targets_errors() {
        with_client(|client| async move {
            let result = client
                .call_tool(
                    CallToolRequestParams::new("abcop_inspection")
                        .with_arguments(args_map(serde_json::json!({}))),
                )
                .await
                .expect("call");
            assert!(result.is_error == Some(true));
            let text = result.content[0].as_text().unwrap().text.clone();
            assert!(text.contains("`path` or `paths`"), "{text}");
            let _ = client.cancel().await;
        })
        .await;
    }

    #[tokio::test]
    async fn inspect_paths_arg_accepted() {
        with_client(|client| async move {
            let result = client
                .call_tool(
                    CallToolRequestParams::new("abcop_inspection").with_arguments(args_map(
                        serde_json::json!({ "paths": ["/no/such/abcop_mcp_paths.rb"] }),
                    )),
                )
                .await
                .expect("call");
            assert!(result.is_error == Some(true));
            let text = result.content[0].as_text().unwrap().text.clone();
            assert!(text.contains("No such file"), "{text}");
            let _ = client.cancel().await;
        })
        .await;
    }

    #[tokio::test]
    async fn inspect_path_array_accepted() {
        with_client(|client| async move {
            let result = client
                .call_tool(
                    CallToolRequestParams::new("abcop_inspection").with_arguments(args_map(
                        serde_json::json!({ "path": ["/no/such/abcop_mcp_path.rb"] }),
                    )),
                )
                .await
                .expect("call");
            assert!(result.is_error == Some(true));
            let text = result.content[0].as_text().unwrap().text.clone();
            assert!(text.contains("No such file"), "{text}");
            let _ = client.cancel().await;
        })
        .await;
    }
}
