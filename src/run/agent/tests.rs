//! The adapters without a process: what each client can enforce, the command
//! line, the prompt, and how an event stream is read.

use std::fs;

use super::*;
use crate::model::{AgentInput, NetworkMode, SecretsMode};
use crate::project::tests::Scratch;
use crate::store::tests::{agent_input, memory};

mod command_line;
mod controls;
mod output;
mod prompt;
mod questions;
mod tools;

use command_line::{args, codex, disabled, paths, value};
use controls::Tap;
use prompt::{section, task};

fn profile(edit: impl FnOnce(&mut AgentInput)) -> AgentProfile {
    let mut input = agent_input("Tester", "worker");
    edit(&mut input);
    memory().create_agent(input).unwrap()
}

/// Everything a Claude Code shell agent has to be allowed, and a policy that denies no path.
fn shell_profile() -> AgentProfile {
    profile(|i| {
        let p = &mut i.permissions;
        p.shell_execute = true;
        p.filesystem.write = true;
        p.filesystem.delete = true;
        p.network = NetworkMode::Unrestricted;
    })
}

fn policy(edit: impl FnOnce(&mut ToolPolicy)) -> ToolPolicy {
    let mut policy = ToolPolicy::default();
    edit(&mut policy);
    policy
}

fn open() -> ToolPolicy {
    policy(|p| {
        p.denied_paths.clear();
        p.denied_commands.clear();
        p.network_mode = NetworkMode::Unrestricted;
    })
}

fn refused(client: Client, profile: &AgentProfile, policy: &ToolPolicy) -> Refusal {
    controls(client, profile, policy).unwrap_err()
}
