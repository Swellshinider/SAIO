//! The machine-readable reports agents return and test pipelines produce. See
//! `docs/agents/runner.md`.
//!
//! A report is validated by reading it into its type: `deny_unknown_fields`
//! rejects extra fields, and the `version` field must be the report's own name.
//! The JSON schema handed to a client sits next to the type it describes, so a
//! report has one definition. Every field is required (the clients' structured
//! output modes demand it), so "nothing" is an empty string or list.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::model::Verdict;

/// The most bytes a report may have, as the client sent it and as it is stored.
pub const MAX_REPORT_BYTES: usize = 64 * 1024;

pub const PLAN: &str = "PlanReport.v1";
pub const WORKER: &str = "WorkerReport.v1";
pub const REVIEW: &str = "ReviewReport.v1";
pub const DECISION: &str = "DecisionReport.v1";
pub const TASK_PICK: &str = "TaskPickReport.v1";
pub const TEST: &str = "TestReport.v1";
pub const PUBLISH: &str = "PublishReport.v1";

/// The most instances a decision may ask for. A bigger number is an invalid report.
pub const MAX_DECISION_COUNT: u32 = 32;
/// The most characters the `reason` of a decision may have.
pub const MAX_DECISION_REASON: usize = 512;
/// The most characters the `reason` of a task pick may have.
pub const MAX_TASK_PICK_REASON: usize = 512;
const MAX_TASK_PICK_ID: usize = 128;

/// The most characters of a question an agent may ask, which are cut there, and of an answer
/// the operator may give, which is refused past it.
pub const MAX_QUESTION: usize = 1000;
pub const MAX_ANSWER: usize = 4000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanReport {
    pub version: String,
    pub summary: String,
    /// In the order they are to be done.
    pub items: Vec<PlanItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanItem {
    pub title: String,
    pub description: String,
    /// The paths the item touches.
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub version: String,
    pub summary: String,
    pub changed_paths: Vec<String>,
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewReport {
    pub version: String,
    pub verdict: Verdict,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    /// Empty when the finding is about the change as a whole.
    pub path: String,
    pub message: String,
}

/// What an orchestrator answers for an `OrchestratorDecision` node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionReport {
    pub version: String,
    /// One of the options of the decision node.
    pub choice: String,
    /// How many instances to run, for a node whose policy is `orchestrator`. `0` asks for none.
    pub count: u32,
    /// Why, in a few words.
    pub reason: String,
}

/// What the read-only AI Task Picker returns when selecting the next Open task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPickReport {
    pub version: String,
    /// Id of an existing Open task, or empty string `""` if no task should run now.
    pub task_id: String,
    /// Short explanation (<= 512 chars).
    pub reason: String,
}

/// The text a source control step's agent writes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishReport {
    pub version: String,
    pub commit_message: String,
    pub title: String,
    pub body: String,
}

/// What a `TestPipeline` node records. SAIO writes it, no client does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestReport {
    pub version: String,
    pub passed: bool,
    pub results: Vec<CommandResult>,
    /// Commands after the first failure, which did not run.
    pub not_run: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandResult {
    /// As configured, redacted and cut short.
    pub command: String,
    /// `None` when the command did not end by itself (stopped or timed out).
    pub exit_code: Option<i32>,
    pub passed: bool,
    /// The end of the output, redacted and bounded.
    pub output: String,
}

impl TestReport {
    pub fn new(results: Vec<CommandResult>, not_run: u32) -> Self {
        Self {
            version: TEST.into(),
            passed: not_run == 0 && results.iter().all(|r| r.passed),
            results,
            not_run,
        }
    }
}

/// A report a client returned, validated.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Plan(PlanReport),
    Worker(WorkerReport),
    Review(ReviewReport),
    Decision(DecisionReport),
    TaskPick(TaskPickReport),
    Publish(PublishReport),
}

impl Report {
    /// What a reviewer concluded. `None` for the reports that carry no verdict.
    pub fn verdict(&self) -> Option<Verdict> {
        match self {
            Self::Review(review) => Some(review.verdict),
            _ => None,
        }
    }

    /// The same report with `f` applied to every string it holds (but not to the
    /// version or the verdict, which are not free text).
    pub fn redacted(&self, f: &dyn Fn(&str) -> String) -> Self {
        let all = |texts: &[String]| texts.iter().map(|t| f(t)).collect::<Vec<_>>();
        match self {
            Self::Plan(r) => Self::Plan(PlanReport {
                version: r.version.clone(),
                summary: f(&r.summary),
                items: r
                    .items
                    .iter()
                    .map(|i| PlanItem {
                        title: f(&i.title),
                        description: f(&i.description),
                        paths: all(&i.paths),
                    })
                    .collect(),
            }),
            Self::Worker(r) => Self::Worker(WorkerReport {
                version: r.version.clone(),
                summary: f(&r.summary),
                changed_paths: all(&r.changed_paths),
                notes: f(&r.notes),
            }),
            Self::Review(r) => Self::Review(ReviewReport {
                version: r.version.clone(),
                verdict: r.verdict,
                findings: r
                    .findings
                    .iter()
                    .map(|x| Finding {
                        path: f(&x.path),
                        message: f(&x.message),
                    })
                    .collect(),
            }),
            Self::Decision(r) => Self::Decision(DecisionReport {
                version: r.version.clone(),
                choice: f(&r.choice),
                count: r.count,
                reason: f(&r.reason),
            }),
            Self::TaskPick(r) => Self::TaskPick(TaskPickReport {
                version: r.version.clone(),
                task_id: f(&r.task_id),
                reason: f(&r.reason),
            }),
            Self::Publish(r) => Self::Publish(PublishReport {
                version: r.version.clone(),
                commit_message: f(&r.commit_message),
                title: f(&r.title),
                body: f(&r.body),
            }),
        }
    }

    /// The report as stored: compact JSON, in the order of the type.
    pub fn to_json(&self) -> String {
        let text = match self {
            Self::Plan(r) => serde_json::to_string(r),
            Self::Worker(r) => serde_json::to_string(r),
            Self::Review(r) => serde_json::to_string(r),
            Self::Decision(r) => serde_json::to_string(r),
            Self::TaskPick(r) => serde_json::to_string(r),
            Self::Publish(r) => serde_json::to_string(r),
        };
        text.unwrap_or_default()
    }
}

/// Whether `name` is a report an agent can be asked for. Any other
/// `output_schema` is free-form: the client is given no schema and its final
/// message is kept as text.
pub fn known(name: &str) -> bool {
    [PLAN, WORKER, REVIEW, DECISION, TASK_PICK, PUBLISH].contains(&name)
}

/// The text of a report, without the code fence a model sometimes wraps it in.
fn unfenced(text: &str) -> &str {
    let text = text.trim();
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let body = rest.split_once('\n').map_or("", |(_, body)| body);
    body.trim_end().strip_suffix("```").unwrap_or(body).trim()
}

/// Reads `text` as the report `name`. It fails when the text is too long, is
/// not JSON, has a field the report does not, lacks one it has, or says it is
/// another version. `name` must be `known`.
pub fn validate(name: &str, text: &str) -> Result<Report, &'static str> {
    const INVALID: &str = "invalid_report";
    let text = unfenced(text);
    if text.len() > MAX_REPORT_BYTES {
        return Err(INVALID);
    }
    fn read<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, &'static str> {
        serde_json::from_str(text).map_err(|_| INVALID)
    }
    let report = match name {
        PLAN => Report::Plan(read(text)?),
        WORKER => Report::Worker(read(text)?),
        REVIEW => Report::Review(read(text)?),
        DECISION => Report::Decision(read(text)?),
        TASK_PICK => Report::TaskPick(read(text)?),
        PUBLISH => Report::Publish(read(text)?),
        _ => return Err(INVALID),
    };
    let (version, in_bounds) = match &report {
        Report::Plan(r) => (&r.version, true),
        Report::Worker(r) => (&r.version, true),
        Report::Review(r) => (&r.version, true),
        Report::Decision(r) => (
            &r.version,
            r.count <= MAX_DECISION_COUNT && r.reason.chars().count() <= MAX_DECISION_REASON,
        ),
        Report::TaskPick(r) => (
            &r.version,
            r.task_id.chars().count() <= MAX_TASK_PICK_ID
                && r.reason.chars().count() <= MAX_TASK_PICK_REASON,
        ),
        // Longer text is cut where it is used. Blank text names nothing.
        Report::Publish(r) => (
            &r.version,
            !r.commit_message.trim().is_empty() && !r.title.trim().is_empty(),
        ),
    };
    if version == name && in_bounds {
        Ok(report)
    } else {
        Err(INVALID)
    }
}

/// What an agent that may ask ended its step with: a question for the operator, or its
/// report, as the text `validate` (or `free_text`) reads.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Question(String),
    Report(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<R> {
    question: Option<String>,
    report: Option<R>,
}

/// Reads the envelope `asking_schema` describes: exactly one of a question and the report.
/// An empty question counts as none. The question is cut at `MAX_QUESTION` characters.
pub fn read_asking(name: &str, text: &str) -> Result<Asked, &'static str> {
    const INVALID: &str = "invalid_report";
    if text.len() > MAX_REPORT_BYTES {
        return Err(INVALID);
    }
    let text = asking_object(text).ok_or(INVALID)?;
    let envelope: Envelope<Value> = serde_json::from_str(text).map_err(|_| INVALID)?;
    let question = envelope.question.as_deref().map(str::trim);
    match (question.filter(|q| !q.is_empty()), envelope.report) {
        (Some(question), None) => Ok(Asked::Question(
            question.chars().take(MAX_QUESTION).collect(),
        )),
        (None, Some(Value::String(text))) if !known(name) => Ok(Asked::Report(text)),
        (None, Some(Value::Object(_))) => {
            // Read the original fields again because Value has already dropped duplicate keys.
            fn read<R: DeserializeOwned + Serialize>(text: &str) -> Result<Asked, &'static str> {
                let envelope: Envelope<R> = serde_json::from_str(text).map_err(|_| INVALID)?;
                let report = envelope.report.ok_or(INVALID)?;
                serde_json::to_string(&report)
                    .map(Asked::Report)
                    .map_err(|_| INVALID)
            }
            match name {
                PLAN => read::<PlanReport>(text),
                WORKER => read::<WorkerReport>(text),
                REVIEW => read::<ReviewReport>(text),
                DECISION => read::<DecisionReport>(text),
                TASK_PICK => read::<TaskPickReport>(text),
                PUBLISH => read::<PublishReport>(text),
                _ => Err(INVALID),
            }
        }
        _ => Err(INVALID),
    }
}

/// Take one object as a whole, so an invalid object cannot expose a valid nested fragment.
fn asking_object(text: &str) -> Option<&str> {
    let delimiters = ['{', '}', '[', ']'];
    let start = text.find(delimiters)?;
    let end = text.rfind(delimiters)?;
    if text.as_bytes()[start] != b'{' || text.as_bytes()[end] != b'}' {
        return None;
    }
    let (before, after) = (&text[..start], &text[end + 1..]);
    let (before, after) = if before.contains("```") || after.contains("```") {
        let (before, indent) = before.rsplit_once('\n')?;
        let (trailing, after) = after.split_once('\n')?;
        if !indent.trim().is_empty() || !trailing.trim().is_empty() {
            return None;
        }
        let before = before.trim_end();
        let after = after.trim_start();
        let (before, opening) = before.rsplit_once('\n').unwrap_or(("", before));
        let (closing, after) = after.split_once('\n').unwrap_or((after, ""));
        if !(opening.trim() == "```" || opening.trim().eq_ignore_ascii_case("```json"))
            || closing.trim() != "```"
        {
            return None;
        }
        (before, after)
    } else {
        (before, after)
    };
    [before, after]
        .into_iter()
        .all(|prose| {
            !prose.contains("```")
                && serde_json::from_str::<serde::de::IgnoredAny>(prose.trim()).is_err()
        })
        .then_some(&text[start..=end])
}

/// A free-form final message, kept as text and cut at the limit.
pub fn free_text(text: &str) -> String {
    let mut end = text.len().min(MAX_REPORT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

// ---- Schemas ---------------------------------------------------------------

fn string() -> Value {
    json!({"type": "string"})
}

fn strings() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

fn integer(what: &str) -> Value {
    json!({"type": "integer", "description": what})
}

fn list(item: Value) -> Value {
    json!({"type": "array", "items": item})
}

/// An object whose fields are all required, and that allows no other.
fn object(fields: Vec<(&str, Value)>) -> Value {
    let required: Vec<&str> = fields.iter().map(|(name, _)| *name).collect();
    let properties: Map<String, Value> = fields
        .into_iter()
        .map(|(name, schema)| (name.to_owned(), schema))
        .collect();
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

fn version(name: &str) -> Value {
    json!({"type": "string", "enum": [name]})
}

/// The schema of an agent that may ask: `question` or `report`, the other `null`. The report
/// is `name`'s schema, or a string for a free-form profile.
pub fn asking_schema(name: &str) -> Value {
    let report = schema(name).unwrap_or_else(string);
    object(vec![
        (
            "question",
            json!({
                "type": ["string", "null"],
                "description": "One short question for the operator when you cannot go on without an answer, otherwise null."
            }),
        ),
        (
            "report",
            json!({
                "anyOf": [report, {"type": "null"}],
                "description": "Your report when you are done, otherwise null."
            }),
        ),
    ])
}

/// The JSON schema of report `name`, for the client's structured output.
pub fn schema(name: &str) -> Option<Value> {
    Some(match name {
        PLAN => object(vec![
            ("version", version(PLAN)),
            ("summary", string()),
            (
                "items",
                list(object(vec![
                    ("title", string()),
                    ("description", string()),
                    ("paths", strings()),
                ])),
            ),
        ]),
        WORKER => object(vec![
            ("version", version(WORKER)),
            ("summary", string()),
            ("changed_paths", strings()),
            ("notes", string()),
        ]),
        REVIEW => object(vec![
            ("version", version(REVIEW)),
            (
                "verdict",
                json!({"type": "string", "enum": ["approved", "changes_requested"]}),
            ),
            (
                "findings",
                list(object(vec![("path", string()), ("message", string())])),
            ),
        ]),
        DECISION => object(vec![
            ("version", version(DECISION)),
            ("choice", string()),
            (
                "count",
                integer("How many instances to run: 0 for none, at most 32."),
            ),
            (
                "reason",
                json!({"type": "string", "description": "Why, in at most 512 characters."}),
            ),
        ]),
        TASK_PICK => object(vec![
            ("version", version(TASK_PICK)),
            (
                "task_id",
                json!({
                    "type": "string",
                    "description": "Id of one existing Open task to run next, or empty string \"\" if no task should run now."
                }),
            ),
            (
                "reason",
                json!({
                    "type": "string",
                    "description": "Short explanation of why this task was picked (or none), in at most 512 characters."
                }),
            ),
        ]),
        PUBLISH => object(vec![
            ("version", version(PUBLISH)),
            (
                "commit_message",
                json!({"type": "string", "description": "One line, at most 200 characters."}),
            ),
            (
                "title",
                json!({"type": "string", "description": "Pull request title: one line, at most 200 characters."}),
            ),
            (
                "body",
                json!({"type": "string", "description": "Pull request description, in Markdown."}),
            ),
        ]),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> PlanReport {
        PlanReport {
            version: PLAN.into(),
            summary: "Do it".into(),
            items: vec![PlanItem {
                title: "One".into(),
                description: "First".into(),
                paths: vec!["src/a.rs".into()],
            }],
        }
    }

    fn worker() -> WorkerReport {
        WorkerReport {
            version: WORKER.into(),
            summary: "Done".into(),
            changed_paths: vec!["a.txt".into()],
            notes: String::new(),
        }
    }

    fn decision() -> DecisionReport {
        DecisionReport {
            version: DECISION.into(),
            choice: "split".into(),
            count: 3,
            reason: "Three parts".into(),
        }
    }

    fn task_pick() -> TaskPickReport {
        TaskPickReport {
            version: TASK_PICK.into(),
            task_id: "t-0123456789abcdef".into(),
            reason: "Highest impact bug".into(),
        }
    }

    fn publish() -> PublishReport {
        PublishReport {
            version: PUBLISH.into(),
            commit_message: "Add it".into(),
            title: "Add it".into(),
            body: String::new(),
        }
    }

    fn review(verdict: Verdict) -> ReviewReport {
        ReviewReport {
            version: REVIEW.into(),
            verdict,
            findings: vec![Finding {
                path: String::new(),
                message: "Too long".into(),
            }],
        }
    }

    /// Whether `value` fits `schema`, for the few keywords the schemas use.
    fn conforms(schema: &Value, value: &Value) -> bool {
        let Some(kind) = schema["type"].as_str() else {
            return false;
        };
        if let Some(allowed) = schema.get("enum")
            && !allowed.as_array().is_some_and(|a| a.contains(value))
        {
            return false;
        }
        match kind {
            "string" => value.is_string(),
            "integer" => value.is_u64(),
            "array" => value
                .as_array()
                .is_some_and(|items| items.iter().all(|i| conforms(&schema["items"], i))),
            "object" => {
                let (Some(fields), Some(props)) =
                    (value.as_object(), schema["properties"].as_object())
                else {
                    return false;
                };
                let required = schema["required"].as_array().unwrap();
                required
                    .iter()
                    .all(|k| fields.contains_key(k.as_str().unwrap()))
                    && schema["additionalProperties"] == json!(false)
                    && fields
                        .iter()
                        .all(|(k, v)| props.get(k).is_some_and(|s| conforms(s, v)))
            }
            _ => false,
        }
    }

    #[test]
    fn the_schema_and_the_type_agree_on_a_sample() {
        let samples = [
            (PLAN, serde_json::to_value(plan()).unwrap()),
            (WORKER, serde_json::to_value(worker()).unwrap()),
            (
                REVIEW,
                serde_json::to_value(review(Verdict::ChangesRequested)).unwrap(),
            ),
            (DECISION, serde_json::to_value(decision()).unwrap()),
            (PUBLISH, serde_json::to_value(publish()).unwrap()),
            (TASK_PICK, serde_json::to_value(task_pick()).unwrap()),
        ];
        for (name, sample) in samples {
            let schema = schema(name).unwrap();
            assert!(conforms(&schema, &sample), "{name}");
            // Every field the type writes is in the schema, and every one the schema
            // lists is required, so the two lists are the same.
            let mut written: Vec<&String> = sample.as_object().unwrap().keys().collect();
            let mut listed: Vec<String> = schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap().to_owned())
                .collect();
            written.sort();
            listed.sort();
            assert_eq!(written, listed.iter().collect::<Vec<_>>(), "{name}");
            // A sample that breaks the schema is caught by the checker itself.
            let mut extra = sample.clone();
            extra["unexpected"] = json!(1);
            assert!(!conforms(&schema, &extra), "{name}");
            // And the type refuses what the schema refuses.
            assert!(validate(name, &extra.to_string()).is_err(), "{name}");
        }
        assert!(schema("ManagerAnalysis.v1").is_none());
        assert!(schema(TEST).is_none());
    }

    #[test]
    fn a_valid_report_is_read_and_stored_compactly() {
        let text = serde_json::to_string_pretty(&review(Verdict::Approved)).unwrap();
        let report = validate(REVIEW, &text).unwrap();
        assert_eq!(report.verdict(), Some(Verdict::Approved));
        assert!(!report.to_json().contains('\n'));
        assert_eq!(validate(REVIEW, &report.to_json()), Ok(report));
        let worker = validate(WORKER, &serde_json::to_string(&worker()).unwrap()).unwrap();
        assert_eq!(worker.verdict(), None);
    }

    #[test]
    fn a_decision_is_read_and_its_count_is_bounded() {
        let text = serde_json::to_string(&decision()).unwrap();
        let report = validate(DECISION, &text).unwrap();
        assert_eq!(report, Report::Decision(decision()));
        assert_eq!(report.verdict(), None);
        assert_eq!(validate(DECISION, &report.to_json()), Ok(report));
        let mut edge = decision();
        edge.count = MAX_DECISION_COUNT;
        assert!(validate(DECISION, &serde_json::to_string(&edge).unwrap()).is_ok());
        edge.count = MAX_DECISION_COUNT + 1;
        assert_eq!(
            validate(DECISION, &serde_json::to_string(&edge).unwrap()),
            Err("invalid_report")
        );
        // The reason is short: 512 characters fit, 513 do not, counted as characters.
        let mut long = decision();
        long.reason = "é".repeat(MAX_DECISION_REASON);
        assert!(validate(DECISION, &serde_json::to_string(&long).unwrap()).is_ok());
        long.reason.push('x');
        assert_eq!(
            validate(DECISION, &serde_json::to_string(&long).unwrap()),
            Err("invalid_report")
        );
        let schema = schema(DECISION).unwrap();
        let said = schema["properties"]["reason"]["description"]
            .as_str()
            .unwrap();
        assert!(said.contains("512"), "{said}");
        // A count that is negative, fractional or not a number does not parse.
        for bad in [json!(-1), json!(1.5), json!("2"), json!(null)] {
            let mut value = serde_json::to_value(decision()).unwrap();
            value["count"] = bad;
            assert!(validate(DECISION, &value.to_string()).is_err());
        }
        // Strings are redacted, the count and the version are not.
        let Report::Decision(redacted) = validate(DECISION, &text)
            .unwrap()
            .redacted(&|s: &str| s.to_uppercase())
        else {
            panic!("a decision");
        };
        assert_eq!((redacted.choice.as_str(), redacted.count), ("SPLIT", 3));
        assert_eq!(redacted.version, DECISION);
    }

    #[test]
    fn a_code_fence_around_the_report_is_accepted() {
        let text = serde_json::to_string(&worker()).unwrap();
        for wrapped in [
            format!("```json\n{text}\n```"),
            format!("```\n{text}\n```\n"),
            format!("  {text}  "),
        ] {
            assert!(validate(WORKER, &wrapped).is_ok(), "{wrapped}");
        }
    }

    #[test]
    fn what_does_not_fit_is_rejected_with_one_code() {
        let good = serde_json::to_value(worker()).unwrap();
        let mut unknown = good.clone();
        unknown["extra"] = json!("x");
        let mut version = good.clone();
        version["version"] = json!("WorkerReport.v2");
        let mut wrong_name = good.clone();
        wrong_name["version"] = json!(PLAN);
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove("notes");
        let mut bad_type = good.clone();
        bad_type["changed_paths"] = json!("a.txt");
        for bad in [unknown, version, wrong_name, missing, bad_type] {
            assert_eq!(validate(WORKER, &bad.to_string()), Err("invalid_report"));
        }
        for text in ["", "not json", "[]", "null", "{\"a\":1}", "```json\n```"] {
            assert_eq!(validate(WORKER, text), Err("invalid_report"), "{text}");
        }
        // The right report for another name is refused as well.
        let text = serde_json::to_string(&worker()).unwrap();
        assert_eq!(validate(PLAN, &text), Err("invalid_report"));
        assert_eq!(validate("ManagerAnalysis.v1", &text), Err("invalid_report"));
    }

    #[test]
    fn a_verdict_is_one_of_two_words() {
        let mut bad = serde_json::to_value(review(Verdict::Approved)).unwrap();
        for word in ["maybe", "Approved", "approve", ""] {
            bad["verdict"] = json!(word);
            assert!(validate(REVIEW, &bad.to_string()).is_err(), "{word}");
        }
        bad["verdict"] = json!("changes_requested");
        assert_eq!(
            validate(REVIEW, &bad.to_string()).unwrap().verdict(),
            Some(Verdict::ChangesRequested)
        );
    }

    #[test]
    fn a_report_over_the_limit_is_rejected() {
        let mut big = worker();
        big.notes = "x".repeat(MAX_REPORT_BYTES);
        let text = serde_json::to_string(&big).unwrap();
        assert!(text.len() > MAX_REPORT_BYTES);
        assert_eq!(validate(WORKER, &text), Err("invalid_report"));
        big.notes = "x".repeat(MAX_REPORT_BYTES - 200);
        assert!(validate(WORKER, &serde_json::to_string(&big).unwrap()).is_ok());
    }

    #[test]
    fn free_text_is_cut_on_a_character_boundary() {
        let text = "é".repeat(MAX_REPORT_BYTES);
        let kept = free_text(&text);
        assert!(kept.len() <= MAX_REPORT_BYTES);
        assert!(kept.chars().all(|c| c == 'é'));
        assert_eq!(free_text("short"), "short");
    }

    #[test]
    fn a_test_report_passes_only_when_every_command_ran_and_passed() {
        let ok = CommandResult {
            command: "cargo test".into(),
            exit_code: Some(0),
            passed: true,
            output: String::new(),
        };
        let bad = CommandResult {
            exit_code: Some(1),
            passed: false,
            ..ok.clone()
        };
        assert!(TestReport::new(vec![ok.clone()], 0).passed);
        assert!(!TestReport::new(vec![ok.clone(), bad], 1).passed);
        assert!(!TestReport::new(vec![ok], 1).passed);
        let report = TestReport::new(vec![], 0);
        let text = serde_json::to_string(&report).unwrap();
        assert_eq!(serde_json::from_str::<TestReport>(&text).unwrap(), report);
        assert_eq!(report.version, TEST);
    }

    #[test]
    fn a_test_report_is_the_runners_alone_and_no_agent_can_return_it() {
        let report = TestReport::new(
            vec![CommandResult {
                command: "cargo test".into(),
                exit_code: Some(1),
                passed: false,
                output: "boom".into(),
            }],
            2,
        );
        let text = serde_json::to_string(&report).unwrap();
        // What the runner stores is read back whole, with its own version.
        let stored: TestReport = serde_json::from_str(&text).unwrap();
        assert_eq!((stored.version.as_str(), stored.not_run), (TEST, 2));
        assert_eq!(stored, report);
        // An agent is neither handed its schema nor accepted with that report.
        assert!(!known(TEST));
        assert!(schema(TEST).is_none());
        assert_eq!(
            asking_schema(TEST)["properties"]["report"]["anyOf"][0],
            string()
        );
        assert_eq!(validate(TEST, &text), Err("invalid_report"));
        let envelope = format!(r#"{{"question": null, "report": {text}}}"#);
        assert_eq!(read_asking(TEST, &envelope), Err("invalid_report"));
        // Nor can it pass the report off as one of the agent reports.
        for name in [PLAN, WORKER, REVIEW, DECISION, TASK_PICK] {
            assert_eq!(validate(name, &text), Err("invalid_report"), "{name}");
        }
    }

    #[test]
    fn the_asking_schema_wraps_the_report_and_requires_both_fields() {
        for name in [PLAN, WORKER, REVIEW, DECISION, TASK_PICK, "free"] {
            let schema = asking_schema(name);
            assert_eq!(schema["required"], json!(["question", "report"]), "{name}");
            assert_eq!(schema["additionalProperties"], json!(false), "{name}");
            let inner = &schema["properties"]["report"]["anyOf"];
            assert_eq!(inner[1], json!({"type": "null"}), "{name}");
            assert_eq!(inner[0], self::schema(name).unwrap_or(string()), "{name}");
        }
    }

    #[test]
    fn an_asking_agent_ends_with_a_question_or_a_report_never_both() {
        let report = serde_json::to_string(&worker()).unwrap();
        let wrap = |q: &str, r: &str| format!(r#"{{"question": {q}, "report": {r}}}"#);
        assert_eq!(
            read_asking(WORKER, &wrap(r#""  Which one?  ""#, "null")),
            Ok(Asked::Question("Which one?".into()))
        );
        let Ok(Asked::Report(text)) = read_asking(WORKER, &wrap("null", &report)) else {
            panic!("a report");
        };
        assert!(validate(WORKER, &text).is_ok());
        // An empty question counts as none, the way a model fills a field it has nothing for.
        assert!(matches!(
            read_asking(WORKER, &wrap(r#""""#, &report)),
            Ok(Asked::Report(_))
        ));
        assert_eq!(
            read_asking("free", &wrap("null", r#""done""#)),
            Ok(Asked::Report("done".into()))
        );
        for bad in [
            wrap("null", "null"),
            wrap(r#""Which?""#, &report),
            wrap("null", r#""text""#),
            r#"{"question": "Which?", "report": null, "extra": 1}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert_eq!(read_asking(WORKER, &bad), Err("invalid_report"), "{bad}");
        }
        assert_eq!(
            read_asking("free", &wrap("null", &report)),
            Err("invalid_report")
        );
        // A field that is missing is as good as one that is null.
        assert_eq!(
            read_asking(WORKER, r#"{"question": "Which?"}"#),
            Ok(Asked::Question("Which?".into()))
        );
    }

    #[test]
    fn a_single_asking_object_can_be_surrounded_by_prose_and_a_fence() {
        let question = r#"Use "{a}" or "[b]" with ```?"#;
        let object = json!({"question": question, "report": null});
        for text in [
            format!("One question: {object} Please advise."),
            format!("  ```\n{object}\n```\n"),
            format!("One question:\r\n```JSON\r\n\r\n{object}\r\n```\r\nPlease advise."),
        ] {
            assert_eq!(
                read_asking(WORKER, &text),
                Ok(Asked::Question(question.into()))
            );
        }
        let object = json!({"report": worker()});
        let Ok(Asked::Report(text)) = read_asking(WORKER, &format!("Done.\n{object}")) else {
            panic!("a report");
        };
        assert!(validate(WORKER, &text).is_ok());
    }

    #[test]
    fn asking_objects_with_extra_json_or_invalid_wrappers_are_rejected() {
        let object = r#"{"question":"Which?","report":null}"#;
        for bad in [
            format!("{object}\n{object}"),
            format!("{object}\n{{}}"),
            format!("null\n{object}"),
            format!("[{object}]"),
            format!("{{\"wrapper\":{object}}}"),
            format!("{{{object}}}"),
            format!("```json\n{object}"),
            format!("{object}\n```"),
            format!("```json\nProse inside the fence\n{object}\n```"),
            format!("```json\n{object}\n```\n```\n```"),
            format!("{}{object}", "x".repeat(MAX_REPORT_BYTES)),
        ] {
            assert_eq!(read_asking(WORKER, &bad), Err("invalid_report"));
        }
    }

    #[test]
    fn asking_envelopes_and_reports_must_have_unique_recognized_fields() {
        for bad in [
            r#"{"question":null,"question":"Which?"}"#,
            r#"{"report":null,"report":{"version":"WorkerReport.v1","summary":"Done","changed_paths":[],"notes":""}}"#,
            r#"{"report":{"version":"WorkerReport.v1","summary":"First","summary":"Done","changed_paths":[],"notes":""}}"#,
            r#"{"report":{"version":"WorkerReport.v1","summary":"Done","changed_paths":[],"notes":"","extra":true}}"#,
            r#"{"report":["WorkerReport.v1","Done",[],""]}"#,
        ] {
            assert_eq!(read_asking(WORKER, bad), Err("invalid_report"), "{bad}");
        }
    }

    #[test]
    fn a_long_question_is_cut() {
        let text = format!(r#"{{"question": "{}", "report": null}}"#, "é".repeat(5000));
        let Ok(Asked::Question(q)) = read_asking(WORKER, &text) else {
            panic!("a question");
        };
        assert_eq!(q.chars().count(), MAX_QUESTION);
    }

    #[test]
    fn a_task_pick_report_is_validated_bounded_and_redacted() {
        let pick = task_pick();
        let text = serde_json::to_string(&pick).unwrap();
        let report = validate(TASK_PICK, &text).unwrap();
        assert_eq!(report, Report::TaskPick(pick.clone()));
        assert_eq!(report.verdict(), None);
        assert_eq!(validate(TASK_PICK, &report.to_json()), Ok(report.clone()));

        // Empty task_id is valid (means no task ready).
        let empty = TaskPickReport {
            version: TASK_PICK.into(),
            task_id: String::new(),
            reason: "All blocked".into(),
        };
        assert_eq!(
            validate(TASK_PICK, &serde_json::to_string(&empty).unwrap()),
            Ok(Report::TaskPick(empty))
        );

        // Reason is bounded to MAX_TASK_PICK_REASON characters.
        let mut long = pick.clone();
        long.reason = "é".repeat(MAX_TASK_PICK_REASON);
        assert!(validate(TASK_PICK, &serde_json::to_string(&long).unwrap()).is_ok());
        long.reason.push('x');
        assert_eq!(
            validate(TASK_PICK, &serde_json::to_string(&long).unwrap()),
            Err("invalid_report")
        );

        // Unknown fields and wrong version are rejected.
        let mut extra = serde_json::to_value(&pick).unwrap();
        extra["extra"] = json!(true);
        assert_eq!(
            validate(TASK_PICK, &extra.to_string()),
            Err("invalid_report")
        );

        let mut wrong_ver = pick.clone();
        wrong_ver.version = DECISION.into();
        assert_eq!(
            validate(TASK_PICK, &serde_json::to_string(&wrong_ver).unwrap()),
            Err("invalid_report")
        );

        // Redaction applies to task_id and reason, preserving version.
        let Report::TaskPick(redacted) = report.redacted(&|s| s.to_uppercase()) else {
            panic!("task pick");
        };
        assert_eq!(redacted.version, TASK_PICK);
        assert_eq!(redacted.task_id, "T-0123456789ABCDEF");
        assert_eq!(redacted.reason, "HIGHEST IMPACT BUG");
    }
}
