use super::*;

impl Git {
    pub fn new(root: &Path) -> Self {
        let hooks = crate::project::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("saio-empty-hooks");
        Self::with_hooks(root, hooks)
    }

    pub fn with_hooks(root: &Path, hooks: PathBuf) -> Self {
        Self {
            root: root.to_path_buf(),
            root_key: normal(root),
            hooks,
            path: None,
            env: Vec::new(),
            gate: Arc::new(Mutex::new(())),
            trusted: Arc::new(OnceLock::new()),
            trees: Arc::new(Mutex::new(HashMap::new())),
            settings: Settings::from(&ToolPolicy::default()),
        }
    }

    /// A job's policy stays fixed while ownership records and Git locks stay shared.
    pub fn with_policy(&self, policy: &ToolPolicy) -> Self {
        Self {
            settings: Settings::from(policy),
            ..self.clone()
        }
    }

    pub(super) fn settings(&self) -> Settings {
        self.settings.clone()
    }

    /// What a commit, merge or push passes so that no hook runs and nothing is signed,
    /// less what the project's policy allows. `unsigned` is the command's own flag.
    pub(super) fn plain_flags(&self, unsigned: &'static str) -> Vec<&'static str> {
        let settings = self.settings();
        let mut flags = Vec::new();
        if !settings.hooks {
            flags.push("--no-verify");
        }
        if !settings.signing {
            flags.push(unsigned);
        }
        flags
    }

    #[cfg(test)]
    pub fn with_path(mut self, path: OsString) -> Self {
        self.path = Some(path);
        self
    }

    #[cfg(test)]
    pub fn with_env(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    /// The entries of `path` a program may be taken from or started with:
    /// absolute, and not inside the project.
    pub(super) fn safe_dirs(&self, path: &OsStr) -> Vec<PathBuf> {
        process::safe_dirs(path, &self.root_key)
    }

    /// The `PATH` children start with: what the operator's PATH holds, less
    /// the entries that are relative or inside the project.
    fn clean_path(&self) -> Option<OsString> {
        process::clean_path(&std::env::var_os("PATH")?, &self.root_key)
    }

    /// `git` or `gh` on the PATH. Relative entries, and entries inside the
    /// project, are skipped: the project must not be able to supply the program.
    pub(super) fn find(&self, name: &str) -> Option<PathBuf> {
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        };
        self.safe_dirs(&path)
            .into_iter()
            .map(|dir| dir.join(&file))
            .find(|candidate| process::is_program(candidate))
    }

    /// The settings that would let the repository run code, overridden, less what the
    /// project's policy allows: its hooks, and its signing programs. `None` when the
    /// empty hooks folder is needed and not usable.
    pub(super) fn neutral(&self) -> Option<Vec<(String, String)>> {
        let settings = self.settings();
        let mut pairs = Vec::new();
        if !settings.hooks {
            // An empty folder of ours. If anything got into it, git is not run at all.
            let hooks = &self.hooks;
            let linked = fs::symlink_metadata(hooks).is_ok_and(|m| m.file_type().is_symlink());
            if linked || fs::create_dir_all(hooks).is_err() {
                return None;
            }
            if fs::read_dir(hooks).ok()?.next().is_some() {
                return None;
            }
            pairs.push((
                "core.hooksPath".to_owned(),
                hooks.to_string_lossy().into_owned(),
            ));
        }
        let fixed = [
            ("core.fsmonitor", "false"),
            ("protocol.ext.allow", "never"),
            // Merges never verify signatures.
            ("merge.verifysignatures", "false"),
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
        ];
        // Nothing is signed, and no program may be named for it.
        let unsigned = [
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("push.gpgsign", "false"),
            ("gpg.program", ""),
            ("gpg.openpgp.program", ""),
            ("gpg.x509.program", ""),
            ("gpg.ssh.program", ""),
            ("gpg.ssh.defaultkeycommand", ""),
        ];
        let signing: &[(&str, &str)] = if settings.signing { &[] } else { &unsigned };
        pairs.extend(
            fixed
                .iter()
                .chain(signing)
                .map(|(k, v)| (k.to_string(), v.to_string())),
        );
        Some(pairs)
    }

    /// Runs `program`.
    pub(super) fn exec(
        &self,
        program: &Path,
        dir: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<Done, Why> {
        let gh = program.file_stem().is_some_and(|name| name == "gh");
        let extra: &[&str] = if gh { INHERIT_GH } else { &[] };
        let mut vars = process::inherit(&[INHERIT, extra].concat(), &|name| std::env::var_os(name));
        if let Some(path) = self.clean_path() {
            vars.push(("PATH".into(), path));
        }
        vars.push(("NoDefaultCurrentDirectoryInExePath".into(), "1".into()));
        vars.extend(self.env.iter().cloned());
        vars.extend(env.iter().cloned());
        if gh {
            return Self::exec_with_stderr(program, dir, args, &vars, input, timeout);
        }
        // Only the first `OUTPUT_LIMIT` bytes are kept, and what is past them is noted.
        let kept = Arc::new(Mutex::new((Vec::<u8>::new(), false)));
        let sink = kept.clone();
        let spec = Spec {
            program,
            args,
            dir,
            env: &vars,
            input,
            merge_stderr: false,
            timeout: Some(timeout),
            drain: None,
            stop: &|| None,
        };
        let ran = process::run(&spec, move |chunk| {
            let mut state = sink.lock().unwrap_or_else(|e| e.into_inner());
            let room = (OUTPUT_LIMIT as usize).saturating_sub(state.0.len());
            let take = room.min(chunk.len());
            state.0.extend_from_slice(&chunk[..take]);
            state.1 |= take < chunk.len();
        });
        match ran.end {
            End::NotStarted => Err(Why::Spawn),
            End::Timeout | End::Stopped(_) => Err(Why::Timeout),
            End::Exit(code) => {
                // Output that never ended (a grandchild holds the pipe) is not trusted.
                let (bytes, truncated) = if ran.drained {
                    std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()))
                } else {
                    Default::default()
                };
                Ok(Done {
                    code,
                    stdout: String::from_utf8_lossy(&bytes).into_owned(),
                    stderr: String::new(),
                    truncated,
                })
            }
        }
    }

    /// Runs `program` keeping bounded `stdout` and `stderr` on separate pipes so JSON output
    /// stays clean while callers can inspect error messages (such as `gh pr checks` reporting
    /// that no checks exist yet).
    fn exec_with_stderr(
        program: &Path,
        dir: &Path,
        args: &[OsString],
        vars: &[(OsString, OsString)],
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<Done, Why> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::mpsc;
        use std::time::Instant;

        struct BoundedPipe {
            kept: Arc<Mutex<(Vec<u8>, bool)>>,
            finished: mpsc::Receiver<()>,
            clock: Instant,
            waiting: Arc<AtomicU64>,
        }

        fn spawn_reader(mut pipe: impl Read + Send + 'static, limit: usize) -> BoundedPipe {
            let kept = Arc::new(Mutex::new((Vec::<u8>::new(), false)));
            let sink = kept.clone();
            let (done, finished) = mpsc::channel();
            let clock = Instant::now();
            let waiting = Arc::new(AtomicU64::new(0));
            let marker = waiting.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 16 * 1024];
                loop {
                    marker.store(clock.elapsed().as_millis() as u64 + 1, Ordering::SeqCst);
                    let read = pipe.read(&mut buffer);
                    marker.store(0, Ordering::SeqCst);
                    match read {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut state = sink.lock().unwrap_or_else(|e| e.into_inner());
                            let room = limit.saturating_sub(state.0.len());
                            let take = room.min(n);
                            state.0.extend_from_slice(&buffer[..take]);
                            state.1 |= take < n;
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                let _ = done.send(());
            });
            BoundedPipe {
                kept,
                finished,
                clock,
                waiting,
            }
        }

        fn drain(pipe: &BoundedPipe, limit: Instant) -> bool {
            let idle = Duration::from_secs(1);
            loop {
                match pipe.finished.recv_timeout(Duration::from_millis(25)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    _ => return true,
                }
                let since = pipe.waiting.load(Ordering::SeqCst);
                let now = pipe.clock.elapsed().as_millis() as u64 + 1;
                if since != 0 && now.saturating_sub(since) >= idle.as_millis() as u64 {
                    return true;
                }
                if Instant::now() >= limit {
                    return false;
                }
            }
        }

        let (mut live, pipes) =
            process::spawn_live(program, args, dir, vars).map_err(|_| Why::Spawn)?;
        if let Some(text) = input {
            let text = text.to_owned();
            let mut stdin = pipes.stdin;
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        } else {
            drop(pipes.stdin);
        }
        let stdout_pipe = spawn_reader(pipes.stdout, OUTPUT_LIMIT as usize);
        let stderr_pipe = spawn_reader(pipes.stderr, STDERR_LIMIT);

        let deadline = Instant::now() + timeout;
        let code = loop {
            if let Some(code) = live.try_wait() {
                break code;
            }
            if Instant::now() >= deadline {
                live.kill();
                return Err(Why::Timeout);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(500));
        let wait_limit = Instant::now() + wait;
        let stdout_drained = drain(&stdout_pipe, wait_limit);
        let stderr_drained = drain(&stderr_pipe, wait_limit);

        let (bytes, truncated) = if stdout_drained {
            std::mem::take(&mut *stdout_pipe.kept.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            Default::default()
        };
        let (err_bytes, _) = if stderr_drained {
            std::mem::take(&mut *stderr_pipe.kept.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            Default::default()
        };
        Ok(Done {
            code,
            stdout: String::from_utf8_lossy(&bytes).into_owned(),
            stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
            truncated,
        })
    }

    /// The settings and variables every `git` starts with.
    pub(super) fn base(&self, tree: Option<&Tree>, identity: Option<&Author>) -> Option<Base> {
        let mut env: Vec<(OsString, OsString)> = vec![
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ASKPASS".into(), "".into()),
            ("GIT_ATTR_SOURCE".into(), EMPTY_TREE.into()),
            ("GIT_ALLOW_PROTOCOL".into(), PROTOCOLS.into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
            ("GIT_MERGE_AUTOEDIT".into(), "no".into()),
        ];
        if let Some(tree) = tree {
            // Whatever the worktree's `.git` file says, this is the repository used.
            env.push(("GIT_DIR".into(), tree.git_dir.clone().into_os_string()));
        }
        if let Some(who) = identity {
            for (name, value) in [
                ("GIT_AUTHOR_NAME", &who.name),
                ("GIT_AUTHOR_EMAIL", &who.email),
                ("GIT_COMMITTER_NAME", &who.name),
                ("GIT_COMMITTER_EMAIL", &who.email),
            ] {
                env.push((name.into(), value.into()));
            }
        }
        Some(Base {
            pairs: self.neutral()?,
            env,
        })
    }

    /// `git <args>` in `dir`.
    pub(super) fn try_git(&self, dir: &Path, args: &[&str], opts: Opts) -> Result<Done, Why> {
        let program = self.find("git").ok_or(Why::Missing)?;
        let mut base = self.base(opts.tree, opts.identity).ok_or(Why::Unsafe)?;
        if opts.tree.is_some() {
            base.env
                .push(("GIT_WORK_TREE".into(), dir.as_os_str().to_owned()));
        }
        let mut pairs = base.pairs.clone();
        let mut credential_keys: Vec<String> = Vec::new();
        if args
            .first()
            .is_some_and(|command| CHECKED.contains(command))
        {
            let keys = self.local_keys(&program, dir, &base.pairs, &base.env)?;
            pairs.extend(repo_pairs(&keys, &safe_driver(&program)?));
            credential_keys = keys.into_iter().filter(|k| is_helper_key(k)).collect();
        }
        let mut env = base.env;
        if opts.network {
            let trusted = self.trusted();
            // The repository's own helpers are replaced by the operator's.
            credential_keys.push("credential.helper".into());
            credential_keys.extend(trusted.helpers.iter().map(|(k, _)| k.clone()));
            // Every list is reset before any helper is added: an empty value clears the
            // helpers collected so far, scoped ones too, so a late reset would drop the
            // operator's own.
            let mut seen: Vec<String> = Vec::new();
            for key in credential_keys {
                if !seen.contains(&key) {
                    pairs.push((key.clone(), String::new()));
                    seen.push(key);
                }
            }
            pairs.extend(trusted.helpers.iter().cloned());
            let ssh = trusted.ssh.as_deref().unwrap_or("ssh");
            env.push(("GIT_SSH_COMMAND".into(), ssh.into()));
        }
        let mut all = config_args(&pairs);
        all.extend(args.iter().map(OsString::from));
        let timeout = opts.timeout.unwrap_or(if opts.network {
            NETWORK_TIMEOUT
        } else {
            LOCAL_TIMEOUT
        });
        self.exec(&program, dir, &all, &env, opts.input, timeout)
    }

    /// The configuration keys the repository itself defines: its own file, what that
    /// includes, and the worktree's. The operator's user and system files are theirs.
    pub(super) fn local_keys(
        &self,
        program: &Path,
        dir: &Path,
        base: &[(String, String)],
        env: &[(OsString, OsString)],
    ) -> Result<Vec<String>, Why> {
        let mut args = config_args(base);
        args.extend(
            [
                "config",
                "--show-scope",
                "--includes",
                "--list",
                "--name-only",
            ]
            .map(OsString::from),
        );
        let done = self.exec(program, dir, &args, env, None, LOCAL_TIMEOUT)?;
        if done.truncated {
            // More settings than can be checked: do not guess which are missing.
            return Err(Why::Unsafe);
        }
        Ok(done
            .stdout
            .lines()
            .filter_map(|line| {
                let (scope, key) = line.split_once('\t')?;
                matches!(scope, "local" | "worktree").then(|| key.to_owned())
            })
            .collect())
    }

    pub(super) fn git_with(
        &self,
        dir: &Path,
        args: &[&str],
        identity: Option<&Author>,
        network: bool,
    ) -> Option<Done> {
        let opts = Opts {
            identity,
            network,
            ..Opts::default()
        };
        self.try_git(dir, args, opts).ok()
    }

    pub(super) fn git(&self, dir: &Path, args: &[&str]) -> Option<Done> {
        self.git_with(dir, args, None, false)
    }

    pub(super) fn git_ok(&self, dir: &Path, args: &[&str]) -> bool {
        self.git(dir, args).is_some_and(|d| d.success())
    }

    /// The operator's own credential helpers (also the ones for one URL, as
    /// `gh auth setup-git` writes them) and ssh command. Asked with an explicit
    /// scope and from a folder that is not a repository, so nothing the
    /// repository says is read.
    pub(super) fn trusted(&self) -> &Trusted {
        self.trusted.get_or_init(|| {
            let neutral = std::env::temp_dir();
            let mut helpers = Vec::new();
            let mut ssh = None;
            for scope in ["--system", "--global"] {
                let ask = |args: &[&str]| self.try_git(&neutral, args, Opts::default()).ok();
                let listed = ask(&[
                    "config",
                    scope,
                    "--includes",
                    "--null",
                    "--get-regexp",
                    r"^credential\..*helper$",
                ]);
                for entry in listed.iter().flat_map(|d| d.stdout.split('\0')) {
                    let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
                    if is_helper_key(key) && !value.is_empty() {
                        helpers.push((key.to_owned(), value.to_owned()));
                    }
                }
                let command = ask(&[
                    "config",
                    scope,
                    "--includes",
                    "--get-all",
                    "core.sshCommand",
                ]);
                let last = command.iter().flat_map(|d| d.stdout.lines()).last();
                ssh = last
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .or(ssh);
            }
            Trusted { helpers, ssh }
        })
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn has_branch(&self, branch: &str) -> bool {
        is_safe_branch(branch)
            && self.git_ok(
                &self.root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
    }

    /// The commit the local `branch` is at. The caller has checked the name.
    pub(super) fn branch_tip(&self, branch: &str) -> Option<String> {
        let reference = format!("refs/heads/{branch}^{{commit}}");
        self.git(
            &self.root,
            &["rev-parse", "--verify", "--quiet", &reference],
        )
        .filter(Done::success)
        .map(|done| done.stdout.trim().to_owned())
    }

    pub(super) fn trees_dir(&self) -> PathBuf {
        self.root.join(crate::project::DIR).join("worktrees")
    }

    /// The folder of a worktree, with the folders above it made. Refuses a link
    /// anywhere on the way, so a worktree can never land outside `.saio/worktrees`.
    pub(super) fn tree_dir(&self, run_id: &str, name: &str) -> Result<PathBuf, Failure> {
        if !is_safe_name(run_id) || !is_safe_name(name) {
            return Err("worktree_failed");
        }
        if !plain_dir(&self.root.join(crate::project::DIR)) {
            return Err("worktree_failed");
        }
        let base = self.trees_dir();
        let run_dir = base.join(run_id);
        for folder in [&base, &run_dir] {
            match fs::symlink_metadata(folder) {
                Ok(meta) if is_link(&meta) || !meta.is_dir() => {
                    return Err("worktree_failed");
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(folder).map_err(|_| "worktree_failed")?;
                }
                Err(_) => return Err("worktree_failed"),
            }
        }
        Ok(run_dir.join(name))
    }

    /// `dir` is a worktree of ours: inside `.saio/worktrees`, with no `..`.
    pub(super) fn check_tree(&self, dir: &Path) -> Result<(), Failure> {
        let inside = dir.starts_with(self.trees_dir())
            && !dir.components().any(|c| c == Component::ParentDir);
        let mut ancestors = dir.ancestors().take_while(|path| *path != self.root);
        if inside && ancestors.all(plain_dir) {
            Ok(())
        } else {
            Err("worktree_failed")
        }
    }

    /// Notes how a worktree was made, right after Git made it.
    pub(super) fn register(&self, dir: &Path, branch: Option<&str>) -> Result<(), Failure> {
        let ask = |args: &[&str]| {
            self.git(dir, args)
                .filter(Done::success)
                .map(|d| d.stdout.trim().to_owned())
                .ok_or("worktree_failed")
        };
        let git_dir = PathBuf::from(ask(&["rev-parse", "--absolute-git-dir"])?);
        let common = PathBuf::from(ask(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ])?);
        // A linked worktree's Git folder sits in `worktrees` of the project's own.
        let parent = git_dir.parent().map(normal);
        if parent != Some(normal(&common.join("worktrees")))
            || normal(&common) != normal(&self.root.join(".git"))
        {
            return Err("worktree_failed");
        }
        let dot_git = worktree_pointer(&dir.join(".git"))?;
        let tree = Tree {
            git_dir,
            dot_git,
            branch: branch.map(str::to_owned),
        };
        self.remember_tree(dir, tree);
        Ok(())
    }

    pub(super) fn remember_tree(&self, dir: &Path, tree: Tree) {
        self.trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(normal(dir), tree);
    }

    /// Restores the registration from the checkpoint without trusting a replacement `.git` file.
    pub(super) fn restore_tree(
        &self,
        dir: &Path,
        branch: &str,
        dot_git: &str,
    ) -> Result<Tree, Failure> {
        self.check_tree(dir)?;
        let dot_git_path = dir.join(".git");
        if worktree_pointer(&dot_git_path)? != dot_git {
            return Err("worktree_failed");
        }
        let pointer = dot_git.strip_prefix("gitdir: ").ok_or("worktree_failed")?;
        let target = pointer_path(dir, pointer);
        let common = self.root.join(".git");
        let worktrees = common.join("worktrees");
        let git_dir = worktrees.join(target.file_name().ok_or("worktree_failed")?);
        if ![&common, &worktrees, &git_dir]
            .into_iter()
            .all(|path| plain_dir(path))
            || normal(&target) != normal(&git_dir)
            || normal(&pointer_path(
                &git_dir,
                &worktree_pointer(&git_dir.join("commondir"))?,
            )) != normal(&common)
            || normal(&pointer_path(
                &git_dir,
                &worktree_pointer(&git_dir.join("gitdir"))?,
            )) != normal(&dot_git_path)
        {
            return Err("worktree_failed");
        }
        let tree = Tree {
            git_dir,
            dot_git: dot_git.to_owned(),
            branch: Some(branch.to_owned()),
        };
        self.check_tree_identity(dir, &tree)?;
        Ok(tree)
    }

    /// The worktree at `dir` as it was made, if it still is that: the same Git
    /// folder, the same `.git` file, on the same branch. An agent can change
    /// them, and a commit must never land anywhere else.
    pub(super) fn tree(&self, dir: &Path) -> Result<Tree, Failure> {
        self.check_tree(dir)?;
        let found = self
            .trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&normal(dir))
            .cloned();
        let tree = found.ok_or("worktree_failed")?;
        self.check_tree_identity(dir, &tree)?;
        Ok(tree)
    }

    fn check_tree_identity(&self, dir: &Path, tree: &Tree) -> Result<(), Failure> {
        if worktree_pointer(&dir.join(".git"))? != tree.dot_git {
            return Err("worktree_failed");
        }
        let opts = Opts {
            tree: Some(tree),
            ..Opts::default()
        };
        let head = self
            .try_git(dir, &["symbolic-ref", "-q", "HEAD"], opts)
            .map_err(|_| "worktree_failed")?;
        let on = head.success().then(|| head.stdout.trim().to_owned());
        let wanted = tree.branch.as_ref().map(|b| format!("refs/heads/{b}"));
        if on != wanted {
            return Err("worktree_failed");
        }
        Ok(())
    }

    /// The project checkout itself, named exactly as the project is, or the owned worktree
    /// at `dir`. Anything else is refused, a path that only leads back to the project too.
    pub(super) fn root_or_tree(&self, dir: &Path) -> Result<(PathBuf, Option<Tree>), Failure> {
        if dir == self.root {
            Ok((self.root.clone(), None))
        } else {
            Ok((dir.to_path_buf(), Some(self.tree(dir)?)))
        }
    }

    /// `git <args>` in the project checkout (`tree` is `None`) or in an owned worktree.
    pub(super) fn on(&self, dir: &Path, tree: Option<&Tree>, args: &[&str]) -> Option<Done> {
        let opts = Opts {
            tree,
            ..Opts::default()
        };
        self.try_git(dir, args, opts).ok()
    }

    pub(super) fn in_tree(
        &self,
        dir: &Path,
        tree: &Tree,
        args: &[&str],
        identity: Option<&Author>,
    ) -> Option<Done> {
        let opts = Opts {
            identity,
            tree: Some(tree),
            ..Opts::default()
        };
        self.try_git(dir, args, opts).ok()
    }

    /// Removes a worktree and what is left of its folder. Branches stay. A link
    /// is removed as a link, and never followed.
    pub(super) fn drop_tree(&self, dir: &Path) {
        if let Ok(meta) = fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                let _ = fs::remove_dir(dir).or_else(|_| fs::remove_file(dir));
            } else {
                // `remove_dir_all` does not follow links inside either.
                let _ = fs::remove_dir_all(dir);
            }
        }
        self.trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&normal(dir));
        let _ = self.git(&self.root, &["worktree", "prune"]);
    }

    /// Makes `branch` free to be reset: an earlier worktree of ours that has it
    /// checked out (the first Integration node's) is removed. The project's own
    /// worktree never is.
    pub(super) fn free_branch(&self, branch: &str) -> Result<(), Failure> {
        let listed = self
            .git(&self.root, &["worktree", "list", "--porcelain"])
            .filter(|d| d.success() && !d.truncated)
            .ok_or("worktree_failed")?;
        let wanted = format!("branch refs/heads/{branch}");
        let mut at: Option<PathBuf> = None;
        for line in listed.stdout.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                at = Some(PathBuf::from(path));
            } else if line == wanted {
                let path = at.clone().ok_or("worktree_failed")?;
                if !normal(&path).starts_with(normal(&self.trees_dir())) {
                    return Err("worktree_failed");
                }
                self.drop_tree(&path);
            }
        }
        Ok(())
    }

    /// Merges `branch` into the worktree at `dir`. A conflict is aborted.
    pub(super) fn merge(&self, dir: &Path, branch: &str) -> Result<(), Failure> {
        if self.merge_leaving_conflicts(dir, branch)? {
            return Ok(());
        }
        self.abort_merge(dir)?;
        Err("merge_conflict")
    }

    pub(super) fn abort_merge(&self, dir: &Path) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        match self.in_tree(dir, &tree, &["merge", "--abort"], None) {
            Some(done) if done.success() => Ok(()),
            _ => Err("git_failed"),
        }
    }

    /// Merges `branch` into the worktree at `dir`. `false` when the merge stopped and is
    /// still open there.
    pub(super) fn merge_leaving_conflicts(
        &self,
        dir: &Path,
        branch: &str,
    ) -> Result<bool, Failure> {
        let tree = self.tree(dir)?;
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let message = format!("saio: merge {branch}");
        let reference = format!("refs/heads/{branch}");
        let mut args = vec!["merge", "--no-ff", "--no-edit", "--no-verify-signatures"];
        args.extend(self.plain_flags("--no-gpg-sign"));
        args.extend(["--quiet", "-m", &message, &reference]);
        let merged = self.in_tree(dir, &tree, &args, Some(&who));
        if merged.is_some_and(|d| d.success()) {
            return Ok(true);
        }
        let probe = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD"];
        let conflicted = self
            .in_tree(dir, &tree, &probe, None)
            .is_some_and(|d| d.success());
        if conflicted {
            Ok(false)
        } else {
            Err("git_failed")
        }
    }

    /// Where the policy's remote fetches from, or pushes to. The remote is used by its URL,
    /// and the programs it runs on the other side are named on the command line,
    /// because `remote.<name>.uploadpack`, `receivepack` and `vcs` in the repository's
    /// own configuration would run code, and cannot be overridden by a later setting.
    /// A URL that names a transport helper (`<helper>::<address>`) is refused with
    /// `failed`, and a remote name that is not safe with `remote_invalid`.
    pub(super) fn remote_url(&self, push: bool, failed: Failure) -> Result<String, Failure> {
        let remote = self.settings().remote;
        if !is_safe_remote(&remote) {
            return Err("remote_invalid");
        }
        let mut args = vec!["remote", "get-url"];
        if push {
            args.push("--push");
        }
        args.extend(["--", &remote]);
        let done = self
            .git(&self.root, &args)
            .filter(|d| d.success() && !d.truncated)
            .ok_or(failed)?;
        let url = done.stdout.trim().to_owned();
        let odd = url.is_empty()
            || url.starts_with('-')
            || url.contains("::")
            || url.contains(char::is_control);
        if odd { Err(failed) } else { Ok(url) }
    }

    /// The commit `branch` is at on the remote, `None` when the remote has no such branch.
    pub(super) fn remote_tip(&self, branch: &str) -> Result<Option<String>, Failure> {
        let url = self.remote_url(true, "remote_failed")?;
        self.remote_tip_at(branch, &url)
    }

    /// The tip at the exact destination a push will use, including a separate push URL.
    pub(super) fn remote_tip_at(&self, branch: &str, url: &str) -> Result<Option<String>, Failure> {
        let reference = format!("refs/heads/{branch}");
        let args = [
            "ls-remote",
            "--exit-code",
            "--heads",
            "--upload-pack=git-upload-pack",
            "--",
            url,
            &reference,
        ];
        let done = self
            .git_with(&self.root, &args, None, true)
            .ok_or("remote_failed")?;
        match done.code {
            // Exit 2: reachable, and no such branch.
            Some(2) => Ok(None),
            Some(0) if !done.truncated => {
                // The pattern also matches longer names that end the same way, so
                // only a line for exactly this ref counts.
                Ok(done.stdout.lines().find_map(|line| {
                    let (sha, name) = line.split_once(['\t', ' '])?;
                    (name.trim() == reference && is_commit_id(sha)).then(|| sha.to_owned())
                }))
            }
            _ => Err("remote_failed"),
        }
    }

    pub(super) fn program_missing(&self, name: &str) -> bool {
        self.find(name).is_none()
    }

    pub(super) fn head_within(&self, timeout: Duration) -> Result<String, Why> {
        let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let opts = Opts {
            timeout: Some(timeout),
            ..Opts::default()
        };
        let done = self.try_git(&self.root, &args, opts)?;
        let head = done.stdout.trim();
        if done.success() && is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err(Why::Spawn)
        }
    }

    /// Reads may target the project checkout or an owned, revalidated worktree.
    pub(super) fn changes_tree(&self, dir: &Path, base: &str) -> Result<Option<Tree>, Failure> {
        if normal(dir) == self.root_key {
            if base != "HEAD" {
                return Err("git_failed");
            }
            self.inspect()?;
            Ok(None)
        } else if is_commit_id(base) {
            self.tree(dir).map(Some)
        } else {
            Err("git_failed")
        }
    }

    pub(super) fn read_git(
        &self,
        dir: &Path,
        tree: Option<&Tree>,
        args: &[&str],
    ) -> Result<Done, Failure> {
        self.try_git(
            dir,
            args,
            Opts {
                tree,
                ..Opts::default()
            },
        )
        .map_err(Why::code)
    }

    pub(super) fn untracked(&self, dir: &Path, tree: Option<&Tree>) -> Result<Done, Failure> {
        let done = self.read_git(
            dir,
            tree,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        if !done.success() {
            return Err("git_failed");
        }
        Ok(done)
    }

    pub(super) fn checked_file(&self, dir: &Path, path: &str) -> Result<(), Failure> {
        if path.is_empty() || path.contains(['\\', ':']) {
            return Err("unsafe_path");
        }
        let mut at = dir.to_path_buf();
        let parts: Vec<_> = Path::new(path).components().collect();
        for (i, part) in parts.iter().enumerate() {
            let Component::Normal(name) = part else {
                return Err("unsafe_path");
            };
            if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".saio") {
                return Err("unsafe_path");
            }
            at.push(name);
            // The final symlink is diffed as a link; never traverse a directory link.
            if i + 1 < parts.len() && fs::symlink_metadata(&at).is_ok_and(|m| is_link(&m)) {
                return Err("unsafe_path");
            }
        }
        if fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return Err("unsafe_path");
        }
        Ok(())
    }

    pub(super) fn new_file_diff(
        &self,
        dir: &Path,
        tree: Option<&Tree>,
        path: &str,
        stat: bool,
    ) -> Result<Done, Failure> {
        self.checked_file(dir, path)?;
        let format = if stat { "--numstat" } else { "--patch" };
        let done = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                format,
                "-z",
                "--",
                "/dev/null",
                path,
            ],
        )?;
        if !matches!(done.code, Some(0 | 1)) {
            return Err("git_failed");
        }
        Ok(done)
    }
}
