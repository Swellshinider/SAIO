//! Native workflow node executors: `File`, `Transform`, `Command`, `HttpRequest`, `GitHub`,
//! and `DiscordWebhook`.

pub mod actions;
pub mod csv;
pub mod file;
pub mod transform;

pub use actions::{
    ActionJob, ActionResult, execute_action_os, execute_real_action, simulate_action,
};
pub use file::execute_file_node;
pub use transform::execute_transform_node;
