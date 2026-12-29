//! Starting programs for the runner. `git`, `gh`, the clients and the test
//! commands all go through here: found only on the PATH, started directly (no
//! shell) with an environment the caller spells out, an optional timeout and
//! a stop signal. They are stopped with everything they started.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::providers::kill_tree;

/// A path to compare with another: links resolved, no `\\?\` prefix, and on
/// Windows lower case, because that file system ignores case.
pub fn normal(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().into_owned();
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text,
    };
    PathBuf::from(if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    })
}

/// The entries of `path` a program may be taken from or started with:
/// absolute, and not inside the project (`root_key`, as `normal` makes it).
pub fn safe_dirs(path: &OsStr, root_key: &Path) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !normal(dir).starts_with(root_key))
        .collect()
}

/// The entries of `path` that are absolute and inside none of the `roots`.
pub fn dirs_outside(path: &OsStr, roots: &[PathBuf]) -> Vec<PathBuf> {
    let keys: Vec<_> = roots.iter().map(|root| normal(root)).collect();
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !keys.iter().any(|key| normal(dir).starts_with(key)))
        .collect()
}

/// The `PATH` a child starts with: `path` less the entries that are relative
/// or inside the project.
pub fn clean_path(path: &OsStr, root_key: &Path) -> Option<OsString> {
    std::env::join_paths(safe_dirs(path, root_key)).ok()
}

pub fn is_program(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// A program found on the PATH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: PathBuf,
    /// A `.cmd` shim (an npm-installed client). Windows starts it through
    /// `cmd.exe`, whose quoting cannot be trusted with arbitrary text, so only
    /// plain arguments may be passed to it.
    pub shim: bool,
}

/// `name` in `dirs`, in order. A bare name only: a name with a separator, or
/// that names a folder, is never looked up. On Windows a real `.exe` anywhere
/// on the PATH wins over a `.cmd` shim.
pub fn find_program(dirs: &[PathBuf], name: &str) -> Option<Program> {
    let plain = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0']);
    if !plain {
        return None;
    }
    let find = |file: &str, shim: bool| {
        dirs.iter()
            .map(|dir| dir.join(file))
            .find(|candidate| is_program(candidate))
            .map(|path| Program { path, shim })
    };
    if !cfg!(windows) {
        return find(name, false);
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        return find(name, false);
    }
    if lower.ends_with(".cmd") {
        return find(name, true);
    }
    find(&format!("{name}.exe"), false).or_else(|| find(&format!("{name}.cmd"), true))
}

/// The variables of `names` that the parent has, as a child's environment.
pub fn inherit(
    names: &[&str],
    lookup: &dyn Fn(&str) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    names
        .iter()
        .filter_map(|name| Some(((*name).into(), lookup(name)?)))
        .collect()
}

/// Everything about one run of a program.
pub struct Spec<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub dir: &'a Path,
    /// The whole environment of the child. Nothing else is inherited.
    pub env: &'a [(OsString, OsString)],
    /// Written to standard input, which is then closed. Without it, input is null.
    pub input: Option<&'a str>,
    /// Standard error goes into the same stream as standard output. Otherwise it is dropped.
    pub merge_stderr: bool,
    pub timeout: Option<Duration>,
    /// How long to wait for the output once the program has ended. `None`: the
    /// time left before the deadline, with a minimum of half a second.
    pub drain: Option<Duration>,
    /// Polled while the program runs. A reason stops the program and its tree.
    pub stop: &'a dyn Fn() -> Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Exit(Option<i32>),
    Timeout,
    Stopped(&'static str),
    /// It could not be started.
    NotStarted,
}

pub struct Ran {
    pub end: End,
    /// All the output was read. When a grandchild holds the pipe open, it was not.
    pub drained: bool,
}

/// Runs the program. The output arrives in chunks on a reader thread, which
/// may still be running after this returns if a grandchild holds the pipe, so
/// `on_chunk` must be safe to call late.
pub fn run(spec: &Spec, on_chunk: impl FnMut(&[u8]) + Send + 'static) -> Ran {
    run_inner::<_, fn(&[u8])>(spec, on_chunk, None)
}

/// Runs the program, delivering standard output and standard error to separate
/// callbacks on independent reader threads (ignoring `spec.merge_stderr`).
/// Like [`run`], callbacks may still be called late if a grandchild holds a pipe.
pub fn run_with_stderr(
    spec: &Spec,
    on_stdout: impl FnMut(&[u8]) + Send + 'static,
    on_stderr: impl FnMut(&[u8]) + Send + 'static,
) -> Ran {
    run_inner(spec, on_stdout, Some(on_stderr))
}

struct PipeDrain {
    finished: mpsc::Receiver<()>,
    clock: Instant,
    waiting: Arc<AtomicU64>,
}

impl PipeDrain {
    fn spawn(
        mut reader: std::io::PipeReader,
        mut on_chunk: impl FnMut(&[u8]) + Send + 'static,
    ) -> Self {
        let (done, finished) = mpsc::channel();
        // When the reader began to wait for more (milliseconds since `clock`, plus one), or 0
        // while it is busy. A reader that waits and gets nothing has read all that was written.
        let clock = Instant::now();
        let waiting = Arc::new(AtomicU64::new(0));
        let marker = waiting.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            loop {
                marker.store(clock.elapsed().as_millis() as u64 + 1, Ordering::SeqCst);
                let read = reader.read(&mut buffer);
                marker.store(0, Ordering::SeqCst);
                match read {
                    Ok(0) => break,
                    Ok(n) => on_chunk(&buffer[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = done.send(());
        });
        Self {
            finished,
            clock,
            waiting,
        }
    }

    fn drain(&self, limit: Instant, idle: Duration) -> bool {
        loop {
            match self.finished.recv_timeout(Duration::from_millis(25)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => return true,
            }
            let since = self.waiting.load(Ordering::SeqCst);
            let now = self.clock.elapsed().as_millis() as u64 + 1;
            if since != 0 && now.saturating_sub(since) >= idle.as_millis() as u64 {
                return true;
            }
            if Instant::now() >= limit {
                return false;
            }
        }
    }
}

fn run_inner<F, G>(spec: &Spec, on_stdout: F, on_stderr: Option<G>) -> Ran
where
    F: FnMut(&[u8]) + Send + 'static,
    G: FnMut(&[u8]) + Send + 'static,
{
    let ended = |end| Ran { end, drained: true };
    if let Some(reason) = (spec.stop)() {
        return ended(End::Stopped(reason));
    }
    let capture_stderr = on_stderr.is_some();
    // A program that was just installed or updated can be held for a moment by a
    // scanner or the updater. That is worth a few tries, and nothing else is.
    let mut tries = 0;
    let (mut child, stdout_reader, stderr_reader) = loop {
        match start_pipes(spec, capture_stderr) {
            Ok(started) => break started,
            Err(e) if tries < 20 && transient(&e) && (spec.stop)().is_none() => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => return ended(End::NotStarted),
        }
    };
    if let (Some(text), Some(mut stdin)) = (spec.input, child.stdin.take()) {
        let text = text.to_owned();
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let stdout_drain = PipeDrain::spawn(stdout_reader, on_stdout);
    let stderr_drain = stderr_reader
        .zip(on_stderr)
        .map(|(reader, on_err)| PipeDrain::spawn(reader, on_err));

    let deadline = spec.timeout.map(|timeout| Instant::now() + timeout);
    let end = loop {
        match child.try_wait() {
            Ok(Some(status)) => break End::Exit(status.code()),
            Ok(None) => {}
            Err(_) => break End::Exit(None),
        }
        if let Some(reason) = (spec.stop)() {
            stop_tree(&mut child);
            break End::Stopped(reason);
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            stop_tree(&mut child);
            break End::Timeout;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    #[cfg(unix)]
    kill_group(child.id());
    let wait = match (end, spec.drain) {
        (End::Exit(_), Some(drain)) => drain,
        (End::Exit(_), None) => {
            let minimum = Duration::from_millis(500);
            deadline.map_or(minimum, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .max(minimum)
            })
        }
        // Stopped by force: what is left in the pipe is read, briefly.
        _ => Duration::from_secs(2),
    };
    // The end of the output is the pipe closing, but another process can hold its write end
    // (one that started at the same moment, on Windows, inherited it). So a reader that has
    // waited for more without getting any, for this long, has read everything there was.
    let idle = match end {
        End::Exit(_) => Duration::from_secs(1),
        _ => Duration::from_millis(500),
    };
    let limit = Instant::now() + wait;
    let mut drained = stdout_drain.drain(limit, idle);
    if let Some(stderr_drain) = stderr_drain {
        drained &= stderr_drain.drain(limit, idle);
    }
    Ran { end, drained }
}

/// The command for `program`: no inherited environment, no console window, and on Unix its own
/// process group, so the whole tree can be stopped.
fn command(program: &Path, args: &[OsString], dir: &Path, env: &[(OsString, OsString)]) -> Command {
    let mut process = Command::new(program);
    process
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }
    process
}

/// A program that keeps running: its input stays open for more, and its output and errors
/// come back on their own pipes. Dropping it stops the program and everything it started.
pub struct Live {
    child: std::process::Child,
    stopped: bool,
}

pub struct LivePipes {
    pub stdin: std::process::ChildStdin,
    pub stdout: std::process::ChildStdout,
    pub stderr: std::process::ChildStderr,
}

/// Starts a long-lived program (an interactive client session).
pub fn spawn_live(
    program: &Path,
    args: &[OsString],
    dir: &Path,
    env: &[(OsString, OsString)],
) -> std::io::Result<(Live, LivePipes)> {
    let mut tries = 0;
    let mut child = loop {
        let mut process = command(program, args, dir, env);
        process
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match spawn_quiet(&mut process) {
            Ok(child) => break child,
            Err(e) if tries < 20 && transient(&e) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e),
        }
    };
    let pipes = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
        (Some(stdin), Some(stdout), Some(stderr)) => LivePipes {
            stdin,
            stdout,
            stderr,
        },
        _ => {
            stop_tree(&mut child);
            return Err(std::io::Error::other("pipes"));
        }
    };
    Ok((
        Live {
            child,
            stopped: false,
        },
        pipes,
    ))
}

impl Live {
    /// The exit code once it has ended: `Some(None)` for an exit without one.
    pub fn try_wait(&mut self) -> Option<Option<i32>> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.code()),
            Ok(None) => None,
            Err(_) => Some(None),
        }
    }

    /// Stops the program and its tree. Safe to call again, and after it has ended.
    pub fn kill(&mut self) {
        if !self.stopped {
            self.stopped = true;
            stop_tree(&mut self.child);
            let _ = self.child.wait();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Starts the program, with the read end(s) of the pipe(s) its output goes into.
fn start_pipes(
    spec: &Spec,
    capture_stderr: bool,
) -> std::io::Result<(
    std::process::Child,
    std::io::PipeReader,
    Option<std::io::PipeReader>,
)> {
    let (stdout_reader, stdout_writer) = std::io::pipe()?;
    let mut process = command(spec.program, spec.args, spec.dir, spec.env);
    process.stdin(if spec.input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let stderr_reader = if capture_stderr {
        let (err_reader, err_writer) = std::io::pipe()?;
        process.stdout(Stdio::from(stdout_writer));
        process.stderr(Stdio::from(err_writer));
        Some(err_reader)
    } else if spec.merge_stderr {
        process.stdout(stdout_writer.try_clone()?);
        process.stderr(Stdio::from(stdout_writer));
        None
    } else {
        process.stdout(Stdio::from(stdout_writer));
        process.stderr(Stdio::null());
        None
    };
    let child = spawn_quiet(&mut process)?;
    // Our copies of the write ends go with the command, or the readers never see the end.
    drop(process);
    Ok((child, stdout_reader, stderr_reader))
}

/// Starts `process`. On Windows, suppresses OS critical-error dialogs on the calling
/// thread while `CreateProcessW` runs so a corrupt or incompatible `.exe` fails with an
/// error code instead of blocking `std`'s global process-spawn lock on a modal dialog.
#[cfg(windows)]
fn spawn_quiet(process: &mut Command) -> std::io::Result<std::process::Child> {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetThreadErrorMode() -> u32;
        fn SetThreadErrorMode(new_mode: u32, old_mode: *mut u32) -> i32;
    }

    struct Restore(Option<u32>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(old) = self.0 {
                let mut ignored = 0u32;
                unsafe {
                    SetThreadErrorMode(old, &mut ignored);
                }
            }
        }
    }

    let mut old = 0u32;
    let changed = unsafe {
        let mode = GetThreadErrorMode() | SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX;
        SetThreadErrorMode(mode, &mut old) != 0
    };
    let _guard = Restore(changed.then_some(old));
    process.spawn()
}

#[cfg(not(windows))]
fn spawn_quiet(process: &mut Command) -> std::io::Result<std::process::Child> {
    process.spawn()
}

/// A failure to start that passes: the program is busy (an update writes it, `ETXTBSY`) or
/// a scanner holds it (Windows `ERROR_SHARING_VIOLATION`).
fn transient(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::ExecutableFileBusy
        || (cfg!(windows) && error.raw_os_error() == Some(32))
}

/// Stops the child and everything it started.
fn stop_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    kill_group(child.id());
    // On Windows this is `taskkill /T`, which needs the child still alive.
    kill_tree(child);
}

/// Kills the child's process group: its own, because it was made the leader.
/// Also reaps what a client that exited left behind. A group that is already
/// gone is not an error.
#[cfg(unix)]
fn kill_group(pid: u32) {
    let kill = ["/bin/kill", "/usr/bin/kill"]
        .into_iter()
        .map(Path::new)
        .find(|path| path.exists());
    if let Some(kill) = kill {
        let _ = Command::new(kill)
            .args(["-9", "--"])
            .arg(format!("-{pid}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_excluded_folder_stays_on_the_path() {
        let base = std::env::temp_dir().join("saio-dirs-outside");
        let [a, b, tools] = ["a", "b", "tools"].map(|name| base.join(name));
        let path = std::env::join_paths([a.join("bin"), b.clone(), tools.clone()]).unwrap();
        assert_eq!(dirs_outside(&path, &[a, b]), std::slice::from_ref(&tools));
    }
    use crate::project::tests::Scratch;

    #[test]
    fn a_program_is_found_only_in_the_dirs_given_and_by_a_bare_name() {
        let dir = Scratch::new("find");
        let name = if cfg!(windows) { "tool.exe" } else { "tool" };
        fs::write(dir.0.join(name), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut mode = fs::metadata(dir.0.join(name)).unwrap().permissions();
            mode.set_mode(0o755);
            fs::set_permissions(dir.0.join(name), mode).unwrap();
        }
        let dirs = vec![dir.0.clone()];
        let found = find_program(&dirs, "tool").unwrap();
        assert_eq!(found.path, dir.0.join(name));
        assert!(!found.shim);
        for odd in [
            "", ".", "..", "../tool", "a/tool", "a\\tool", "tool:x", "t*",
        ] {
            assert!(find_program(&dirs, odd).is_none(), "{odd:?}");
        }
        assert!(find_program(&[], "tool").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_real_executable_wins_over_a_shim_even_in_a_later_dir() {
        let (first, second) = (Scratch::new("shim-a"), Scratch::new("shim-b"));
        fs::write(first.0.join("tool.cmd"), "x").unwrap();
        fs::write(second.0.join("tool.exe"), "x").unwrap();
        let dirs = vec![first.0.clone(), second.0.clone()];
        let found = find_program(&dirs, "tool").unwrap();
        assert_eq!(found.path, second.0.join("tool.exe"));
        let only = find_program(&dirs[..1], "tool").unwrap();
        assert!(only.shim);
    }

    #[test]
    fn the_path_loses_relative_and_project_entries() {
        let (root, other) = (Scratch::new("path-root"), Scratch::new("path-other"));
        let inside = root.0.join("bin");
        fs::create_dir_all(&inside).unwrap();
        let path = std::env::join_paths([
            PathBuf::from("relative"),
            inside,
            other.0.clone(),
            root.0.clone(),
        ])
        .unwrap();
        let dirs = safe_dirs(&path, &normal(&root.0));
        assert_eq!(dirs, vec![other.0.clone()]);
    }

    #[test]
    fn a_broken_executable_fails_promptly_as_not_started() {
        let dir = Scratch::new("broken-exec");
        let exe = dir.0.join(if cfg!(windows) { "bad.exe" } else { "bad" });
        fs::write(
            &exe,
            if cfg!(windows) {
                "not really"
            } else {
                "#!/nonexistent-saio-interpreter\n"
            },
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut mode = fs::metadata(&exe).unwrap().permissions();
            mode.set_mode(0o755);
            fs::set_permissions(&exe, mode).unwrap();
        }
        let spec = Spec {
            program: &exe,
            args: &[],
            dir: &dir.0,
            env: &[],
            input: None,
            merge_stderr: false,
            timeout: Some(Duration::from_secs(5)),
            drain: None,
            stop: &|| None,
        };
        let started = Instant::now();
        let ran = run(&spec, |_| {});
        assert_eq!(ran.end, End::NotStarted);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
