use super::*;
use crate::project::{self, tests::Scratch};
use crate::run::fake::{Scripted, ScriptedTurn, wait};
use crate::store::tests::agent_input;

mod attachments;
mod git;
mod guided;
mod history;
mod instructions;
mod queue;
mod supervisor;
mod worktrees;

/// A fake backend whose worktrees are real folders under the project, as Git makes them.
fn scripted_in(dir: &Scratch) -> Arc<Scripted> {
    let fake = Scripted::shared();
    *fake.git.tree_root.lock().unwrap() = Some(dir.0.clone());
    fake
}

fn setup_project(label: &str, writable: bool) -> (Scratch, project::Workspace, String) {
    let dir = Scratch::new(label);
    let ws = project::create(&dir.0, project::tests::plain("Demo")).unwrap();
    crate::run::fake::ready_app_db(&dir);
    let mut input = agent_input("Builder", "worker");
    input.permissions.filesystem.write = writable;
    input.permissions.filesystem.delete = writable;
    input.permissions.shell_execute = writable;
    let profile = ws.store.create_agent(input).unwrap();
    (dir, ws, profile.id)
}

// ---- Worktrees ---------------------------------------------------------

fn create_input(profile_id: String, location: ExecutionLocation) -> ThreadCreate {
    ThreadCreate {
        profile_id,
        title: None,
        model_override: None,
        permission_mode: Some(PermissionMode::Auto),
        location,
        task_id: None,
        skill_overrides: Default::default(),
        instruction_overrides: Default::default(),
    }
}

fn worktree_thread(ws: &project::Workspace, profile_id: String) -> Thread {
    let input = create_input(profile_id, ExecutionLocation::Worktree);
    ws.store.create_thread(input).unwrap()
}

fn send_and_settle(
    sup: &ThreadSupervisor,
    ws: &project::Workspace,
    id: &str,
    text: &str,
    turn: u32,
) {
    sup.send(ThreadCommand::SendMessage {
        thread_id: id.to_owned(),
        text: text.into(),
        attachments: Vec::new(),
    });
    wait("turn settles", || {
        let th = ws.store.thread(id).unwrap();
        th.active_turn == turn && th.status == ThreadStatus::Idle
    });
}

fn failure_code(sup: &ThreadSupervisor, code: &'static str) {
    wait("failure notice", || {
        sup.notices().any(
            |n| matches!(n, ThreadNotice::Failed { error: Error::Validation(c), .. } if c == code),
        )
    });
}
