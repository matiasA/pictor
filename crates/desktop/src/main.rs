//! `imgedit-desktop` — the native desktop app.
//!
//! Packages everything into one window. It starts the editor's HTTP server
//! *in-process* (the same `agent_editor_api` library the standalone server
//! uses), and the native webview is a supervisor UI pointed at it. Because the
//! embedded server is the single host, external agents (the OpenAI harness, an
//! MCP client) can connect to the same `127.0.0.1` port and operate on the very
//! same document the human is watching.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use agent_editor_api::{router, AppState};
use agent_editor_core::Engine;

/// Port the embedded server listens on; the bundled UI talks to it.
const PORT: u16 = 7788;

fn main() {
    // Run the editor server on its own thread + runtime so it is fully decoupled
    // from Tauri's event loop.
    std::thread::spawn(|| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            let canvas = std::env::var("CANVAS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(768u32);
            let state = AppState::new(Engine::new("desktop", canvas, canvas));
            let app = router(state);
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", PORT))
                .await
                .expect("bind editor server");
            axum::serve(listener, app).await.expect("serve editor");
        });
    });

    // Give the server a moment to come up before the webview hits it.
    std::thread::sleep(std::time::Duration::from_millis(400));

    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running imgedit-desktop");
}
