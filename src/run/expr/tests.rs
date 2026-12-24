use super::*;
use serde_json::json;

fn sample_ctx() -> ExprContext {
    let mut review = BTreeMap::new();
    review.insert(
        "verdict".into(),
        TypedValue::new(
            ValueType::Text,
            json!("changes_requested"),
            Taint::UntrustedAgent,
        ),
    );
    review.insert(
        "findings".into(),
        TypedValue::new(
            ValueType::List,
            json!(["Fix null check", "Add test"]),
            Taint::UntrustedAgent,
        ),
    );
    let mut metrics = BTreeMap::new();
    metrics.insert(
        "count".into(),
        TypedValue::new(ValueType::Number, json!(5), Taint::Trusted),
    );
    metrics.insert(
        "token".into(),
        TypedValue::new(ValueType::Text, json!("ghp_secret123"), Taint::Secret),
    );
    let mut outputs = BTreeMap::new();
    outputs.insert("review".into(), review);
    outputs.insert("metrics".into(), metrics);
    let mut inputs = BTreeMap::new();
    inputs.insert("env".into(), json!("staging"));
    ExprContext::from_maps(outputs, inputs)
}

#[test]
fn evaluates_paths_comparisons_and_boolean_ops() {
    let ctx = sample_ctx();
    assert_eq!(
        eval_bool(
            "review.verdict == \"changes_requested\" && metrics.count >= 3",
            &ctx
        ),
        Ok((true, Taint::UntrustedAgent))
    );
    assert_eq!(
        eval_bool("review.findings.length == 2 && !is_empty(inputs.env)", &ctx),
        Ok((true, Taint::UntrustedAgent))
    );
    assert_eq!(
        eval_expr("review.findings[0]", &ctx).unwrap().value,
        json!("Fix null check")
    );
    assert_eq!(
        eval_bool("review.findings contains \"Add test\"", &ctx),
        Ok((true, Taint::UntrustedAgent))
    );
    assert!(validate_expr("a == ").is_err());
}

#[test]
fn a_simple_expression_reads_as_a_comparison_and_back() {
    for (text, number) in [
        ("review.verdict == \"approved\"", false),
        ("\"My step\".summary contains \"a \\\"b\\\"\"", false),
        ("build.exit_code > 3", true),
        ("build.exit_code != -1", true),
        ("is_empty(review.findings)", false),
        ("!is_empty(loop.item.paths[0])", false),
        ("tests.passed", false),
        ("!tests.passed", false),
    ] {
        let read = Comparison::parse(text).unwrap_or_else(|| panic!("{text}"));
        let of = if number {
            ValueType::Number
        } else {
            ValueType::Any
        };
        assert_eq!(read.to_expr(of), text);
    }
    assert_eq!(
        Comparison::parse("{{tests.passed == false}}").unwrap().test,
        Test::False
    );
    for text in [
        "",
        "a.b && c.d",
        "a.b == c.d",
        "!(a.b)",
        "verdict",
        "a.b >= 2",
    ] {
        assert_eq!(Comparison::parse(text), None, "{text}");
    }
}

#[test]
fn renaming_a_step_called_loop_keeps_the_built_in_loop_fields() {
    assert_eq!(
        rename_step(
            "loop.item.title == loop.output && loop.index > 1",
            "loop",
            "each"
        ),
        "loop.item.title == each.output && loop.index > 1"
    );
    assert_eq!(
        rename_in_template(
            "{{loop.item}} {{loop.items}} {{loop.index_of}}",
            "loop",
            "each"
        ),
        "{{loop.item}} {{each.items}} {{each.index_of}}"
    );
}

#[test]
fn a_renamed_step_is_renamed_in_what_reads_it() {
    let text = "a {{plan.items}} {{my-plan.items}} {{x.plan.y}} plan.items {{ plan.summary }}";
    assert_eq!(
        rename_in_template(text, "plan", "Meu plano"),
        "a {{\"Meu plano\".items}} {{my-plan.items}} {{x.plan.y}} plan.items {{ \"Meu plano\".summary }}"
    );
    assert_eq!(
        rename_step("\"Meu plano\".items", "Meu plano", "plan"),
        "plan.items"
    );
    let mut ctx = sample_ctx();
    let review = ctx.outputs["review"].clone();
    ctx.outputs.insert("Minha revisão".into(), review);
    let expr = "\"Minha revisão\".findings.length == 2";
    assert!(eval_bool(expr, &ctx).unwrap().0);
    assert_eq!(references(expr), ["Minha revisão"]);
}

#[test]
fn enforces_sink_taint_rules() {
    let ctx = sample_ctx();
    // Prompt accepts untrusted agent findings.
    let (rendered, taint) =
        render_template("Fix: {{review.findings}}", &ctx, SinkKind::Prompt).unwrap();
    assert!(rendered.contains("Fix null check"));
    assert_eq!(taint, Taint::UntrustedAgent);

    // CommandArg and UrlOrPath refuse untrusted agent data.
    assert_eq!(
        render_template("--fix {{review.verdict}}", &ctx, SinkKind::CommandArg),
        Err("untrusted_input")
    );
    assert_eq!(
        render_template("/items/{{review.verdict}}", &ctx, SinkKind::UrlOrPath),
        Err("untrusted_input")
    );
    // CommandArg accepts trusted inputs.
    assert_eq!(
        render_template("--env={{inputs.env}}", &ctx, SinkKind::CommandArg),
        Ok(("--env=staging".into(), Taint::Trusted))
    );
    // Prompt and Message refuse secrets.
    assert_eq!(
        render_template("tok={{metrics.token}}", &ctx, SinkKind::Prompt),
        Err("untrusted_input")
    );
    assert_eq!(
        render_template("tok={{metrics.token}}", &ctx, SinkKind::Message),
        Err("untrusted_input")
    );
    // HttpHeaderAuth allows secrets at execution time.
    assert_eq!(
        render_template("Bearer {{metrics.token}}", &ctx, SinkKind::HttpHeaderAuth),
        Ok(("Bearer ghp_secret123".into(), Taint::Secret))
    );
}

#[test]
fn extracts_review_outputs_and_suggests_compatible_ports() {
    let outputs = extract_agent_outputs(
        report::REVIEW,
        r#"{"verdict":"approved","findings":["Minor nit"],"summary":"Looks good"}"#,
    );
    assert_eq!(outputs["verdict"].value_type, ValueType::Text);
    assert_eq!(outputs["findings"].value_type, ValueType::List);
    assert_eq!(outputs["verdict"].taint, Taint::UntrustedAgent);
}

#[test]
fn compatible_suggestions_only_returns_strict_ancestors() {
    let mut a = FlowNode::new("a", NodeKind::File);
    a.depends_on = vec![];
    let mut b = FlowNode::new("b", NodeKind::Transform);
    b.depends_on = vec!["a".into()];
    let mut c = FlowNode::new("c", NodeKind::Transform);
    c.depends_on = vec!["b".into()];
    let suggestions = compatible_suggestions(&[a, b, c], &[], ValueType::Any, "b");
    assert!(!suggestions.is_empty());
    assert!(suggestions.iter().all(|s| s.step == "a"));
}

#[test]
fn render_template_truncates_utf8_safely_and_enforces_file_or_body_sink() {
    let ctx = sample_ctx();
    // Secret refused by FileOrBody sink.
    assert_eq!(
        render_template("secret={{metrics.token}}", &ctx, SinkKind::FileOrBody),
        Err("untrusted_input")
    );
    // Multibyte UTF-8 right across the 64 KiB boundary never panics or exceeds cap.
    let mut tpl = "a".repeat(MAX_TEMPLATE_BYTES - 1);
    tpl.push('é');
    tpl.push_str("tail-after-cap");
    let (rendered, _) = render_template(&tpl, &ctx, SinkKind::Prompt).unwrap();
    assert!(rendered.len() <= MAX_TEMPLATE_BYTES);
    assert!(!rendered.contains("tail-after-cap"));

    // Non-manual trigger inputs are marked UntrustedExternal.
    let mut triggered_ctx = ExprContext::from_maps(BTreeMap::new(), {
        let mut m = BTreeMap::new();
        m.insert("path".into(), json!("inbox.csv"));
        m
    });
    triggered_ctx.run_inputs_taint = Taint::UntrustedExternal;
    assert_eq!(
        render_template("{{inputs.path}}", &triggered_ctx, SinkKind::UrlOrPath),
        Err("untrusted_input")
    );
}
