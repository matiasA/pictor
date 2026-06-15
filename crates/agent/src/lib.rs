//! In-process AI agent: the OpenAI-compatible tool-calling loop, in Rust.
//!
//! This is what lets the desktop app be self-contained — the user types a task,
//! the agent edits, no external script. It drives any OpenAI-compatible chat API
//! (OpenAI, OpenRouter, Groq, Ollama, LM Studio, vLLM…) and applies each tool
//! call to a live [`Engine`], invoking `on_change` after every mutation so a
//! front-end can refresh its preview as the agent works.
//!
//! The agent perceives the semantic descriptor, never pixels; on a rejected
//! command it receives the structured error and self-corrects — same contract as
//! every other front-end.

use std::sync::Mutex;

use agent_editor_core::document::LayerKind;
use agent_editor_core::{Command, Engine, LayerRef, Rgba};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// e.g. "https://api.openai.com/v1" or "http://localhost:11434/v1".
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
}

fn default_max_steps() -> u32 {
    40
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRun {
    pub steps: u32,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("agent config is incomplete: {0}")]
    BadConfig(String),
    #[error("LLM request failed: {0}")]
    Request(String),
    #[error("LLM response was not understood: {0}")]
    BadResponse(String),
}

impl AgentError {
    pub fn to_json(&self) -> Value {
        let kind = match self {
            AgentError::BadConfig(_) => "bad_config",
            AgentError::Request(_) => "request_failed",
            AgentError::BadResponse(_) => "bad_response",
        };
        json!({ "error": kind, "message": self.to_string() })
    }
}

const SYSTEM: &str = "You are an autonomous image-editing agent operating a layered editor through tools. \
You reason about SEMANTIC LAYERS, not pixels — a human watches the rendered result. \
Work incrementally: call describe_document to orient, then issue commands. Name layers \
meaningfully and record intent with set_metadata. Prefer execute_batch for grouped changes. \
If a command errors you get a structured error (e.g. the list of valid layer names) — fix it and retry. \
Use non-destructive adjustment layers for global tone. Call finish when the goal is met.";

/// Run the agent against `engine` until it finishes or hits `max_steps`.
/// `on_change` is called after every applied command (for live preview).
pub async fn run(
    cfg: &AgentConfig,
    goal: &str,
    engine: &Mutex<Engine>,
    on_change: &(dyn Fn() + Sync),
) -> Result<AgentRun, AgentError> {
    if cfg.api_key.trim().is_empty() || cfg.base_url.trim().is_empty() || cfg.model.trim().is_empty()
    {
        return Err(AgentError::BadConfig("base_url, api_key and model are required".into()));
    }

    let client = reqwest::Client::new();
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let tools = tool_schema();

    let mut messages = vec![
        json!({ "role": "system", "content": SYSTEM }),
        json!({ "role": "user", "content": format!("Goal: {goal}") }),
    ];

    let mut steps = 0u32;
    let mut total_tool_calls = 0u32;

    for _ in 0..cfg.max_steps {
        let body = json!({
            "model": cfg.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
        });

        let resp = client
            .post(&url)
            .bearer_auth(&cfg.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| AgentError::Request(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(AgentError::Request(format!("HTTP {status}: {text}")));
        }

        let data: Value = resp.json().await.map_err(|e| AgentError::BadResponse(e.to_string()))?;
        let message = data["choices"][0]["message"].clone();
        if message.is_null() {
            return Err(AgentError::BadResponse("no choices in response".into()));
        }
        messages.push(message.clone());

        let tool_calls = message["tool_calls"].as_array().cloned().unwrap_or_default();
        if tool_calls.is_empty() {
            // No tools requested. If the model never called any tool, it almost
            // certainly doesn't support (or the gateway didn't forward) function
            // calling — surface that clearly instead of failing silently.
            let content = message["content"].as_str().unwrap_or("").to_string();
            let msg = if total_tool_calls == 0 {
                format!(
                    "El modelo no pidió ninguna herramienta — es probable que el modelo o el \
                     gateway no soporten function/tool calling. Probá con otro modelo (p.ej. \
                     gpt-4o-mini, o uno con tool-calling). Respuesta del modelo: {}",
                    if content.is_empty() { "(vacía)" } else { &content }
                )
            } else if content.is_empty() {
                "done".to_string()
            } else {
                content
            };
            return Ok(AgentRun { steps, message: msg });
        }

        for tc in tool_calls {
            total_tool_calls += 1;
            let id = tc["id"].as_str().unwrap_or("").to_string();
            let name = tc["function"]["name"].as_str().unwrap_or("").to_string();
            let args_str = tc["function"]["arguments"].as_str().unwrap_or("{}");
            let args: Value = serde_json::from_str(args_str).unwrap_or(json!({}));
            eprintln!("[agent] tool #{total_tool_calls}: {name} {}", truncate(args_str, 140));

            if name == "finish" {
                let summary =
                    args["summary"].as_str().unwrap_or("done").to_string();
                return Ok(AgentRun { steps, message: summary });
            }

            let result = dispatch(&name, &args, engine, on_change);
            if matches!(name.as_str(), "execute_command" | "execute_batch" | "remove_background") {
                steps += 1;
            }
            messages.push(json!({
                "role": "tool",
                "tool_call_id": id,
                "content": result,
            }));
        }
    }

    Ok(AgentRun { steps, message: format!("reached max_steps ({})", cfg.max_steps) })
}

/// Execute one tool against the engine, returning a text result for the model.
fn dispatch(name: &str, args: &Value, engine: &Mutex<Engine>, on_change: &(dyn Fn() + Sync)) -> String {
    match name {
        "describe_document" => engine.lock().unwrap().describe().to_text(),

        "execute_command" => {
            let cmd_val = args.get("command").cloned().unwrap_or_else(|| args.clone());
            run_command(cmd_val, engine, on_change)
        }

        "execute_batch" => {
            let cmds_val = args.get("commands").cloned().unwrap_or(Value::Null);
            match serde_json::from_value::<Vec<Command>>(cmds_val) {
                Ok(cmds) => {
                    let mut eng = engine.lock().unwrap();
                    let out = eng.execute_batch(cmds);
                    drop(eng);
                    on_change();
                    match out {
                        Ok(o) => format!("{}\n{}", o.message, describe(engine)),
                        Err(e) => format!("ERROR: {}", e.to_json()),
                    }
                }
                Err(e) => format!("ERROR: invalid commands: {e}"),
            }
        }

        "remove_background" => {
            let tolerance = args["tolerance"].as_f64().unwrap_or(0.12) as f32;
            let color = args
                .get("color")
                .and_then(|v| serde_json::from_value::<Rgba>(v.clone()).ok());
            // Resolve the target: explicit name, else the top-most raster layer.
            let target = match args.get("target").and_then(|v| v.as_str()) {
                Some(t) if !t.is_empty() => LayerRef::from(t),
                _ => {
                    let eng = engine.lock().unwrap();
                    match eng
                        .document
                        .layers
                        .iter()
                        .rev()
                        .find(|l| matches!(l.kind, LayerKind::Raster(_)))
                    {
                        Some(l) => LayerRef::Id(l.id),
                        None => return "ERROR: no hay ninguna capa raster para quitarle el fondo".into(),
                    }
                }
            };
            let cmd = Command::RemoveBackground { target, color, tolerance };
            let mut eng = engine.lock().unwrap();
            let out = eng.execute(cmd);
            drop(eng);
            on_change();
            match out {
                Ok(o) => format!("{}\n{}", o.message, describe(engine)),
                Err(e) => format!("ERROR: {}", e.to_json()),
            }
        }

        "undo" => {
            let mut eng = engine.lock().unwrap();
            let r = eng.undo();
            drop(eng);
            on_change();
            match r {
                Ok(_) => format!("undone\n{}", describe(engine)),
                Err(e) => format!("ERROR: {}", e.to_json()),
            }
        }

        other => format!("ERROR: unknown tool '{other}'"),
    }
}

fn run_command(cmd_val: Value, engine: &Mutex<Engine>, on_change: &(dyn Fn() + Sync)) -> String {
    match serde_json::from_value::<Command>(cmd_val) {
        Ok(cmd) => {
            let mut eng = engine.lock().unwrap();
            let out = eng.execute(cmd);
            drop(eng);
            on_change();
            match out {
                Ok(o) => format!("{}\n{}", o.message, describe(engine)),
                Err(e) => format!("ERROR: {}", e.to_json()),
            }
        }
        Err(e) => format!("ERROR: invalid command: {e}"),
    }
}

fn describe(engine: &Mutex<Engine>) -> String {
    engine.lock().unwrap().describe().to_text()
}

fn truncate(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_string()
    } else {
        format!("{}…", &s[..n])
    }
}

fn tool_schema() -> Value {
    let command_doc = "A document command object with an `op` field, one of: load_image, add_layer, \
        remove_layer, reorder_layer, set_opacity, set_blend_mode, set_visible, set_metadata, crop, \
        resize, adjust, set_adjustments, draw_rect, fill, remove_background. Layers are addressed via \
        `target`: a name string, {\"index\":N}, or a uuid. Colors are {\"r\":0-255,\"g\":..,\"b\":..,\"a\":0-255}. \
        To delete/erase the background of a layer use \
        {\"op\":\"remove_background\",\"target\":\"<layer>\",\"tolerance\":0.12} (optionally a \"color\").";
    json!([
        {
            "type": "function",
            "function": {
                "name": "describe_document",
                "description": "Return the semantic description of the document (layers, metadata, history). Never pixels.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "execute_command",
                "description": "Apply one command. On failure returns a structured error (e.g. valid layer names) — fix and retry.",
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "object", "description": command_doc } },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "execute_batch",
                "description": "Apply an atomic group of commands (all-or-nothing, one undo step).",
                "parameters": {
                    "type": "object",
                    "properties": { "commands": { "type": "array", "items": { "type": "object" }, "description": command_doc } },
                    "required": ["commands"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "remove_background",
                "description": "Make a layer's background transparent (erase/delete/quitar the background). \
                    Use this for requests like 'remove the background' / 'eliminá el fondo'. If `target` is \
                    omitted it applies to the top-most raster layer.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Layer name (optional; defaults to the top raster layer)." },
                        "tolerance": { "type": "number", "description": "0..1 color-match threshold. Default 0.12; raise it if too little is removed." },
                        "color": { "type": "object", "description": "Optional explicit background color {r,g,b,a} to key out." }
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "undo",
                "description": "Undo the last command.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "finish",
                "description": "Call when the goal is achieved, with a short summary.",
                "parameters": {
                    "type": "object",
                    "properties": { "summary": { "type": "string" } },
                    "required": ["summary"]
                }
            }
        }
    ])
}
