//! The stdio kumo-mcp of a computer where Better Kumo Desktop serves agents
//! (`kumo_core::desktop::LocalMcp`): it passes calls on to the app's server, so the chat is open to
//! agents only while that server runs.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use kumo_core::desktop::{LocalMcp, LocalMcpServer};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{ErrorData, RoleClient, RoleServer, ServerHandler, ServiceExt};

use crate::http;
use crate::remote::Remote;

/// The app may be starting its server: a server file names it before it answers.
const STARTING: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(250);
/// Images come back as base64, up to 8 MB per reply.
const MAX_REPLY: usize = 64 * 1024 * 1024;

pub fn in_use(standalone: bool) -> Option<LocalMcp> {
    if standalone || std::env::var_os("KUMO_MCP_STANDALONE").is_some_and(|v| v != "0") {
        return None;
    }
    LocalMcp::in_use(&LocalMcp::default_path())
}

pub fn not_running(local: &LocalMcp) -> String {
    let keep = if local.keep_running {
        "Its background server is not running either (it starts at login)."
    } else {
        "Better Kumo Desktop runs kumo-mcp only while it is open, unless Settings → AI agents (MCP) → \"Keep kumo-mcp running after you quit\" is on."
    };
    format!(
        "Kumospace chat is not available: Better Kumo Desktop is not running. {keep} Ask the user to open Better Kumo Desktop, then call again."
    )
}

fn token() -> anyhow::Result<String> {
    http::load_token(&http::default_token_path())?
        .context("kumo-mcp's token is missing; open Better Kumo Desktop, which creates it")
}

pub fn remote(local: &LocalMcp) -> anyhow::Result<Remote> {
    if !server_listed() {
        anyhow::bail!("{}", not_running(local));
    }
    Ok(Remote {
        url: local.url(),
        token: token()?,
    })
}

fn server_listed() -> bool {
    LocalMcpServer::load(&LocalMcpServer::default_path()).is_some()
}

type Upstream = RunningService<RoleClient, ()>;

/// The connection a call used, so a late failure on an old one cannot drop its replacement.
type Generation = u64;

#[derive(Clone)]
pub struct Proxy {
    local: LocalMcp,
    info: ServerConfig,
    tools: Arc<Vec<Tool>>,
    names: Arc<HashSet<String>>,
    upstream: Arc<tokio::sync::Mutex<(Generation, Option<Upstream>)>>,
}

impl Proxy {
    /// From this process's own server, so its `--read-only` holds.
    pub fn new(local: LocalMcp, info: ServerConfig, tools: Vec<Tool>) -> Self {
        let names = tools.iter().map(|t| t.name.to_string()).collect();
        Self {
            local,
            info,
            tools: Arc::new(tools),
            names: Arc::new(names),
            upstream: Arc::default(),
        }
    }

    async fn connect(&self) -> anyhow::Result<(Generation, rmcp::Peer<RoleClient>)> {
        // Set before queueing for the lock and covering the handshake: behind a listener that
        // accepts and never answers, every waiting call fails within one window, not one each.
        let deadline = tokio::time::Instant::now() + STARTING;
        let mut slot = tokio::time::timeout_at(deadline, self.upstream.lock())
            .await
            .map_err(|_| anyhow::anyhow!("its server did not answer"))?;
        if let Some(up) = slot.1.as_ref().filter(|up| !up.is_closed()) {
            return Ok((slot.0, up.peer().clone()));
        }
        slot.1 = None;
        loop {
            let attempt = tokio::time::timeout_at(deadline, self.handshake())
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("its server did not answer")));
            match attempt {
                Ok(up) => {
                    let peer = up.peer().clone();
                    slot.0 += 1;
                    slot.1 = Some(up);
                    return Ok((slot.0, peer));
                }
                Err(e) if !server_listed() || tokio::time::Instant::now() >= deadline => {
                    return Err(e);
                }
                Err(_) => tokio::time::sleep(RETRY).await,
            }
        }
    }

    async fn handshake(&self) -> anyhow::Result<Upstream> {
        let config = StreamableHttpClientTransportConfig::with_uri(self.local.url())
            .auth_header(token()?)
            .max_json_response_size(MAX_REPLY);
        let transport = StreamableHttpClientTransport::from_config(config);
        Ok(().serve(transport).await?)
    }

    async fn forget(&self, generation: Option<Generation>) {
        let up = {
            let mut slot = self.upstream.lock().await;
            if generation.is_some_and(|g| g != slot.0) {
                return;
            }
            slot.1.take()
        };
        if let Some(up) = up {
            let _ = up.cancel().await;
        }
    }

    async fn call(&self, request: CallToolRequestParams) -> Result<CallToolResult, ErrorData> {
        let (generation, peer) = match self.connect().await {
            Ok(connected) => connected,
            Err(e) => {
                let text = if server_listed() {
                    format!("{} ({e:#})", not_running(&self.local))
                } else {
                    not_running(&self.local)
                };
                return Ok(CallToolResult::error(vec![ContentBlock::text(text)]));
            }
        };
        match peer.call_tool(request).await {
            Ok(result) => Ok(result),
            Err(rmcp::ServiceError::McpError(e)) => Err(e),
            Err(e) => {
                // Not tried again: a message may have gone out before the reply was lost.
                self.forget(Some(generation)).await;
                Ok(CallToolResult::error(vec![ContentBlock::text(format!(
                    "Lost the connection to Better Kumo Desktop's kumo-mcp ({e}). It may have quit or restarted; call again to retry."
                ))]))
            }
        }
    }
}

impl ServerHandler for Proxy {
    fn get_info(&self) -> ServerConfig {
        self.info.clone()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: (*self.tools).clone(),
            ..Default::default()
        })
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if !self.names.contains(request.name.as_ref()) {
            return Err(ErrorData::invalid_params(
                format!("no tool named {}", request.name),
                None,
            ));
        }
        self.call(request).await.map(CallToolResponse::Complete)
    }
}

pub async fn serve(proxy: Proxy) -> anyhow::Result<()> {
    let keep = proxy.clone();
    let service = proxy.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    keep.forget(None).await;
    Ok(())
}
