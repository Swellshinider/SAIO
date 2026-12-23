//! A join whose branches conflict: the merge stays open in SAIO's own worktree until an
//! agent or the operator has resolved it. See `docs/security/git.md`.

use std::collections::BTreeSet;
use std::io::BufRead;

use super::*;

/// The most conflicted files whose changes are shown, and the most of one file's patch.
pub const SHOWN_RESOLUTION_FILES: usize = 20;
const SHOWN_RESOLUTION_BYTES: usize = 16 * 1024;

/// What the folder of an open conflict holds beyond the merge as Git made it: one bounded
/// patch per conflicted file. Read-only; it blocks, so it never runs on the UI thread.
pub fn resolution_diffs(
    root: &Path,
    run_id: &str,
    run_branch: &str,
    conflict: &MergeConflict,
) -> Result<Vec<FileDiff>, Failure> {
    let git = Git::new(root);
    let dir = git.reopen(run_id, run_branch, conflict)?;
    conflict
        .files
        .iter()
        .take(SHOWN_RESOLUTION_FILES)
        .map(|file| {
            let mut diff = git.file_diff(&dir, &conflict.expected, &file.path)?;
            if diff.text.len() > SHOWN_RESOLUTION_BYTES {
                let end = diff.text.floor_char_boundary(SHOWN_RESOLUTION_BYTES);
                diff.text.truncate(end);
                diff.truncated = true;
            }
            Ok(diff)
        })
        .collect()
}

/// The folder an open conflict is in, only when it is a real folder inside `.saio/worktrees`.
pub fn conflict_folder(root: &Path, run_id: &str, tree: &str) -> Option<PathBuf> {
    if !is_safe_name(run_id) || !is_safe_name(tree) {
        return None;
    }
    let mut dir = root.to_path_buf();
    for part in [crate::project::DIR, "worktrees", run_id, tree] {
        dir.push(part);
        if !plain_dir(&dir) {
            return None;
        }
    }
    Some(dir)
}

/// How the lines Git writes around a conflict with `branch` start: its own labels, and
/// those of the driver that replaces a repository's ([`safe_driver`](super::config)).
/// A lone `=======` is not one: Markdown uses it.
fn markers(branch: &str) -> [String; 4] {
    [
        "<<<<<<< HEAD".into(),
        format!(">>>>>>> refs/heads/{branch}"),
        "<<<<<<< ours".into(),
        ">>>>>>> theirs".into(),
    ]
}

fn has_markers(path: &Path, branch: &str) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !is_link(&m)) {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return true;
    };
    let starts = markers(branch);
    io::BufReader::new(file).split(b'\n').any(|line| {
        line.map_or(true, |line| {
            starts.iter().any(|m| line.starts_with(m.as_bytes()))
        })
    })
}

impl Git {
    /// The worktree of `spec` with its branches merged. On a conflict the merge is left open.
    pub(super) fn join_keeping_conflicts(
        &self,
        spec: &TreeSpec,
    ) -> Result<(PathBuf, Option<MergeConflict>), Failure> {
        if !spec.merge.iter().all(|b| is_safe_branch(b)) {
            return Err("worktree_failed");
        }
        let dir = self.worktree(&TreeSpec {
            merge: Vec::new(),
            ..spec.clone()
        })?;
        let conflict = self.merge_all(&dir, &spec.name, &spec.merge)?;
        Ok((dir, conflict))
    }

    fn merge_all(
        &self,
        dir: &Path,
        name: &str,
        branches: &[String],
    ) -> Result<Option<MergeConflict>, Failure> {
        for (i, branch) in branches.iter().enumerate() {
            if self.has_branch(branch) && !self.merge_leaving_conflicts(dir, branch)? {
                let conflict = self.record(dir, name, branch, &branches[i + 1..]);
                if conflict.is_err() {
                    let _ = self.abort_merge(dir);
                }
                return conflict.map(Some);
            }
        }
        Ok(None)
    }

    /// What Git left open in `dir`. A merge with nothing unmerged, or with more files than
    /// can be listed, is not one to resolve.
    fn record(
        &self,
        dir: &Path,
        name: &str,
        branch: &str,
        remaining: &[String],
    ) -> Result<MergeConflict, Failure> {
        let unmerged = self.unmerged(dir)?;
        if unmerged.is_empty() || unmerged.len() > MAX_CONFLICT_FILES {
            return Err("merge_conflict");
        }
        let ours = self.commit_at(dir, "HEAD")?.ok_or("git_failed")?;
        let theirs = self.commit_at(dir, "MERGE_HEAD")?.ok_or("git_failed")?;
        // The merge as Git made it, markers and all: what a resolution is compared with.
        // Same labels as the merge, so renamed files get the same names.
        let reference = format!("refs/heads/{branch}");
        let merged = self.ask_tree(
            dir,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                "HEAD",
                &reference,
            ],
        )?;
        let expected = merged.stdout.lines().next().unwrap_or_default().to_owned();
        if merged.code != Some(1) || !is_commit_id(&expected) {
            return Err("git_failed");
        }
        let mut files = Vec::new();
        for path in unmerged {
            self.checked_file(dir, &path)
                .map_err(|_| "merge_conflict")?;
            files.push(ConflictFile {
                markers: has_markers(&dir.join(&path), branch),
                initial: self.signature(dir, &path)?,
                path,
            });
        }
        Ok(MergeConflict {
            tree: name.to_owned(),
            branch: branch.to_owned(),
            files,
            remaining: remaining.to_vec(),
            state: ConflictState::Open,
            ours,
            theirs,
            expected,
            checkpoint: self.tree(dir)?.dot_git,
            profile: None,
            by_agent: false,
        })
    }

    /// The conflict's worktree, verified against what it was when made: it works after a
    /// restart too.
    pub(super) fn reopen(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> Result<PathBuf, Failure> {
        if !is_safe_branch(branch)
            || !is_safe_branch(&conflict.branch)
            || !is_commit_id(&conflict.ours)
            || !is_commit_id(&conflict.theirs)
            || !is_commit_id(&conflict.expected)
        {
            return Err("worktree_failed");
        }
        let _gate = self.lock();
        let dir = self.tree_dir(run_id, &conflict.tree)?;
        let tree = self.restore_tree(&dir, branch, &conflict.checkpoint)?;
        self.remember_tree(&dir, tree);
        Ok(dir)
    }

    /// The open merge is still the recorded one, every file is resolved and nothing else
    /// changed, in the folder or in the index.
    pub(super) fn check_resolution(
        &self,
        dir: &Path,
        conflict: &MergeConflict,
    ) -> Result<(), Failure> {
        let at = |name| self.commit_at(dir, name);
        if at("HEAD")?.as_deref() != Some(&conflict.ours)
            || at("MERGE_HEAD")?.as_deref() != Some(&conflict.theirs)
        {
            return Err("conflict_unresolved");
        }
        let unmerged = self.unmerged(dir)?;
        for file in &conflict.files {
            self.checked_file(dir, &file.path)
                .map_err(|_| "conflict_unresolved")?;
            let unresolved = if file.markers {
                has_markers(&dir.join(&file.path), &conflict.branch)
            } else {
                // Without markers the operator's folder is the choice. An agent has to
                // have made one: changed, deleted or staged the file.
                conflict.by_agent
                    && unmerged.contains(&file.path)
                    && self.signature(dir, &file.path)? == file.initial
            };
            if unresolved {
                return Err("conflict_unresolved");
            }
        }
        let expected = conflict.expected.as_str();
        let diff = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
        ];
        let folder = [&diff[..], &[expected, "--"]].concat();
        let index = [&diff[..], &["--cached", expected, "--"]].concat();
        let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
        for args in [&folder[..], &index, &untracked] {
            self.only_conflicted(dir, args, conflict)?;
        }
        Ok(())
    }

    fn only_conflicted(
        &self,
        dir: &Path,
        args: &[&str],
        conflict: &MergeConflict,
    ) -> Result<(), Failure> {
        let done = self.ask_tree(dir, args)?;
        if !done.success() || done.truncated {
            return Err("git_failed");
        }
        let mut changed = done.nul_fields();
        if changed.all(|path| conflict.files.iter().any(|f| f.path == path)) {
            Ok(())
        } else {
            Err("conflict_unresolved")
        }
    }

    /// Commits the resolved merge as SAIO and merges what is left. Safe to repeat after a
    /// commit that was made but never recorded.
    pub(super) fn conclude(
        &self,
        run_id: &str,
        branch: &str,
        conflict: &MergeConflict,
    ) -> Result<(PathBuf, Option<MergeConflict>), Failure> {
        let dir = self.reopen(run_id, branch, conflict)?;
        if self.commit_at(&dir, "HEAD")?.as_deref() == Some(&conflict.ours) {
            self.check_resolution(&dir, conflict)?;
            self.commit_resolution(&dir, conflict)?;
        } else {
            self.check_concluded(&dir, conflict)?;
            if let Some(open) = self.commit_at(&dir, "MERGE_HEAD")? {
                // The merge of a later branch is open already: that is the conflict now.
                let next = conflict
                    .remaining
                    .iter()
                    .position(|b| self.branch_tip(b).as_ref() == Some(&open))
                    .ok_or("conflict_unresolved")?;
                let (name, rest) = (&conflict.remaining[next], &conflict.remaining[next + 1..]);
                let record = self.record(&dir, &conflict.tree, name, rest)?;
                return Ok((dir, Some(record)));
            }
        }
        let next = self.merge_all(&dir, &conflict.tree, &conflict.remaining)?;
        Ok((dir, next))
    }

    fn commit_resolution(&self, dir: &Path, conflict: &MergeConflict) -> Result<(), Failure> {
        let tree = self.tree(dir)?;
        let mut paths = String::new();
        for file in &conflict.files {
            paths.push_str(&file.path);
            paths.push('\0');
        }
        let opts = Opts {
            tree: Some(&tree),
            input: Some(&paths),
            ..Opts::default()
        };
        let staged = self.try_git(
            dir,
            &["update-index", "--add", "--remove", "-z", "--stdin"],
            opts,
        );
        if !staged.is_ok_and(|d| d.success()) || !self.unmerged(dir)?.is_empty() {
            return Err("commit_failed");
        }
        let written = self.ask_tree(dir, &["write-tree"])?;
        let written = written.stdout.trim();
        if !is_commit_id(written) {
            return Err("commit_failed");
        }
        let args = [
            "diff-tree",
            "-r",
            "--name-only",
            "-z",
            &conflict.expected,
            written,
        ];
        self.only_conflicted(dir, &args, conflict)?;
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let message = format!("saio: merge {}", conflict.branch);
        let mut args = vec!["commit"];
        args.extend(self.plain_flags("--no-gpg-sign"));
        args.extend(["--quiet", "-m", &message]);
        match self.in_tree(dir, &tree, &args, Some(&who)) {
            Some(done) if done.success() => Ok(()),
            _ => Err("commit_failed"),
        }
    }

    /// `HEAD` moved: only the merge of the recorded parents, changing only the conflicted
    /// files, followed by merges of the branches that were left, counts as concluded.
    fn check_concluded(&self, dir: &Path, conflict: &MergeConflict) -> Result<(), Failure> {
        let range = format!("{}..HEAD", conflict.ours);
        let done = self.ask_tree(dir, &["rev-list", "--first-parent", "--parents", &range])?;
        if !done.success() || done.truncated {
            return Err("git_failed");
        }
        let later: Vec<_> = conflict
            .remaining
            .iter()
            .filter_map(|b| self.branch_tip(b))
            .collect();
        let mut commits: Vec<Vec<&str>> = done
            .stdout
            .lines()
            .map(|line| line.split(' ').collect())
            .collect();
        let first = commits.pop().ok_or("conflict_unresolved")?;
        let resolved = matches!(first[..], [_, ours, theirs]
            if ours == conflict.ours && theirs == conflict.theirs);
        let followed = commits
            .iter()
            .all(|c| c.len() == 3 && later.iter().any(|tip| tip == c[2]));
        if !resolved || !followed {
            return Err("conflict_unresolved");
        }
        let args = [
            "diff-tree",
            "-r",
            "--name-only",
            "-z",
            &conflict.expected,
            first[0],
        ];
        self.only_conflicted(dir, &args, conflict)?;
        self.committed_without_markers(dir, first[0], conflict)
    }

    /// What was committed is looked at, not the folder, where a later merge may be open.
    fn committed_without_markers(
        &self,
        dir: &Path,
        commit: &str,
        conflict: &MergeConflict,
    ) -> Result<(), Failure> {
        let starts = markers(&conflict.branch).map(|m| format!("^{m}"));
        let mut args = vec!["grep", "-l", "-z", "--no-textconv"];
        for start in &starts {
            args.extend(["-e", start]);
        }
        args.push(commit);
        let done = self.ask_tree(dir, &args)?;
        if !matches!(done.code, Some(0 | 1)) || done.truncated {
            return Err("git_failed");
        }
        let prefix = format!("{commit}:");
        let mut found = done.nul_fields().filter_map(|f| f.strip_prefix(&prefix));
        if found.any(|path| conflict.files.iter().any(|f| f.markers && f.path == path)) {
            Err("conflict_unresolved")
        } else {
            Ok(())
        }
    }

    fn ask_tree(&self, dir: &Path, args: &[&str]) -> Result<Done, Failure> {
        let tree = self.tree(dir)?;
        self.read_git(dir, Some(&tree), args)
    }

    fn commit_at(&self, dir: &Path, name: &str) -> Result<Option<String>, Failure> {
        let done = self.ask_tree(dir, &["rev-parse", "--verify", "--quiet", name])?;
        let id = done.stdout.trim();
        Ok((done.success() && is_commit_id(id)).then(|| id.to_owned()))
    }

    fn unmerged(&self, dir: &Path) -> Result<BTreeSet<String>, Failure> {
        let done = self.ask_tree(dir, &["ls-files", "--unmerged", "-z"])?;
        if !done.success() || done.truncated {
            // More unmerged files than can be listed.
            return Err("merge_conflict");
        }
        Ok(done
            .nul_fields()
            .filter_map(|entry| entry.split_once('\t'))
            .map(|(_, path)| path.to_owned())
            .collect())
    }

    /// What is at `path` now, `None` when nothing is. A link is never followed.
    fn signature(&self, dir: &Path, path: &str) -> Result<Option<String>, Failure> {
        let meta = match fs::symlink_metadata(dir.join(path)) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("git_failed"),
        };
        if is_link(&meta) {
            let target = fs::read_link(dir.join(path)).map_err(|_| "git_failed")?;
            return Ok(Some(format!("link:{}", target.to_string_lossy())));
        }
        let done = self.ask_tree(dir, &["hash-object", "--no-filters", "--", path])?;
        if !done.success() {
            return Err("git_failed");
        }
        Ok(Some(done.stdout.trim().to_owned()))
    }
}
