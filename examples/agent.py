#!/usr/bin/env python3
"""
Drive the agent-native image editor with ANY OpenAI-compatible chat API
(OpenAI, OpenRouter, Together, Groq, Ollama, LM Studio, vLLM, llama.cpp …).

The agent edits through the HTTP API (`imgedit-api`) via function calling, while
a human supervises the live preview at http://127.0.0.1:7000 in a browser.
The model perceives the *semantic descriptor* — never pixels.

Usage
-----
  # 1) start the editor server (terminal 1)
  BIND=127.0.0.1:7000 CANVAS_W=768 CANVAS_H=768 cargo run -p agent-editor-api

  # 2) open http://127.0.0.1:7000 in a browser to watch

  # 3) run the agent (terminal 2)
  pip install openai requests
  export OPENAI_BASE_URL=https://api.openai.com/v1   # or any compatible endpoint
  export OPENAI_API_KEY=sk-...                        # 'ollama' / anything for local
  export MODEL=gpt-4o-mini                            # or llama3.1, qwen2.5, etc.
  python examples/agent.py "Make a simple sunset poster: warm sky, a sun, a darker foreground band."

Point it at a local model instead:
  export OPENAI_BASE_URL=http://localhost:11434/v1   # Ollama
  export OPENAI_API_KEY=ollama
  export MODEL=llama3.1
"""

import json
import os
import sys

import requests
from openai import OpenAI

API = os.environ.get("IMGEDIT_API", "http://127.0.0.1:7000")
MODEL = os.environ.get("MODEL", "gpt-4o-mini")
MAX_STEPS = int(os.environ.get("MAX_STEPS", "40"))

client = OpenAI(
    base_url=os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1"),
    api_key=os.environ.get("OPENAI_API_KEY", "not-needed"),
)

COMMAND_DOC = (
    "A document command object with an `op` field, one of: "
    "load_image, add_layer, remove_layer, reorder_layer, set_opacity, "
    "set_blend_mode, set_visible, set_metadata, crop, resize, adjust, "
    "set_adjustments, draw_rect, fill. "
    "Layers are addressed via `target`: a name string, {\"index\": N}, or a uuid. "
    "Colors are {\"r\":0-255,\"g\":..,\"b\":..,\"a\":0-255}. "
    "Examples: "
    '{"op":"add_layer","name":"sky","kind":"raster","fill":{"r":250,"g":160,"b":90}} ; '
    '{"op":"draw_rect","target":"sky","rect":{"x":0,"y":500,"width":768,"height":268},'
    '"color":{"r":40,"g":30,"b":60},"fill":true} ; '
    '{"op":"add_layer","name":"mood","kind":"adjustment",'
    '"effects":[{"effect":"contrast","amount":0.2}]} ; '
    '{"op":"set_opacity","target":"mood","opacity":0.6}'
)

TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "describe_document",
            "description": "Return the semantic description of the document "
            "(layers, metadata, history). Never returns pixels. Call this first "
            "and whenever you need to re-orient.",
            "parameters": {"type": "object", "properties": {}},
        },
    },
    {
        "type": "function",
        "function": {
            "name": "execute_command",
            "description": "Apply one command to the document. On failure you get "
            "a structured error (e.g. the list of layer names that exist) — fix and retry.",
            "parameters": {
                "type": "object",
                "properties": {"command": {"type": "object", "description": COMMAND_DOC}},
                "required": ["command"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "execute_batch",
            "description": "Apply an atomic group of commands (all-or-nothing, one undo step). "
            "Use this for a multi-step change you want applied together.",
            "parameters": {
                "type": "object",
                "properties": {
                    "commands": {
                        "type": "array",
                        "items": {"type": "object"},
                        "description": COMMAND_DOC,
                    }
                },
                "required": ["commands"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "undo",
            "description": "Undo the last command.",
            "parameters": {"type": "object", "properties": {}},
        },
    },
    {
        "type": "function",
        "function": {
            "name": "render_preview",
            "description": "Save a PNG preview of the current document to preview.png. "
            "The human supervisor sees it live; use sparingly to checkpoint.",
            "parameters": {"type": "object", "properties": {}},
        },
    },
    {
        "type": "function",
        "function": {
            "name": "finish",
            "description": "Call when the goal is achieved. Provide a short summary.",
            "parameters": {
                "type": "object",
                "properties": {"summary": {"type": "string"}},
                "required": ["summary"],
            },
        },
    },
]


def descriptor_text(doc: dict) -> str:
    lines = [
        f"{doc['name']}  {doc['canvas']['width']}x{doc['canvas']['height']}  "
        f"(history {doc['history_len']})"
    ]
    for i in range(len(doc["layers"]) - 1, -1, -1):
        l = doc["layers"][i]
        extra = ""
        if l.get("effects"):
            extra = " effects=" + ",".join(
                f"{e['effect']}({e['amount']})" for e in l["effects"]
            )
        if l.get("metadata"):
            extra += f" meta={l['metadata']}"
        hidden = "" if l["visible"] else " HIDDEN"
        lines.append(
            f"  [{i}] {l['name']} ({l['kind']}) op={l['opacity']:.2f} "
            f"{l['blend_mode']}{hidden}{extra}"
        )
    return "\n".join(lines)


def run_tool(name: str, args: dict) -> str:
    """Execute a tool against the HTTP API; return a compact text result."""
    try:
        if name == "describe_document":
            r = requests.get(f"{API}/document", timeout=30)
            return descriptor_text(r.json())

        if name == "execute_command":
            r = requests.post(f"{API}/command", json=args["command"], timeout=60)
        elif name == "execute_batch":
            r = requests.post(f"{API}/batch", json=args["commands"], timeout=120)
        elif name == "undo":
            r = requests.post(f"{API}/undo", timeout=30)
        elif name == "render_preview":
            r = requests.get(f"{API}/render", params={"preview": 900}, timeout=60)
            with open("preview.png", "wb") as f:
                f.write(r.content)
            return "saved preview.png (human is watching the live canvas)"
        else:
            return f"unknown tool: {name}"

        if r.status_code >= 400:
            # Structured editor error — hand it straight back so the model fixes itself.
            return "ERROR: " + r.text
        body = r.json()
        msg = body.get("output", {}).get("message", "ok")
        return f"{msg}\n{descriptor_text(body['document'])}"
    except requests.RequestException as e:
        return f"TRANSPORT ERROR (is imgedit-api running on {API}?): {e}"


SYSTEM = (
    "You are an autonomous image-editing agent operating a layered editor through tools. "
    "You reason about SEMANTIC LAYERS, not pixels — a human watches the rendered result. "
    "Work incrementally: describe_document to orient, then issue commands. Name layers "
    "meaningfully and record intent with set_metadata. Prefer execute_batch for grouped "
    "changes. If a command errors, read the structured error and correct it. "
    "Use non-destructive adjustment layers for global tone. Call finish when done."
)


def main():
    goal = " ".join(sys.argv[1:]).strip()
    if not goal:
        print('usage: python examples/agent.py "your editing goal"')
        sys.exit(1)

    messages = [
        {"role": "system", "content": SYSTEM},
        {"role": "user", "content": f"Goal: {goal}"},
    ]

    for step in range(MAX_STEPS):
        resp = client.chat.completions.create(
            model=MODEL, messages=messages, tools=TOOLS, tool_choice="auto"
        )
        msg = resp.choices[0].message
        messages.append(msg.model_dump(exclude_none=True))

        if not msg.tool_calls:
            if msg.content:
                print(f"\n[assistant] {msg.content}")
            continue

        for tc in msg.tool_calls:
            name = tc.function.name
            try:
                args = json.loads(tc.function.arguments or "{}")
            except json.JSONDecodeError:
                args = {}

            if name == "finish":
                print(f"\n✅ DONE: {args.get('summary', '')}")
                run_tool("render_preview", {})
                return

            print(f"[step {step}] {name}({json.dumps(args)[:120]})")
            result = run_tool(name, args)
            print("    →", result.replace("\n", "\n      "))
            messages.append(
                {"role": "tool", "tool_call_id": tc.id, "content": result}
            )

    print("\n⏹  reached MAX_STEPS without finishing")


if __name__ == "__main__":
    main()
