//! `serve`: GET /tools, GET /health, POST /call.
//!
//! The envelope matches Python 1.5.2: `{"success","result"}` or `{"error"}`.
//! One thread per connection, `std::net` only.

use crate::engine::Engine;
use crate::json::{self, Value};
use crate::mcp;
use crate::VERSION;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

/// Maximum accepted HTTP request body size (2 MiB).
const MAX_HTTP_BODY_BYTES: usize = 2_000_000;
/// Maximum accepted HTTP header block size (64 KiB).
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;

pub fn listen(engine: Engine, host: &str, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind((host, port)).map_err(|err| format!("bind: {err}"))?;
    serve_listener(engine, listener)
}

pub fn serve_listener(mut engine: Engine, listener: TcpListener) -> Result<(), String> {
    // Enforce STELE_TOOLS / STELE_DISABLE / AGENTS.md tool-group surface identically to MCP.
    let surface = Arc::new(Mutex::new(mcp::groups::Surface::open(
        &engine.project_dir(),
    )?));
    // The store is held for one request at a time (see `call`).
    engine.release_store();
    let addr = listener
        .local_addr()
        .map_err(|err| format!("addr: {err}"))?;
    eprintln!("stele-context serve http://{addr}");
    let engine = Arc::new(Mutex::new(engine));
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let engine = Arc::clone(&engine);
        let surface = Arc::clone(&surface);
        thread::spawn(move || {
            let _ = handle_connection(&engine, &surface, stream);
        });
    }
    Ok(())
}

fn handle_connection(
    engine: &Mutex<Engine>,
    surface: &Mutex<mcp::groups::Surface>,
    mut stream: TcpStream,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let response = match read_request(&mut stream) {
        Ok(text) => answer(engine, surface, &text),
        Err((status, msg)) => http(
            status,
            &json::to_string(&Value::object(vec![("error", Value::string(msg))])),
        ),
    };
    stream.write_all(response.as_bytes())?;
    Ok(())
}

fn read_request(stream: &mut TcpStream) -> Result<String, (u16, &'static str)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut expected_total: Option<usize> = None;
    loop {
        let n = stream.read(&mut tmp).map_err(|_| (400, "Read failed"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if expected_total.is_none() {
            if let Some(end) = find_sep(&buf) {
                if end > MAX_HTTP_HEADER_BYTES {
                    return Err((413, "Request headers too large"));
                }
                let headers = String::from_utf8_lossy(&buf[..end]);
                let cl = parse_content_length(&headers)?;
                let need = end
                    .checked_add(4)
                    .and_then(|v| v.checked_add(cl))
                    .ok_or((413, "Payload too large"))?;
                expected_total = Some(need);
            } else if buf.len() > MAX_HTTP_HEADER_BYTES {
                return Err((413, "Request headers too large"));
            }
        }
        if let Some(need) = expected_total {
            if buf.len() >= need {
                buf.truncate(need);
                break;
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn find_sep(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_content_length(headers: &str) -> Result<usize, (u16, &'static str)> {
    let mut found: Option<usize> = None;
    for line in headers.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        let raw = value.trim();
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err((400, "Invalid Content-Length"));
        }
        let len = raw
            .parse::<usize>()
            .map_err(|_| (413, "Content-Length exceeds maximum body size"))?;
        if len > MAX_HTTP_BODY_BYTES {
            return Err((413, "Content-Length exceeds maximum body size"));
        }
        if let Some(prev) = found {
            if prev != len {
                return Err((400, "Conflicting Content-Length headers"));
            }
        }
        found = Some(len);
    }
    Ok(found.unwrap_or(0))
}

fn answer(engine: &Mutex<Engine>, surface: &Mutex<mcp::groups::Surface>, request: &str) -> String {
    let mut lines = request.lines();
    let Some(start) = lines.next() else {
        return http(
            400,
            &json::to_string(&Value::object(vec![("error", Value::string("empty"))])),
        );
    };
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let body = request.split("\r\n\r\n").nth(1).unwrap_or("");
    let selection = {
        let Ok(mut surf) = surface.lock() else {
            return http(
                500,
                &json::to_string(&Value::object(vec![("error", Value::string("lock"))])),
            );
        };
        let _ = surf.refresh(mcp::lite_tools());
        surf.selection().clone()
    };
    let (status, payload) = match (method, path) {
        ("GET", "/health") => (200, health(engine)),
        ("GET", "/tools") => (200, tools(&selection)),
        ("POST", "/call") => call(engine, &selection, body),
        _ => (
            404,
            Value::object(vec![("error", Value::string("Not found"))]),
        ),
    };
    http(status, &json::to_string(&payload))
}

fn health(engine: &Mutex<Engine>) -> Value {
    let Ok(engine) = engine.lock() else {
        return Value::object(vec![("error", Value::string("lock"))]);
    };
    Value::object(vec![
        ("status", Value::string("healthy")),
        ("version", Value::string(VERSION)),
        ("storage", engine.storage_report()),
    ])
}

fn tools(selection: &mcp::groups::Selection) -> Value {
    let mut doc = mcp::tools_document();
    if selection.is_default() {
        return doc;
    }
    if let Value::Object(pairs) = &mut doc {
        for (key, val) in pairs.iter_mut() {
            if key == "tools" {
                if let Value::Array(rows) = val {
                    rows.retain(|row| {
                        let name = match field(row, "name") {
                            Some(Value::String(s)) => s.as_str(),
                            _ => "",
                        };
                        selection.hidden(name).is_none()
                    });
                }
            }
        }
    }
    doc
}

fn call(engine: &Mutex<Engine>, selection: &mcp::groups::Selection, body: &str) -> (u16, Value) {
    let Ok(request) = json::parse(body) else {
        return (
            400,
            Value::object(vec![("error", Value::string("Invalid JSON"))]),
        );
    };
    let tool = match field(&request, "tool") {
        Some(Value::String(name)) if !name.is_empty() => name.clone(),
        _ => {
            return (
                400,
                Value::object(vec![("error", Value::string("Missing 'tool' field"))]),
            )
        }
    };
    let params = field(&request, "parameters")
        .cloned()
        .unwrap_or(Value::object(vec![]));
    let Ok(mut engine) = engine.lock() else {
        return (500, Value::object(vec![("error", Value::string("lock"))]));
    };
    if !known_tool(&tool) {
        let available = mcp::lite_tools()
            .iter()
            .copied()
            .filter(|name| selection.hidden(name).is_none())
            .map(Value::string)
            .collect();
        return (
            200,
            Value::object(vec![
                ("error", Value::string(format!("Unknown tool: {tool}"))),
                ("available_tools", Value::Array(available)),
            ]),
        );
    }
    if let Some(why) = selection.hidden(&tool) {
        return (
            403,
            Value::object(vec![(
                "error",
                Value::string(selection.refusal(&tool, &why)),
            )]),
        );
    }
    // 1.5.2 `execute_tool`: a TypeError from binding is "Invalid
    // parameters", any other exception is "Tool execution failed" with the
    // self-healing hint, and a result that needs guidance carries the hint
    // both on the envelope and inside the result.
    if let Err(message) = mcp::bind_args(&tool, &params, true) {
        return (
            200,
            Value::object(vec![(
                "error",
                Value::string(format!("Invalid parameters for {tool}: {message}")),
            )]),
        );
    }
    if let Err(message) = engine.reacquire_store() {
        return (
            200,
            Value::object(vec![(
                "error",
                Value::string(format!("Tool execution failed: {message}")),
            )]),
        );
    }
    // 2.4: a read tool with worktree_root answers for that worktree.
    let outcome = match crate::engine::overlay::requested(&params) {
        Some(tree) => {
            static OVERLAYS: std::sync::OnceLock<
                std::sync::Mutex<crate::engine::overlay::Overlays>,
            > = std::sync::OnceLock::new();
            let mut overlays = OVERLAYS
                .get_or_init(|| std::sync::Mutex::new(crate::engine::overlay::Overlays::new()))
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            overlays
                .run(&mut engine, &tree, |tree_engine| {
                    mcp::dispatch(tree_engine, &tool, &params)
                })
                .and_then(|(value, ran)| {
                    value.map(|value| crate::engine::overlay::annotate(value, &ran))
                })
        }
        None => {
            // 2.7: a lookup first refreshes an index behind the project.
            let before = if mcp::LOOKUPS.contains(&tool.as_str()) {
                let hints = mcp::hints::Hints::current(&engine.project_dir());
                engine.refresh_before(|paths| hints.index_call(paths))
            } else {
                None
            };
            mcp::dispatch(&mut engine, &tool, &params).map(|mut value| {
                if let Some(before) = before {
                    before.apply(&mut value);
                }
                value
            })
        }
    };
    engine.release_store();
    match outcome {
        Ok(mut result) => {
            let hint = mcp::result_hint(&tool, &result);
            let mut pairs = vec![("success".to_string(), Value::Bool(true))];
            if let Some(hint) = hint {
                if let Value::Object(fields) = &mut result {
                    if !fields.iter().any(|(key, _)| key == "hint") {
                        fields.push(("hint".to_string(), Value::string(&hint)));
                    }
                }
                pairs.push(("result".to_string(), result));
                pairs.push(("hint".to_string(), Value::string(hint)));
            } else {
                pairs.push(("result".to_string(), result));
            }
            (200, Value::Object(pairs))
        }
        Err(message) => {
            let mut pairs = vec![(
                "error".to_string(),
                Value::string(format!("Tool execution failed: {message}")),
            )];
            if let Some(hint) = mcp::healing_hint(&tool, &message.to_lowercase()) {
                pairs.push(("hint".to_string(), Value::string(hint)));
            }
            (200, Value::Object(pairs))
        }
    }
}

fn known_tool(name: &str) -> bool {
    mcp::tool_known(name)
}

fn http(status: u16, body: &str) -> String {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(pairs) = value else {
        return None;
    };
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, item)| item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn health_tools_and_stats_round_trip() {
        let dir = crate::test_dir("http");
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::open(Some(&dir)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let _ = serve_listener(engine, listener);
        });
        let health = request(port, "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(health.contains("healthy"), "{health}");
        let health_body = json::parse(http_body(&health)).unwrap();
        let storage = field(&health_body, "storage").unwrap();
        for key in STORAGE_KEYS {
            assert!(field(storage, key).is_some(), "missing storage.{key}");
        }
        let tools = request(port, "GET /tools HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let tools_body = json::parse(http_body(&tools)).unwrap();
        let Value::Array(rows) = field(&tools_body, "tools").unwrap() else {
            panic!("tools");
        };
        assert_eq!(rows.len(), mcp::lite_tools().len());
        for row in rows {
            assert!(field(row, "name").is_some());
            assert!(field(row, "description").is_some(), "{row:?}");
            let params = field(row, "parameters").unwrap();
            assert!(matches!(field(params, "type"), Some(Value::String(kind)) if kind == "object"));
        }
        let unknown = request(
            port,
            "POST /call HTTP/1.1\r\nHost: localhost\r\nContent-Length: 32\r\n\r\n{\"tool\":\"stats\",\"parameters\":{}}",
        );
        assert!(unknown.contains("Unknown tool"), "{unknown}");
        let body = "{\"tool\":\"doctor\",\"parameters\":{}}";
        let call = request(
            port,
            &format!(
                "POST /call HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(call.contains("success"), "{call}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const STORAGE_KEYS: &[&str] = &[
        "chunk_count",
        "document_count",
        "session_count",
        "total_tokens",
        "version_count",
        "annotation_count",
        "history_count",
        "kv_cache_size_bytes",
        "database_size_bytes",
        "storage_dir",
        "symbol_count",
        "definition_count",
        "reference_count",
        "edge_count",
        "runtime_symbol_count",
        "locked_documents",
        "expired_locks",
        "active_lock_agents",
        "total_conflicts",
        "last_conflict_at",
    ];

    fn http_body(response: &str) -> &str {
        response.split("\r\n\r\n").nth(1).unwrap_or("")
    }

    fn request(port: u16, message: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(message.as_bytes()).unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).unwrap();
        buf
    }
}
