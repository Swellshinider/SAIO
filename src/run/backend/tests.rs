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

mod clients;
mod commands;
mod end_to_end;
mod sessions;

use commands::test_job;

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
            read_only_root: false,
            timeout_seconds: Some(60),
            cancel: Arc::new(AtomicBool::new(false)),
            asking: false,
            session: None,
            recovery_checkpoint: None,
            memory: false,
            endpoint: None,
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
