# agent-editor

An image editor designed so an **AI agent is the primary operator**, not a human
with a mouse. The human supervises a live preview and can intervene; the agent
edits through a machine interface.

> **¿Cómo se usa / cómo conecto un agente?** → **[USAGE.md](USAGE.md)** (guía de uso).
> Este README cubre el diseño y la arquitectura.

The real bottleneck isn't the API — it's the **state representation the agent
understands**. Agents don't reason about pixels, they reason about *semantic
objects*. So the core of this project is a **document model** of named, annotated
layers, on top of which run **composable, reversible commands**. The agent never
sees pixels; it sees a compact, semantic [descriptor](#what-the-agent-sees).

This is the image step of a larger image → video → 3D vision. The architecture is
left open to that, but **this iteration implements images only**.

## Workspace

```
crates/
  core/     # the library: Document, Layer, Command, History, Engine, renderer
  cli/      # `imgedit`         — text/command face (stateless over a project file)
  api/      # `imgedit-api`     — HTTP face + live preview (SSE); also a reusable lib
  mcp/      # `imgedit-mcp`     — Model Context Protocol server (tools over stdio)
  cloud/    # `imgedit-cloud`   — multi-tenant, credit-metered subscription backend
  desktop/  # `imgedit-desktop` — native Tauri app (embeds the server + webview)
```

The three front-ends are **thin wrappers over the same `core`**. The core has no
idea whether it is being driven by HTTP, the CLI, or MCP. None is privileged.

```
            ┌──────────── agent-editor-core ────────────┐
   HTTP  ──▶│  Engine = Document + History + AssetStore  │◀── MCP (stdio tools)
   CLI   ──▶│  execute(Command) / undo / redo / render   │
            └────────────────────────────────────────────┘
```

## Design decisions (the interesting ones)

| Decision | Why |
|---|---|
| `Command` is a single **serde-tagged enum**, not `Box<dyn Command>` | Every command round-trips JSON ↔ struct for free — exactly the surface the API, CLI and MCP tools all need. Adding a command = one variant + one match arm; the compiler enforces totality. |
| **Undo via state snapshots**, not inverse commands | Pixel ops (crop, adjust) have no clean mathematical inverse. We snapshot what's needed to revert. |
| **Redo re-executes the original command** | The history is a literal, reproducible script. Replaying it yields a bit-identical document. |
| Layers are addressed by **`LayerRef`: name \| index \| uuid** | A UUID is miserable for an LLM to copy around. The semantic *name* is the handle; uuid stays the stable backing. |
| Errors are **structured and actionable** | The agent has no UI. A "layer not found" error carries the list of layers that *do* exist, so it recovers in one turn. |
| Two ways to adjust: **`adjust` bakes** into a raster layer; an **adjustment layer** is non-destructive | `adjust` is predictable ("I changed exactly this layer"). An adjustment layer re-processes everything below it at composite time (opacity = strength) and never touches the source pixels — cheap to tweak/undo. Both share the same effect math. |
| `load_image` is **content-addressed** (blake3) | History replays reproducibly regardless of the filesystem; the path is normalized to a digest before it enters history. |
| **Preview ≠ render** | Live supervision streams a downscaled PNG (cheap); export renders at native resolution. |
| **Batch is atomic** | An agent's "create + set opacity + reorder" applies all-or-nothing and is one undo step. |

## The document model

- `Document` = `Canvas` + ordered `Vec<Layer>` (index 0 = bottom).
- `Layer` = stable `id`, semantic `name`, `kind` (raster / adjustment / text),
  `opacity`, `blend_mode`, `bounds`, `visible`, and free-form `metadata`
  (so the agent records *intent*, e.g. `intent=character_shadow`).
- Every mutation is a `Command`. The `History` keeps undo/redo and serializes to
  a reproducible JSON script.

### What the agent sees

Never pixels — this `DocumentDescriptor` (text form shown; JSON also available):

```
Document 'demo' [eb7f7893]  canvas 200x120  (2 layers, history 4)
  [1] shape                raster     op=1.00 blend=normal   meta={"intent": "hero_box"}
  [0] background           raster     op=1.00 blend=normal
```

Raster layers expose a `content_digest` so the agent can tell whether pixels
changed without ever inspecting them.

## Commands (MVP)

`load_image`, `add_layer`, `remove_layer`, `reorder_layer`, `set_opacity`,
`set_blend_mode`, `set_visible`, `set_metadata`, `crop`, `resize`, `adjust`
(brightness/contrast/saturation/hue_rotate, baked into a raster layer),
`set_adjustments` (edit a non-destructive adjustment layer's effects),
`draw_rect`, `fill`, `remove_background` (flood-fill the background to transparent),
and `batch`.
Rendering/export/undo/redo are engine operations, not commands.

A non-destructive adjustment layer affects everything composited below it:

```jsonc
{ "op": "add_layer", "name": "mood", "kind": "adjustment",
  "effects": [ { "effect": "brightness", "amount": -0.4 },
               { "effect": "saturation", "amount": 0.2 } ] }
{ "op": "set_opacity", "target": "mood", "opacity": 0.6 }   // 0.6 = 60% strength
{ "op": "set_adjustments", "target": "mood",
  "effects": [ { "effect": "contrast", "amount": 0.3 } ] }  // retune, reversibly
```

Every command is just JSON with an `op` field. Layers are addressed via `target`:

```jsonc
{ "op": "set_opacity", "target": "character_shadow", "opacity": 0.4 }   // by name
{ "op": "set_opacity", "target": { "index": 0 }, "opacity": 0.4 }       // by index
{ "op": "set_opacity", "target": "f47ac10b-...", "opacity": 0.4 }       // by uuid
```

Adding a new command: add a variant to `enum Command`, add a match arm in
`Command::apply`, done. The core doesn't otherwise change.

---

## Build

```bash
cargo build            # builds all four crates
cargo test -p agent-editor-core   # 17 unit/integration tests on the model + undo/redo
```

---

## 1) CLI — `imgedit`

Stateless over a *project file* (the reproducible script). Loaded images are
content-addressed in a sidecar `<file>.assets/`.

```bash
imgedit new project.json --name demo --width 200 --height 120

# add a white background and a blue rectangle on its own layer
imgedit apply project.json '{"op":"add_layer","name":"background","kind":"raster","fill":{"r":255,"g":255,"b":255}}'
imgedit apply project.json '{"op":"add_layer","name":"shape","kind":"raster"}'
imgedit apply project.json '{"op":"draw_rect","target":"shape","rect":{"x":40,"y":30,"width":120,"height":60},"color":{"r":30,"g":80,"b":220},"fill":true}'

# record intent as metadata (does not dirty the render)
imgedit apply project.json '{"op":"set_metadata","target":"shape","key":"intent","value":"hero_box"}'

# adjust, then undo it
imgedit apply project.json '{"op":"adjust","target":"background","effects":[{"effect":"brightness","amount":-0.3}]}'
imgedit undo project.json

# load an existing image (path is normalized to a content digest)
imgedit apply project.json '{"op":"load_image","path":"/abs/path/photo.png","name":"photo"}'

imgedit describe project.json          # agent-facing text view
imgedit describe project.json --json   # full JSON descriptor
imgedit render  project.json --out out.png
imgedit render  project.json --out preview.png --preview 800
imgedit history project.json           # history with timestamps + messages
imgedit script  project.json           # the reproducible command script
```

A batch is atomic — if any command fails, none apply:

```bash
imgedit batch project.json '[
  {"op":"set_opacity","target":"shape","opacity":0.8},
  {"op":"set_blend_mode","target":"shape","mode":"multiply"}
]'
```

---

## 2) HTTP API — `imgedit-api`

Holds one live document session. Open `http://127.0.0.1:7000` in a browser to
**supervise**: an auto-refreshing preview (via SSE) and the live layer list.

```bash
BIND=127.0.0.1:7000 CANVAS_W=512 CANVAS_H=512 imgedit-api
```

| Method | Route | Purpose |
|---|---|---|
| `GET`  | `/`         | Live preview page for the human supervisor |
| `GET`  | `/document` | Agent-facing descriptor (JSON) |
| `GET`  | `/render`   | Flattened PNG (`?preview=N` to downscale) |
| `POST` | `/command`  | Apply one command (JSON body) |
| `POST` | `/batch`    | Apply an atomic array of commands |
| `POST` | `/undo` `/redo` | History control |
| `GET`  | `/history`  | History as JSON |
| `GET`  | `/events`   | Server-Sent Events: descriptor after each change |
| `POST` | `/new`      | Replace the document with a blank canvas (`{name,width,height}`) |
| `POST` | `/upload`   | Upload an image (raw PNG/JPEG body, `?name=`) → new raster layer |
| `POST` | `/agent`    | Run the in-process AI agent on a task (`{goal,base_url,api_key,model}`) |

```bash
curl -X POST localhost:7000/command -H 'content-type: application/json' \
  -d '{"op":"add_layer","name":"bg","kind":"raster","fill":{"r":200,"g":40,"b":40}}'

# a failed command returns HTTP 400 + a structured error:
#   {"error":"layer_not_found","reference":"nope","available":["bg"]}

curl localhost:7000/render -o frame.png
```

---

## 3) MCP server — `imgedit-mcp`

A Model Context Protocol server over stdio (newline-delimited JSON-RPC 2.0), so
an agent invokes editor operations as native **tools**.

Tools: `describe_document`, `execute_command`, `execute_batch`, `undo`, `redo`,
`render_preview` (returns a PNG image block), `get_history`.

Register it with an MCP-capable agent client, e.g.:

```jsonc
{
  "mcpServers": {
    "imgedit": { "command": "/abs/path/target/debug/imgedit-mcp" }
  }
}
```

Or drive it by hand:

```bash
printf '%s\n' \
 '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}' \
 '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
 '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":{"op":"add_layer","name":"bg","kind":"raster","fill":{"r":10,"g":20,"b":30}}}}}' \
 | imgedit-mcp
```

---

## Example: an agent editing an image

A plausible session the agent drives (any of the three interfaces — same core):

1. **Perceive.** `describe_document` →
   `Document 'poster' 1024x1024 (0 layers, history 0)`.
2. **Lay down a background**, recording intent:
   ```json
   { "op": "add_layer", "name": "sky", "kind": "raster", "fill": {"r":135,"g":206,"b":235} }
   { "op": "set_metadata", "target": "sky", "key": "intent", "value": "background_gradient_placeholder" }
   ```
3. **Bring in a photo** and place it on top:
   ```json
   { "op": "load_image", "path": "/assets/character.png", "name": "character" }
   ```
4. **Add a shadow** as its own semantic layer, then soften it atomically:
   ```json
   { "op": "batch", "commands": [
       { "op": "add_layer", "name": "character_shadow", "kind": "raster" },
       { "op": "draw_rect", "target": "character_shadow",
         "rect": {"x":300,"y":820,"width":420,"height":80},
         "color": {"r":0,"g":0,"b":0,"a":160}, "fill": true },
       { "op": "set_blend_mode", "target": "character_shadow", "mode": "multiply" },
       { "op": "set_opacity", "target": "character_shadow", "opacity": 0.5 },
       { "op": "reorder_layer", "target": "character_shadow", "new_index": 1 }
   ]}
   ```
5. **Tweak and verify.** `adjust` the photo's contrast, call `render_preview`,
   inspect, and `undo` if the descriptor's `content_digest` shows it overshot.
6. **A wrong reference self-corrects.** Targeting `"charcter_shadow"` (typo)
   returns `{"error":"layer_not_found","available":["sky","character","character_shadow"]}`
   — the agent fixes the name and retries in one turn.
7. **Reproduce.** `get_history` / `imgedit script` emits the exact command list;
   replaying it rebuilds the document bit-for-bit.

Meanwhile the human watches `http://127.0.0.1:7000`, the preview refreshing after
each command, and can `POST /undo` or issue their own command at any point.

---

## Packaging & monetization

Two packaging targets sit on the same core:

### Desktop app — `crates/desktop` (Tauri v2)

Bundles everything into one native window: it starts the editor's HTTP server
in-process and the webview supervises it. Because the embedded server is the
single host, external agents (the OpenAI harness, MCP) connect to the same
`127.0.0.1:7788` and edit the very document the human is watching.

```bash
cargo run -p agent-editor-desktop                 # run the window
cargo install tauri-cli && cargo tauri build      # .deb / .AppImage / .dmg / .msi
```

### Subscription backend — `crates/cloud`

The commercial spine for the product model **"the agent edits, you supervise"**:
a multi-tenant, **credit-metered** service. The editor core stays pure; the cloud
crate adds the parts a SaaS needs, all behind trait seams so the metered core is
testable offline and the real integrations plug in unchanged.

- **Accounts / plans / API keys** with a credit balance (`accounts`). Plans:
  free (50), starter (1 000, $9), pro (5 000, $19) credits/mo — tune in one file.
- **Credit meter** (`meter`): previews are free; mutations cost 1–2; a full-res
  render costs 5; an agent run has a small base fee plus what it edits.
- **Per-user session store** of live engines (`sessions`), isolated by account.
- **`Service`**: every call *authenticates → prices → charges → runs →
  **refunds if the editor rejects the command***. Users never pay for errors.
- **Server-side agent** (`agent::AgentRunner`): the LLM loop runs on the server
  (so we hold the key and meter usage). `ScriptedAgent` is the tested stand-in;
  the OpenAI-backed runner from `examples/agent.py` drops into the same seam.
- **Billing** (`billing::Billing`): a Stripe webhook → `BillingEvent` → grant
  credits. `MockBilling` is the offline stand-in.

```bash
BIND=127.0.0.1:7100 cargo run -p agent-editor-cloud
```

| Method | Route | Notes |
|---|---|---|
| `POST` | `/v1/signup` | demo only — in prod the Stripe checkout webhook creates the account |
| `GET`  | `/v1/account` | plan + remaining credits |
| `POST` | `/v1/sessions` | create an editing session |
| `POST` | `/v1/sessions/:id/command` · `/batch` | metered edits |
| `POST` | `/v1/sessions/:id/agent` | `{ "goal": "..." }` — server-side agent run, metered |
| `GET`  | `/v1/sessions/:id/document` · `/render` | descriptor / PNG (`x-credits-remaining` header) |

Auth is `Authorization: Bearer <api_key>`. Status codes carry meaning:
**401** (bad key), **400** (rejected edit, with the structured error), and
**402 Payment Required** (out of credits, `{"error":"insufficient_credits","needed":N,"balance":M}`).

```bash
KEY=$(curl -s -XPOST localhost:7100/v1/signup -d '{"email":"you@x.com","plan":"starter"}' | jq -r .api_key)
SID=$(curl -s -XPOST localhost:7100/v1/sessions -H "authorization: Bearer $KEY" -d '{}' | jq -r .session_id)
curl -s -XPOST localhost:7100/v1/sessions/$SID/agent -H "authorization: Bearer $KEY" -d '{"goal":"sunset poster"}'
curl -s localhost:7100/v1/account -H "authorization: Bearer $KEY"      # see credits drop
```

**To production:** swap the in-memory `Accounts`/`Sessions` for Postgres + object
storage, implement the Stripe `Billing` impl (verify signature, map price → plan)
and the OpenAI-backed `AgentRunner`, put it behind TLS, and ship the desktop app
(or a web client) as the human supervisor. Metering, auth, isolation and the
refund-on-failure guarantee are already done and tested.

---

## How to test it

| Layer | How |
|---|---|
| **Unit / model** | `cargo test -p agent-editor-core` — 22 tests on the document model, undo/redo, atomic batch rollback, reproducible-script replay, adjustment layers, and structured errors. |
| **Billing / metering** | `cargo test -p agent-editor-cloud` — 9 tests on credit charging, refund-on-failure, out-of-credits, session isolation, render pricing, and the agent meter. |
| **CLI by hand** | The `imgedit` commands above. Stateless and scriptable — good for CI. |
| **HTTP + eyeballs** | Run `imgedit-api`, open `http://127.0.0.1:7000`, and `curl` commands at it; the preview refreshes live. |
| **MCP by hand** | Pipe JSON-RPC lines into `imgedit-mcp` (see above), or register it in any MCP client. |
| **Real LLM agent** | The OpenAI-compatible harness below. |

## Connect an LLM (OpenAI-compatible)

`examples/agent.py` lets **any OpenAI-compatible chat API** drive the editor via
function calling: OpenAI, OpenRouter, Together, Groq, and local servers like
**Ollama, LM Studio, vLLM, llama.cpp**. The agent edits through the HTTP API
while a human watches the live preview — the model perceives the semantic
descriptor, the human sees pixels.

```bash
# terminal 1 — the editor + live preview
BIND=127.0.0.1:7000 CANVAS_W=768 CANVAS_H=768 cargo run -p agent-editor-api
# open http://127.0.0.1:7000 in a browser

# terminal 2 — the agent
pip install -r examples/requirements.txt

# point at any compatible endpoint:
export OPENAI_BASE_URL=https://api.openai.com/v1   # OpenAI
export OPENAI_API_KEY=sk-...
export MODEL=gpt-4o-mini
#   …or a local model:
# export OPENAI_BASE_URL=http://localhost:11434/v1 ; export OPENAI_API_KEY=ollama ; export MODEL=llama3.1

python examples/agent.py "Make a simple sunset poster: warm sky, a sun, a darker foreground band."
```

The harness exposes the editor as tools (`describe_document`, `execute_command`,
`execute_batch`, `undo`, `render_preview`, `finish`), runs the tool-calling loop,
and feeds structured errors straight back so the model self-corrects (a wrong
layer name returns the list of valid names). Knobs: `MODEL`, `OPENAI_BASE_URL`,
`OPENAI_API_KEY`, `IMGEDIT_API`, `MAX_STEPS`.

> **MCP route instead?** If your client speaks MCP (not OpenAI function calling),
> register `imgedit-mcp` directly — same operations, no harness needed. Use the
> OpenAI harness when your model only does OpenAI-style tool calls.

## Not in this iteration

No video, no 3D (architecture left open). No rich editing GUI — the human
observes and intervenes by text/API. Text *layer* rendering is a stub (the type
exists for extension; everything else — raster, adjustment layers — is live).
