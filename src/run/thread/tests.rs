use super::*;
use crate::project::{self, tests::Scratch};
use crate::run::fake::{Scripted, ScriptedTurn, wait};
use crate::store::tests::agent_input;

mod attachments;
mod chat_modes;
mod git;
mod history;
mod instructions;
mod plan;
mod preamble;
mod queue;
mod subagents;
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
    let app_db = crate::run::fake::ready_app_db(&dir);
    let app_store = Store::open_app(&app_db).unwrap();
    let mut input = agent_input("Builder", "worker");
    input.permissions.filesystem.write = writable;
    input.permissions.filesystem.delete = writable;
    input.permissions.shell_execute = writable;
    let profile = app_store.create_agent(input).unwrap();
    (dir, ws, profile.id)
}

fn app_store_of(ws: &project::Workspace) -> Store {
    let path = project::tests::app_db_beside(Path::new(&ws.info.path));
    Store::open_app(&path).unwrap()
}

// ---- Worktrees ---------------------------------------------------------

fn create_input(profile_id: String, location: ExecutionLocation) -> ThreadCreate {
    ThreadCreate {
        profile_id,
        title: None,
        model_override: None,
        location,
        task_id: None,
        skill_overrides: Default::default(),
        instruction_overrides: Default::default(),
        permission_mode: None,
        ..Default::default()
    }
}

fn worktree_thread(ws: &project::Workspace, profile_id: String) -> Thread {
    let input = create_input(profile_id, ExecutionLocation::Worktree);
    ws.store
        .create_thread_from(&app_store_of(ws), input)
        .unwrap()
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

#[test]
fn without_an_app_database_a_start_is_refused_and_the_other_commands_still_work() {
    let (dir, ws, profile_id) = setup_project("th-no-app-db", true);
    let fake = scripted_in(&dir);
    // The parent of the app database is a file, so it cannot be created.
    let blocker = dir.0.join("blocker");
    std::fs::write(&blocker, "").unwrap();
    let sup = ThreadSupervisor::spawn(
        &project::db_path(&dir.0),
        &blocker.join("saio.db"),
        &dir.0,
        fake.clone(),
    )
    .unwrap();
    let input = create_input(profile_id, ExecutionLocation::Local);
    let thread = ws
        .store
        .create_thread_from(&app_store_of(&ws), input)
        .unwrap();

    sup.send(ThreadCommand::SendMessage {
        thread_id: thread.id.clone(),
        text: "Hello".into(),
        attachments: Vec::new(),
    });
    failure_code(&sup, "provider_not_runnable");
    assert_eq!(fake.sessions.opened.load(Ordering::SeqCst), 0);

    sup.send(ThreadCommand::UpdateControls {
        thread_id: thread.id.clone(),
        provider_id: None,
        model_override: Some("opus".into()),
        effort: ReasoningEffort::Default,
    });
    failure_code(&sup, "app_db_unavailable");

    sup.send(ThreadCommand::Archive {
        thread_id: thread.id.clone(),
    });
    wait("archived", || ws.store.thread(&thread.id).unwrap().archived);
}
