//! Questions an agent asks, and answering them.

use super::*;

// ---- Questions ---------------------------------------------------------------------------

/// An agent that may end a step with a question.
fn asker(store: &Store) -> String {
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    store.create_agent(input).unwrap().id
}

/// A step that ends with a question, in the session `s-1`.
pub(super) fn asks(question: &str) -> Step {
    Step::Ok(AgentResult {
        question: Some(question.into()),
        session: Some("s-1".into()),
        ..AgentResult::default()
    })
}

pub(super) fn answer(rig: &Rig, run: &str, node: &str, text: &str) -> Command {
    answer_instance(rig, run, node, 0, text)
}

pub(super) fn answer_instance(rig: &Rig, run: &str, node: &str, index: u32, text: &str) -> Command {
    let state = rig.node(run, node);
    Command::Answer {
        run: run.into(),
        node: node.into(),
        target: super::QuestionTarget {
            instance: index,
            round: state.round,
            question: state
                .agent_instances
                .get(index as usize)
                .map_or(0, |a| a.question_id),
        },
        text: text.into(),
    }
}

pub(super) fn started(rig: &Rig, node: &str) -> Vec<(bool, Option<String>)> {
    let sessions = rig.fake.sessions.lock().unwrap();
    let of = sessions.iter().filter(|s| s.0 == node);
    of.map(|s| (s.1, s.2.clone())).collect()
}

#[test]
fn recovery_resumes_only_the_interrupted_agent_and_keeps_its_usage() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake
        .script("a", vec![Step::SessionLost, ok(), Step::SessionLost, ok()]);
    let id = rig.start(vec![retrying(instances(agent("a", &p, &[]), 2), 2)], vec![]);
    let state = rig.node(&id, "a");
    assert_eq!(state.status, NodeStatus::AwaitingResume);
    assert_eq!(state.finished, 1);
    assert_eq!(state.attempts, 0);
    assert_eq!(rig.fake.launched().len(), 2);
    let paused = |node: &NodeState| {
        node.agent_instances
            .iter()
            .position(|agent| agent.status == InstanceStatus::AwaitingResume)
            .unwrap()
    };
    let index = paused(&state);
    let resume = |dispatch| Command::ResumeAgent {
        run: id.clone(),
        node: "a".into(),
        instance: index as u32,
        dispatch,
    };
    let initial = state.agent_instances[index].dispatch;
    rig.send(resume(initial));
    let state = rig.node(&id, "a");
    assert_eq!(paused(&state), index);
    assert_eq!(state.finished, 1);
    assert_eq!(state.agent_instances[index].usage.turns, 2);
    let latest = state.agent_instances[index].dispatch;
    rig.send(resume(initial));
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(resume(latest));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        started(&rig, "a"),
        vec![
            (false, None),
            (false, None),
            (false, Some("thread-original".into())),
            (false, Some("thread-original".into()))
        ]
    );
    let limits = rig.fake.limits.lock().unwrap();
    assert_eq!(limits[3].0, limits[0].0.map(|seconds| seconds - 6));
    assert_eq!(limits[3].1, limits[0].1.map(|turns| turns - 2));
    assert_eq!(limits[3].2, limits[0].2.map(|calls| calls - 4));
}

#[test]
fn recovery_after_reopening_requires_the_saved_session_or_an_explicit_restart() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::SessionLost, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.store().interrupt_runs().unwrap();
    rig.fake.no_session.store(true, Ordering::SeqCst);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(started(&rig, "a"), vec![(false, None)]);
    assert!(rig.node(&id, "a").can_restart_interrupted());
    rig.send(Command::Retry {
        run: id.clone(),
        node: "a".into(),
    });
    assert_eq!(started(&rig, "a"), vec![(false, None), (false, None)]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn exhausted_recovery_allowance_does_not_spawn_a_replacement() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::SessionLost]);
    let mut node = retrying(agent("a", &p, &[]), 2);
    node.timeout_seconds = Some(3);
    let id = rig.start(vec![node], vec![]);
    let dispatch = rig.node(&id, "a").agent_instances[0].dispatch;
    rig.send(Command::ResumeAgent {
        run: id.clone(),
        node: "a".into(),
        instance: 0,
        dispatch,
    });
    let node = rig.node(&id, "a");
    assert_eq!(
        node.agent_instances[0].resume_failure.as_deref(),
        Some("timeout")
    );
    assert_eq!(node.attempts, 0);
    assert!(node.can_restart_interrupted());
    assert_eq!(rig.fake.launched(), vec!["a"]);
}

#[test]
fn recovery_saves_a_running_session_on_orderly_shutdown() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    rig.fake.native_recovery.store(true, Ordering::SeqCst);
    rig.fake.script("a", vec![Step::HangSession, ok()]);
    let id = rig.prepare(vec![agent("a", &p, &[])], vec![], FlowSettings::default());
    rig.engine.handle(Msg::Command(Command::Begin(id.clone())));
    rig.until(|rig| rig.fake.started() == 1);
    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert_eq!(rig.node(&id, "a").agent_instances[0].usage.seconds, 3);
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(
        started(&rig, "a"),
        vec![(false, None), (false, Some("thread-original".into()))]
    );
}

#[test]
fn an_agent_that_asks_waits_and_is_continued_in_its_session_when_answered() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which database?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[]), agent("b", &p, &["a"])], vec![]);

    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::AwaitingAnswer);
    let instance = &a.agent_instances[0];
    assert_eq!(instance.question.as_deref(), Some("Which database?"));
    assert_eq!(
        (instance.session.as_deref(), instance.asked),
        (Some("s-1"), 1)
    );
    // The run waits for the operator, like for an approval, and `b` does not start.
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
    assert_eq!(rig.fake.launched(), vec!["a"]);
    assert_eq!(started(&rig, "a"), vec![(true, None)]);
    assert!(rig.kinds(&id).contains(&EventKind::QuestionAsked));

    // An empty answer, a long one and one for a node that asked nothing are refused.
    rig.send(answer(&rig, &id, "a", "  \n "));
    assert_eq!(rig.failure(), Some("invalid_answer"));
    rig.send(answer(&rig, &id, "a", &"x".repeat(report::MAX_ANSWER + 1)));
    assert_eq!(rig.failure(), Some("invalid_answer"));
    rig.send(answer(&rig, &id, "b", "Postgres"));
    assert_eq!(rig.failure(), Some("invalid_state"));
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer);

    rig.send(answer(&rig, &id, "a", "  Postgres "));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    // The agent is continued in the session that asked, and told only the answer.
    assert_eq!(
        started(&rig, "a"),
        vec![(true, None), (true, Some("s-1".into()))]
    );
    let prompts = prompts_of(&rig, "a");
    assert!(prompts[0].contains("# Task") && prompts[0].contains("`question`"));
    assert!(
        prompts[1].contains(
            "

Postgres

"
        ) && !prompts[1].contains("# Task")
    );
    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::Succeeded);
    assert!(a.agent_instances[0].session.is_none());
    assert_eq!(a.agent_instances[0].history[0].answer, "Postgres");
    assert!(rig.kinds(&id).contains(&EventKind::QuestionAnswered));
    // It cost two agent runs, one for each turn.
    assert_eq!(rig.run(&id).totals.agent_runs, 3);
}

#[test]
fn an_answer_continues_on_the_branch_the_question_saved_the_work_to() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "This one"));
    let trees = rig.fake.vcs.trees.lock().unwrap().clone();
    let of: Vec<_> = trees.iter().filter(|t| t.name == "a-0").collect();
    assert_eq!(of.len(), 2);
    assert_eq!(of[0].start, None, "the first start is from the base commit");
    assert_eq!(
        of[1].start, of[1].branch,
        "the second builds on the first's work"
    );
    assert!(of[1].start.is_some());
}

#[test]
fn the_questions_of_a_step_are_limited_by_its_profile_and_the_last_answer_is_told_so() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_questions = Some(2);
    let p = rig.store().create_agent(input).unwrap().id;
    let asked = (0..2).map(|n| asks(&format!("Q{n}")));
    rig.fake
        .script("a", asked.chain(std::iter::once(ok())).collect());
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    for n in 0..2 {
        assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer, "{n}");
        rig.send(answer(&rig, &id, "a", "Go on"));
    }
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let flags: Vec<bool> = started(&rig, "a").iter().map(|s| s.0).collect();
    assert_eq!(flags, [true, true, false], "no third question");
    assert!(prompts_of(&rig, "a")[2].contains("may not ask again"));
}

#[test]
fn an_agent_whose_profile_does_not_say_so_is_never_offered_a_question() {
    let mut rig = Rig::new();
    let p = worker(rig.store());
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a"), vec![(false, None)]);
    assert!(!prompts_of(&rig, "a")[0].contains("`question`"));
}

#[test]
fn unlimited_questions_can_continue_past_the_retained_history() {
    let mut rig = Rig::new();
    let mut input = agent_input("Asker", "worker");
    input.permissions.can_ask = true;
    input.limits.max_questions = None;
    let p = rig.store().create_agent(input).unwrap().id;
    let questions = (0..34).map(|n| asks(&format!("Q{n}?")));
    rig.fake.script("a", questions.chain([ok()]).collect());
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    for n in 0..34 {
        assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer, "{n}");
        rig.send(answer(&rig, &id, "a", "Go on"));
    }
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let state = rig.node(&id, "a");
    let history = &state.agent_instances[0].history;
    assert_eq!(history.len(), 33);
    assert_eq!(history.first().unwrap().question, "Q1?");
    assert_eq!(history.last().unwrap().question, "Q33?");
}

#[test]
fn a_question_survives_interruption_and_ends_with_a_cancelled_run() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?")]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(Command::Cancel(id.clone()));
    let run = rig.run(&id);
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!(run.node("a").unwrap().status, NodeStatus::Skipped);
    // Nothing to answer any more.
    rig.send(answer(&rig, &id, "a", "Late"));
    assert_eq!(rig.failure(), Some("invalid_state"));

    // Reopening leaves the run interrupted and the question intact.
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.store().interrupt_runs().unwrap();
    let a = rig.node(&id, "a");
    assert_eq!(a.status, NodeStatus::AwaitingAnswer);
    let instance = &a.agent_instances[0];
    assert_eq!(
        (
            instance.question.as_deref(),
            instance.session.as_deref(),
            instance.asked
        ),
        (Some("Which?"), Some("s-1"), 1)
    );
    rig.send(Command::Resume(id.clone()));
    assert_eq!(rig.run(&id).status, RunStatus::AwaitingApproval);
}

#[test]
fn an_answer_is_not_held_back_by_the_run_limit_it_continues_a_start_already_counted() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("a", vec![asks("Which?"), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let mut run = rig.run(&id);
    run.budget.max_agent_runs = run.totals.agent_runs;
    rig.store().save_run(&run).unwrap();

    rig.send(answer(&rig, &id, "a", "This one"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a").len(), 2);
}

#[test]
fn a_question_without_a_session_can_be_answered_in_a_fresh_prompt() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let lost = Step::Ok(AgentResult {
        question: Some("Which?".into()),
        ..AgentResult::default()
    });
    rig.fake.script("a", vec![lost, ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingAnswer);
    rig.send(answer(&rig, &id, "a", "Use SQLite"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(started(&rig, "a"), vec![(true, None), (true, None)]);
    assert!(prompts_of(&rig, "a")[1].contains("# Earlier questions and answers"));
    assert!(prompts_of(&rig, "a")[1].contains("Use SQLite"));
}

#[test]
fn an_unavailable_session_and_a_failed_continuation_keep_the_redacted_answer() {
    let mut rig = Rig::new();
    rig.fake.no_session.store(true, Ordering::SeqCst);
    let p = asker(rig.store());
    let mut node = agent("a", &p, &[]);
    node.on_failure.action = FailureAction::Retry;
    node.on_failure.max_retries = 1;
    rig.fake
        .script("a", vec![asks("Which?"), Step::Fail("timeout"), ok()]);
    let id = rig.start(vec![node], vec![]);
    rig.send(answer(&rig, &id, "a", "SQLite, token=privatevalue"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    for prompt in &prompts_of(&rig, "a")[1..] {
        assert!(prompt.contains("# Earlier questions and answers"));
        assert!(prompt.contains("SQLite") && prompt.contains("[redacted]"));
        assert!(!prompt.contains("privatevalue"));
    }
    assert!(started(&rig, "a").iter().all(|entry| entry.1.is_none()));
}

#[test]
fn reopening_while_a_retry_asks_for_approval_keeps_the_answer() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let mut node = retrying(agent("a", &p, &[]), 1);
    node.approval_required = true;
    rig.fake
        .script("a", vec![asks("Which?"), Step::Fail("timeout"), ok()]);
    let id = rig.start(vec![node], vec![]);
    let approval = rig.node(&id, "a").approval_id.unwrap();
    rig.send(Command::Approve(approval));
    rig.send(answer(&rig, &id, "a", "SQLite"));
    assert_eq!(rig.node(&id, "a").status, NodeStatus::AwaitingApproval);
    rig.store().interrupt_runs().unwrap();
    rig.send(Command::Resume(id.clone()));
    let approval = rig.node(&id, "a").approval_id.unwrap();
    rig.send(Command::Approve(approval));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert!(prompts_of(&rig, "a")[2].contains(r#"Answer: "SQLite""#));
}

#[test]
fn an_interrupted_answer_keeps_its_checkpoint_and_gets_a_new_question_id() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script(
        "a",
        vec![asks("Which?"), Step::Hang, asks("One more?"), ok()],
    );
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    let answer_text = "Use this YAML:\n---\ndatabase: SQLite";
    let previous = answer(&rig, &id, "a", answer_text);
    rig.engine.handle(Msg::Command(previous.clone()));
    rig.until(|rig| rig.fake.started() == 2);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    assert_eq!(rig.run(&id).status, RunStatus::Interrupted);
    assert!(rig.node(&id, "a").agent_instances[0].checkpoint.is_some());
    rig.send(Command::Resume(id.clone()));
    let trees = rig.fake.vcs.trees.lock().unwrap();
    assert_eq!(trees[2].start, trees[2].branch);
    drop(trees);
    let fresh = &prompts_of(&rig, "a")[2];
    assert!(fresh.contains("# Earlier questions and answers"));
    assert!(fresh.contains(&serde_json::to_string(answer_text).unwrap()));
    assert_eq!(started(&rig, "a")[2].1, None);

    rig.send(previous);
    assert_eq!(rig.failure(), Some("invalid_state"));
    rig.send(answer(&rig, &id, "a", "Proceed"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
}

#[test]
fn interrupting_a_fresh_retry_with_answers_still_restarts_from_the_original_base() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let node = retrying(agent("a", &p, &[]), 1);
    rig.fake.script(
        "a",
        vec![asks("Which?"), Step::Fail("timeout"), Step::Hang, ok()],
    );
    let id = rig.start(vec![node], vec![]);
    let answer = answer(&rig, &id, "a", "SQLite");
    rig.engine.handle(Msg::Command(answer));
    rig.until(|rig| rig.fake.started() == 3);

    rig.engine.shutdown_waiting(Some(&rig.inbox));
    rig.send(Command::Resume(id.clone()));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.fake.vcs.trees.lock().unwrap()[3].start, None);
    assert!(prompts_of(&rig, "a")[3].contains(r#"Answer: "SQLite""#));
}

#[test]
fn rework_clears_the_answers_from_the_previous_work() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    rig.fake.script("work", vec![asks("Which?"), ok(), ok()]);
    rig.fake.script(
        "review",
        vec![
            verdict(Verdict::ChangesRequested),
            verdict(Verdict::Approved),
        ],
    );
    let flow = vec![agent("work", &p, &[]), agent("review", &p, &["work"])];
    let id = rig.start(flow, vec![rework("review", "work", 1)]);
    rig.send(answer(&rig, &id, "work", "Use SQLite"));

    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    let work = prompts_of(&rig, "work");
    assert_eq!(work.len(), 3);
    assert!(work[1].contains("Use SQLite"));
    assert!(!work[2].contains("Use SQLite"));
    assert!(rig.node(&id, "work").agent_instances[0].history.is_empty());
}

#[test]
fn a_continuation_spends_only_the_remaining_limits_and_cumulative_cost_delta() {
    let mut rig = Rig::new();
    rig.fake.cumulative_cost.store(true, Ordering::SeqCst);
    let mut p = agent_input("Asker", "worker");
    p.permissions.can_ask = true;
    p.limits.max_turns = Some(5);
    p.limits.max_tool_calls = Some(4);
    p.limits.max_runtime_seconds = Some(20);
    let p = rig.store().create_agent(p).unwrap().id;
    let first = Step::Ok(AgentResult {
        question: Some("Which?".into()),
        session: Some("s-1".into()),
        usage: AgentUsage {
            turns: 2,
            tool_calls: 4,
            seconds: 7,
        },
        cost_usd: Some(0.25),
        ..AgentResult::default()
    });
    rig.fake.script("a", vec![first, spent(0.375, 2)]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "Do it"));
    assert_eq!(rig.run(&id).status, RunStatus::Succeeded);
    assert_eq!(rig.run(&id).totals.cost_usd, 0.375);
    assert_eq!(
        *rig.fake.limits.lock().unwrap(),
        [(Some(20), Some(5), Some(4)), (Some(13), Some(3), Some(0))]
    );
    let briefed = rig.fake.briefed.lock().unwrap();
    assert_eq!(briefed[1].2, briefed[0].2.map(|budget| budget - 0.25));
}

#[test]
fn no_turn_is_launched_if_the_first_turn_exhausted_its_allowance() {
    let mut rig = Rig::new();
    let p = asker(rig.store());
    let Step::Ok(mut response) = asks("Which?") else {
        unreachable!()
    };
    response.usage.turns = 10000;
    rig.fake.script("a", vec![Step::Ok(response), ok()]);
    let id = rig.start(vec![agent("a", &p, &[])], vec![]);
    rig.send(answer(&rig, &id, "a", "Do it"));
    assert_eq!(started(&rig, "a").len(), 1);
    assert_eq!(
        rig.node(&id, "a").failure.as_deref(),
        Some("limit_exceeded")
    );
}
