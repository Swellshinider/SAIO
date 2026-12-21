use super::*;

// ---- Questions ----------------------------------------------------------------------------

const ASKING: Ask = Ask { asking: true };

fn asking_plan(client: Client, profile: &AgentProfile, ask: Ask) -> Result<Plan, &'static str> {
    let c = controls(client, profile, &open()).unwrap();
    plan(client, &c, profile, None, &paths(), true, ask)
}

#[test]
fn an_agent_that_may_ask_is_given_the_envelope_and_keeps_no_session() {
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let a = asking_plan(Client::ClaudeCode, &known, ASKING)
        .unwrap()
        .args;
    assert!(a.contains(&"--no-session-persistence".to_owned()));
    assert!(!a.contains(&"--resume".to_owned()));
    // The client is given the envelope, around the report's own schema.
    let schema: serde_json::Value =
        serde_json::from_str(value(&a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::asking_schema("WorkerReport.v1"));
    // The last turn may not ask, and its schema is the report's own.
    let a = asking_plan(Client::ClaudeCode, &known, Ask::default())
        .unwrap()
        .args;
    let schema: serde_json::Value =
        serde_json::from_str(value(&a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::schema("WorkerReport.v1").unwrap());

    let reader = codex(|_| {});
    let a = asking_plan(Client::Codex, &reader, ASKING).unwrap().args;
    assert_eq!(&a[..1], ["exec"]);
    assert!(a.contains(&"--ephemeral".to_owned()));
    assert_eq!(value(&a, "--sandbox"), Some("read-only"));
    assert!(
        a.contains(&"--output-schema".to_owned()),
        "free-form still gets the envelope"
    );
}

#[test]
fn a_session_name_that_is_not_plain_is_refused() {
    for bad in ["", "--last", "a b", "a;b", "a\nb", &"x".repeat(65)] {
        assert!(!safe_session(bad), "{bad:?}");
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
fn a_question_ends_the_step() {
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
    let plain = prompt(Some(&task()), &known, &[], &[], &Dynamic::default());
    assert!(!plain.contains("question"));
    let asking = prompt(
        Some(&task()),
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
    let text = prompt(Some(&task()), &p, &[], &[], &dynamic);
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
        Some(&task()),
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
