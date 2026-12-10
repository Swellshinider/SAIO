use super::*;

// ---- Questions ----------------------------------------------------------------------------

const ASKING: Ask = Ask {
    asking: true,
    persist: true,
    resume: None,
    start_id: None,
};

fn asking_plan(client: Client, profile: &AgentProfile, ask: Ask) -> Result<Plan, &'static str> {
    let c = controls(client, profile, &open()).unwrap();
    plan(client, &c, profile, None, &paths(), true, ask)
}

#[test]
fn an_agent_that_may_ask_keeps_its_session_and_an_answer_continues_it() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let a = asking_plan(Client::ClaudeCode, &known, ASKING)
        .unwrap()
        .args;
    assert!(!a.contains(&"--no-session-persistence".to_owned()));
    assert!(!a.contains(&"--resume".to_owned()));
    // The client is given the envelope, around the report's own schema.
    let schema: serde_json::Value =
        serde_json::from_str(value(&a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::asking_schema("WorkerReport.v1"));
    let resume = Ask {
        asking: false,
        persist: true,
        resume: Some("3f2a-bc"),
        start_id: None,
    };
    let a = asking_plan(Client::ClaudeCode, &known, resume)
        .unwrap()
        .args;
    assert_eq!(value(&a, "--resume"), Some("3f2a-bc"));
    assert!(!a.contains(&"--no-session-persistence".to_owned()));
    // The last turn may not ask, and its schema is the report's own.
    let schema: serde_json::Value =
        serde_json::from_str(value(&a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::schema("WorkerReport.v1").unwrap());

    let reader = codex(|_| {});
    let a = asking_plan(Client::Codex, &reader, ASKING).unwrap().args;
    assert_eq!(&a[..1], ["exec"]);
    assert!(!a.contains(&"--ephemeral".to_owned()));
    assert_eq!(value(&a, "--sandbox"), Some("read-only"));
    assert!(
        a.contains(&"--output-schema".to_owned()),
        "free-form still gets the envelope"
    );
    let a = asking_plan(Client::Codex, &reader, resume).unwrap().args;
    assert_eq!(&a[..2], ["exec", "resume"]);
    assert!(!a.contains(&"--ephemeral".to_owned()));
    assert!(!a.contains(&"--sandbox".to_owned()));
    assert!(a.contains(&"sandbox_mode=read-only".to_owned()));
    assert_eq!(&a[a.len() - 2..], ["3f2a-bc", "-"]);
}

#[test]
fn a_session_name_that_is_not_plain_is_never_an_argument() {
    let p = profile(|_| {});
    for bad in ["", "--last", "a b", "a;b", "a\nb", &"x".repeat(65)] {
        let ask = Ask {
            asking: false,
            persist: true,
            resume: Some(bad),
            start_id: None,
        };
        for client in [Client::ClaudeCode, Client::Codex] {
            assert_eq!(
                asking_plan(client, &p, ask).unwrap_err(),
                "client_unsafe",
                "{bad:?}"
            );
        }
    }
    assert!(safe_session("019e0a1c-7b3d-7f10-8a55-0123456789ab"));
}

fn asking_run(
    client: Client,
    text: &str,
    profile: &AgentProfile,
) -> Result<AgentResult, AgentFailure> {
    let mut events = Events {
        asking: true,
        ..Events::default()
    };
    for line in text.lines() {
        events.line(client, line);
    }
    events.result(End::Exit(Some(0)), profile, &Redactor::new([]))
}

#[test]
fn a_question_ends_the_step_with_the_session_that_asked() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let asks = r#"{"question":"Which database?","report":null}"#;
    let claude = |init: &str, out: &str| {
        format!(
            "{init}\n{}",
            serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
                "result": "", "structured_output": serde_json::from_str::<serde_json::Value>(out).unwrap(),
                "total_cost_usd": 0.25})
        )
    };
    let init = r#"{"type":"system","subtype":"init","session_id":"abc-123"}"#;
    let result = asking_run(Client::ClaudeCode, &claude(init, asks), &known).unwrap();
    assert_eq!(result.question.as_deref(), Some("Which database?"));
    assert_eq!(result.session.as_deref(), Some("abc-123"));
    assert_eq!((result.report, result.cost_usd), (None, Some(0.25)));

    let codex_log = |thread: &str| {
        [
            format!(r#"{{"type":"thread.started","thread_id":"{thread}"}}"#),
            serde_json::json!({"type": "item.completed",
                "item": {"type": "agent_message", "text": asks}})
            .to_string(),
            r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#.to_owned(),
        ]
        .join("\n")
    };
    let result = asking_run(Client::Codex, &codex_log("t-1"), &known).unwrap();
    assert_eq!(result.question.as_deref(), Some("Which database?"));
    assert_eq!(result.session.as_deref(), Some("t-1"));

    // A name that is not plain, or none, is no session: the engine fails the step then.
    let result = asking_run(Client::Codex, &codex_log("--evil"), &known).unwrap();
    assert_eq!((result.question.is_some(), result.session), (true, None));
    let bare = r#"{"type":"system","subtype":"init"}"#;
    let result = asking_run(Client::ClaudeCode, &claude(bare, asks), &known).unwrap();
    assert_eq!((result.question.is_some(), result.session), (true, None));
}

#[test]
fn an_agent_that_may_ask_can_still_just_report() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let worker = serde_json::json!({"version": "WorkerReport.v1", "summary": "Done",
        "changed_paths": [], "notes": ""});
    let text = serde_json::json!({"question": null, "report": worker}).to_string();
    let log = serde_json::json!({"type": "item.completed",
        "item": {"type": "agent_message", "text": text}})
    .to_string()
        + "\n"
        + r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#;
    let result = asking_run(Client::Codex, &log, &known).unwrap();
    assert_eq!(result.question, None);
    assert!(result.report.unwrap().contains("\"summary\":\"Done\""));
    // A report that is not wrapped is not one, for an agent that may ask.
    let bare = serde_json::json!({"type": "item.completed",
        "item": {"type": "agent_message", "text": worker.to_string()}})
    .to_string()
        + "\n"
        + r#"{"type":"turn.completed"}"#;
    assert_eq!(
        asking_run(Client::Codex, &bare, &known).unwrap_err(),
        "invalid_report"
    );
}

#[test]
fn the_prompt_offers_a_question_only_to_an_agent_that_may_ask() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let plain = prompt(&task(), &known, &[], &[], &Dynamic::default());
    assert!(!plain.contains("question"));
    let asking = prompt(
        &task(),
        &known,
        &[],
        &[],
        &Dynamic {
            asking: true,
            ..Dynamic::default()
        },
    );
    assert!(asking.contains("one short question (at most 1000 characters)"));
    assert!(asking.contains("\"anyOf\""));
    let more = answer_prompt("  Postgres  ", true, "WorkerReport.v1");
    assert!(more.contains("\n\nPostgres\n\n") && more.contains("`question`"));
    // The last turn is told the report's own format, and that it is not wrapped.
    let last = answer_prompt("Postgres", false, "WorkerReport.v1");
    assert!(last.contains("may not ask again") && last.contains("not wrapped"));
    assert!(last.contains("changed_paths") && !last.contains("\"anyOf\""));
    let free = answer_prompt("Postgres", false, "free");
    assert!(free.contains("short summary") && !free.contains("not wrapped"));
}

#[test]
fn a_continued_session_stays_the_session_when_the_client_does_not_name_one_again() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let asks = r#"{"question":"Which?","report":null}"#;
    let log = [
        serde_json::json!({"type": "item.completed",
            "item": {"type": "agent_message", "text": asks}})
        .to_string(),
        r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#.to_owned(),
    ]
    .join("\n");
    let mut events = Events {
        asking: true,
        session: Some("s-0".into()),
        ..Events::default()
    };
    for line in log.lines() {
        events.line(Client::Codex, line);
    }
    let result = events
        .result(End::Exit(Some(0)), &known, &Redactor::new([]))
        .unwrap();
    assert_eq!(result.session.as_deref(), Some("s-0"));
}

#[test]
fn a_continued_session_survives_a_start_up_event_that_does_not_name_it() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let asks = serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
        "result": "", "structured_output": {"question": "Which?", "report": null}});
    for init in [
        r#"{"type":"system","subtype":"init"}"#,
        r#"{"type":"system","subtype":"init","session_id":"--evil"}"#,
    ] {
        let mut events = Events {
            asking: true,
            session: Some("s-0".into()),
            ..Events::default()
        };
        events.line(Client::ClaudeCode, init);
        events.line(Client::ClaudeCode, &asks.to_string());
        let result = events
            .result(End::Exit(Some(0)), &known, &Redactor::new([]))
            .unwrap();
        assert_eq!(result.session.as_deref(), Some("s-0"), "{init}");
    }
}

#[test]
fn prompt_includes_resolved_global_skills_with_nonce_delimiters() {
    let p = profile(|_| {});
    let skills = crate::skills::ResolvedSkills {
        items: vec![crate::skills::ResolvedSkill {
            id: "sk-style".into(),
            name: "Clean Diffs".into(),
            description: "Keep patches small.".into(),
            content: "Always minimize diff footprint.".into(),
            version: 1,
            priority: 0,
            source: crate::skills::SkillSource::Global,
            estimated_tokens: 25,
        }],
        total_tokens: 25,
        omitted_count: 0,
    };
    let dynamic = Dynamic {
        nonce: Some("abc123"),
        skills,
        ..Dynamic::default()
    };
    let text = prompt(&task(), &p, &[], &[], &dynamic);
    assert!(text.contains("# Agent skills"));
    assert!(text.contains("-----BEGIN AGENT SKILLS abc123-----"));
    assert!(text.contains("Always minimize diff footprint."));
    assert!(text.contains("-----END AGENT SKILLS abc123-----"));
}

#[test]
fn prompt_places_library_instructions_before_skills_and_explains_precedence() {
    let p = profile(|i| i.instructions.custom = Some("PROFILE_GUIDANCE".into()));
    let resolved = |name: &str| crate::skills::ResolvedSkills {
        items: vec![crate::skills::ResolvedSkill {
            id: name.into(),
            name: name.into(),
            description: String::new(),
            content: format!("{name}_BODY"),
            version: 1,
            priority: 0,
            source: crate::skills::SkillSource::Global,
            estimated_tokens: 10,
        }],
        total_tokens: 10,
        omitted_count: 0,
    };
    let text = prompt(
        &task(),
        &p,
        &[],
        &[],
        &Dynamic {
            nonce: Some("test-guidance"),
            instructions: resolved("LIBRARY_GUIDANCE"),
            skills: resolved("SKILL_GUIDANCE"),
            ..Dynamic::default()
        },
    );
    assert!(text.find("PROFILE_GUIDANCE").unwrap() < text.find("LIBRARY_GUIDANCE_BODY").unwrap());
    assert!(
        text.find("LIBRARY_GUIDANCE_BODY").unwrap() < text.find("SKILL_GUIDANCE_BODY").unwrap()
    );
    assert!(
        text.contains("Follow SAIO runtime rules first, then the profile's custom instructions")
    );
    assert!(text.contains("test-guidance"));
}
