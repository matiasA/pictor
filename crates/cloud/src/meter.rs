//! The credit cost model — the heart of metered billing.
//!
//! Kept in one place so pricing is auditable and easy to tune. Previews are free
//! (the human supervises constantly); mutations cost a little; full-resolution
//! renders cost more (they are the expensive, deliverable artifact).

use agent_editor_core::Command;

/// Credits charged for applying a command. A batch costs the sum of its parts
/// (minimum 1), so one big atomic edit is priced like the work it does.
pub fn command_cost(cmd: &Command) -> i64 {
    match cmd {
        Command::Batch { commands } => {
            commands.iter().map(command_cost).sum::<i64>().max(1)
        }
        // Loading an image ingests + decodes an asset: slightly pricier.
        Command::LoadImage { .. } => 2,
        // Pixel-wide ops are the heavier mutations.
        Command::Resize { .. }
        | Command::Crop { .. }
        | Command::Adjust { .. }
        | Command::RemoveBackground { .. } => 2,
        // Everything else is a cheap structural/property change.
        _ => 1,
    }
}

/// Credits charged for a full-resolution render/export (the sellable output).
pub const FULL_RENDER_COST: i64 = 5;

/// Previews used for live supervision are free.
pub const PREVIEW_COST: i64 = 0;

/// A flat base fee for kicking off a server-side agent run, on top of the
/// per-command costs the agent then incurs as it edits.
pub const AGENT_BASE_COST: i64 = 1;
