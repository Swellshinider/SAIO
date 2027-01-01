//! The pipe the interactive client adapters (`session_claude`, `session_codex`) speak over:
//! one JSON value per line each way, on a client process that keeps running between turns
//!. Input is written on its own thread, so a client that stops reading never
//! blocks the supervisor. Output is read on another; errors are drained on a third and only
//! their tail is kept, for the message when the client ends.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Failure;
use super::agent::Lines;
use super::process::{Live, LivePipes, spawn_live};

/// How much of the client's error output is kept for the closing message.
const STDERR_TAIL: usize = 4 * 1024;

/// The longest line read from a session. A permission request carries the whole input of a
/// tool, such as a file to write, so it is far above the limit of a one-shot run.
const MAX_SESSION_LINE: usize = 16 * 1024 * 1024;

/// What the backend found and checked for a client, handed to its adapter.
pub(super) struct Launch {
    pub program: PathBuf,
    /// A `.cmd` shim: every argument must pass `agent::shim_safe`.
    pub shim: bool,
    /// The whole environment of the client (the runner's allowlist).
    pub env: Vec<(OsString, OsString)>,
    pub version: Option<String>,
    /// A folder under the project's `.saio/`, made for this thread, for the adapter's own
    /// files (Claude Code's settings file). Never inside the workspace the agent edits.
    pub files: PathBuf,
    /// The project memory tool the client is given. `None` when it is off.
    pub memory: Option<crate::memory::Server>,
    /// The SAIO configuration MCP server. `Some` only in `/config` chat sessions.
    pub config_mcp: Option<crate::config_mcp::Server>,
    /// The SAIO subagent delegation MCP server. `Some` only for eligible parent conversations.
    pub subagents: Option<crate::subagents::Server>,
}

pub(super) struct Wire {
    /// Lines for the writer thread. Gone once the client is stopped.
    input: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    /// The writer could not write: the client is gone.
    broken: Arc<AtomicBool>,
    live: Mutex<Live>,
}

pub(super) struct Output {
    stdout: std::process::ChildStdout,
    stderr: std::process::ChildStderr,
}

/// Starts the client. Nothing is read until `read` is called with what to do with each line.
pub(super) fn spawn(
    program: &Path,
    args: &[OsString],
    dir: &Path,
    env: &[(OsString, OsString)],
) -> Result<(Arc<Wire>, Output), Failure> {
    let (
        live,
        LivePipes {
            stdin,
            stdout,
            stderr,
        },
    ) = spawn_live(program, args, dir, env).map_err(|_| "client_missing")?;
    let (input, lines) = mpsc::channel::<Vec<u8>>();
    let broken = Arc::new(AtomicBool::new(false));
    let flag = broken.clone();
    std::thread::spawn(move || {
        let mut stdin = stdin;
        for line in lines {
            if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                flag.store(true, Ordering::SeqCst);
                break;
            }
        }
    });
    Ok((
        Arc::new(Wire {
            input: Mutex::new(Some(input)),
            broken,
            live: Mutex::new(live),
        }),
        Output { stdout, stderr },
    ))
}

impl Wire {
    /// Queues one value as a line for the client. Fails once the client is gone.
    pub(super) fn send(&self, value: &Value) -> Result<(), Failure> {
        let mut line = serde_json::to_vec(value).map_err(|_| "session_closed")?;
        line.push(b'\n');
        if self.broken.load(Ordering::SeqCst) {
            return Err("session_closed");
        }
        let input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        match input.as_ref().map(|tx| tx.send(line)) {
            Some(Ok(())) => Ok(()),
            _ => Err("session_closed"),
        }
    }

    /// Stops the client and everything it started. Safe to call again. The process goes
    /// first, so a write blocked on a client that stopped reading ends with the pipe.
    pub(super) fn kill(&self) {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).kill();
        self.input.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn exit_code(&self, wait: Duration) -> Option<i32> {
        let until = Instant::now() + wait;
        loop {
            if let Some(code) = self
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_wait()
            {
                return code;
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Reads the client's output on a thread of its own. `on_line` gets each line that is a JSON
/// value (others are skipped). A line over `MAX_SESSION_LINE` ends the session: it may be a
/// request the client now waits on. When the output ends,
/// `on_end` gets the exit code, if the client ended within a moment, and the tail of what it
/// wrote to standard error, unredacted: the adapter sanitizes it before it goes anywhere.
pub(super) fn read(
    output: Output,
    wire: Arc<Wire>,
    mut on_line: impl FnMut(Value) + Send + 'static,
    on_end: impl FnOnce(Option<i32>, String) + Send + 'static,
) {
    let Output {
        mut stdout,
        mut stderr,
    } = output;
    let tail = Arc::new(Mutex::new(VecDeque::<u8>::new()));
    let tail_writer = tail.clone();
    let drain = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buffer) {
            if n == 0 {
                break;
            }
            let mut tail = tail_writer.lock().unwrap_or_else(|e| e.into_inner());
            tail.extend(&buffer[..n]);
            let extra = tail.len().saturating_sub(STDERR_TAIL);
            tail.drain(..extra);
        }
    });
    std::thread::spawn(move || {
        let mut lines = Lines::up_to(MAX_SESSION_LINE);
        // What was already read after a cut line belongs to a session that is over.
        let mut ended = false;
        let mut each = |bytes: &[u8], cut: bool| {
            if cut {
                ended = true;
                wire.kill();
            }
            if ended {
                return;
            }
            if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
                on_line(value);
            }
        };
        let mut buffer = [0u8; 16 * 1024];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => lines.feed(&buffer[..n], &mut each),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        lines.finish(&mut each);
        let code = wire.exit_code(Duration::from_secs(2));
        // A grandchild can hold the error pipe open: give it a moment, not forever.
        let until = Instant::now() + Duration::from_millis(500);
        while !drain.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let bytes: Vec<u8> = tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect();
        on_end(code, String::from_utf8_lossy(&bytes).into_owned());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn a_line_over_the_limit_ends_the_session() {
        let dir = Scratch::new("wire");
        let line = "x".repeat(MAX_SESSION_LINE + 1);
        std::fs::write(dir.0.join("out"), format!("{line}\n{{}}\n")).unwrap();
        // A client that writes the line and then waits, as one with an open request does.
        let (program, args) = if cfg!(windows) {
            let shell = std::env::var_os("ComSpec").unwrap();
            (shell, ["/d", "/c", "type out & ping -n 60 127.0.0.1 >nul"])
        } else {
            (OsString::from("/bin/sh"), ["-c", "cat out; sleep 60", "sh"])
        };
        let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
        let env: Vec<_> = std::env::vars_os().collect();
        let (wire, output) = spawn(Path::new(&program), &args, &dir.0, &env).unwrap();
        let (ended, end) = mpsc::channel();
        let (seen, lines) = mpsc::channel();
        let on_line = move |value| seen.send(value).unwrap();
        read(output, wire, on_line, move |_, _| ended.send(()).unwrap());
        end.recv_timeout(Duration::from_secs(20))
            .expect("the client is stopped");
        assert_eq!(lines.try_iter().count(), 0, "nothing is read after the cut");
    }
}
