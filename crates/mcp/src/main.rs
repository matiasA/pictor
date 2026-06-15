//! `imgedit-mcp` — the Model Context Protocol face of the editor core.
//!
//! A minimal, dependency-light MCP server over stdio (newline-delimited JSON-RPC
//! 2.0). It exposes the core operations as tools so an agent can invoke them
//! natively. Like every other front-end, it is a thin wrapper over [`Engine`].
//!
//! Tools:
//!   - describe_document : the agent's semantic view (never pixels)
//!   - execute_command   : apply one Command (JSON with an `op` field)
//!   - execute_batch     : apply an atomic group of commands
//!   - undo / redo       : history control
//!   - render_preview    : a downscaled PNG (returned as an image block)
//!   - get_history       : the reproducible command script

use std::io::{BufRead, Write};

use agent_editor_core::render::RenderOpts;
use agent_editor_core::{Command, Engine};
use base64::Engine as _;
use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2025-06-18";

fn main() {
    let mut engine = Engine::new("mcp-session", 512, 512);

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) if !l.trim().is_empty() => l,
            Ok(_) => continue,
            Err(_) => break,
        };
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        // Notifications (no id) get no response.
        if id.is_none() {
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => ok(id, initialize(&params)),
            "ping" => ok(id, json!({})),
            "tools/list" => ok(id, json!({ "tools": tool_list() })),
            "tools/call" => match call_tool(&mut engine, &params) {
                Ok(content) => ok(id, json!({ "content": content })),
                Err(msg) => ok(
                    id,
                    json!({ "content": [text(&msg)], "isError": true }),
                ),
            },
            _ => err(id, -32601, &format!("method not found: {method}")),
        };

        let _ = writeln!(out, "{}", response);
        let _ = out.flush();
    }
}

fn initialize(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(|v| v.as_str())
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "imgedit-mcp", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn call_tool(engine: &mut Engine, params: &Value) -> Result<Vec<Value>, String> {
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));

    match name {
        "describe_document" => {
            let desc = engine.describe();
            Ok(vec![
                text(&desc.to_text()),
                json_block(serde_json::to_value(&desc).unwrap()),
            ])
        }

        "execute_command" => {
            let cmd_json = args.get("command").cloned().unwrap_or(args.clone());
            let cmd: Command = serde_json::from_value(cmd_json)
                .map_err(|e| format!("invalid command: {e}"))?;
            let out = engine.execute(cmd).map_err(|e| e.to_string())?;
            Ok(vec![text(&out.message), text(&engine.describe().to_text())])
        }

        "execute_batch" => {
            let cmds_json = args.get("commands").cloned().unwrap_or(Value::Null);
            let cmds: Vec<Command> = serde_json::from_value(cmds_json)
                .map_err(|e| format!("invalid commands: {e}"))?;
            let out = engine.execute_batch(cmds).map_err(|e| e.to_string())?;
            Ok(vec![text(&out.message), text(&engine.describe().to_text())])
        }

        "undo" => {
            let out = engine.undo().map_err(|e| e.to_string())?;
            Ok(vec![text(&out.message), text(&engine.describe().to_text())])
        }

        "redo" => {
            let out = engine.redo().map_err(|e| e.to_string())?;
            Ok(vec![text(&out.message), text(&engine.describe().to_text())])
        }

        "render_preview" => {
            let max_dim = args.get("max_dim").and_then(|v| v.as_u64()).unwrap_or(768) as u32;
            let png = engine
                .render_png(RenderOpts::Preview { max_dim })
                .map_err(|e| e.to_string())?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
            Ok(vec![json!({
                "type": "image",
                "data": b64,
                "mimeType": "image/png",
            })])
        }

        "get_history" => Ok(vec![json_block(engine.history_json())]),

        other => Err(format!("unknown tool: {other}")),
    }
}

fn tool_list() -> Vec<Value> {
    let command_doc = "A document command object. Has an `op` field, one of: \
        load_image, add_layer, remove_layer, reorder_layer, set_opacity, set_blend_mode, \
        set_visible, set_metadata, crop, resize, adjust, set_adjustments, draw_rect, fill, \
        remove_background. Layers are addressed via `target` by name (string), {\"index\":N}, \
        or uuid. To erase a layer's background: \
        {\"op\":\"remove_background\",\"target\":\"<layer>\",\"tolerance\":0.12}.";
    vec![
        tool(
            "describe_document",
            "Return the agent-facing semantic description of the document (layers, \
             metadata, history state). Never returns pixels.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "execute_command",
            "Apply a single command to the document. On failure returns a structured \
             error (e.g. listing available layer names).",
            json!({
                "type": "object",
                "properties": { "command": { "type": "object", "description": command_doc } },
                "required": ["command"]
            }),
        ),
        tool(
            "execute_batch",
            "Apply an atomic group of commands. If any fails, none are applied. One undo \
             step reverts the whole batch.",
            json!({
                "type": "object",
                "properties": {
                    "commands": { "type": "array", "items": { "type": "object" },
                                  "description": command_doc }
                },
                "required": ["commands"]
            }),
        ),
        tool("undo", "Undo the last command.", json!({ "type": "object", "properties": {} })),
        tool("redo", "Redo the last undone command.", json!({ "type": "object", "properties": {} })),
        tool(
            "render_preview",
            "Render a downscaled PNG preview of the current document (image block).",
            json!({
                "type": "object",
                "properties": { "max_dim": { "type": "integer", "default": 768 } }
            }),
        ),
        tool(
            "get_history",
            "Return the reproducible command history/script.",
            json!({ "type": "object", "properties": {} }),
        ),
    ]
}

// ---- JSON-RPC / MCP helpers ------------------------------------------------

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({ "name": name, "description": description, "inputSchema": schema })
}

fn text(s: &str) -> Value {
    json!({ "type": "text", "text": s })
}

fn json_block(v: Value) -> Value {
    text(&serde_json::to_string_pretty(&v).unwrap_or_default())
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn err(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
