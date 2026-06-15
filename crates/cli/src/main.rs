//! `imgedit` — the text/command face of the editor core.
//!
//! Stateless over a project file. The project file is the *reproducible script*:
//! a list of commands plus canvas init. Every invocation replays the script to
//! rebuild the document, performs the requested operation, and writes it back.
//! Undo/redo move commands between the `script` and `redo` lists, so they work
//! across invocations. Loaded image bytes are content-addressed in a sidecar
//! `<file>.assets/` directory.

use std::path::{Path, PathBuf};

use agent_editor_core::{AssetStore, Command, Engine};
use agent_editor_core::render::RenderOpts;
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};

#[derive(Parser)]
#[command(name = "imgedit", about = "Agent-native image editor (CLI)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new empty project file.
    New {
        file: PathBuf,
        #[arg(long, default_value = "untitled")]
        name: String,
        #[arg(long, default_value_t = 512)]
        width: u32,
        #[arg(long, default_value_t = 512)]
        height: u32,
    },
    /// Apply a single command given as JSON.
    Apply {
        file: PathBuf,
        /// e.g. '{"op":"add_layer","name":"bg","kind":"raster"}'
        json: String,
    },
    /// Apply an atomic batch given as a JSON array of commands.
    Batch {
        file: PathBuf,
        json: String,
    },
    /// Print the agent-facing description of the document.
    Describe {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Flatten and write a PNG (or any format inferred from --out extension).
    Render {
        file: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Downscale the longest side to N pixels (preview).
        #[arg(long)]
        preview: Option<u32>,
    },
    /// Print the command history (with timestamps and messages).
    History {
        file: PathBuf,
    },
    /// Print the reproducible command script (JSON array).
    Script {
        file: PathBuf,
    },
    /// Undo the last command.
    Undo {
        file: PathBuf,
    },
    /// Redo the last undone command.
    Redo {
        file: PathBuf,
    },
}

/// On-disk project = reproducible script + canvas init + redo stack.
#[derive(Serialize, Deserialize)]
struct Project {
    name: String,
    width: u32,
    height: u32,
    #[serde(default)]
    script: Vec<serde_json::Value>,
    #[serde(default)]
    redo: Vec<serde_json::Value>,
}

impl Project {
    fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading project {}", path.display()))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    /// Replay the script into a fresh engine, rebuilding document + history.
    fn rebuild(&self, file: &Path) -> Result<Engine> {
        let assets = AssetStore::on_disk(assets_dir(file))?;
        let mut engine = Engine::new(&self.name, self.width, self.height).with_assets(assets);
        for v in &self.script {
            let cmd: Command = serde_json::from_value(v.clone())
                .with_context(|| format!("parsing stored command: {v}"))?;
            engine
                .execute(cmd)
                .map_err(|e| anyhow::anyhow!("replay failed: {}", e))?;
        }
        Ok(engine)
    }
}

fn assets_dir(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".assets");
    PathBuf::from(s)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::New { file, name, width, height } => {
            let p = Project { name, width, height, script: vec![], redo: vec![] };
            p.save(&file)?;
            println!("created project {}", file.display());
        }

        Cmd::Apply { file, json } => {
            let mut p = Project::load(&file)?;
            let cmd: Command =
                serde_json::from_str(&json).context("parsing command JSON")?;
            let mut engine = p.rebuild(&file)?;
            let out = engine
                .execute(cmd)
                .map_err(|e| anyhow::anyhow!("{}", serde_json::to_string(&e.to_json()).unwrap_or_default()))?;
            // Persist the normalized script (paths rewritten to asset digests).
            p.script = as_array(engine.script());
            p.redo.clear();
            p.save(&file)?;
            println!("{}", out.message);
            print!("{}", engine.describe().to_text());
        }

        Cmd::Batch { file, json } => {
            let mut p = Project::load(&file)?;
            let cmds: Vec<Command> =
                serde_json::from_str(&json).context("parsing command array JSON")?;
            let mut engine = p.rebuild(&file)?;
            let out = engine
                .execute_batch(cmds)
                .map_err(|e| anyhow::anyhow!("{}", serde_json::to_string(&e.to_json()).unwrap_or_default()))?;
            p.script = as_array(engine.script());
            p.redo.clear();
            p.save(&file)?;
            println!("{}", out.message);
            print!("{}", engine.describe().to_text());
        }

        Cmd::Describe { file, json } => {
            let p = Project::load(&file)?;
            let engine = p.rebuild(&file)?;
            let desc = engine.describe();
            if json {
                println!("{}", serde_json::to_string_pretty(&desc)?);
            } else {
                print!("{}", desc.to_text());
            }
        }

        Cmd::Render { file, out, preview } => {
            let p = Project::load(&file)?;
            let engine = p.rebuild(&file)?;
            let opts = match preview {
                Some(max_dim) => RenderOpts::Preview { max_dim },
                None => RenderOpts::Full,
            };
            let img = engine.render(opts);
            img.save(&out).with_context(|| format!("saving {}", out.display()))?;
            println!("rendered {}x{} → {}", img.width(), img.height(), out.display());
        }

        Cmd::History { file } => {
            let p = Project::load(&file)?;
            let engine = p.rebuild(&file)?;
            println!("{}", serde_json::to_string_pretty(&engine.history_json())?);
        }

        Cmd::Script { file } => {
            let p = Project::load(&file)?;
            println!("{}", serde_json::to_string_pretty(&p.script)?);
        }

        Cmd::Undo { file } => {
            let mut p = Project::load(&file)?;
            match p.script.pop() {
                Some(cmd) => {
                    p.redo.push(cmd);
                    p.save(&file)?;
                    let engine = p.rebuild(&file)?;
                    println!("undone.");
                    print!("{}", engine.describe().to_text());
                }
                None => println!("nothing to undo"),
            }
        }

        Cmd::Redo { file } => {
            let mut p = Project::load(&file)?;
            match p.redo.pop() {
                Some(cmd) => {
                    p.script.push(cmd);
                    p.save(&file)?;
                    let engine = p.rebuild(&file)?;
                    println!("redone.");
                    print!("{}", engine.describe().to_text());
                }
                None => println!("nothing to redo"),
            }
        }
    }
    Ok(())
}

fn as_array(v: serde_json::Value) -> Vec<serde_json::Value> {
    match v {
        serde_json::Value::Array(a) => a,
        _ => vec![],
    }
}
