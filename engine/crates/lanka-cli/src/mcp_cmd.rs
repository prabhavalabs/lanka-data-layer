//! AI assistants: `lanka connect` prints how to connect one to the public
//! MCP server, and `lanka mcp` without a database is that server for clients
//! that only start programs: every message on stdin is sent to `/mcp` and
//! its answer written to stdout.

use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Args;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Stdout};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::api_client::Problem;

const NAME: &str = "lanka-data-layer";

#[derive(Args, Debug)]
pub struct ConnectArgs {
    /// claude-code, codex, gemini, cursor, vscode, windsurf, claude or json;
    /// leave out to see all of them.
    pub client: Option<String>,
}

/// `(id, what to do, the command, config or address)`, per client.
fn clients(url: &str) -> Vec<(&'static str, &'static str, String)> {
    let pretty = |v: Value| serde_json::to_string_pretty(&v).unwrap_or_default();
    vec![
        (
            "claude-code",
            "Claude Code: run",
            format!("claude mcp add --transport http {NAME} {url}"),
        ),
        (
            "codex",
            "Codex: run",
            format!("codex mcp add {NAME} --url {url}"),
        ),
        (
            "gemini",
            "Gemini CLI: run",
            format!("gemini mcp add --transport http {NAME} {url}"),
        ),
        (
            "claude",
            "Claude on the web and desktop: Settings, Connectors, Add custom connector, then paste",
            url.to_owned(),
        ),
        (
            "cursor",
            "Cursor: put into ~/.cursor/mcp.json",
            pretty(json!({ "mcpServers": { NAME: { "url": url } } })),
        ),
        (
            "vscode",
            "VS Code: put into .vscode/mcp.json",
            pretty(json!({ "servers": { NAME: { "type": "http", "url": url } } })),
        ),
        (
            "windsurf",
            "Windsurf: put into ~/.codeium/windsurf/mcp_config.json",
            pretty(json!({ "mcpServers": { NAME: { "serverUrl": url } } })),
        ),
        (
            "json",
            "Any client that starts a program (stdio)",
            pretty(json!({ "mcpServers": { NAME: { "command": "lanka", "args": ["mcp"] } } })),
        ),
    ]
}

/// One client prints only what to run or paste, so it can be piped.
pub fn connect(api: &str, a: &ConnectArgs) -> Result<()> {
    let all = clients(&endpoint(api)?);
    if let Some(id) = &a.client {
        let Some((_, _, what)) = all.iter().find(|(c, _, _)| c == id) else {
            let ids: Vec<&str> = all.iter().map(|c| c.0).collect();
            return Err(Problem::new(
                "not_found",
                format!("no client \"{id}\" (clients: {})", ids.join(", ")),
            )
            .into());
        };
        println!("{what}");
        return Ok(());
    }
    for (_, how, what) in &all {
        println!("{how}");
        for l in what.lines() {
            println!("    {l}");
        }
        println!();
    }
    println!(
        "No key and no account. Then ask, for example:\n    Do potato prices follow inflation in Sri Lanka? Use Lanka Data Layer."
    );
    Ok(())
}

fn endpoint(api: &str) -> Result<String> {
    let base = reqwest::Url::parse(api.trim()).with_context(|| format!("{api:?} is not a URL"))?;
    Ok(base.join("/mcp")?.to_string())
}

/// What a request says about itself, repeated in headers as the HTTP
/// transport asks (revision 2026-07-28: method and name).
fn headers(message: &Value, version: Option<&str>) -> Vec<(&'static str, String)> {
    let mut h = Vec::new();
    let params = &message["params"];
    let own = params["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str();
    if let Some(v) = own.or(version) {
        h.push(("mcp-protocol-version", v.to_owned()));
    }
    if let Some(m) = message["method"].as_str() {
        h.push(("mcp-method", m.to_owned()));
        let name = match m {
            "resources/read" => params["uri"].as_str(),
            _ => params["name"].as_str(),
        };
        if let Some(n) = name.filter(|n| n.is_ascii()) {
            h.push(("mcp-name", n.to_owned()));
        }
    }
    h
}

/// Sends one message; `None` when it has no answer (a notification).
async fn forward(
    http: &reqwest::Client,
    url: &str,
    message: &Value,
    version: Option<&str>,
) -> Option<Value> {
    let id = message.get("id").cloned();
    let sent = async {
        let mut r = http
            .post(url)
            .header("accept", "application/json, text/event-stream");
        for (k, v) in headers(message, version) {
            r = r.header(k, v);
        }
        let res = r.json(message).send().await.map_err(|e| e.to_string())?;
        let status = res.status();
        let body = res.bytes().await.map_err(|e| e.to_string())?;
        if body.is_empty() {
            return Ok(None);
        }
        let v: Value = serde_json::from_slice(&body)
            .map_err(|_| format!("the server answered {status} without JSON"))?;
        if v.get("jsonrpc").is_some() || v.is_array() {
            return Ok(Some(v));
        }
        // the web server in front refused it: a problem document
        Err(v["detail"]
            .as_str()
            .map_or_else(|| format!("the server answered {status}"), str::to_owned))
    }
    .await;
    // a notification has no answer, whatever happened to it
    let id = id?;
    match sent {
        Ok(answer) => answer,
        Err(e) => Some(json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32603, "message": format!("{url}: {e}") }
        })),
    }
}

async fn write(out: &Mutex<Stdout>, v: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    let mut o = out.lock().await;
    o.write_all(&line).await?;
    o.flush().await?;
    Ok(())
}

/// `lanka mcp` without a database: the public server over stdio.
pub async fn bridge(api: &str) -> Result<()> {
    let url: Arc<str> = endpoint(api)?.into();
    let http = reqwest::Client::builder()
        .tls_backend_rustls()
        .user_agent(concat!("lanka-cli/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    eprintln!("lanka mcp: serving {url} (set DATABASE_URL to serve your own database)");
    let out = Arc::new(Mutex::new(tokio::io::stdout()));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut version: Option<String> = None;
    let mut running: JoinSet<Result<()>> = JoinSet::new();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            let e = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } });
            write(&out, &e).await?;
            continue;
        };
        if message["method"] == "initialize" {
            // what follows speaks the revision agreed here
            if let Some(v) = forward(&http, &url, &message, None).await {
                version = v["result"]["protocolVersion"].as_str().map(str::to_owned);
                write(&out, &v).await?;
            }
            continue;
        }
        let (http, url, out, version) = (http.clone(), url.clone(), out.clone(), version.clone());
        running.spawn(async move {
            match forward(&http, &url, &message, version.as_deref()).await {
                Some(v) => write(&out, &v).await,
                None => Ok(()),
            }
        });
        while let Some(done) = running.try_join_next() {
            done??;
        }
    }
    while let Some(done) = running.join_next().await {
        done??;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_on_the_api_host() {
        assert_eq!(
            endpoint("https://example.org").expect("url"),
            "https://example.org/mcp"
        );
        assert!(endpoint("nonsense").is_err());
    }

    #[test]
    fn requests_repeat_themselves_in_headers() {
        let m = json!({ "method": "tools/call", "params": { "name": "search_catalog" } });
        assert_eq!(
            headers(&m, Some("2025-06-18")),
            [
                ("mcp-protocol-version", "2025-06-18".to_owned()),
                ("mcp-method", "tools/call".to_owned()),
                ("mcp-name", "search_catalog".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_request_is_answered_and_a_failed_notification_is_not() {
        let http = reqwest::Client::new();
        let url = "http://127.0.0.1:1/mcp";
        let m = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
        let v = forward(&http, url, &m, None).await.expect("an answer");
        assert_eq!(v["id"], 7);
        assert_eq!(v["error"]["code"], -32603);
        let n = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(forward(&http, url, &n, None).await.is_none());
    }
}
