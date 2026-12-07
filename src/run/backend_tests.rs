//! The real backend, against a fake client: a tiny program, compiled once, that
//! is put on a temporary PATH under the client's name. It reads standard input,
//! prints what a scenario says, and exits, so the real process path (stdin,
//! streamed output, redaction on disk, timeout and stop with a child tree) runs
//! on every platform. Nothing here needs a provider, an account or a network.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::*;
use crate::model::*;
use crate::project::tests::Scratch;
use crate::run::{Command as RunCommand, Runner, prepare};
use crate::store::Store;
use crate::store::tests::{agent_input, memory};

/// What the fake client does, line by line, for each call (sections are
/// separated by `---`): `stdin`, `argv`, `env` and `cwd` write what it saw to
/// files next to it, `say` and `raw` print, `err` writes to standard error,
/// `hex` writes bytes, `flood <lines> <width>` prints a lot, `write <file> <text>`
/// creates a file in its working directory, `child` starts a process that
/// outlives it, `sleep <ms>`, `hang` and `exit <code>`. For the interactive
/// sessions, `readline` reads one line of input and adds it to `lines-<call>.txt`,
/// and `say` puts the id of the last line read (its `request_id`, or its JSON-RPC
/// `id` as written) where it has `{id}`.
const FAKE: &str = r#"
use std::io::{Read, Write};
use std::process::Stdio;

fn main() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().to_path_buf();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("__sleep") {
        for _ in 0..1200 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        return;
    }
    let calls = dir.join("calls.txt");
    let n: usize = std::fs::read_to_string(&calls)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    std::fs::write(&calls, (n + 1).to_string()).unwrap();
    let scenario = std::fs::read_to_string(dir.join("scenario.txt")).unwrap_or_default();
    let sections: Vec<&str> = scenario.split("\n---\n").collect();
    let section = sections[n.min(sections.len() - 1)];
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut last_id = String::new();
    for line in section.lines() {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "stdin" => {
                let mut text = Vec::new();
                let _ = std::io::stdin().read_to_end(&mut text);
                std::fs::write(dir.join(format!("stdin-{n}.txt")), text).unwrap();
            }
            "argv" => std::fs::write(dir.join(format!("argv-{n}.txt")), args[1..].join("\n")).unwrap(),
            "env" => {
                let names: Vec<String> = std::env::vars_os()
                    .map(|(k, _)| k.to_string_lossy().into_owned())
                    .collect();
                std::fs::write(dir.join(format!("env-{n}.txt")), names.join("\n")).unwrap();
            }
            "cwd" => {
                let cwd = std::env::current_dir().unwrap();
                std::fs::write(dir.join(format!("cwd-{n}.txt")), cwd.to_string_lossy().as_bytes()).unwrap();
            }
            "init" => {
                // What Claude Code says first: its mode from the settings file it was
                // pointed at, its tools from `--tools`, and its MCP servers.
                let after = |flag: &str| {
                    let at = args.iter().position(|a| a == flag)?;
                    args.get(at + 1).cloned()
                };
                let mut tools: Vec<String> = after("--tools")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::to_owned)
                    .collect();
                let mut mode = "default".to_owned();
                if let Some(file) = after("--settings") {
                    // A file that was just written can be held for a moment by a scanner.
                    let mut text = String::new();
                    for _ in 0..100 {
                        match std::fs::read_to_string(&file) {
                            Ok(read) => {
                                text = read;
                                break;
                            }
                            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
                        }
                    }
                    if let Some(at) = text.find("\"defaultMode\":\"") {
                        let tail = &text[at + 15..];
                        mode = tail[..tail.find('"').unwrap()].to_owned();
                    }
                }
                let mut mcp = "[]";
                for option in rest.split_whitespace() {
                    if let Some(extra) = option.strip_prefix("tool=") {
                        tools.push(extra.to_owned());
                    } else if let Some(forced) = option.strip_prefix("mode=") {
                        mode = forced.to_owned();
                    } else if option == "mcp" {
                        mcp = "[{\"name\":\"x\"}]";
                    }
                }
                let tools: Vec<String> = tools.iter().map(|t| format!("\"{t}\"")).collect();
                let session = after("--session-id").or_else(|| after("--resume"));
                let session = session.map(|id| format!(",\"session_id\":\"{id}\"")).unwrap_or_default();
                writeln!(
                    out,
                    "{{\"type\":\"system\",\"subtype\":\"init\",\"tools\":[{}],\"permissionMode\":\"{mode}\",\"mcp_servers\":{mcp}{session}}}",
                    tools.join(",")
                )
                .unwrap();
                out.flush().unwrap();
            }
            "transcript" => {
                let cwd = std::env::current_dir().unwrap().to_string_lossy().replace('\\', "\\\\");
                let (path, line) = if rest == "claude" {
                    let i = args.iter().position(|a| a == "--session-id").unwrap();
                    let id = &args[i + 1];
                    let path = std::path::PathBuf::from(std::env::var_os("CLAUDE_CONFIG_DIR").unwrap())
                        .join("projects/worktree").join(format!("{id}.jsonl"));
                    (path, format!("{{\"type\":\"user\",\"sessionId\":\"{id}\",\"cwd\":\"{cwd}\"}}"))
                } else {
                    let path = std::path::PathBuf::from(std::env::var_os("CODEX_HOME").unwrap())
                        .join("sessions/2026/11/30").join(format!("rollout-2026-11-30T02-03-04-{rest}.jsonl"));
                    (path, format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{rest}\",\"cwd\":\"{cwd}\"}}}}"))
                };
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, format!("{line}\n")).unwrap();
            }
            "readline" => {
                let mut read = String::new();
                let _ = std::io::stdin().read_line(&mut read);
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join(format!("lines-{n}.txt")))
                    .unwrap();
                log.write_all(read.as_bytes()).unwrap();
                last_id = if let Some(at) = read.find("\"request_id\":\"") {
                    let tail = &read[at + 14..];
                    tail[..tail.find('"').unwrap_or(0)].to_owned()
                } else if let Some(at) = read.find("\"id\":") {
                    let tail = &read[at + 5..];
                    tail[..tail.find([',', '}']).unwrap_or(0)].to_owned()
                } else {
                    String::new()
                };
            }
            "say" => {
                writeln!(out, "{}", rest.replace("{id}", &last_id)).unwrap();
                out.flush().unwrap();
            }
            "raw" => {
                write!(out, "{rest}").unwrap();
                out.flush().unwrap();
            }
            "err" => eprintln!("{rest}"),
            "hex" => {
                let bytes: Vec<u8> = rest
                    .split_whitespace()
                    .map(|h| u8::from_str_radix(h, 16).unwrap())
                    .collect();
                out.write_all(&bytes).unwrap();
                out.flush().unwrap();
            }
            "flood" => {
                let mut it = rest.split_whitespace();
                let lines: usize = it.next().unwrap().parse().unwrap();
                let width: usize = it.next().unwrap().parse().unwrap();
                let text = "x".repeat(width);
                for _ in 0..lines {
                    writeln!(out, "{text}").unwrap();
                }
                out.flush().unwrap();
            }
            "write" => {
                let (file, text) = rest.split_once(' ').unwrap_or((rest, ""));
                std::fs::write(file, text).unwrap();
            }
            "holder" => {
                // A process that outlives it and keeps its output open.
                let child = std::process::Command::new(&exe)
                    .arg("__sleep")
                    .stdin(Stdio::null())
                    .spawn()
                    .unwrap();
                std::fs::write(dir.join("holder.pid"), child.id().to_string()).unwrap();
            }
            "child" => {
                let child = std::process::Command::new(&exe)
                    .arg("__sleep")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                std::fs::write(dir.join("child.pid"), child.id().to_string()).unwrap();
            }
            "sleep" => std::thread::sleep(std::time::Duration::from_millis(rest.trim().parse().unwrap())),
            "hang" => loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
            },
            "exit" => std::process::exit(rest.trim().parse().unwrap_or(0)),
            _ => {}
        }
    }
}
"#;

/// The fake client, compiled once and kept in a folder named for its source, so every test
/// process (and every later run) shares it. The folder is beside the test binary, in the
/// build's own `target` folder, and not in a temporary folder that other accounts can write
/// to and plant a program in.
fn fake_exe() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        FAKE.hash(&mut hasher);
        let beside = std::env::current_exe().expect("the test binary has a path");
        let dir = beside
            .parent()
            .expect("and a folder")
            .join(format!("saio-fake-client-{:x}", hasher.finish()));
        let name = if cfg!(windows) { "fake.exe" } else { "fake" };
        let exe = dir.join(name);
        if exe.is_file() {
            return exe;
        }
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join(format!("fake-{}.rs", std::process::id()));
        let partial = dir.join(format!("partial-{}-{name}", std::process::id()));
        fs::write(&source, FAKE).unwrap();
        // `cargo test` sets CARGO, and rustc is beside it.
        let cargo = std::env::var_os("CARGO").map(PathBuf::from);
        let rustc = cargo.map_or_else(|| "rustc".into(), |c| c.with_file_name("rustc"));
        let built = Command::new(rustc)
            .args(["--edition", "2021", "-C", "opt-level=0", "-o"])
            .arg(&partial)
            .arg(&source)
            .output()
            .expect("rustc runs");
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        // Another test process may have won the race, which is fine.
        let _ = fs::rename(&partial, &exe);
        let _ = fs::remove_file(&source);
        let _ = fs::remove_file(&partial);
        assert!(exe.is_file());
        exe
    })
}

/// Puts the fake client at `to`, as a hard link when it can. A file that was just
/// written and is run at once can fail to start on Linux (`text file busy`) when
/// another test forks in between, and a link writes nothing.
fn put_fake(to: &Path) {
    // A scanner can hold a new file for a moment, so this tries again for a while.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let linked = fs::hard_link(fake_exe(), to);
        if linked.is_ok() && to.is_file() {
            return;
        }
        let copied = fs::copy(fake_exe(), to);
        if copied.is_ok() && to.is_file() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no fake client at {to:?}: link {linked:?}, copy {copied:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A project, a PATH folder holding the fake client, and the backend over them.
struct Fx {
    root: Scratch,
    bin: Scratch,
    work: PathBuf,
    backend: RealBackend,
}

impl Fx {
    /// `program` is the name the fake answers to, `scenario` what it does.
    fn new(program: &str, scenario: &str) -> Self {
        let (root, bin) = (Scratch::new("agent-root"), Scratch::new("agent-bin"));
        let name = if cfg!(windows) {
            format!("{program}.exe")
        } else {
            program.to_owned()
        };
        put_fake(&bin.0.join(name));
        fs::write(bin.0.join("scenario.txt"), scenario).unwrap();
        let work = root.0.join(".saio/worktrees/run-1/a-0");
        fs::create_dir_all(&work).unwrap();
        let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
        Self {
            root,
            bin,
            work,
            backend,
        }
    }

    fn claude(scenario: &str) -> Self {
        // Claude Code starts with an init event, which the backend checks.
        Self::new("claude", &format!("init\n{scenario}"))
    }

    fn job(&self, profile: AgentProfile) -> AgentJob {
        AgentJob {
            run_id: "run-1".into(),
            node_id: "a".into(),
            instance: 0,
            round: 1,
            profile,
            policy: ToolPolicy::default(),
            prompt: "PROMPT-CANARY-123 do the thing".into(),
            budget_left_usd: Some(2.5),
            workdir: self.work.clone(),
            timeout_seconds: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            asking: false,
            session: None,
            recovery_checkpoint: None,
        }
    }

    fn saw(&self, name: &str) -> String {
        fs::read_to_string(self.bin.0.join(name)).unwrap_or_default()
    }

    fn log(&self) -> String {
        let path = self.root.0.join(".saio/runs/run-1/a-0-1.jsonl");
        fs::read_to_string(path).unwrap_or_default()
    }
}

fn profile(role: &str, edit: impl FnOnce(&mut crate::model::AgentInput)) -> AgentProfile {
    let mut input = agent_input("Tester", role);
    edit(&mut input);
    memory().create_agent(input).unwrap()
}

/// A Claude Code profile that only reads, with the free-form schema.
fn reader() -> AgentProfile {
    profile("worker", |_| {})
}

fn with_schema(schema: &str) -> AgentProfile {
    profile("worker", |i| i.output_schema = schema.into())
}

fn codex_profile(edit: impl FnOnce(&mut crate::model::AgentInput)) -> AgentProfile {
    profile("worker", |i| {
        i.model_policy.provider = "codex".into();
        i.model_policy.model = "default".into();
        edit(i)
    })
}

/// A policy with nothing to deny, which Codex needs because it can express none of it.
fn open_policy() -> ToolPolicy {
    ToolPolicy {
        denied_paths: vec![],
        denied_commands: vec![],
        ..ToolPolicy::default()
    }
}

fn worker_report(summary: &str) -> String {
    json!({"version": "WorkerReport.v1", "summary": summary, "changed_paths": ["a.txt"], "notes": ""})
        .to_string()
}

fn review_report(verdict: &str) -> String {
    let findings = if verdict == "approved" {
        json!([])
    } else {
        json!([{"path": "a.txt", "message": "FINDING-CANARY-1"}])
    };
    json!({"version": "ReviewReport.v1", "verdict": verdict, "findings": findings}).to_string()
}

/// A Claude Code `result` event.
fn claude_result(text: &str) -> String {
    let event = json!({
        "type": "result", "subtype": "success", "is_error": false, "result": text,
        "total_cost_usd": 0.25,
        "usage": {"input_tokens": 10, "output_tokens": 5,
                  "cache_creation_input_tokens": 1, "cache_read_input_tokens": 1000},
    });
    format!("say {event}")
}

fn codex_result(text: &str) -> String {
    let message =
        json!({"type": "item.completed", "item": {"type": "agent_message", "text": text}});
    let done = json!({"type": "turn.completed",
        "usage": {"input_tokens": 100, "cached_input_tokens": 50, "output_tokens": 20}});
    format!("say {message}\nsay {done}")
}

#[test]
fn questions_use_the_envelope_without_persisting_an_unowned_session() {
    let question = r#"{"question":"Which?","report":null}"#;
    let fx = Fx::claude(&format!("argv\n{}", claude_result(question)));
    let mut job = fx.job(reader());
    job.asking = true;
    job.session = Some("old-session".into());
    let asked = fx.backend.run_agent(&job).unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which?"));
    assert!(asked.session.is_none());
    let args = fx.saw("argv-0.txt");
    assert!(args.lines().any(|arg| arg == "--no-session-persistence"));
    assert!(
        !args
            .lines()
            .any(|arg| arg == "--resume" || arg == "old-session")
    );

    let thread = r#"say {"type":"thread.started","thread_id":"unowned-1"}"#;
    let fx = Fx::new(
        "codex",
        &format!("argv\n{thread}\n{}", codex_result(question)),
    );
    let mut job = fx.job(codex_profile(|_| {}));
    job.policy = open_policy();
    job.asking = true;
    let asked = fx.backend.run_agent(&job).unwrap();
    assert_eq!(asked.question.as_deref(), Some("Which?"));
    assert!(asked.session.is_none());
    let args = fx.saw("argv-0.txt");
    assert!(args.lines().any(|arg| arg == "--ephemeral"));
    assert!(!args.lines().any(|arg| arg == "resume"));
}

#[test]
fn codex_retries_an_owned_native_session_and_refuses_an_ambiguous_one() {
    const ID: &str = "019e0a1c-7b3d-7f10-8a55-0123456789ab";
    let home = Scratch::new("recovery-codex");
    let start = json!({"type": "thread.started", "thread_id": ID});
    let mut fx = Fx::new(
        "codex",
        &format!(
            "argv\ntranscript {ID}\nsay {start}\nsay {{\"type\":\"turn.failed\"}}\nexit 1\n---\nargv\nsay {start}\n{}",
            codex_result("continued")
        ),
    );
    fx.backend.recovery_home = Some(home.0.clone());
    let mut job = fx.job(codex_profile(|_| {}));
    job.policy = open_policy();
    job.recovery_checkpoint = Some("verified-git-pointer".into());
    let failed = fx.backend.run_agent(&job).unwrap_err();
    assert_eq!(failed.code, "session_interrupted");
    assert_eq!(failed.session.as_deref(), Some(ID));
    assert!(!fx.saw("argv-0.txt").lines().any(|arg| arg == "--ephemeral"));
    assert!(fx.backend.session_available(&job, ID));
    let checkpoint = job
        .recovery_checkpoint
        .replace("different-git-pointer".into());
    assert!(!fx.backend.session_available(&job, ID));
    job.recovery_checkpoint = checkpoint;

    job.round += 1;
    job.session = failed.session.map(String::from);
    assert_eq!(
        fx.backend.run_agent(&job).unwrap().report.as_deref(),
        Some("continued")
    );
    let args = fx.saw("argv-1.txt");
    assert!(args.starts_with("exec\nresume\n"));
    assert!(args.ends_with(&format!("\n{ID}\n-")));
    assert!(args.lines().any(|arg| arg == "sandbox_mode=read-only"));

    let name = format!("rollout-2026-11-30T02-03-04-{ID}.jsonl");
    let archive = home.0.join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    fs::copy(
        home.0.join("sessions/2026/11/30").join(&name),
        archive.join(&name),
    )
    .unwrap();
    job.round += 1;
    assert_eq!(
        fx.backend.run_agent(&job).unwrap_err().code,
        "session_unavailable"
    );
    assert_eq!(fx.saw("calls.txt"), "2");
}

#[test]
fn claude_preassigns_an_owned_session_and_rechecks_permissions_on_resume() {
    let home = Scratch::new("recovery-claude");
    let mut fx = Fx::new(
        "claude",
        "argv\ninit\ntranscript claude\nexit 1\n---\nargv\ninit tool=UnexpectedTool\nexit 1",
    );
    fx.backend.recovery_home = Some(home.0.clone());
    let mut job = fx.job(reader());
    job.recovery_checkpoint = Some("verified-git-pointer".into());
    let failed = fx.backend.run_agent(&job).unwrap_err();
    assert_eq!(failed.code, "session_interrupted");
    let id = failed.session.unwrap();
    let args = fx.saw("argv-0.txt");
    assert!(args.contains(&format!("--session-id\n{id}")));
    assert!(!args.contains("--no-session-persistence"));

    job.round += 1;
    job.session = Some(id.to_string());
    assert_eq!(
        fx.backend.run_agent(&job).unwrap_err().code,
        "session_unavailable"
    );
    let args = fx.saw("argv-1.txt");
    assert!(args.contains(&format!("--resume\n{id}")));
    assert!(!args.contains("--session-id"));
}

fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(180);
    while !done() {
        assert!(Instant::now() < deadline, "never held: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pid_alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else if Path::new("/proc").exists() {
        // A zombie is gone for our purposes: it only waits for its parent to reap it.
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => !stat
                .rsplit(')')
                .next()
                .unwrap_or("")
                .trim_start()
                .starts_with('Z'),
            Err(_) => false,
        }
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    }
}

// ---- Running a client -------------------------------------------------------------------

#[test]
fn a_client_runs_in_the_worktree_and_the_prompt_is_on_stdin_only() {
    let report = worker_report("Did it");
    let fx = Fx::claude(&format!(
        "stdin\nargv\ncwd\nsay {{\"type\":\"system\",\"subtype\":\"notice\"}}\n{}\nexit 0",
        claude_result(&report)
    ));
    let mut profile = with_schema("WorkerReport.v1");
    profile.model_policy.model = "sonnet".into();
    let result = fx.backend.run_agent(&fx.job(profile)).unwrap();

    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    assert!(!argv.contains("PROMPT-CANARY"), "{argv}");
    assert!(!argv.contains("do the thing"), "{argv}");
    assert!(argv.lines().any(|a| a == "stream-json"));
    assert_eq!(
        normal(Path::new(fx.saw("cwd-0.txt").trim())),
        normal(&fx.work)
    );
    // Cost and tokens are what the client reported. Cache reads are not counted.
    assert_eq!(result.cost_usd, Some(0.25));
    assert_eq!(result.tokens, Some(16));
    assert_eq!(result.verdict, None);
    let stored = result.report.unwrap();
    assert!(stored.contains("Did it") && !stored.contains('\n'));
    // The log has what the client printed, one JSON value per line.
    let log = fx.log();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(
        log.lines()
            .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok())
    );
    // And the files the client was told to read are SAIO's, next to the log.
    let settings =
        fs::read_to_string(fx.root.0.join(".saio/runs/run-1/a-0-1.claude.json")).unwrap();
    assert!(settings.contains("\"permissions\""));
}

#[test]
fn a_review_report_sets_the_verdict() {
    let fx = Fx::claude(&format!(
        "{}\nexit 0",
        claude_result(&review_report("changes_requested"))
    ));
    let profile = profile("reviewer", |i| i.output_schema = "ReviewReport.v1".into());
    let result = fx.backend.run_agent(&fx.job(profile)).unwrap();
    assert_eq!(result.verdict, Some(Verdict::ChangesRequested));
}

#[test]
fn structured_output_from_the_client_is_the_report() {
    let event = json!({"type": "result", "subtype": "success", "is_error": false,
        "result": "", "structured_output": serde_json::from_str::<serde_json::Value>(&worker_report("S")).unwrap(),
        "total_cost_usd": 0.1, "usage": {"input_tokens": 1, "output_tokens": 1}});
    let fx = Fx::claude(&format!("say {event}\nexit 0"));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("\"summary\":\"S\""));
}

#[test]
fn a_free_form_profile_keeps_the_final_message_as_text() {
    let fx = Fx::claude(&format!(
        "{}\nexit 0",
        claude_result("All done. Nothing to report.")
    ));
    let result = fx.backend.run_agent(&fx.job(reader())).unwrap();
    assert_eq!(
        result.report.as_deref(),
        Some("All done. Nothing to report.")
    );
    assert_eq!(result.verdict, None);
}

#[test]
fn a_report_that_does_not_fit_fails_the_node_with_invalid_report() {
    let wrong_version = worker_report("x").replace("WorkerReport.v1", "WorkerReport.v2");
    let extra = worker_report("x").replace('}', ",\"extra\":1}");
    for text in [
        "not json at all",
        wrong_version.as_str(),
        extra.as_str(),
        "{}",
    ] {
        let fx = Fx::claude(&format!("{}\nexit 0", claude_result(text)));
        let result = fx
            .backend
            .run_agent(&fx.job(with_schema("WorkerReport.v1")));
        assert_eq!(result.unwrap_err(), "invalid_report", "{text}");
    }
    // No final message at all is the same.
    let fx =
        Fx::claude("say {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\nexit 0");
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")));
    assert_eq!(result.unwrap_err(), "invalid_report");
    // A reviewer that is not asked for a review report cannot gate the run.
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("approved")));
    let result = fx.backend.run_agent(&fx.job(profile("reviewer", |_| {})));
    assert_eq!(result.unwrap_err(), "invalid_report");
    assert_eq!(fx.saw("calls.txt"), "", "the client was not even started");
}

#[test]
fn a_client_that_fails_is_client_failed() {
    for scenario in [
        "exit 3".to_owned(),
        // `is_error` with the subtype `success`, as an expired sign-in answers.
        "say {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"Not logged in\"}\nexit 1".to_owned(),
        // Exit 0 without ever saying it finished.
        "say {\"type\":\"system\"}\nexit 0".to_owned(),
        format!("{}\nexit 2", claude_result("fine")),
    ] {
        let fx = Fx::claude(&scenario);
        let result = fx.backend.run_agent(&fx.job(reader()));
        assert_eq!(result.unwrap_err(), "client_failed", "{scenario}");
    }
}

#[test]
fn the_client_budget_cap_is_its_own_failure() {
    let fx = Fx::claude(
        "say {\"type\":\"result\",\"subtype\":\"error_max_budget_usd\",\"is_error\":true}\nexit 1",
    );
    let result = fx.backend.run_agent(&fx.job(reader()));
    assert_eq!(result.unwrap_err(), "budget_exceeded");
}

#[test]
fn codex_is_started_with_its_own_flags_and_read() {
    let report = worker_report("Codex did it");
    let fx = Fx::new(
        "codex",
        &format!("stdin\nargv\n{}\nexit 0", codex_result(&report)),
    );
    let mut job = fx.job(codex_profile(|i| {
        i.output_schema = "WorkerReport.v1".into()
    }));
    job.policy = open_policy();
    let result = fx.backend.run_agent(&job).unwrap();
    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    assert!(argv.lines().next() == Some("exec"));
    assert!(argv.lines().any(|a| a == "--output-schema"));
    assert!(!argv.contains("PROMPT-CANARY"));
    // Input and output tokens. Cached input is part of the input.
    assert_eq!((result.tokens, result.cost_usd), (Some(120), None));
    assert!(result.report.unwrap().contains("Codex did it"));
    let schema = fs::read_to_string(fx.root.0.join(".saio/runs/run-1/a-0-1.schema.json")).unwrap();
    assert!(schema.contains("WorkerReport.v1"));
    // A retry of the connection is not a failure. A failed turn is.
    let fx = Fx::new(
        "codex",
        "say {\"type\":\"error\",\"message\":\"Reconnecting... 1/5\"}\nsay {\"type\":\"turn.failed\",\"error\":{\"message\":\"x\"}}\nexit 1",
    );
    let mut job = fx.job(codex_profile(|_| {}));
    job.policy = open_policy();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "client_failed");
}

#[test]
fn what_the_client_cannot_enforce_is_not_started_at_all() {
    let fx = Fx::claude("stdin\nexit 0");
    let secrets = profile("worker", |i| i.permissions.secrets = SecretsMode::Selected);
    assert_eq!(
        fx.backend.run_agent(&fx.job(secrets)).unwrap_err(),
        "permission_not_enforceable"
    );
    // Codex cannot express the default policy's denied paths.
    let fx = Fx::new("codex", "stdin\nexit 0");
    let result = fx.backend.run_agent(&fx.job(codex_profile(|_| {})));
    assert_eq!(result.unwrap_err(), "permission_not_enforceable");
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn the_environment_is_the_allowlist_and_nothing_else() {
    let fx = Fx::claude(&format!("env\n{}\nexit 0", claude_result("ok")));
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    let names: Vec<String> = fx.saw("env-0.txt").lines().map(str::to_owned).collect();
    assert!(!names.is_empty());
    let allowed: Vec<String> = INHERIT
        .iter()
        .chain(INHERIT_CLAUDE)
        .chain(INHERIT_CLIENT)
        .chain(&["PATH", "NoDefaultCurrentDirectoryInExePath", "NO_COLOR"])
        .map(|n| n.to_ascii_lowercase())
        .collect();
    for name in &names {
        assert!(
            allowed.contains(&name.to_ascii_lowercase()),
            "{name} is not on the allowlist"
        );
    }
    for banned in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "NODE_OPTIONS",
        "SSH_AUTH_SOCK",
    ] {
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case(banned)),
            "{banned}"
        );
    }
    assert!(
        !names
            .iter()
            .any(|n| n.to_ascii_uppercase().starts_with("GIT_"))
    );
}

#[test]
fn the_environment_builder_drops_what_is_not_listed() {
    let parent = [
        ("HOME", "/home/me"),
        ("GH_TOKEN", "ghp_canary"),
        ("GITHUB_TOKEN", "canary"),
        ("ANTHROPIC_API_KEY", "sk-ant-canary"),
        ("OPENAI_API_KEY", "sk-canary"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_SSH_COMMAND", "evil"),
        ("NODE_OPTIONS", "--require evil.js"),
        ("LD_PRELOAD", "evil.so"),
        ("SAIO_CANARY_SECRET", "canary"),
        ("CLAUDE_CONFIG_DIR", "/home/me/.claude"),
        ("CODEX_HOME", "/home/me/.codex"),
        ("HTTPS_PROXY", "http://user:proxy-password@proxy:3128"),
    ];
    let lookup = |name: &str| {
        parent
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| OsString::from(v))
    };
    let names = |env: Vec<(OsString, OsString)>| -> Vec<String> {
        env.into_iter()
            .map(|(n, _)| n.to_string_lossy().into_owned())
            .collect()
    };
    let claude = names(child_env(
        &lookup,
        Some("/usr/bin".into()),
        Some(Client::ClaudeCode),
    ));
    assert!(claude.contains(&"CLAUDE_CONFIG_DIR".to_owned()));
    assert!(!claude.contains(&"CODEX_HOME".to_owned()));
    let codex = names(child_env(&lookup, None, Some(Client::Codex)));
    assert!(codex.contains(&"CODEX_HOME".to_owned()));
    assert!(!codex.contains(&"CLAUDE_CONFIG_DIR".to_owned()));
    assert!(
        !codex.contains(&"PATH".to_owned()),
        "no PATH when there is none"
    );
    let plain = names(child_env(&lookup, None, None));
    for kept in [
        "HOME",
        "HTTPS_PROXY",
        "NO_COLOR",
        "NoDefaultCurrentDirectoryInExePath",
    ] {
        assert!(plain.contains(&kept.to_owned()), "{kept}");
    }
    for dropped in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "GIT_CONFIG_COUNT",
        "GIT_SSH_COMMAND",
        "NODE_OPTIONS",
        "LD_PRELOAD",
        "SAIO_CANARY_SECRET",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
    ] {
        assert!(!plain.contains(&dropped.to_owned()), "{dropped}");
    }
    // A proxy address with a password is a value the log must never hold.
    let env = child_env(&lookup, None, None);
    assert_eq!(
        secret_values(&env),
        vec!["http://user:proxy-password@proxy:3128".to_owned()]
    );
}

#[test]
fn nothing_secret_looking_reaches_the_log_or_the_stored_report() {
    let secret_report = json!({"version": "WorkerReport.v1", "changed_paths": [],
        "summary": "key sk-ant-api03-CanaryCanaryCanary1234 and password=hunter2hunter2",
        "notes": "Authorization: Bearer canarycanarycanary"})
    .to_string();
    let fx = Fx::claude(&format!(
        "say {{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"token=abcdef1234567890 and ghp_abcdefghijklmnopqrstuvwxyz0123456789\"}}]}}}}\n\
         say {{\"api_key\":\"sk-ant-api03-CanaryCanaryCanary1234\"}}\n\
         say plain text with Authorization: Bearer canarycanarycanary in it\n\
         err stderr says password: hunter2hunter2\n\
         {}\nexit 0",
        claude_result(&secret_report)
    ));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    let log = fx.log();
    for canary in [
        "CanaryCanaryCanary1234",
        "hunter2hunter2",
        "canarycanarycanary",
        "abcdef1234567890",
        "abcdefghijklmnopqrstuvwxyz0123456789",
    ] {
        assert!(!log.contains(canary), "{canary} is in the log: {log}");
        assert!(
            !result.report.as_ref().unwrap().contains(canary),
            "{canary}"
        );
    }
    assert!(log.contains("[redacted]"));
    // Still one JSON value per line, with the lines that are not JSON wrapped.
    assert!(
        log.lines()
            .all(|l| serde_json::from_str::<serde_json::Value>(l).is_ok()),
        "{log}"
    );
    assert!(log.contains("\"saio\":\"text\""));
    // And the cost is still read, because events are read before they are redacted.
    assert_eq!(result.cost_usd, Some(0.25));
}

#[test]
fn partial_lines_invalid_utf8_and_huge_lines_are_survived() {
    let report = worker_report("end");
    let result_event = claude_result(&report).replacen("say ", "", 1);
    // The result is the last line and has no line break; before it, bytes that are
    // not UTF-8 and one line of three million characters.
    let fx = Fx::claude(&format!(
        "hex ff fe 41 0a\nflood 1 3000000\nflood 3 100\nraw {result_event}"
    ));
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("end"));
    let log = fx.log();
    assert!(log.len() < 100_000, "{} bytes", log.len());
    assert!(log.contains("\"cut\":true"));
    assert!(log.contains('\u{fffd}'));
}

#[test]
fn a_client_that_never_reads_its_input_is_not_waited_on() {
    // A prompt far larger than a pipe, and a client that exits at once.
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let mut job = fx.job(reader());
    job.prompt = "p".repeat(4 * 1024 * 1024);
    assert!(fx.backend.run_agent(&job).is_ok());
}

#[test]
fn a_client_that_hangs_is_stopped_at_the_timeout() {
    let fx = Fx::claude("hang");
    let mut job = fx.job(reader());
    job.timeout_seconds = 1;
    let started = Instant::now();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "timeout");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_stop_ends_the_client_and_everything_it_started() {
    let fx = Fx::claude("child\nsay {\"type\":\"system\"}\nhang");
    let job = fx.job(reader());
    let cancel = job.cancel.clone();
    let backend = Arc::new(fx.backend);
    let runner = {
        let backend = backend.clone();
        std::thread::spawn(move || backend.run_agent(&job))
    };
    let pid_file = fx.bin.0.join("child.pid");
    eventually("the client started its child", || {
        assert!(!runner.is_finished(), "the client ended early");
        fs::read_to_string(&pid_file).is_ok_and(|t| t.trim().parse::<u32>().is_ok())
    });
    let pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid_alive(pid));
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(runner.join().unwrap().unwrap_err(), "cancelled");
    eventually("the child is gone", || !pid_alive(pid));
}

#[test]
fn a_stop_that_came_first_starts_nothing() {
    let fx = Fx::claude("stdin\nexit 0");
    let job = fx.job(reader());
    job.cancel.store(true, Ordering::SeqCst);
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "cancelled");
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn the_profile_limits_stop_a_client_that_goes_on_calling_tools() {
    let tool = |n: u32| {
        format!(
            r#"say {{"type":"assistant","message":{{"id":"m{n}","usage":{{"input_tokens":5,"output_tokens":1}},"content":[{{"type":"tool_use","id":"t{n}","name":"Read"}}]}}}}"#
        )
    };
    let script = format!("{}\n{}\n{}\n{}\nhang", tool(1), tool(2), tool(3), tool(4));
    let fx = Fx::claude(&script);
    let mut profile = reader();
    profile.limits.max_tool_calls = 2;
    let started = Instant::now();
    let failure = fx.backend.run_agent(&fx.job(profile)).unwrap_err();
    assert_eq!(failure, "limit_exceeded");
    // What the messages used before it was stopped is not lost, and no cost was reported.
    assert!(failure.tokens.unwrap() >= 18, "{failure:?}");
    assert_eq!(failure.cost_usd, None);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_successful_exit_cannot_hide_a_tool_call_over_the_limit() {
    let result = claude_result("done");
    let tool = r#"say {"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Read"}]}}"#;
    let fx = Fx::claude(&format!("{tool}\n{result}"));
    let mut job = fx.job(reader());
    job.profile.limits.max_tool_calls = 0;
    let failure = fx.backend.run_agent(&job).unwrap_err();
    assert_eq!(failure, "limit_exceeded");
    assert_eq!(failure.usage.tool_calls, 1);
}

#[test]
fn a_client_planted_in_the_project_is_never_used() {
    let fx = Fx::claude("stdin\nexit 0");
    // The PATH names a folder inside the project, and a relative one.
    let inside = fx.root.0.join("tools");
    fs::create_dir_all(&inside).unwrap();
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&inside.join(name));
    let path = std::env::join_paths([inside, PathBuf::from("tools")]).unwrap();
    let backend = RealBackend::new(&fx.root.0).with_path(path);
    assert_eq!(
        backend.run_agent(&fx.job(reader())).unwrap_err(),
        "client_missing"
    );
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn a_link_where_the_logs_go_is_refused() {
    let fx = Fx::claude("stdin\nexit 0");
    let elsewhere = Scratch::new("agent-elsewhere");
    let runs = fx.root.0.join(".saio/runs");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&elsewhere.0, &runs).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&elsewhere.0, &runs).is_ok();
    if !linked {
        return; // this account may not make links
    }
    assert_eq!(
        fx.backend.run_agent(&fx.job(reader())).unwrap_err(),
        "log_failed"
    );
    assert_eq!(fs::read_dir(&elsewhere.0).unwrap().count(), 0);
    assert_eq!(fx.saw("calls.txt"), "");
}

#[test]
fn a_log_is_never_written_through_a_link_planted_at_its_name() {
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let target = Scratch::new("agent-target");
    let secret = target.0.join("precious.txt");
    fs::write(&secret, "keep").unwrap();
    let dir = fx.root.0.join(".saio/runs/run-1");
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join("a-0-1.jsonl");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&secret, &log).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&secret, &log).is_ok();
    if !linked {
        return;
    }
    // A link at the file's name is not followed: the start fails, the file is untouched.
    assert!(fx.backend.run_agent(&fx.job(reader())).is_err());
    assert_eq!(fs::read_to_string(&secret).unwrap(), "keep");
}

#[test]
fn a_log_left_by_an_earlier_start_of_the_same_number_is_replaced() {
    let fx = Fx::claude(&format!("{}\nexit 0", claude_result("ok")));
    let dir = fx.root.0.join(".saio/runs/run-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a-0-1.jsonl"), "old\n").unwrap();
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    assert!(!fx.log().contains("old"));
}

#[test]
fn a_worktree_outside_the_layout_is_refused() {
    let fx = Fx::claude("stdin\nexit 0");
    let mut job = fx.job(reader());
    job.workdir = fx.root.0.clone();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");
    let mut job = fx.job(reader());
    job.run_id = "other".into();
    assert_eq!(fx.backend.run_agent(&job).unwrap_err(), "worktree_failed");
    for bad in ["../x", "a b", "A", "a&b"] {
        let mut job = fx.job(reader());
        job.node_id = bad.into();
        assert_eq!(
            fx.backend.run_agent(&job).unwrap_err(),
            "client_unsafe",
            "{bad}"
        );
    }
}

#[test]
fn a_model_name_with_shell_syntax_never_reaches_a_client() {
    let fx = Fx::claude("stdin\nexit 0");
    for model in [
        "x&calc",
        "x\"y",
        "%PATH%",
        "a^b",
        "a\nb",
        "a|b",
        "a b",
        "a;b",
        "$(x)",
        "`x`",
        "",
        "a>b",
        "x'y",
        "..\\x",
        &"m".repeat(65),
    ] {
        let mut profile = reader();
        profile.model_policy.model = model.into();
        let result = fx.backend.run_agent(&fx.job(profile));
        assert_eq!(result.unwrap_err(), "client_unsafe", "{model:?}");
        assert!(!agent::safe_model(model), "{model:?}");
    }
    assert_eq!(fx.saw("calls.txt"), "");
}

#[cfg(windows)]
#[test]
fn an_npm_shim_gets_plain_arguments_only_and_still_runs() {
    // Only a `.cmd` on the PATH, as with an npm-installed client.
    let (root, bin) = (Scratch::new("shim-root"), Scratch::new("shim-bin"));
    put_fake(&bin.0.join("fake.exe"));
    fs::write(
        bin.0.join("claude.cmd"),
        "@ECHO off\r\n\"%~dp0fake.exe\" %*\r\n",
    )
    .unwrap();
    let report = worker_report("via shim");
    fs::write(
        bin.0.join("scenario.txt"),
        format!("init\nstdin\nargv\n{}\nexit 0", claude_result(&report)),
    )
    .unwrap();
    let work = root.0.join(".saio/worktrees/run-1/a-0");
    fs::create_dir_all(&work).unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let fx = Fx {
        root,
        bin,
        work,
        backend,
    };
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")))
        .unwrap();
    assert!(result.report.unwrap().contains("via shim"));
    assert!(fx.saw("stdin-0.txt").contains("PROMPT-CANARY-123"));
    let argv = fx.saw("argv-0.txt");
    // The inline schema needs quotes, which a shim cannot be trusted with.
    assert!(!argv.contains("--json-schema"), "{argv}");
    assert!(argv.lines().all(agent::shim_safe), "{argv}");
}

// ---- Test commands ---------------------------------------------------------------------

fn cargo_dir() -> OsString {
    let cargo = std::env::var("CARGO").expect("run through cargo test");
    Path::new(&cargo).parent().unwrap().as_os_str().to_owned()
}

fn test_job(commands: &[&str], dir: &Path) -> TestJob {
    TestJob {
        run_id: "run-1".into(),
        node_id: "t".into(),
        commands: commands.iter().map(|c| c.to_string()).collect(),
        denied_commands: Vec::new(),
        workdir: dir.to_path_buf(),
        timeout_seconds: 120,
        cancel: Arc::new(AtomicBool::new(false)),
    }
}

fn test_report(result: &TestResult) -> TestReport {
    serde_json::from_str(result.report.as_ref().unwrap()).unwrap()
}

#[test]
fn test_commands_run_without_a_shell_and_make_a_report() {
    let root = Scratch::new("tests-root");
    let backend = RealBackend::new(&root.0).with_path(cargo_dir());
    let result = backend
        .run_tests(&test_job(
            &[
                "cargo --version",
                "cargo --definitely-not-a-flag",
                "cargo --version",
            ],
            &root.0,
        ))
        .unwrap();
    assert!(!result.passed);
    let report = test_report(&result);
    assert_eq!(report.version, "TestReport.v1");
    assert_eq!(
        report.results.len(),
        2,
        "the run stops at the first failure"
    );
    assert_eq!(report.not_run, 1);
    assert!(report.results[0].passed && report.results[0].output.contains("cargo"));
    assert!(!report.results[1].passed);
    assert_ne!(report.results[1].exit_code, Some(0));
    // Standard error is part of what is kept: that is where a failure says why.
    assert!(!report.results[1].output.is_empty());

    let ok = backend
        .run_tests(&test_job(&["cargo --version"], &root.0))
        .unwrap();
    assert!(ok.passed && test_report(&ok).passed);
}

#[test]
fn a_test_command_that_needs_a_shell_is_refused_and_nothing_runs() {
    let root = Scratch::new("tests-shell");
    let marker = root.0.join("marker.txt");
    let backend = RealBackend::new(&root.0).with_path(cargo_dir());
    for command in [
        "cargo --version | more",
        "cargo --version && cargo --version",
        "cargo --version; cargo --version",
        "cargo --version & cargo --version",
        "cargo --version > marker.txt",
        "cargo --version < marker.txt",
        "cargo $(echo x)",
        "cargo `echo x`",
        "cargo $HOME",
        "cargo --version\ncargo --version",
        "(cargo --version)",
        "FOO=1 cargo --version",
        "cargo \"unterminated",
        "",
        "   ",
    ] {
        let job = test_job(&["cargo --version", command], &root.0);
        let result = backend.run_tests(&job);
        assert_eq!(result.unwrap_err(), "command_unsupported", "{command:?}");
    }
    assert!(!marker.exists());
    // A program that is not on the PATH, or is named by a path, is not run.
    for command in [
        "definitely-not-installed",
        "./cargo",
        "..\\cargo",
        "/usr/bin/env x",
    ] {
        let result = backend.run_tests(&test_job(&[command], &root.0));
        assert_eq!(result.unwrap_err(), "command_missing", "{command}");
    }
}

#[test]
fn quotes_group_words_and_what_is_quoted_is_not_syntax() {
    let (root, bin) = (Scratch::new("tests-quote"), Scratch::new("tests-quote-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "argv\nexit 0").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let job = test_job(&["printer \"a|b && c\" 'd e'  plain \"\""], &root.0);
    assert!(backend.run_tests(&job).unwrap().passed);
    let argv = fs::read_to_string(bin.0.join("argv-0.txt")).unwrap();
    assert_eq!(
        argv.split('\n').collect::<Vec<_>>(),
        ["a|b && c", "d e", "plain", ""]
    );
}

#[test]
fn a_test_commands_output_is_bounded_and_redacted() {
    let (root, bin) = (Scratch::new("tests-out"), Scratch::new("tests-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(
        bin.0.join("scenario.txt"),
        "flood 2000 100\nsay password=hunter2hunter2 and sk-ant-api03-CanaryCanaryCanary1234\nerr tail line\nexit 1",
    )
    .unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let result = backend
        .run_tests(&test_job(&["printer password=hunter2hunter2"], &root.0))
        .unwrap();
    assert!(!result.passed);
    let report = test_report(&result);
    let output = &report.results[0].output;
    assert!(output.len() <= EXCERPT, "{}", output.len());
    assert!(output.contains("tail line"), "the end is what is kept");
    assert!(!output.contains("hunter2hunter2") && !output.contains("CanaryCanaryCanary1234"));
    assert!(!report.results[0].command.contains("hunter2hunter2"));
    assert!(result.report.unwrap().len() < MAX_REPORT_BYTES);
}

#[test]
fn a_test_command_is_stopped_at_the_timeout_and_on_cancel() {
    let (root, bin) = (Scratch::new("tests-hang"), Scratch::new("tests-hang-bin"));
    let name = if cfg!(windows) {
        "hanger.exe"
    } else {
        "hanger"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "hang").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let mut job = test_job(&["hanger"], &root.0);
    job.timeout_seconds = 1;
    assert_eq!(backend.run_tests(&job).unwrap_err(), "timeout");
    // Stopped before it starts, it never does.
    let job = test_job(&["hanger"], &root.0);
    job.cancel.store(true, Ordering::SeqCst);
    assert_eq!(backend.run_tests(&job).unwrap_err(), "cancelled");

    // Stopped while it runs, it takes the processes it started with it.
    fs::write(bin.0.join("scenario.txt"), "child\nhang").unwrap();
    let job = test_job(&["hanger"], &root.0);
    let cancel = job.cancel.clone();
    let backend = Arc::new(backend);
    let running = {
        let backend = backend.clone();
        std::thread::spawn(move || backend.run_tests(&job))
    };
    let pid_file = bin.0.join("child.pid");
    eventually("the command started its child", || {
        assert!(!running.is_finished(), "the command ended early");
        fs::read_to_string(&pid_file).is_ok_and(|t| t.trim().parse::<u32>().is_ok())
    });
    let pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(running.join().unwrap().unwrap_err(), "cancelled");
    eventually("the child is gone", || !pid_alive(pid));
}

#[cfg(windows)]
#[test]
fn a_test_command_that_is_a_shim_gets_plain_arguments_only() {
    let (root, bin) = (Scratch::new("tests-shim"), Scratch::new("tests-shim-bin"));
    fs::write(bin.0.join("tool.cmd"), "@ECHO off\r\necho ran %*\r\n").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    let report = test_report(
        &backend
            .run_tests(&test_job(&["tool plain-arg a=b:c"], &root.0))
            .unwrap(),
    );
    let output = &report.results[0].output;
    assert!(
        output.contains("ran plain-arg") && output.contains("a=b:c"),
        "{report:?}"
    );
    for command in [
        "tool \"a b\"",
        "tool 'a&b'",
        "tool \"%PATH%\"",
        "tool \"a^b\"",
        "tool \"(x)\"",
    ] {
        let result = backend.run_tests(&test_job(&[command], &root.0));
        assert_eq!(result.unwrap_err(), "command_unsupported", "{command}");
    }
}

// ---- Arguments for a shim ------------------------------------------------------------------

#[test]
fn only_plain_arguments_pass_for_a_shim() {
    for good in [
        "--tools",
        "Read,Grep,Glob",
        "approval_policy=never",
        "../../../runs/run-1/a-0-1.claude.json",
        "1.5",
        "-",
    ] {
        assert!(agent::shim_safe(good), "{good}");
    }
    for bad in [
        "",
        "a&b",
        "a|b",
        "a<b",
        "a>b",
        "a^b",
        "%PATH%",
        "a\"b",
        "a b",
        "a\nb",
        "a\rb",
        "(x)",
        "!x!",
        "a;b",
        "a'b",
        "a`b",
        "$x",
        "{\"a\":1}",
        "a\tb",
        "a\\b",
        "é",
    ] {
        assert!(!agent::shim_safe(bad), "{bad:?}");
    }
    assert!(shim_path_safe(Path::new(
        r"C:\Users\me\AppData\Roaming\npm\claude.cmd"
    )));
    for bad in [
        r"C:\a&b\claude.cmd",
        r"C:\100%\claude.cmd",
        "C:\\a^b\\c.cmd",
        r"C:\a(1)\c.cmd",
    ] {
        assert!(!shim_path_safe(Path::new(bad)), "{bad}");
    }
}

// ---- Everything together -----------------------------------------------------------------------

#[test]
fn a_run_with_the_real_backend_and_a_fake_client_reworks_until_the_review_approves() {
    let (dir, home) = (Scratch::new("e2e"), Scratch::new("e2e-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let workspace = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let store = &workspace.store;
    store.set_provider_enabled("claude-code", true).unwrap();
    store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    // A worker that writes a file, and a reviewer that asks for changes once.
    let mut worker = agent_input("Wanda Worker", "worker");
    worker.permissions.filesystem.write = true;
    worker.output_schema = "WorkerReport.v1".into();
    let worker = store.create_agent(worker).unwrap();
    let mut reviewer = agent_input("Rex Reviewer", "reviewer");
    reviewer.output_schema = "ReviewReport.v1".into();
    let reviewer = store.create_agent(reviewer).unwrap();
    let mut work = FlowNode::new("work", NodeKind::Agent);
    work.profile_id = Some(worker.id.clone());
    let mut review = FlowNode::new("review", NodeKind::Agent);
    review.profile_id = Some(reviewer.id.clone());
    review.depends_on = vec!["work".into()];
    let flow = store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![work, review],
            rework_edges: vec![ReworkEdge {
                from: "review".into(),
                to: "work".into(),
                max_loops: 2,
            }],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let task = store
        .create_task(crate::store::tests::task_input("Add a file"))
        .unwrap();

    // The client is called four times: worker, reviewer, worker, reviewer.
    let bin = Scratch::new("e2e-bin");
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&bin.0.join(name));
    let scenario = [
        format!(
            "init\nstdin\nwrite done-1.txt one\n{}\nexit 0",
            claude_result(&worker_report("first try"))
        ),
        format!(
            "init\nstdin\n{}\nexit 0",
            claude_result(&review_report("changes_requested"))
        ),
        format!(
            "init\nstdin\nwrite done-2.txt two\n{}\nexit 0",
            claude_result(&worker_report("second try"))
        ),
        format!(
            "init\nstdin\n{}\nexit 0",
            claude_result(&review_report("approved"))
        ),
    ]
    .join("\n---\n");
    fs::write(bin.0.join("scenario.txt"), scenario).unwrap();

    let real = Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let backend = Arc::new(
        RealBackend::new(&dir.0)
            .with_git(real)
            .with_path(bin.0.clone().into_os_string()),
    );
    let run = prepare(store, backend.vcs(), &task.id, &flow.id).unwrap();
    let id = run.id.clone();
    let runner = Runner::spawn(&crate::project::db_path(&dir.0), backend.clone()).unwrap();
    runner.send(RunCommand::Begin(id.clone()));
    let reader = Store::open(&crate::project::db_path(&dir.0)).unwrap();
    // Slow when the machine is busy, so it waits long, and says where it was if it gives up.
    let deadline = Instant::now() + Duration::from_secs(180);
    while reader.run(&id).unwrap().status.is_active() {
        assert!(
            Instant::now() < deadline,
            "the run never ended: {:?}",
            reader.events(&id).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let run = reader.run(&id).unwrap();
    let trail: Vec<_> = reader
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.rework_loops, vec![1]);
    assert_eq!(run.totals.agent_runs, 4);

    // The last attempt's work is committed on the worker's branch, by the profile.
    let files = git(&["ls-tree", "-r", "--name-only", &format!("saio/{id}/work-0")]);
    assert_eq!(files.lines().collect::<Vec<_>>(), ["a.txt", "done-2.txt"]);
    assert_eq!(
        git(&["log", "-1", "--format=%an", &format!("saio/{id}/work-0")]),
        "Wanda Worker"
    );
    // The reports are stored, validated, on the nodes.
    let reviewed = run.node("review").unwrap();
    assert_eq!(reviewed.verdict, Some(Verdict::Approved));
    assert!(reviewed.reports[0].contains("approved"));
    assert!(run.node("work").unwrap().reports[0].contains("second try"));
    // The reviewer was told what the worker reported.
    let first_review = fs::read_to_string(bin.0.join("stdin-1.txt")).unwrap();
    assert!(first_review.contains("first try"), "{first_review}");
    assert!(first_review.contains("Add a file"));
    // The second worker was told what the reviewer asked for, which the reset of the
    // reviewer's node did not take away.
    let second_work = fs::read_to_string(bin.0.join("stdin-2.txt")).unwrap();
    assert!(
        second_work.contains("# Review feedback to address"),
        "{second_work}"
    );
    assert!(
        second_work.contains("a.txt: FINDING-CANARY-1"),
        "{second_work}"
    );
    let first_work = fs::read_to_string(bin.0.join("stdin-0.txt")).unwrap();
    assert!(!first_work.contains("FINDING-CANARY-1"));
    // Every start has its log and the files the client read.
    let logs: Vec<String> = fs::read_dir(dir.0.join(".saio/runs").join(&id))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        logs.iter().filter(|n| n.ends_with(".jsonl")).count() >= 4,
        "{logs:?}"
    );
    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("done-1.txt").exists() && !dir.0.join("done-2.txt").exists());
    drop(runner);
}

#[test]
fn a_planned_run_fans_out_to_one_worker_per_item_and_integrates_them() {
    let (dir, home) = (Scratch::new("e2e-fan"), Scratch::new("e2e-fan-home"));
    fs::write(home.0.join("gitconfig"), "").unwrap();
    fs::write(home.0.join("gitconfig-system"), "").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir.0)
            .env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(dir.0.join("a.txt"), "base\n").unwrap();
    let workspace = crate::project::create(&dir.0, crate::project::tests::plain("Demo")).unwrap();
    let store = &workspace.store;
    store.set_provider_enabled("claude-code", true).unwrap();
    store
        .record_check("claude-code", ProviderStatus::Available, Some("1".into()))
        .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);

    // A planner whose report is the plan, and workers that each write a file.
    let mut planner = agent_input("Pia Planner", "planner");
    planner.output_schema = "PlanReport.v1".into();
    let planner = store.create_agent(planner).unwrap();
    let mut worker = agent_input("Wanda Worker", "worker");
    worker.permissions.filesystem.write = true;
    worker.output_schema = "WorkerReport.v1".into();
    worker.limits.max_instances = 2;
    let worker = store.create_agent(worker).unwrap();
    let mut plan = FlowNode::new("plan", NodeKind::Agent);
    plan.profile_id = Some(planner.id.clone());
    let mut fan = FlowNode::new("fan", NodeKind::DynamicFanout);
    fan.depends_on = vec!["plan".into()];
    let mut each = FlowNode::new("each", NodeKind::Agent);
    each.profile_id = Some(worker.id.clone());
    each.depends_on = vec!["fan".into()];
    // One at a time, so the fake client is called in a known order.
    each.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 2,
        concurrency_cap: 1,
    };
    let mut merge = FlowNode::new("merge", NodeKind::Integration);
    merge.depends_on = vec!["each".into()];
    let flow = store
        .create_flow(FlowInput {
            name: "Flow".into(),
            description: String::new(),
            nodes: vec![plan, fan, each, merge],
            rework_edges: vec![],
            settings: FlowSettings::default(),
        })
        .unwrap();
    let task = store
        .create_task(crate::store::tests::task_input("Add two files"))
        .unwrap();

    let bin = Scratch::new("e2e-fan-bin");
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    put_fake(&bin.0.join(name));
    let plan_report = json!({
        "version": "PlanReport.v1", "summary": "PLAN-SUMMARY-CANARY",
        "items": [
            {"title": "MAKE-ONE", "description": "write one", "paths": ["item-one.txt"]},
            {"title": "MAKE-TWO", "description": "write two", "paths": ["item-two.txt"]},
        ],
    })
    .to_string();
    let scenario = [
        format!("init\nstdin\n{}\nexit 0", claude_result(&plan_report)),
        format!(
            "init\nstdin\nwrite item-one.txt one\n{}\nexit 0",
            claude_result(&worker_report("one"))
        ),
        format!(
            "init\nstdin\nwrite item-two.txt two\n{}\nexit 0",
            claude_result(&worker_report("two"))
        ),
    ]
    .join("\n---\n");
    fs::write(bin.0.join("scenario.txt"), scenario).unwrap();

    let real = Git::with_hooks(&dir.0, home.0.join("hooks"))
        .with_env("GIT_CONFIG_GLOBAL", home.0.join("gitconfig"))
        .with_env("GIT_CONFIG_SYSTEM", home.0.join("gitconfig-system"))
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    let backend = Arc::new(
        RealBackend::new(&dir.0)
            .with_git(real)
            .with_path(bin.0.clone().into_os_string()),
    );
    let run = prepare(store, backend.vcs(), &task.id, &flow.id).unwrap();
    let id = run.id.clone();
    let runner = Runner::spawn(&crate::project::db_path(&dir.0), backend.clone()).unwrap();
    runner.send(RunCommand::Begin(id.clone()));
    let reader = Store::open(&crate::project::db_path(&dir.0)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    while reader.run(&id).unwrap().status.is_active() {
        assert!(
            Instant::now() < deadline,
            "the run never ended: {:?}",
            reader.events(&id).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let run = reader.run(&id).unwrap();
    let trail: Vec<_> = reader
        .events(&id)
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.node_id, e.detail))
        .collect();
    assert_eq!(run.status, RunStatus::Succeeded, "{trail:?}");
    assert_eq!(run.nodes.len(), 4, "no node was added");
    assert_eq!(run.totals.agent_runs, 3);
    let fan = run.node("fan").unwrap();
    assert_eq!(fan.items.len(), 2);
    assert_eq!(fan.items[1].title, "MAKE-TWO");
    let each = run.node("each").unwrap();
    assert_eq!((each.instances, each.finished), (2, 2));

    // The run branch holds the base and both workers' files, merged in item order.
    let files = git(&["ls-tree", "-r", "--name-only", &run.branch]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["a.txt", "item-one.txt", "item-two.txt"]
    );
    for n in 0..2 {
        let branch = format!("saio/{id}/each-{n}");
        assert_eq!(git(&["log", "-1", "--format=%an", &branch]), "Wanda Worker");
    }
    // The planner was not told about items, and each worker was told its own and no other.
    let told = |n: usize| fs::read_to_string(bin.0.join(format!("stdin-{n}.txt"))).unwrap();
    assert!(!told(0).contains("Your plan item"));
    for (n, mine, other) in [(1, "MAKE-ONE", "MAKE-TWO"), (2, "MAKE-TWO", "MAKE-ONE")] {
        let prompt = told(n);
        assert!(prompt.contains("# Your plan item"), "{prompt}");
        assert!(prompt.contains(mine) && !prompt.contains(other), "{prompt}");
        assert!(!prompt.contains("PLAN-SUMMARY-CANARY"), "{prompt}");
    }
    // Every instance has its own log.
    let logs: Vec<String> = fs::read_dir(dir.0.join(".saio/runs").join(&id))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    for log in ["plan-0-1.jsonl", "each-0-1.jsonl", "each-1-1.jsonl"] {
        assert!(logs.iter().any(|n| n == log), "{log} in {logs:?}");
    }
    // The project is exactly as it was.
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert!(!dir.0.join("item-one.txt").exists());
    drop(runner);
}

#[test]
fn the_policy_is_applied_to_the_program_that_will_run() {
    let (root, bin) = (Scratch::new("tests-deny"), Scratch::new("tests-deny-bin"));
    let name = if cfg!(windows) {
        "printer.exe"
    } else {
        "printer"
    };
    put_fake(&bin.0.join(name));
    fs::write(bin.0.join("scenario.txt"), "argv\nexit 0").unwrap();
    let backend = RealBackend::new(&root.0).with_path(bin.0.clone().into_os_string());
    // Entries in any spelling deny the file that is found, and nothing is started.
    for entry in [
        "printer *",
        "PRINTER *",
        "printer.exe *",
        "Printer.CMD secret",
        "printer secret",
    ] {
        let mut job = test_job(&["printer secret"], &root.0);
        job.denied_commands = vec![entry.into()];
        assert_eq!(
            backend.run_tests(&job).unwrap_err(),
            "command_denied",
            "{entry}"
        );
    }
    assert_eq!(
        fs::read_to_string(bin.0.join("calls.txt")).unwrap_or_default(),
        ""
    );
    // A command the policy does not name still runs.
    let mut job = test_job(&["printer other"], &root.0);
    job.denied_commands = vec!["printer secret".into()];
    assert!(backend.run_tests(&job).unwrap().passed);
    // On Windows the program is found whatever case the text uses, and is still denied.
    #[cfg(windows)]
    {
        let mut job = test_job(&["PRINTER secret"], &root.0);
        job.denied_commands = vec!["printer secret".into()];
        assert_eq!(backend.run_tests(&job).unwrap_err(), "command_denied");
    }
}

#[test]
fn a_client_that_does_not_look_as_asked_is_stopped_and_fails_closed() {
    // Its start-up event says it did not read SAIO's settings (its mode is not the file's),
    // or it has a tool the plan did not name, or an MCP server.
    for init in [
        "init mode=default",
        "init tool=Bash",
        "init mcp",
        "init mode=bypassPermissions",
    ] {
        let fx = Fx::new("claude", &format!("{init}\nhang"));
        let started = Instant::now();
        let failure = fx.backend.run_agent(&fx.job(reader())).unwrap_err();
        assert_eq!(failure, "client_mismatch", "{init}");
        assert!(started.elapsed() < Duration::from_secs(30), "{init}");
    }
    // The structured output tool that `--json-schema` adds is the one extra it may have.
    let report = worker_report("ok");
    let fx = Fx::new(
        "claude",
        &format!(
            "init tool=StructuredOutput\n{}\nexit 0",
            claude_result(&report)
        ),
    );
    assert!(
        fx.backend
            .run_agent(&fx.job(with_schema("WorkerReport.v1")))
            .is_ok()
    );
    // A client that never says what it is, and then finishes, fails the same way.
    let fx = Fx::new("claude", &format!("{}\nexit 0", claude_result("done")));
    let failure = fx.backend.run_agent(&fx.job(reader())).unwrap_err();
    assert_eq!(failure, "client_mismatch");
    // It tells its mode only because SAIO's file said so: the plan and the file agree.
    let fx = Fx::claude(&format!("argv\n{}\nexit 0", claude_result("done")));
    fx.backend.run_agent(&fx.job(reader())).unwrap();
    let argv = fx.saw("argv-0.txt");
    assert!(argv.lines().any(|a| a == "--setting-sources="), "{argv}");
    assert!(!argv.lines().any(|a| a == "--permission-mode"), "{argv}");
}

#[test]
fn a_secret_at_the_cut_of_a_tests_output_does_not_leave_its_tail() {
    let redactor = Redactor::new([]);
    // The secret sits where the end of the output is cut, wherever that falls in it.
    for shift in 0..40 {
        let secret = "password=hunter2hunter2xyz";
        let head = "a".repeat(3000);
        let tail = "b".repeat(EXCERPT - 10 - shift);
        let text = format!("{head} {secret} {tail}\n");
        let mut kept = Tail::default();
        kept.feed(&redactor, text.as_bytes());
        let output = kept.finish(&redactor);
        assert!(output.len() <= EXCERPT);
        assert!(
            !output.contains("unter2") && !output.contains("xyz"),
            "{shift}: {output}"
        );
    }
    // Whole lines go from the front, and a secret on a line that was dropped is gone with it.
    let mut kept = Tail::default();
    for n in 0..2000 {
        let line = format!("line {n} token=abcdef{n:06}\n");
        kept.feed(&redactor, line.as_bytes());
    }
    let output = kept.finish(&redactor);
    assert!(output.len() <= EXCERPT && output.contains("line 1999"));
    assert!(!output.contains("abcdef"), "{output}");
    // A key that runs over lines is out.
    let mut kept = Tail::default();
    kept.feed(
        &redactor,
        b"x\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBg\nrows\n-----END PRIVATE KEY-----\ndone",
    );
    let output = kept.finish(&redactor);
    assert!(
        !output.contains("MIIEvQ") && output.ends_with("done"),
        "{output}"
    );
}

#[test]
fn two_agents_of_a_run_can_start_together() {
    let root = Scratch::new("agent-race");
    fs::create_dir_all(root.0.join(".saio/worktrees/run-1")).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let started: Vec<_> = (0..8u32)
        .map(|instance| {
            let (barrier, root) = (barrier.clone(), root.0.clone());
            std::thread::spawn(move || {
                let work = root.join(format!(".saio/worktrees/run-1/a-{instance}"));
                fs::create_dir_all(&work).unwrap();
                let job = AgentJob {
                    run_id: "run-1".into(),
                    node_id: "a".into(),
                    instance,
                    round: 1,
                    profile: reader(),
                    policy: ToolPolicy::default(),
                    prompt: String::new(),
                    budget_left_usd: None,
                    workdir: work,
                    timeout_seconds: 1,
                    cancel: Arc::new(AtomicBool::new(false)),
                    asking: false,
                    session: None,
                    recovery_checkpoint: None,
                };
                barrier.wait();
                RunFiles::new(&root, &job).map(|_| ())
            })
        })
        .collect();
    for thread in started {
        assert_eq!(thread.join().unwrap(), Ok(()));
    }
    // A folder is fine and a link or a file is not, however it got there.
    let dir = root.0.join("x");
    fs::create_dir(&dir).unwrap();
    assert_eq!(ensure_dir(&dir), Ok(()));
    fs::write(root.0.join("f"), "").unwrap();
    assert_eq!(ensure_dir(&root.0.join("f")), Err("log_failed"));
}

#[test]
fn a_test_command_gets_no_session_bus_or_runtime_folder() {
    let parent = [
        ("HOME", "/h"),
        ("XDG_RUNTIME_DIR", "/run/user/1"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1/bus"),
    ];
    let lookup = |name: &str| {
        parent
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| OsString::from(v))
    };
    let names = |client| -> Vec<String> {
        child_env(&lookup, None, client)
            .into_iter()
            .map(|(n, _)| n.to_string_lossy().into_owned())
            .collect()
    };
    let tests = names(None);
    assert!(tests.contains(&"HOME".to_owned()));
    assert!(!tests.contains(&"XDG_RUNTIME_DIR".to_owned()));
    assert!(!tests.contains(&"DBUS_SESSION_BUS_ADDRESS".to_owned()));
    for client in [Client::ClaudeCode, Client::Codex] {
        let names = names(Some(client));
        assert!(names.contains(&"XDG_RUNTIME_DIR".to_owned()), "{client:?}");
        assert!(
            names.contains(&"DBUS_SESSION_BUS_ADDRESS".to_owned()),
            "{client:?}"
        );
    }
}

#[test]
fn a_process_that_holds_the_output_open_does_not_hold_the_run() {
    // The client ends and leaves a process behind that still has its output. The pipe never
    // closes, but nothing more comes through it, so the run goes on once that is plain.
    let report = worker_report("done");
    let fx = Fx::claude(&format!("holder\n{}\nexit 0", claude_result(&report)));
    let started = Instant::now();
    let result = fx
        .backend
        .run_agent(&fx.job(with_schema("WorkerReport.v1")));
    let took = started.elapsed();
    let holder: Option<u32> = fs::read_to_string(fx.bin.0.join("holder.pid"))
        .ok()
        .and_then(|t| t.trim().parse().ok());
    // On Unix the group is stopped with the client. Elsewhere it is stopped here.
    if let Some(pid) = holder {
        kill_pid(pid);
    }
    assert!(result.unwrap().report.unwrap().contains("done"));
    assert!(took < Duration::from_secs(9), "{took:?}");
}

fn kill_pid(pid: u32) {
    let status = if cfg!(windows) {
        Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).output()
    };
    drop(status);
}

// ---- Interactive sessions (ADR-0015) ----------------------------------------------------

use crate::run::session::SessionOpen;
#[cfg(windows)]
use crate::run::session::{ApprovalReply, SessionEvent, SessionTurn};

fn session_open(fx: &Fx, profile: AgentProfile) -> SessionOpen {
    SessionOpen {
        thread_id: "th-1".into(),
        profile,
        model_override: None,
        policy: ToolPolicy::default(),
        permission_mode: PermissionMode::Ask,
        location: ExecutionLocation::Worktree,
        workdir: fx.work.clone(),
        idle_timeout: Duration::from_secs(600),
    }
}

#[cfg(windows)]
fn turn(turn: u32, text: &str) -> SessionTurn {
    SessionTurn {
        turn,
        text: text.into(),
        permission_mode: PermissionMode::Ask,
        model_override: None,
    }
}

#[cfg(windows)]
/// The next event that is not a streamed fragment or usage, or a panic after a while.
fn next_event(events: &std::sync::mpsc::Receiver<SessionEvent>) -> SessionEvent {
    events
        .recv_timeout(Duration::from_secs(20))
        .expect("an event from the session")
}

#[test]
fn a_client_build_not_verified_for_sessions_is_refused() {
    let fx = Fx::new("claude", "say 2.0.1 (Claude Code)");
    let (tx, _rx) = std::sync::mpsc::channel();
    let refused = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx);
    assert_eq!(refused.err(), Some("session_unverified"));
    assert_eq!(
        session_verified("claude-code", Some("2.1.332 (Claude Code)")),
        cfg!(windows)
    );
    assert_eq!(
        session_verified("codex", Some("codex-cli 0.172.0")),
        cfg!(windows)
    );
    assert!(!session_verified("codex", Some("codex-cli 0.173.0")));
    assert!(!session_verified("claude-code", None));
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_claude_code_session_runs_two_turns_on_one_process_and_asks_before_a_write() {
    let fx = Fx::new(
        "claude",
        r#"say 2.1.332 (Claude Code)
---
argv
readline
say {"type":"control_response","response":{"subtype":"success","request_id":"{id}","response":{}}}
readline
say {"type":"system","subtype":"init","session_id":"s-1","tools":["Read","Grep","Glob"],"mcp_servers":[],"permissionMode":"default"}
say {"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}}
say {"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"a.txt","content":"hi"},"tool_use_id":"toolu_1"}}
readline
say {"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.02,"usage":{"input_tokens":3,"output_tokens":4,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"model_usage_since_last_result":{"m":{"costUSD":0.02}}}
readline
say {"type":"system","subtype":"init","session_id":"s-1","tools":["Read","Grep","Glob"],"mcp_servers":[],"permissionMode":"default"}
say {"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.03,"usage":{"input_tokens":1,"output_tokens":1,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"model_usage_since_last_result":{"m":{"costUSD":0.01}}}
hang"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx)
        .expect("the session opens");
    let argv = fx.saw("argv-1.txt");
    for flag in [
        "--input-format",
        "--permission-prompt-tool",
        "--restricted",
        "--no-session-persistence",
        "--setting-sources=",
    ] {
        assert!(argv.lines().any(|a| a == flag), "{flag} in {argv}");
    }

    session.send_turn(turn(1, "PROMPT-ONE")).unwrap();
    let mut asked = None;
    let mut completed = None;
    let mut started = false;
    let mut text = String::new();
    while completed.is_none() {
        match next_event(&rx) {
            SessionEvent::Started { session_ref } => {
                started = session_ref.is_some_and(|r| r.session_id == "s-1" && !r.resumable);
            }
            SessionEvent::TextDelta { text: t, .. } => text.push_str(&t),
            SessionEvent::ApprovalRequested {
                turn: 1,
                request_id,
                action,
                ..
            } => {
                assert!(matches!(action, ThreadApprovalAction::WriteFile { .. }));
                session
                    .respond_approval(ApprovalReply {
                        request_id: request_id.clone(),
                        turn: 1,
                        approved: false,
                        reason: Some("operator_denied"),
                    })
                    .unwrap();
                asked = Some(request_id);
            }
            SessionEvent::TurnCompleted { turn: 1, usage } => completed = Some(usage),
            SessionEvent::TurnFailed { code, detail, .. } => panic!("{code} {detail:?}"),
            _ => {}
        }
    }
    assert!(started);
    assert_eq!(text, "Hello");
    assert!(asked.is_some());
    let usage = completed.flatten().expect("usage of the turn");
    assert_eq!(usage.cost_usd, Some(0.02));

    session.send_turn(turn(2, "PROMPT-TWO")).unwrap();
    loop {
        match next_event(&rx) {
            SessionEvent::TurnCompleted { turn: 2, usage } => {
                assert_eq!(usage.and_then(|u| u.cost_usd), Some(0.01));
                break;
            }
            SessionEvent::TurnFailed { code, .. } => panic!("{code}"),
            _ => {}
        }
    }
    let lines = fx.saw("lines-1.txt");
    assert!(lines.contains("\"initialize\""), "{lines}");
    assert!(lines.contains("PROMPT-ONE") && lines.contains("PROMPT-TWO"));
    assert!(
        lines.contains("\"perm-1\"") && lines.contains("\"deny\""),
        "{lines}"
    );
    session.shutdown();
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_codex_session_starts_a_thread_and_runs_a_turn() {
    let fx = Fx::new(
        "codex",
        r#"say codex-cli 0.172.0
---
argv
readline
say {"id":{id},"result":{"userAgent":"x"}}
readline
readline
say {"id":{id},"result":{"thread":{"id":"native-th"}}}
readline
say {"id":{id},"result":{"turn":{"id":"t-1","status":"inProgress"}}}
say {"method":"item/agentMessage/delta","params":{"threadId":"native-th","turnId":"t-1","itemId":"m1","delta":"Hi"}}
say {"method":"thread/tokenUsage/updated","params":{"threadId":"native-th","turnId":"t-1","tokenUsage":{"total":{"inputTokens":5,"cachedInputTokens":0,"outputTokens":2,"reasoningOutputTokens":0,"totalTokens":7},"last":{"inputTokens":5,"cachedInputTokens":0,"outputTokens":2,"reasoningOutputTokens":0,"totalTokens":7}}}}
say {"method":"turn/completed","params":{"threadId":"native-th","turn":{"id":"t-1","status":"completed","error":null}}}
hang"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, codex_profile(|_| {})), tx)
        .expect("the session opens");
    match next_event(&rx) {
        SessionEvent::Started { session_ref } => {
            assert_eq!(session_ref.unwrap().session_id, "native-th");
        }
        other => panic!("{other:?}"),
    }
    assert!(fx.saw("argv-1.txt").lines().any(|a| a == "app-server"));
    session.send_turn(turn(1, "PROMPT-ONE")).unwrap();
    let mut text = String::new();
    loop {
        match next_event(&rx) {
            SessionEvent::TextDelta { text: t, .. } => text.push_str(&t),
            SessionEvent::TurnCompleted { turn: 1, usage } => {
                assert_eq!(
                    usage.map(|u| (u.input_tokens, u.output_tokens)),
                    Some((5, 2))
                );
                break;
            }
            SessionEvent::TurnFailed { code, detail, .. } => panic!("{code} {detail:?}"),
            _ => {}
        }
    }
    assert_eq!(text, "Hi");
    let lines = fx.saw("lines-1.txt");
    for needle in [
        "\"thread/start\"",
        "\"untrusted\"",
        "\"turn/start\"",
        "PROMPT-ONE",
    ] {
        assert!(lines.contains(needle), "{needle} in {lines}");
    }
    session.shutdown();
}

// Sessions are verified on Windows only, and refused elsewhere.
#[cfg(windows)]
#[test]
fn a_client_that_dies_mid_turn_closes_the_session() {
    let fx = Fx::new(
        "claude",
        r#"say 2.1.332 (Claude Code)
---
readline
say {"type":"control_response","response":{"subtype":"success","request_id":"{id}","response":{}}}
readline
err CRASH-DETAIL
exit 3"#,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut session = fx
        .backend
        .open_session(session_open(&fx, profile("coder", |_| {})), tx)
        .expect("the session opens");
    session.send_turn(turn(1, "go")).unwrap();
    let mut failed = false;
    loop {
        match next_event(&rx) {
            SessionEvent::TurnFailed { code, .. } => {
                assert_eq!(code, "session_closed");
                failed = true;
            }
            SessionEvent::SessionClosed { reason } => {
                assert_eq!(reason, Some("session_closed"));
                break;
            }
            _ => {}
        }
    }
    assert!(failed);
}
