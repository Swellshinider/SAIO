//! The adapters without a process: what each client can enforce, the command
//! line, the prompt, and how an event stream is read.

use std::fs;

use super::*;
use crate::model::{AgentInput, NetworkMode, SecretsMode};
use crate::project::tests::Scratch;
use crate::store::tests::{agent_input, memory};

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

// ---- What each client can enforce -----------------------------------------------------

#[test]
fn the_providers_of_the_catalog_are_the_clients() {
    for id in ["claude-code", "codex"] {
        let client = Client::for_provider(id).unwrap();
        assert_eq!(crate::providers::command(id), Some(client.program()));
    }
    assert_eq!(Client::for_provider("anthropic"), None);
    assert_eq!(Client::for_provider("openai"), None);
}

#[test]
fn claude_code_reads_with_deny_rules_for_the_policys_paths() {
    let c = controls(Client::ClaudeCode, &profile(|_| {}), &ToolPolicy::default()).unwrap();
    assert_eq!(
        (c.read, c.write, c.shell, c.web),
        (true, false, false, false)
    );
    assert!(c.allow.is_empty());
    // `/etc/**` in the policy is absolute, which the client writes with two slashes.
    for rule in ["Read(//etc/**)", "Read(~/.ssh/**)", "Read(**/.env)"] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
    // Nothing can edit, so there are no edit rules and no shell rules.
    assert!(
        !c.deny
            .iter()
            .any(|r| r.starts_with("Edit(") || r.starts_with("Bash("))
    );
}

#[test]
fn claude_code_writes_without_a_shell_and_the_edit_rules_follow() {
    let writer = profile(|i| i.permissions.filesystem.write = true);
    let c = controls(Client::ClaudeCode, &writer, &ToolPolicy::default()).unwrap();
    assert!(c.write && !c.shell);
    assert!(c.deny.contains(&"Edit(//etc/**)".to_owned()));
    // Edit and write tools cannot delete a file, so `delete` off holds without a shell.
    assert!(!writer.permissions.filesystem.delete);
}

#[test]
fn claude_code_gets_a_shell_only_when_the_profile_may_do_everything_it_can() {
    let c = controls(Client::ClaudeCode, &shell_profile(), &open()).unwrap();
    assert_eq!((c.read, c.write, c.shell, c.web), (true, true, true, true));
    assert_eq!(c.allow, ["Bash", "WebFetch", "WebSearch"]);
    assert!(c.deny.is_empty() || c.deny.iter().all(|r| r.starts_with("Bash(")));

    // The policy's denied commands become shell rules, the command alone and with arguments.
    let denying = policy(|p| {
        *p = open();
        p.denied_commands = vec!["rm -rf /".into(), "sudo *".into()];
    });
    let c = controls(Client::ClaudeCode, &shell_profile(), &denying).unwrap();
    for rule in [
        "Bash(rm -rf /)",
        "Bash(rm -rf / *)",
        "Bash(sudo *)",
        "Bash(sudo)",
        "Bash(git push)",
        "Bash(git push *)",
    ] {
        assert!(c.deny.contains(&rule.to_owned()), "{rule}: {:?}", c.deny);
    }
}

#[test]
fn claude_code_refuses_what_its_shell_would_break() {
    let claude = Client::ClaudeCode;
    let shell = |edit: &dyn Fn(&mut AgentInput)| {
        profile(|i| {
            let p = &mut i.permissions;
            p.shell_execute = true;
            p.filesystem.write = true;
            p.filesystem.delete = true;
            p.network = NetworkMode::Unrestricted;
            edit(i);
        })
    };
    let cases: Vec<(AgentProfile, ToolPolicy, Refusal)> = vec![
        (
            shell(&|i| i.permissions.filesystem.write = false),
            open(),
            "shell_writes",
        ),
        (
            shell(&|i| i.permissions.filesystem.delete = false),
            open(),
            "shell_writes",
        ),
        (
            shell(&|i| i.permissions.filesystem.read = false),
            open(),
            "shell_reads",
        ),
        (
            shell(&|i| i.permissions.network = NetworkMode::Disabled),
            open(),
            "shell_network",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.network_mode = NetworkMode::Disabled),
            "shell_network",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.denied_paths = vec!["~/.ssh/**".into()]),
            "shell_paths",
        ),
        (
            shell(&|_| {}),
            policy(|p| *p = open()).tap(|p| p.denied_commands = vec!["x(y)".into()]),
            "denied_command",
        ),
        (
            profile(|i| {
                i.permissions.filesystem.read = false;
            }),
            ToolPolicy::default(),
            "no_tools",
        ),
    ];
    for (profile, policy, why) in cases {
        assert_eq!(refused(claude, &profile, &policy), why);
    }
}

/// Lets a test change a value in a chain.
trait Tap: Sized {
    fn tap(mut self, edit: impl FnOnce(&mut Self)) -> Self {
        edit(&mut self);
        self
    }
}

impl Tap for ToolPolicy {}

#[test]
fn what_no_client_can_express_is_refused_for_both() {
    let table: Vec<(AgentProfile, ToolPolicy, Refusal)> = vec![
        (
            profile(|i| i.permissions.secrets = SecretsMode::Selected),
            open(),
            "secrets",
        ),
        (
            profile(|i| i.permissions.secrets = SecretsMode::RuntimeInjected),
            open(),
            "secrets",
        ),
        (
            profile(|i| i.permissions.git.push = true),
            open(),
            "git_push",
        ),
        (
            profile(|i| i.permissions.filesystem.allowed_paths = vec!["src/**".into()]),
            open(),
            "allowed_paths",
        ),
        (
            profile(|i| i.permissions.filesystem.allowed_paths = vec!["**".into(), "docs".into()]),
            open(),
            "allowed_paths",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Allowlist),
            open(),
            "network_hosts",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Restricted),
            open(),
            "network_hosts",
        ),
        (
            profile(|i| i.permissions.network = NetworkMode::Unrestricted),
            open().tap(|p| p.network_mode = NetworkMode::Allowlist),
            "network_hosts",
        ),
    ];
    for client in [Client::ClaudeCode, Client::Codex] {
        for (profile, policy, why) in &table {
            assert_eq!(refused(client, profile, policy), *why, "{client:?}");
        }
    }
    // The whole worktree, spelled the usual ways, is the one path list that works.
    for paths in [vec!["**"], vec!["./**", " **/* "], vec![""], vec![]] {
        let paths: Vec<String> = paths.into_iter().map(String::from).collect();
        let p = profile(|i| i.permissions.filesystem.allowed_paths = paths);
        assert!(controls(Client::ClaudeCode, &p, &open()).is_ok());
    }
    // A network that is off in either place is off.
    let net = profile(|i| i.permissions.network = NetworkMode::Disabled);
    let c = controls(Client::ClaudeCode, &net, &open()).unwrap();
    assert!(!c.web);
}

#[test]
fn codex_reads_everything_and_the_sandbox_is_all_it_has() {
    let codex = Client::Codex;
    // Its sandbox does not hide files, and it has no path or command rules.
    assert_eq!(
        refused(codex, &profile(|_| {}), &ToolPolicy::default()),
        "denied_paths"
    );
    let paths_only = policy(|p| p.denied_commands.clear());
    assert_eq!(
        refused(codex, &profile(|_| {}), &paths_only),
        "denied_paths"
    );
    assert!(controls(codex, &profile(|_| {}), &open()).is_ok());
    // Denied commands matter only to a profile that has the shell.
    let commands = open().tap(|p| p.denied_commands = vec!["sudo *".into()]);
    assert!(controls(codex, &profile(|_| {}), &commands).is_ok());
    let shell = profile(|i| i.permissions.shell_execute = true);
    assert_eq!(refused(codex, &shell, &commands), "denied_commands");
    assert!(controls(codex, &shell, &open()).is_ok());
    // It cannot be kept from reading, or from deleting while it may write.
    let blind = profile(|i| i.permissions.filesystem.read = false);
    assert_eq!(refused(codex, &blind, &open()), "no_read");
    let no_delete = profile(|i| i.permissions.filesystem.write = true);
    assert_eq!(refused(codex, &no_delete, &open()), "delete_denied");
    let both = profile(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
    });
    assert!(controls(codex, &both, &open()).is_ok());
    // Delete without write changes nothing: the sandbox is read-only then.
    let only_delete = profile(|i| i.permissions.filesystem.delete = true);
    assert!(controls(codex, &only_delete, &open()).is_ok());
}

#[test]
fn a_profile_that_cannot_run_is_refused_with_the_code_that_says_why() {
    let claude = Client::ClaudeCode;
    let policy = ToolPolicy::default();
    assert_eq!(runnable(claude, &profile(|_| {}), &policy), Ok(()));
    let secret = profile(|i| i.permissions.secrets = SecretsMode::Selected);
    assert_eq!(
        runnable(claude, &secret, &policy),
        Err("permission_not_enforceable")
    );
    let model = profile(|i| i.model_policy.model = "opus&calc".into());
    assert_eq!(runnable(claude, &model, &policy), Err("node_not_runnable"));
}

#[test]
fn a_reviewer_has_to_answer_with_a_review_report() {
    let mut reviewer = profile(|_| {});
    reviewer.role = "reviewer".into();
    assert!(needs_review_report(&reviewer));
    reviewer.output_schema = "ReviewReport.v1".into();
    assert!(!needs_review_report(&reviewer));
    reviewer.role = "review_synthesizer".into();
    reviewer.output_schema = "WorkerReport.v1".into();
    assert!(needs_review_report(&reviewer));
    assert!(!needs_review_report(&profile(|_| {})));
}

#[test]
fn model_names_are_plain() {
    for good in [
        "sonnet",
        "opus",
        "claude-sonnet-5-5",
        "gpt-5.1-codex",
        "o3:high",
        "default",
    ] {
        assert!(safe_model(good), "{good}");
    }
    for bad in [
        "",
        "a b",
        "a&b",
        "a\"b",
        "%X%",
        "a^b",
        "a\nb",
        "a/b",
        "a;b",
        "é",
        &"m".repeat(65),
    ] {
        assert!(!safe_model(bad), "{bad:?}");
    }
}

// ---- Command line -------------------------------------------------------------------------

fn paths() -> Paths<'static> {
    Paths {
        settings: "../../../runs/r/a-0-1.claude.json",
        schema: "../../../runs/r/a-0-1.schema.json",
    }
}

fn args(client: Client, profile: &AgentProfile, policy: &ToolPolicy, inline: bool) -> Plan {
    let c = controls(client, profile, policy).unwrap();
    plan(client, &c, profile, Some(2.5), &paths(), inline).unwrap()
}

fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

#[test]
fn claude_code_is_started_read_only_with_its_own_controls() {
    let reviewer = profile(|i| i.output_schema = "ReviewReport.v1".into());
    let p = args(Client::ClaudeCode, &reviewer, &ToolPolicy::default(), true);
    let a = &p.args;
    assert_eq!(a[0], "-p");
    assert_eq!(value(a, "--output-format"), Some("stream-json"));
    assert!(a.contains(&"--verbose".to_owned()));
    assert_eq!(value(a, "--model"), Some("sonnet"));
    assert_eq!(value(a, "--permission-mode"), Some("dontAsk"));
    assert_eq!(value(a, "--permission-prompts"), Some("none"));
    assert_eq!(value(a, "--tools"), Some("Read,Grep,Glob"));
    assert_eq!(value(a, "--setting-sources"), Some("user"));
    assert_eq!(value(a, "--max-budget-usd"), Some("2.5000"));
    for flag in [
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
    ] {
        assert!(a.contains(&flag.to_owned()), "{flag}");
    }
    assert_eq!(value(a, "--settings"), Some(paths().settings));
    // The schema the client is given is the one of the report.
    let schema: serde_json::Value =
        serde_json::from_str(value(a, "--json-schema").unwrap()).unwrap();
    assert_eq!(schema, report::schema("ReviewReport.v1").unwrap());
    // The rules are in the file SAIO writes, not in the arguments.
    let settings: serde_json::Value = serde_json::from_str(p.settings.as_ref().unwrap()).unwrap();
    assert!(settings["permissions"]["deny"].as_array().unwrap().len() >= 3);
    assert!(!a.iter().any(|x| x.contains("Read(") || x.contains("Bash")));
    // No file for a schema the client takes inline.
    assert!(p.schema.is_none());
}

#[test]
fn claude_code_flags_follow_the_permissions() {
    let writer = profile(|i| i.permissions.filesystem.write = true);
    let a = args(Client::ClaudeCode, &writer, &ToolPolicy::default(), false).args;
    assert_eq!(value(&a, "--permission-mode"), Some("acceptEdits"));
    assert_eq!(value(&a, "--tools"), Some("Read,Grep,Glob,Edit,Write"));
    // Free-form profile, and a shim: no schema argument.
    assert!(!a.contains(&"--json-schema".to_owned()));
    let shell = args(Client::ClaudeCode, &shell_profile(), &open(), true);
    assert_eq!(
        value(&shell.args, "--tools"),
        Some("Read,Grep,Glob,Edit,Write,Bash,WebFetch,WebSearch")
    );
    let settings: serde_json::Value =
        serde_json::from_str(shell.settings.as_ref().unwrap()).unwrap();
    assert_eq!(settings["permissions"]["allow"][0], "Bash");
    // A known report on a shim: no inline schema either.
    let known = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let plain = args(Client::ClaudeCode, &known, &ToolPolicy::default(), false).args;
    assert!(!plain.contains(&"--json-schema".to_owned()));
    // No budget, no flag.
    let c = controls(Client::ClaudeCode, &known, &ToolPolicy::default()).unwrap();
    let none = plan(Client::ClaudeCode, &c, &known, None, &paths(), false)
        .unwrap()
        .args;
    assert!(!none.contains(&"--max-budget-usd".to_owned()));
    // A tiny budget is still a budget.
    let tiny = plan(Client::ClaudeCode, &c, &known, Some(0.0), &paths(), false)
        .unwrap()
        .args;
    assert_eq!(value(&tiny, "--max-budget-usd"), Some("0.0001"));
}

#[test]
fn codex_is_started_with_a_sandbox_and_no_prompts() {
    let reader = codex(|_| {});
    let p = args(Client::Codex, &reader, &open(), true);
    let a = &p.args;
    assert_eq!(a[0], "exec");
    assert_eq!(
        a.last().unwrap(),
        "-",
        "the prompt is read from standard input"
    );
    for flag in [
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--ignore-rules",
        "--skip-git-repo-check",
    ] {
        assert!(a.contains(&flag.to_owned()), "{flag}");
    }
    assert_eq!(value(a, "--sandbox"), Some("read-only"));
    assert!(a.contains(&"approval_policy=never".to_owned()));
    assert!(a.contains(&"web_search=live".to_owned()));
    // No shell tool without `shell_execute`, no model flag for the default model.
    assert_eq!(a.iter().filter(|x| *x == "--disable").count(), 2);
    assert!(!a.contains(&"-m".to_owned()));
    assert!(!a.iter().any(|x| x.contains("workspace_write")));
    // A free-form profile has no schema file.
    assert!(!a.contains(&"--output-schema".to_owned()) && p.schema.is_none());

    let writer = codex(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
        i.permissions.shell_execute = true;
        i.model_policy.model = "gpt-5.1".into();
        i.output_schema = "WorkerReport.v1".into();
    });
    let p = args(Client::Codex, &writer, &open(), true);
    let a = &p.args;
    assert_eq!(value(a, "--sandbox"), Some("workspace-write"));
    assert_eq!(value(a, "-m"), Some("gpt-5.1"));
    assert!(!a.contains(&"--disable".to_owned()));
    // The network is on because it is on in the profile and in the policy.
    assert!(a.contains(&"sandbox_workspace_write.network_access=true".to_owned()));
    assert!(a.contains(&"web_search=live".to_owned()));
    for setting in [
        "sandbox_workspace_write.exclude_slash_tmp=true",
        "sandbox_workspace_write.exclude_tmpdir_env_var=true",
    ] {
        assert!(a.contains(&setting.to_owned()), "{setting}");
    }
    assert_eq!(value(a, "--output-schema"), Some(paths().schema));
    let schema: serde_json::Value = serde_json::from_str(p.schema.as_ref().unwrap()).unwrap();
    assert_eq!(schema, report::schema("WorkerReport.v1").unwrap());

    let off = codex(|i| {
        i.permissions.filesystem.write = true;
        i.permissions.filesystem.delete = true;
    });
    let a = args(
        Client::Codex,
        &off,
        &open().tap(|p| p.network_mode = NetworkMode::Disabled),
        true,
    )
    .args;
    assert!(a.contains(&"sandbox_workspace_write.network_access=false".to_owned()));
    assert!(a.contains(&"web_search=disabled".to_owned()));
}

fn codex(edit: impl FnOnce(&mut AgentInput)) -> AgentProfile {
    profile(|i| {
        i.model_policy.provider = "codex".into();
        i.model_policy.model = "default".into();
        i.permissions.network = NetworkMode::Unrestricted;
        edit(i);
    })
}

#[test]
fn nothing_in_the_arguments_is_more_than_plain_text_for_a_shim() {
    // Every combination of tools, for both clients, with the schema left out as for a shim.
    for client in [Client::ClaudeCode, Client::Codex] {
        let first = if client == Client::ClaudeCode { 1 } else { 0 };
        for bits in first..16u32 {
            let c = Controls {
                read: bits & 1 != 0,
                write: bits & 2 != 0,
                shell: bits & 4 != 0,
                web: bits & 8 != 0,
                allow: vec!["Bash".into()],
                deny: vec!["Bash(sudo *)".into()],
            };
            for schema in [
                "",
                "ManagerAnalysis.v1",
                "WorkerReport.v1",
                "PlanReport.v1",
                "ReviewReport.v1",
            ] {
                let p = profile(|i| i.output_schema = schema.into());
                let plan = plan(client, &c, &p, Some(12.3456), &paths(), false).unwrap();
                for arg in &plan.args {
                    assert!(shim_safe(arg), "{client:?} {bits} {schema}: {arg:?}");
                }
            }
        }
    }
}

#[test]
fn a_model_name_that_is_not_plain_is_refused_whatever_the_client_is() {
    for model in ["a&b", "a\"b", "%PATH%", "a^b", "a\nb", "x y", ""] {
        let mut p = profile(|_| {});
        p.model_policy.model = model.into();
        for client in [Client::ClaudeCode, Client::Codex] {
            let c = Controls {
                read: true,
                write: false,
                shell: false,
                web: false,
                allow: vec![],
                deny: vec![],
            };
            for inline in [true, false] {
                let result = plan(client, &c, &p, None, &paths(), inline);
                assert_eq!(result.unwrap_err(), "client_unsafe", "{model:?}");
            }
        }
    }
}

// ---- Prompt ---------------------------------------------------------------------------------

fn task() -> Task {
    Task {
        id: "t".into(),
        title: "Add a login page".into(),
        description: "Users need to sign in.".into(),
        acceptance_criteria: vec!["It renders".into(), "It validates".into()],
        priority: crate::model::Priority::Medium,
        status: crate::model::TaskStatus::Open,
        labels: vec![],
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[test]
fn the_prompt_has_the_task_the_instructions_the_reports_and_the_schema() {
    let p = profile(|i| {
        i.instructions.custom = Some("Prefer small commits.".into());
        i.output_schema = "WorkerReport.v1".into();
    });
    let upstream = vec![(
        "plan".to_owned(),
        vec!["{\"summary\":\"PLAN-CANARY\"}".to_owned()],
    )];
    let text = prompt(&task(), &p, &upstream);
    for expected in [
        "Add a login page",
        "Users need to sign in.",
        "- It renders",
        "- It validates",
        "Prefer small commits.",
        "Role: worker",
        "## plan",
        "PLAN-CANARY",
        "WorkerReport.v1",
        "changed_paths",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
    // A profile without a known report is asked for a summary.
    let free = prompt(&task(), &profile(|_| {}), &[]);
    assert!(free.contains("short summary") && !free.contains("JSON schema"));
    assert!(!free.contains("Reports of earlier steps"));
}

#[test]
fn the_prompt_is_bounded() {
    let mut big = task();
    big.description = "d".repeat(10 * 1024 * 1024);
    let report = "r".repeat(60 * 1024);
    let upstream: Vec<(String, Vec<String>)> = (0..20)
        .map(|i| (format!("n{i}"), vec![report.clone()]))
        .collect();
    let text = prompt(&big, &profile(|_| {}), &upstream);
    assert!(text.len() <= MAX_PROMPT, "{}", text.len());
    assert!(text.contains("more earlier reports were left out"));
}

// ---- Output --------------------------------------------------------------------------------

fn lines(chunks: &[&[u8]]) -> Vec<(String, bool)> {
    let mut seen = Vec::new();
    let mut lines = Lines::default();
    for chunk in chunks {
        lines.feed(chunk, &mut |bytes, cut| {
            seen.push((String::from_utf8_lossy(bytes).into_owned(), cut));
        });
    }
    lines.finish(&mut |bytes, cut| seen.push((String::from_utf8_lossy(bytes).into_owned(), cut)));
    seen
}

#[test]
fn lines_are_cut_where_the_stream_breaks_them() {
    let seen = lines(&[b"one\ntw", b"o\r\n\nthree", b"\nfour"]);
    let text: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(text, ["one", "two", "three", "four"]);
    assert!(seen.iter().all(|(_, cut)| !cut));
    assert!(lines(&[b""]).is_empty());
    assert_eq!(lines(&[b"\xff\xfe\n"])[0].0, "\u{fffd}\u{fffd}");
}

#[test]
fn a_line_past_the_limit_is_cut_and_the_next_one_is_fine() {
    let long = vec![b'x'; MAX_LINE + 5000];
    let seen = lines(&[&long[..MAX_LINE / 2], &long[MAX_LINE / 2..], b"\nafter\n"]);
    assert_eq!(seen.len(), 2);
    assert!(seen[0].1 && seen[0].0.len() == MAX_LINE);
    assert_eq!(seen[1], ("after".to_owned(), false));
}

fn run(client: Client, text: &str, profile: &AgentProfile) -> Result<AgentResult, Failure> {
    let mut events = Events::default();
    for line in text.lines() {
        events.line(client, line);
    }
    events.result(End::Exit(Some(0)), profile, &Redactor::new([]))
}

#[test]
fn claude_code_events_give_the_cost_the_tokens_and_the_report() {
    let log = [
        r#"{"type":"system","subtype":"init","tools":["Read"]}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"Read"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#,
        "this is not an event",
        r#"{"broken":"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.5,"usage":{"input_tokens":100,"output_tokens":20,"cache_creation_input_tokens":3,"cache_read_input_tokens":99999}}"#,
    ]
    .join("\n");
    let result = run(Client::ClaudeCode, &log, &profile(|_| {})).unwrap();
    assert_eq!((result.cost_usd, result.tokens), (Some(0.5), Some(123)));
    assert_eq!(result.report.as_deref(), Some("done"));
    // A cost that is not a sane number is not a cost.
    for bad in ["-1", "-0.5"] {
        let log = format!(
            r#"{{"type":"result","subtype":"success","is_error":false,"result":"x","total_cost_usd":{bad}}}"#
        );
        let result = run(Client::ClaudeCode, &log, &profile(|_| {})).unwrap();
        assert_eq!(result.cost_usd, None, "{bad}");
    }
    // A client that does not say what it spent is counted by runs and time only.
    let log = r#"{"type":"result","subtype":"success","is_error":false,"result":"x"}"#;
    let result = run(Client::ClaudeCode, log, &profile(|_| {})).unwrap();
    assert_eq!((result.cost_usd, result.tokens), (None, None));
}

#[test]
fn claude_code_errors_are_errors_whatever_the_subtype_says() {
    for log in [
        r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}"#,
        r#"{"type":"result","subtype":"error_during_execution","is_error":false}"#,
        r#"{"type":"assistant","message":{"content":[]}}"#,
    ] {
        assert_eq!(
            run(Client::ClaudeCode, log, &profile(|_| {})).unwrap_err(),
            "client_failed"
        );
    }
}

#[test]
fn codex_events_give_the_last_message_and_add_the_turns_up() {
    let log = [
        r#"{"type":"thread.started","thread_id":"t"}"#,
        r#"{"type":"turn.started"}"#,
        r#"{"type":"item.completed","item":{"type":"command_execution","command":"ls"}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"first"}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"last"}}"#,
        r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":20}}"#,
    ]
    .join("\n");
    let result = run(Client::Codex, &log, &profile(|_| {})).unwrap();
    assert_eq!(result.report.as_deref(), Some("last"));
    assert_eq!((result.tokens, result.cost_usd), (Some(120), None));
    let failed = r#"{"type":"turn.failed","error":{"message":"x"}}"#;
    assert_eq!(
        run(Client::Codex, failed, &profile(|_| {})).unwrap_err(),
        "client_failed"
    );
}

#[test]
fn the_limits_count_turns_and_tool_calls() {
    let mut events = Events::default();
    let call =
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use"},{"type":"tool_use"}]}}"#;
    events.line(Client::ClaudeCode, call);
    assert!(!events.over_limit(5, 2));
    events.line(Client::ClaudeCode, call);
    assert!(events.over_limit(5, 2), "four tool calls");
    assert!(events.over_limit(1, 100), "two turns");
    let mut events = Events::default();
    let shell = r#"{"type":"item.completed","item":{"type":"command_execution"}}"#;
    for _ in 0..3 {
        events.line(Client::Codex, shell);
    }
    assert!(events.over_limit(10, 2));
}

#[test]
fn how_a_run_ended_decides_what_it_is() {
    let events = Events::default();
    let p = profile(|_| {});
    let redactor = Redactor::new([]);
    assert_eq!(
        events.result(End::Timeout, &p, &redactor).unwrap_err(),
        "timeout"
    );
    assert_eq!(
        events
            .result(End::Stopped("cancelled"), &p, &redactor)
            .unwrap_err(),
        "cancelled"
    );
    assert_eq!(
        events
            .result(End::Stopped("limit_exceeded"), &p, &redactor)
            .unwrap_err(),
        "limit_exceeded"
    );
    assert_eq!(
        events.result(End::NotStarted, &p, &redactor).unwrap_err(),
        "client_failed"
    );
    assert_eq!(
        events
            .result(End::Exit(Some(1)), &p, &redactor)
            .unwrap_err(),
        "client_failed"
    );
    assert_eq!(
        events.result(End::Exit(None), &p, &redactor).unwrap_err(),
        "client_failed"
    );
}

#[test]
fn the_log_stops_at_its_limit_and_the_stream_is_read_to_its_end() {
    let dir = Scratch::new("log-cap");
    let path = dir.0.join("log.jsonl");
    let file = fs::File::create(&path).unwrap();
    let over = Arc::new(AtomicBool::new(false));
    let mut stream = Stream::new(
        Client::ClaudeCode,
        Arc::new(Redactor::new([])),
        Some(file),
        (100, 1),
        over.clone(),
    );
    stream.log_max = 300;
    let tool = r#"{"type":"assistant","message":{"content":[{"type":"tool_use"}]}}"#;
    for _ in 0..50 {
        stream.feed(format!("{tool}\n").as_bytes());
    }
    stream.feed(br#"{"type":"result","subtype":"success","is_error":false,"result":"end"}"#);
    let events = stream.close();
    // The events after the log was full were still read.
    assert!(events.done && events.text.as_deref() == Some("end"));
    assert!(over.load(Ordering::SeqCst));
    let log = fs::read_to_string(&path).unwrap();
    assert!(log.len() < 600, "{}", log.len());
    assert!(log.trim_end().ends_with(r#"{"saio":"log_full"}"#), "{log}");
    // After it was closed, a late write goes nowhere.
    stream.feed(b"more\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), log);
}
