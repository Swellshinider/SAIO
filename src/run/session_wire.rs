//! The pipe the interactive client adapters (`session_claude`, `session_codex`) speak over:
//! one JSON value per line each way, on a client process that keeps running between turns
//! (ADR-0015). Output is read on its own thread; errors are drained on another and only
//! their tail is kept, for the message when the client ends.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Failure;
use super::agent::Lines;
use super::process::{Live, LivePipes, spawn_live};

/// How much of the client's error output is kept for the closing message.
const STDERR_TAIL: usize = 4 * 1024;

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
}

pub(super) struct Wire {
    stdin: Mutex<Option<std::process::ChildStdin>>,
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
    Ok((
        Arc::new(Wire {
            stdin: Mutex::new(Some(stdin)),
            live: Mutex::new(live),
        }),
        Output { stdout, stderr },
    ))
}

impl Wire {
    /// Writes one value as a line. Fails once the client is gone.
    pub(super) fn send(&self, value: &Value) -> Result<(), Failure> {
        let mut line = serde_json::to_vec(value).map_err(|_| "session_closed")?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pipe) = stdin.as_mut() else {
            return Err("session_closed");
        };
        if pipe.write_all(&line).and_then(|()| pipe.flush()).is_err() {
            *stdin = None;
            return Err("session_closed");
        }
        Ok(())
    }

    /// Stops the client and everything it started. Safe to call again.
    pub(super) fn kill(&self) {
        self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.live.lock().unwrap_or_else(|e| e.into_inner()).kill();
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
/// value (others, and lines cut at the length limit, are skipped). When the output ends,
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
        let mut lines = Lines::default();
        let mut each = |bytes: &[u8], cut: bool| {
            if cut {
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
