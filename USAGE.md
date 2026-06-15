# Cómo usar agent-editor

Guía única de uso. Si es tu primera vez, leé **El mapa** y después saltá a la
sección de tu caso. La referencia de diseño está en el [README](README.md).

---

## El mapa

Un **core** en Rust (el modelo de documento + comandos) y **5 binarios** que son
envoltorios finos sobre el mismo core. Ninguno es privilegiado.

| Binario | Qué es | Para qué lo usás |
|---|---|---|
| `imgedit`        | CLI sobre un archivo de proyecto | probar/scriptear a mano, CI |
| `imgedit-api`    | servidor HTTP + preview en vivo | que un agente edite y vos supervises en el navegador |
| `imgedit-mcp`    | servidor MCP (stdio) | conectar un agente nativo (Claude Desktop, Cursor…) |
| `imgedit-desktop`| app de escritorio (Tauri) | todo en una ventana nativa |
| `imgedit-cloud`  | backend multi-tenant con créditos | el producto monetizable (suscripción) |

**Idea central:** el agente **no ve píxeles**, ve un *descriptor semántico* (capas
con nombre, opacidad, metadatos). Edita mandando **comandos JSON** (`{"op":...}`).
Si un comando falla, recibe un **error estructurado** con los datos para corregir.

---

## ¿Cuál uso? (árbol de decisión)

- Quiero **probarlo yo, rápido** → **CLI** (sección 1).
- Quiero que **un agente LLM lo maneje** y mirarlo en vivo → **API + harness** (sección 2). ← *la forma más común*
- Uso **Claude Desktop / Cursor / un cliente MCP** → **MCP** (sección 3).
- Quiero una **app nativa** en una ventana → **Desktop** (sección 4).
- Estoy armando el **producto que se cobra** → **Cloud** (sección 5).

---

## Setup (una vez)

```bash
cd "editor"
cargo build            # compila core + cli + api + mcp + cloud
cargo test             # 31 tests (modelo, undo/redo, metering)
# la app de escritorio se compila aparte (trae las libs GUI):
cargo build -p agent-editor-desktop
```

---

## 1) Vos, a mano — CLI

Stateless sobre un archivo de proyecto (que ES el script reproducible).

```bash
BIN=./target/debug/imgedit

$BIN new proyecto.json --name demo --width 768 --height 768
$BIN apply proyecto.json '{"op":"add_layer","name":"cielo","kind":"raster","fill":{"r":250,"g":160,"b":90}}'
$BIN apply proyecto.json '{"op":"add_layer","name":"sol","kind":"raster"}'
$BIN apply proyecto.json '{"op":"draw_rect","target":"sol","rect":{"x":300,"y":160,"width":160,"height":160},"color":{"r":255,"g":240,"b":180},"fill":true}'

$BIN describe proyecto.json          # lo que "ve" el agente (texto)
$BIN render   proyecto.json --out salida.png
$BIN undo     proyecto.json
$BIN script   proyecto.json          # el historial reproducible
```

---

## 2) Un agente LLM + supervisión en vivo  ← recomendado para empezar

El agente edita por HTTP; vos mirás el preview en el navegador. Funciona con
**cualquier API compatible con OpenAI** (OpenAI, OpenRouter, Groq, o local con
Ollama / LM Studio / vLLM).

```bash
# terminal 1 — el editor + preview
BIND=127.0.0.1:7000 CANVAS_W=768 CANVAS_H=768 cargo run -p agent-editor-api
#   abrí http://127.0.0.1:7000 en el navegador

# terminal 2 — el agente
pip install -r examples/requirements.txt
export OPENAI_BASE_URL=https://api.openai.com/v1   # o http://localhost:11434/v1 (Ollama)
export OPENAI_API_KEY=sk-...                        # 'ollama' / cualquier cosa para local
export MODEL=gpt-4o-mini                            # o llama3.1, qwen2.5…
python examples/agent.py "Hacé un póster de atardecer: cielo cálido, un sol, franja oscura abajo."
```

Vas a ver el canvas refrescarse después de cada comando del agente. Podés
intervenir en cualquier momento con `curl` (sección 6) o desde la app desktop.

---

## 3) Un agente nativo por MCP (Claude Desktop, Cursor, etc.)

`imgedit-mcp` expone las operaciones como **tools** MCP por stdio. Registralo en
tu cliente:

```jsonc
{
  "mcpServers": {
    "imgedit": { "command": "/ruta/absoluta/target/debug/imgedit-mcp" }
  }
}
```

Tools disponibles: `describe_document`, `execute_command`, `execute_batch`,
`undo`, `redo`, `render_preview` (devuelve la imagen), `get_history`.

Probarlo a mano:

```bash
printf '%s\n' \
 '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}' \
 '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
 '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":{"op":"add_layer","name":"bg","kind":"raster","fill":{"r":10,"g":20,"b":30}}}}}' \
 | ./target/debug/imgedit-mcp
```

---

## 4) App de escritorio — autónoma (el agente corre adentro)

Una ventana nativa que empaqueta **todo**: el editor, el preview en vivo y **el
agente corriendo dentro de la app** (en Rust, sin script externo). Es el producto
de punta a punta.

```bash
cargo run -p agent-editor-desktop
# instaladores:
cargo install tauri-cli && cargo tauri build -p agent-editor-desktop
```

La ventana tiene:

1. **⚙ Datos de la API del agente** — Base URL (compatible con OpenAI), API key y
   modelo. Se guardan en este equipo (localStorage). Sirve OpenAI, OpenRouter,
   Groq, o local (Ollama `http://localhost:11434/v1`, LM Studio, vLLM).
2. **Tarea** — escribís qué querés ("atardecer cálido con un sol…", "recortá al
   personaje y subí el contraste") y **▶ Ejecutar con el agente**. El canvas se
   actualiza en vivo mientras el agente edita.
3. **⬆ Subir imagen** — cargás una imagen para editar (se agrega como capa).
4. **🗋 Lienzo nuevo** — empezás desde cero (ancho×alto) para crear con el agente.
5. **Documento** — lista de capas + Undo/Redo/Export PNG.
6. **Comando manual** (avanzado) — para intervenir tipeando JSON.

Como el servidor embebido es el host único, un agente externo (harness de la
sección 2 o MCP) también puede conectarse al **mismo** `127.0.0.1:7788` y editar
el documento que estás viendo.

---

## 5) Backend SaaS (el producto que se cobra)

Multi-tenant con **créditos**: cada operación cobra, los renders HD cobran más, y
**se reembolsa si el comando falla**. El agente corre del lado del servidor.

```bash
BIND=127.0.0.1:7100 cargo run -p agent-editor-cloud

KEY=$(curl -s -XPOST localhost:7100/v1/signup -H 'content-type: application/json' \
      -d '{"email":"vos@x.com","plan":"starter"}' | jq -r .api_key)
SID=$(curl -s -XPOST localhost:7100/v1/sessions -H "authorization: Bearer $KEY" \
      -H 'content-type: application/json' -d '{}' | jq -r .session_id)

# el agente del lado del servidor (metered)
curl -s -XPOST localhost:7100/v1/sessions/$SID/agent -H "authorization: Bearer $KEY" \
     -H 'content-type: application/json' -d '{"goal":"póster de atardecer"}'

curl -s localhost:7100/v1/account -H "authorization: Bearer $KEY"   # ver créditos
```

Auth: `Authorization: Bearer <api_key>`. Códigos: **401** key inválida ·
**400** comando rechazado (con error estructurado) · **402** sin créditos.

---

## Cómo conectar un agente — las 3 formas

| Forma | Cuándo | Cómo |
|---|---|---|
| **Harness OpenAI** (`examples/agent.py`) | tu modelo hace tool-calling estilo OpenAI; querés supervisión humana en vivo | sección 2 |
| **MCP** (`imgedit-mcp`) | tu cliente habla MCP (Claude Desktop, Cursor) | sección 3 |
| **API directa** | tenés tu propio loop/orquestador | que tu código haga `POST /command` etc. contra `imgedit-api` (o el cloud con auth) |

En las tres, el agente hace lo mismo: pide `describe_document`, manda comandos
JSON, lee el resultado/error, repite. El contrato es idéntico porque las tres
pegan al mismo core.

### El loop que hace el agente (modelo mental)

```
1. describe_document        → "veo: [cielo, sol]  768x768"
2. execute_command {op:...} → aplica, devuelve el nuevo estado
3. si error → {"error":"layer_not_found","available":[...]} → corrige y reintenta
4. repetir hasta lograr el objetivo
5. render / export
```

---

## 6) Intervenir / referencia rápida de comandos

Contra `imgedit-api` (sección 2), cualquiera puede mandar comandos mientras el
agente trabaja:

```bash
curl -XPOST localhost:7000/command -H 'content-type: application/json' \
  -d '{"op":"set_opacity","target":"sol","opacity":0.6}'
```

**Comandos** (todos llevan `op`; las capas se direccionan por `target`: nombre,
`{"index":N}` o uuid):

| op | ejemplo |
|---|---|
| `load_image` | `{"op":"load_image","path":"/abs/foto.png","name":"foto"}` |
| `add_layer` | `{"op":"add_layer","name":"cielo","kind":"raster","fill":{"r":250,"g":160,"b":90}}` |
| `add_layer` (ajuste) | `{"op":"add_layer","name":"tono","kind":"adjustment","effects":[{"effect":"contrast","amount":0.2}]}` |
| `remove_layer` | `{"op":"remove_layer","target":"cielo"}` |
| `reorder_layer` | `{"op":"reorder_layer","target":"sol","new_index":0}` |
| `set_opacity` | `{"op":"set_opacity","target":"sol","opacity":0.5}` |
| `set_blend_mode` | `{"op":"set_blend_mode","target":"sol","mode":"multiply"}` |
| `set_visible` | `{"op":"set_visible","target":"sol","visible":false}` |
| `set_metadata` | `{"op":"set_metadata","target":"sol","key":"intent","value":"foco"}` |
| `crop` | `{"op":"crop","bounds":{"x":0,"y":0,"width":400,"height":400}}` |
| `resize` | `{"op":"resize","width":1024,"height":1024}` |
| `adjust` (hornea en raster) | `{"op":"adjust","target":"foto","effects":[{"effect":"brightness","amount":-0.2}]}` |
| `set_adjustments` (capa de ajuste) | `{"op":"set_adjustments","target":"tono","effects":[{"effect":"saturation","amount":0.3}]}` |
| `draw_rect` | `{"op":"draw_rect","target":"sol","rect":{"x":300,"y":160,"width":160,"height":160},"color":{"r":255,"g":240,"b":180},"fill":true}` |
| `fill` | `{"op":"fill","target":"cielo","color":{"r":0,"g":0,"b":0}}` |
| `remove_background` (quita el fondo) | `{"op":"remove_background","target":"foto","tolerance":0.12}` |
| `batch` (atómico) | `{"op":"batch","commands":[ ... ]}` |

Efectos de ajuste: `brightness`, `contrast`, `saturation` (−1..1), `hue_rotate`
(grados). Blend modes: `normal`, `multiply`, `screen`, `overlay`, `soft_light`,
`hard_light`, `darken`, `lighten`.
```
