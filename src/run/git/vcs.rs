use super::*;

impl Vcs for Git {
    fn branch_head(&self, branch: &str) -> Result<String, Failure> {
        if !is_safe_branch(branch) {
            return Err("git_failed");
        }
        let reference = format!("refs/heads/{branch}");
        let done = self.read_git(&self.root, None, &["rev-parse", "--verify", &reference])?;
        let head = done.stdout.trim();
        if done.success() && !done.truncated && is_commit_id(head) {
            Ok(head.to_owned())
        } else {
            Err("git_failed")
        }
    }

    fn current_branch(&self) -> Result<Option<String>, Failure> {
        let done = self.read_git(&self.root, None, &["symbolic-ref", "--quiet", "HEAD"])?;
        match done.code {
            Some(0) if !done.truncated => done
                .stdout
                .trim()
                .strip_prefix("refs/heads/")
                .map(|branch| Some(branch.to_owned()))
                .ok_or("git_failed"),
            Some(1) => Ok(None),
            _ => Err("git_failed"),
        }
    }

    fn changes(&self, dir: &Path, base: &str) -> Result<Changes, Failure> {
        let _gate = self.lock();
        let tree = self.changes_tree(dir, base)?;
        let tree = tree.as_ref();
        let names = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-status",
                "-z",
                base,
                "--",
            ],
        )?;
        let stats = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--numstat",
                "-z",
                base,
                "--",
            ],
        )?;
        if !names.success() || !stats.success() {
            return Err("git_failed");
        }
        let mut kinds = HashMap::new();
        let mut fields = names.nul_fields();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            let kind = match status {
                "A" => FileChangeKind::Created,
                "D" => FileChangeKind::Deleted,
                _ => FileChangeKind::Modified,
            };
            kinds.insert(path, kind);
        }
        let redactor = default_redactor();
        let mut changes = Changes {
            files: Vec::new(),
            truncated: names.truncated || stats.truncated,
        };
        for stat in stats.nul_fields() {
            let mut fields = stat.splitn(3, '\t');
            let (Some(add), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(kind) = kinds.get(path) else {
                continue;
            };
            changes.files.push(ChangedFile {
                path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
                kind: *kind,
                additions: add.parse().unwrap_or(0),
                deletions: del.parse().unwrap_or(0),
            });
        }
        let untracked = self.untracked(dir, tree)?;
        changes.truncated |= untracked.truncated;
        // One Git process per untracked file runs on the supervisor thread, so only the first
        // few are counted. The rest are listed without counts and the list is marked cut.
        let mut counted = 0;
        for path in untracked.nul_fields() {
            if changes.files.iter().any(|file| file.path == path) {
                continue;
            }
            // A nested repository (`sub/`) or an odd name has no diff, but it must never
            // make the whole list fail: it is listed with no counts.
            let stat = if counted < UNTRACKED_STAT_LIMIT {
                counted += 1;
                self.new_file_diff(dir, tree, path, true).ok()
            } else {
                changes.truncated = true;
                None
            };
            if let Some(stat) = &stat {
                changes.truncated |= stat.truncated;
            }
            changes.files.push(ChangedFile {
                path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
                kind: FileChangeKind::Created,
                additions: stat
                    .and_then(|s| s.stdout.split('\t').next()?.parse().ok())
                    .unwrap_or(0),
                deletions: 0,
            });
        }
        changes.files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(changes)
    }

    fn file_diff(&self, dir: &Path, base: &str, path: &str) -> Result<FileDiff, Failure> {
        let _gate = self.lock();
        let tree = self.changes_tree(dir, base)?;
        let tree = tree.as_ref();
        self.checked_file(dir, path)?;
        if !dir.join(path).exists() {
            let object = format!("{base}:{path}");
            let kind = self.read_git(dir, tree, &["cat-file", "-t", &object])?;
            if kind.success() && kind.stdout.trim() == "tree" {
                return Err("unsafe_path");
            }
        }
        let literal = format!(":(literal){path}");
        let mut done = self.read_git(
            dir,
            tree,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--no-color",
                base,
                "--",
                &literal,
            ],
        )?;
        if !done.success() {
            return Err("git_failed");
        }
        if done.stdout.is_empty() {
            let untracked = self.read_git(
                dir,
                tree,
                &[
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    &literal,
                ],
            )?;
            if !untracked.success() || untracked.truncated {
                return Err("git_failed");
            }
            if untracked.nul_fields().any(|p| p == path) {
                done = self.new_file_diff(dir, tree, path, false)?;
            }
        }
        let redactor = default_redactor();
        // Only a line feed starts a line of a diff. Any other break would let the rest of an
        // added line pass for a removed one.
        let text = done.stdout.replace("\r\n", "\n");
        let text = text.replace(['\r', '\u{2028}', '\u{2029}'], "\u{240d}");
        Ok(FileDiff {
            path: sanitize_line(&redactor, path, OUTPUT_LIMIT as usize),
            text: sanitize_multiline(&redactor, &text, OUTPUT_LIMIT as usize),
            truncated: done.truncated,
        })
    }

    fn commit_message(&self, dir: &Path, author: &Author, message: &str) -> Result<bool, Failure> {
        let _gate = self.lock();
        let (dir, tree) = self.root_or_tree(dir)?;
        let (dir, tree) = (dir.as_path(), tree.as_ref());
        if !self
            .on(dir, tree, &["add", "-A"])
            .is_some_and(|d| d.success())
        {
            return Err("commit_failed");
        }
        let staged = self.on(
            dir,
            tree,
            &[
                "diff-index",
                "--no-ext-diff",
                "--no-textconv",
                "--cached",
                "--quiet",
                "HEAD",
                "--",
            ],
        );
        match staged.and_then(|d| d.code) {
            Some(0) => return Ok(false),
            Some(1) => {}
            _ => return Err("commit_failed"),
        }
        let message = sanitize_multiline(&default_redactor(), message, 4000);
        let opts = Opts {
            tree,
            identity: Some(author),
            input: Some(&message),
            ..Opts::default()
        };
        let mut args = vec!["commit"];
        args.extend(self.plain_flags("--no-gpg-sign"));
        args.extend(["--quiet", "-F", "-"]);
        let done = self
            .try_git(dir, &args, opts)
            .map_err(|_| "commit_failed")?;
        if done.success() {
            Ok(true)
        } else {
            Err("commit_failed")
        }
    }

    fn merge_into_base(
        &self,
        dir: &Path,
        branch: &str,
        base_branch: &str,
    ) -> Result<Merged, Failure> {
        if !is_safe_branch(branch) || !is_safe_branch(base_branch) {
            return Err("merge_base_moved");
        }
        let _gate = self.lock();
        let tree = self.tree(dir)?;
        if tree.branch.as_deref() != Some(branch) {
            return Err("worktree_failed");
        }
        if self.current_branch()?.as_deref() != Some(base_branch) {
            return Err("merge_base_moved");
        }
        let git_dir = self.read_git(&self.root, None, &["rev-parse", "--absolute-git-dir"])?;
        if !git_dir.success() || git_dir.truncated {
            return Err("git_failed");
        }
        let git_dir = PathBuf::from(git_dir.stdout.trim());
        if ["MERGE_HEAD", "rebase-merge", "rebase-apply"]
            .iter()
            .any(|name| fs::symlink_metadata(git_dir.join(name)).is_ok())
        {
            return Err("merge_base_moved");
        }
        let status = self.read_git(
            &self.root,
            None,
            &["status", "--porcelain", "--untracked-files=all"],
        )?;
        if !status.success() {
            return Err("git_failed");
        }
        if status.truncated || !status.stdout.is_empty() {
            return Err("merge_base_dirty");
        }
        let reference = format!("refs/heads/{branch}");
        let ancestor = self.read_git(
            &self.root,
            None,
            &["merge-base", "--is-ancestor", &reference, "HEAD"],
        )?;
        match ancestor.code {
            Some(0) => return Ok(Merged::UpToDate),
            Some(1) => {}
            _ => return Err("git_failed"),
        }
        // Detect conflicts without rewriting clean checkout bytes (including line endings).
        let preview = self.read_git(
            &self.root,
            None,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                "HEAD",
                &reference,
            ],
        )?;
        match preview.code {
            Some(0) => {}
            Some(1) => return Err("merge_conflict"),
            _ => return Err("git_failed"),
        }
        // The checkout is clean, so a file the merge adds that already exists there is an
        // ignored one, and Git would overwrite it without a word (`--no-overwrite-ignore`
        // is not honoured by the ort strategy). Refuse before touching anything.
        let result = preview.stdout.lines().next().unwrap_or_default().trim();
        if result.is_empty() || result.starts_with('-') || preview.truncated {
            return Err("git_failed");
        }
        let added = self.read_git(
            &self.root,
            None,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "--diff-filter=A",
                "-z",
                "HEAD",
                result,
                "--",
            ],
        )?;
        if !added.success() || added.truncated {
            return Err("git_failed");
        }
        if added
            .stdout
            .split('\0')
            .filter(|p| !p.is_empty())
            .any(|p| fs::symlink_metadata(self.root.join(p)).is_ok())
        {
            return Err("merge_base_dirty");
        }
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let message = format!("saio: merge {branch}");
        let mut args = vec![
            "merge",
            "--no-ff",
            "--no-edit",
            "--no-overwrite-ignore",
            "--strategy=ort",
            "--no-verify-signatures",
        ];
        args.extend(self.plain_flags("--no-gpg-sign"));
        args.extend(["--quiet", "-m", &message, &reference]);
        let merged = self.git_with(&self.root, &args, Some(&who), false);
        if merged.is_some_and(|d| d.success()) {
            return Ok(Merged::Done { head: self.head()? });
        }
        if self.git_ok(
            &self.root,
            &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"],
        ) {
            if !self.git_ok(&self.root, &["merge", "--abort"]) {
                return Err("git_failed");
            }
            return Err("merge_conflict");
        }
        Err("git_failed")
    }

    fn inspect(&self) -> Result<Repo, Failure> {
        if self.program_missing("git") {
            return Err("git_missing");
        }
        let opts = Opts {
            timeout: Some(INSPECT_TIMEOUT),
            ..Opts::default()
        };
        let ask = |args: &[&str]| self.try_git(&self.root, args, opts).map_err(Why::code);
        let inside = ask(&["rev-parse", "--is-inside-work-tree", "--show-prefix"])?;
        let mut lines = inside.stdout.lines();
        // The project folder itself is the top of the repository.
        let top = inside.success()
            && lines.next() == Some("true")
            && lines.next().is_none_or(str::is_empty);
        if !top {
            return Err("not_a_git_repo");
        }
        let head = self.head_within(INSPECT_TIMEOUT).map_err(|why| match why {
            Why::Spawn => "not_a_git_repo",
            other => other.code(),
        })?;
        let status = ask(&["status", "--porcelain"])?;
        if !status.success() {
            return Err("not_a_git_repo");
        }
        Ok(Repo {
            head,
            dirty: !status.stdout.trim().is_empty(),
        })
    }

    fn gh_available(&self) -> bool {
        self.find("gh").is_some()
    }

    fn head(&self) -> Result<String, Failure> {
        self.head_within(LOCAL_TIMEOUT).map_err(|_| "git_failed")
    }

    fn worktree(&self, spec: &TreeSpec) -> Result<PathBuf, Failure> {
        let named = spec.branch.iter().chain(&spec.start).chain(&spec.merge);
        if !named.into_iter().all(|b| is_safe_branch(b)) || !is_commit_id(&spec.base) {
            return Err("worktree_failed");
        }
        let dir = {
            // One at a time, folders included: two instances make the run's folder together.
            let _gate = self.lock();
            let dir = self.tree_dir(&spec.run_id, &spec.name)?;
            // A tree of an earlier attempt is replaced, so a retry starts fresh.
            if fs::symlink_metadata(&dir).is_ok() {
                self.drop_tree(&dir);
            }
            let _ = self.git(&self.root, &["worktree", "prune"]);
            if let Some(branch) = &spec.branch {
                self.free_branch(branch)?;
            }
            let resume_existing = spec.branch.as_deref().is_some_and(|branch| {
                spec.start.as_deref() == Some(branch) && self.has_branch(branch)
            });
            let path = dir.to_string_lossy();
            let start;
            let mut args = vec!["worktree", "add", "--quiet"];
            if resume_existing {
                // Rework integration resumes the existing run branch at its current tip.
                let branch = spec.branch.as_deref().unwrap();
                args.extend(["--", &path, branch]);
            } else {
                start = match &spec.start {
                    Some(branch) if self.has_branch(branch) => format!("refs/heads/{branch}"),
                    _ => spec.base.clone(),
                };
                match &spec.branch {
                    Some(branch) => args.extend(["-B", branch]),
                    None => args.push("--detach"),
                }
                args.extend(["--", &path, &start]);
            }
            if !self.git_ok(&self.root, &args) {
                return Err("worktree_failed");
            }
            self.register(&dir, spec.branch.as_deref())?;
            dir
        };
        for branch in &spec.merge {
            if self.has_branch(branch) {
                self.merge(&dir, branch)?;
            }
        }
        Ok(dir)
    }

    fn reword(&self, branch: &str, commit: &str, message: &str) -> Result<bool, Failure> {
        self.reword_tip(branch, commit, message)
    }

    fn join(&self, spec: &TreeSpec) -> Result<(PathBuf, Option<MergeConflict>), Failure> {
        self.join_keeping_conflicts(spec)
    }

    fn conflict_tree(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> Result<PathBuf, Failure> {
        self.reopen(run_id, branch, conflict)
    }

    fn check_merge(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> Result<(), Failure> {
        let dir = self.reopen(run_id, branch, conflict)?;
        self.check_resolution(&dir, conflict)
    }

    fn conclude_merge(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> Result<(PathBuf, Option<MergeConflict>), Failure> {
        self.conclude(run_id, branch, conflict)
    }

    fn checkpoint_worktree(&self, dir: &Path) -> Result<String, Failure> {
        let _gate = self.lock();
        Ok(self.tree(dir)?.dot_git)
    }

    fn resume_worktree(
        &self,
        spec: &TreeSpec,
        checkpoint: Option<&str>,
    ) -> Result<PathBuf, Failure> {
        let branch = spec.branch.as_deref().ok_or("worktree_failed")?;
        if !is_safe_branch(branch)
            || branch != format!("saio/{}/{}", spec.run_id, spec.name)
            || !spec.merge.is_empty()
        {
            return Err("worktree_failed");
        }
        let _gate = self.lock();
        let dir = self.tree_dir(&spec.run_id, &spec.name)?;
        if !self.has_branch(branch) {
            return Err("worktree_failed");
        }
        match fs::symlink_metadata(&dir) {
            Ok(_) => {
                if let Some(checkpoint) = checkpoint {
                    let tree = self.restore_tree(&dir, branch, checkpoint)?;
                    self.remember_tree(&dir, tree);
                    return Ok(dir);
                }
                // A question stored without a checkpoint has none to compare. Require Git's reciprocal
                // registration before replacing its checkout.
                self.check_tree(&dir)?;
                let pointer = worktree_pointer(&dir.join(".git"))?;
                self.restore_tree(&dir, branch, &pointer)?;
                self.drop_tree(&dir);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("worktree_failed"),
        }
        let _ = self.git(&self.root, &["worktree", "prune"]);
        let path = dir.to_str().ok_or("worktree_failed")?;
        let args = ["worktree", "add", "--quiet", "--", path, branch];
        if !self.git_ok(&self.root, &args) {
            return Err("worktree_failed");
        }
        self.register(&dir, Some(branch))?;
        self.tree(&dir)?;
        Ok(dir)
    }

    fn commit(&self, dir: &Path, author: &Author, message: &str) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        let run = |args: &[&str], who: Option<&Author>| self.in_tree(dir, &tree, args, who);
        if !run(&["add", "-A"], None).is_some_and(|d| d.success()) {
            return Err("commit_failed");
        }
        // Exit 1 means something is staged. Plumbing never runs an external diff.
        let staged = run(&["diff-index", "--cached", "--quiet", "HEAD", "--"], None);
        match staged.and_then(|d| d.code) {
            Some(0) => return Ok(()),
            Some(1) => {}
            _ => return Err("commit_failed"),
        }
        let message = one_line(message, 200);
        let mut args = vec!["commit"];
        args.extend(self.plain_flags("--no-gpg-sign"));
        args.extend(["--quiet", "-m", &message]);
        match run(&args, Some(author)) {
            Some(done) if done.success() => Ok(()),
            _ => Err("commit_failed"),
        }
    }

    fn discard(&self, dir: &Path) -> Result<(), Failure> {
        let (dir, tree) = self.root_or_tree(dir)?;
        let (dir, tree) = (dir.as_path(), tree.as_ref());
        // A worktree of SAIO's loses everything. The project checkout keeps its ignored
        // files, nested repositories and `.saio`.
        let clean: &[&str] = if tree.is_some() {
            &["clean", "-ffdxq"]
        } else {
            &["clean", "-fdq", "--exclude=/.saio/"]
        };
        let reset = self.on(dir, tree, &["reset", "--hard", "--quiet", "HEAD"]);
        let clean = self.on(dir, tree, clean);
        if reset.is_some_and(|d| d.success()) && clean.is_some_and(|d| d.success()) {
            Ok(())
        } else {
            Err("git_failed")
        }
    }

    fn remote_has(&self, branch: &str) -> Result<bool, Failure> {
        if !is_safe_branch(branch) {
            return Err("remote_failed");
        }
        let local = self.branch_tip(branch).ok_or("remote_failed")?;
        Ok(self.remote_tip(branch)?.is_some_and(|tip| tip == local))
    }

    fn push(&self, branch: &str, force: bool) -> Result<(), Failure> {
        self.push_from(branch, &format!("refs/heads/{branch}"), force)
    }

    fn push_commit(&self, branch: &str, commit: &str, force: bool) -> Result<(), Failure> {
        if !is_commit_id(commit) {
            return Err("push_failed");
        }
        self.push_from(branch, commit, force)
    }

    fn pull_request_exists(&self, branch: &str) -> Result<bool, Failure> {
        if !is_safe_branch(branch) {
            return Err("pr_failed");
        }
        let done = self
            .gh(&pr_list_args(branch), None)
            .filter(Done::success)
            .ok_or("pr_failed")?;
        parse_pull_requests(&done.stdout).ok_or("pr_failed")
    }

    fn open_pull_request(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), Failure> {
        if !is_safe_branch(branch) || !(base.is_empty() || is_safe_branch(base)) {
            return Err("pr_failed");
        }
        match self.gh(&pr_create_args(branch, base, title), Some(body)) {
            Some(done) if done.success() => Ok(()),
            _ => Err("pr_failed"),
        }
    }

    fn pull_request_merged(&self, branch: &str) -> Result<bool, Failure> {
        if !is_safe_branch(branch) {
            return Err("pr_failed");
        }
        let tip = self.branch_tip(branch).ok_or("pr_failed")?;
        let done = self
            .gh(&pr_merged_args(branch), None)
            .filter(Done::success)
            .ok_or("pr_failed")?;
        parse_merged_at(&done.stdout, &tip).ok_or("pr_failed")
    }

    fn merge_pull_request(&self, branch: &str, method: MergeMethod) -> Result<(), Failure> {
        if !is_safe_branch(branch) {
            return Err("pr_merge_failed");
        }
        let tip = self.branch_tip(branch).ok_or("pr_merge_failed")?;
        let (pull_request, host) = self
            .gh(&pr_merge_lookup_args(branch), None)
            .filter(|done| done.success() && !done.truncated)
            .and_then(|done| parse_merge_target(&done.stdout))
            .ok_or("pr_merge_failed")?;
        match self.gh(&pr_merge_args(pull_request, &host, &tip, method), None) {
            Some(done)
                if done.success()
                    && !done.truncated
                    && serde_json::from_str::<serde_json::Value>(&done.stdout)
                        .is_ok_and(|reply| reply["merged"] == true) =>
            {
                Ok(())
            }
            _ => Err("pr_merge_failed"),
        }
    }

    fn pr_checks(&self, branch: &str) -> Result<PrChecksStatus, Failure> {
        if !is_safe_branch(branch) {
            return Err("ci_check_failed");
        }
        let done = self
            .gh(&pr_checks_args(branch), None)
            .ok_or("ci_check_failed")?;
        if done.truncated {
            return Err("ci_check_failed");
        }
        let stdout = done.stdout.trim();
        let no_checks_reported = done
            .stderr
            .to_ascii_lowercase()
            .contains("no checks reported");
        if done.code == Some(1) && no_checks_reported && (stdout.is_empty() || stdout == "[]") {
            return Ok(PrChecksStatus::NoChecks);
        }
        // `gh pr checks` exits 0 (all pass), 1 (any fail), or 8 (pending) and emits JSON on stdout.
        if matches!(done.code, Some(0 | 1 | 8)) && !stdout.is_empty() {
            let status = parse_pr_checks(stdout)?;
            if done.code == Some(8) && status == PrChecksStatus::Passed {
                return Ok(PrChecksStatus::Pending);
            }
            if done.code == Some(1) && status == PrChecksStatus::Passed {
                return Err("ci_check_failed");
            }
            return Ok(status);
        }
        if done.code == Some(8) {
            return Ok(PrChecksStatus::Pending);
        }
        Err("ci_check_failed")
    }

    fn sync_base_branch(&self, base_branch: &str) -> Result<SyncOutcome, Failure> {
        if base_branch.is_empty() {
            return Ok(SyncOutcome::SkippedDetached);
        }
        if !is_safe_branch(base_branch) {
            return Err("git_failed");
        }
        let _gate = self.lock();
        let url = self.remote_url(false, "remote_failed")?;
        let reference = format!("refs/heads/{base_branch}");
        let fetch_args = [
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--upload-pack=git-upload-pack",
            "--quiet",
            "--",
            &url,
            &reference,
        ];
        match self.git_with(&self.root, &fetch_args, None, true) {
            Some(done) if done.success() => {}
            _ => return Err("remote_failed"),
        }
        let fetched = self.read_git(
            &self.root,
            None,
            &["rev-parse", "--verify", "--quiet", "FETCH_HEAD^{commit}"],
        )?;
        let fetch_head = fetched.stdout.trim();
        if !fetched.success() || fetched.truncated || !is_commit_id(fetch_head) {
            return Err("git_failed");
        }
        let local = self.branch_tip(base_branch).ok_or("git_failed")?;
        if local == fetch_head {
            return Ok(SyncOutcome::AlreadyUpToDate);
        }
        let ancestor = self.read_git(
            &self.root,
            None,
            &["merge-base", "--is-ancestor", &reference, fetch_head],
        )?;
        match ancestor.code {
            Some(0) => {}
            Some(1) => return Ok(SyncOutcome::SkippedDiverged),
            _ => return Err("git_failed"),
        }
        if self.current_branch()?.as_deref() == Some(base_branch) {
            let git_dir = self.read_git(&self.root, None, &["rev-parse", "--absolute-git-dir"])?;
            if !git_dir.success() || git_dir.truncated {
                return Err("git_failed");
            }
            let git_dir = PathBuf::from(git_dir.stdout.trim());
            if ["MERGE_HEAD", "rebase-merge", "rebase-apply"]
                .iter()
                .any(|name| fs::symlink_metadata(git_dir.join(name)).is_ok())
            {
                return Ok(SyncOutcome::SkippedDirty);
            }
            let status = self.read_git(
                &self.root,
                None,
                &["status", "--porcelain", "--untracked-files=all"],
            )?;
            if !status.success() {
                return Err("git_failed");
            }
            if status.truncated || !status.stdout.is_empty() {
                return Ok(SyncOutcome::SkippedDirty);
            }
            // The checkout is clean, so any newly added file in `fetch_head` that already
            // exists on disk is gitignored; refuse before fast-forwarding so it is never overwritten.
            let added = self.read_git(
                &self.root,
                None,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--name-only",
                    "--diff-filter=A",
                    "-z",
                    "HEAD",
                    fetch_head,
                    "--",
                ],
            )?;
            if !added.success() || added.truncated {
                return Err("git_failed");
            }
            if added
                .stdout
                .split('\0')
                .filter(|p| !p.is_empty())
                .any(|p| fs::symlink_metadata(self.root.join(p)).is_ok())
            {
                return Ok(SyncOutcome::SkippedDirty);
            }
            let merged = self.git(
                &self.root,
                &[
                    "merge",
                    "--ff-only",
                    "--no-overwrite-ignore",
                    "--no-verify-signatures",
                    "--quiet",
                    fetch_head,
                ],
            );
            if merged.is_some_and(|d| d.success()) {
                Ok(SyncOutcome::Updated)
            } else {
                Err("git_failed")
            }
        } else if self.git_ok(&self.root, &["update-ref", &reference, fetch_head, &local]) {
            Ok(SyncOutcome::Updated)
        } else {
            Err("git_failed")
        }
    }

    fn remove_worktrees(&self, run_id: &str, current: &dyn Fn() -> bool) -> bool {
        self.remove_worktrees_except(run_id, &[], current)
    }

    fn delete_branch(&self, branch: &str, force: bool) -> Result<(), Failure> {
        if !is_safe_branch(branch) {
            return Err("git_failed");
        }
        let _gate = self.lock();
        if !self.has_branch(branch) {
            return Ok(());
        }
        // `-d` keeps a branch with unmerged work; only an explicit `force` uses `-D`.
        let flag = if force { "-D" } else { "-d" };
        if self.git_ok(&self.root, &["branch", flag, "--", branch]) {
            Ok(())
        } else {
            Err("git_failed")
        }
    }

    fn remove_worktrees_except(
        &self,
        run_id: &str,
        keep: &[String],
        current: &dyn Fn() -> bool,
    ) -> bool {
        if !is_safe_name(run_id) {
            return true;
        }
        let run_dir = self.trees_dir().join(run_id);
        let _gate = self.lock();
        // Evaluated under the lock that making a worktree also takes, so a run that
        // started again since cannot have its new worktrees removed.
        if !current() {
            return true;
        }
        // Never through a link: not the worktrees folder, not the run's.
        if ![
            self.root.join(crate::project::DIR),
            self.trees_dir(),
            run_dir.clone(),
        ]
        .iter()
        .all(|folder| plain_dir(folder))
        {
            return true;
        }
        let retained = |name: &OsStr| keep.iter().any(|n| OsStr::new(n) == name);
        if let Ok(entries) = fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                if !retained(&entry.file_name()) {
                    self.drop_tree(&entry.path());
                }
            }
        }
        // Only an empty folder goes. What a stuck process holds is left for next time.
        let _ = fs::remove_dir(&run_dir);
        let _ = self.git(&self.root, &["worktree", "prune"]);
        match fs::read_dir(&run_dir) {
            Ok(mut entries) => entries.all(|entry| entry.is_ok_and(|e| retained(&e.file_name()))),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }
}

impl Git {
    /// Sends `source`, a commit or a ref, to the remote as `branch`.
    fn push_from(&self, branch: &str, source: &str, force: bool) -> Result<(), Failure> {
        if !is_safe_branch(branch) || !self.has_branch(branch) {
            return Err("push_failed");
        }
        // Unless the step says otherwise, a remote branch that moved on is refused, not
        // overwritten. Forced, it is overwritten only if it is still where it was just seen.
        let url = self.remote_url(true, "push_failed")?;
        let lease = if force {
            let tip = self
                .remote_tip_at(branch, &url)
                .map_err(|code| match code {
                    "remote_invalid" => code,
                    _ => "push_failed",
                })?;
            Some(format!(
                "--force-with-lease=refs/heads/{branch}:{}",
                tip.unwrap_or_default()
            ))
        } else {
            None
        };
        let refspec = format!("{source}:refs/heads/{branch}");
        let mut args = vec!["push"];
        args.extend(self.plain_flags("--no-signed"));
        args.extend(lease.as_deref());
        args.extend([
            "--receive-pack=git-receive-pack",
            "--no-recurse-submodules",
            "--",
            &url,
            &refspec,
        ]);
        match self.git_with(&self.root, &args, None, true) {
            Some(done) if done.success() => Ok(()),
            _ => Err("push_failed"),
        }
    }
}
