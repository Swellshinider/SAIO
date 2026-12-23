//! Replacing the message of a merge commit SAIO has just made. See `docs/security/git.md`.

use super::*;

impl Git {
    pub(super) fn reword_tip(
        &self,
        branch: &str,
        commit: &str,
        message: &str,
    ) -> Result<bool, Failure> {
        if !is_safe_branch(branch) || !is_commit_id(commit) {
            return Err("commit_failed");
        }
        let _gate = self.lock();
        let reference = format!("refs/heads/{branch}");
        let read = |args: &[&str]| -> Result<String, Failure> {
            let done = self.read_git(&self.root, None, args)?;
            if done.success() && !done.truncated {
                Ok(done.stdout.trim().to_owned())
            } else {
                Err("commit_failed")
            }
        };
        if read(&["rev-parse", "--verify", &reference])? != commit {
            return Ok(false);
        }
        let line = read(&["rev-list", "--parents", "-n", "1", commit])?;
        let [_, first, second] = line.split(' ').collect::<Vec<_>>()[..] else {
            return Ok(false);
        };
        // A branch built on the commit would conflict with its replacement.
        let holders = read(&[
            "for-each-ref",
            "--contains",
            commit,
            "--format=%(refname)",
            "refs/heads",
        ])?;
        if holders.lines().any(|name| name != reference) {
            return Ok(false);
        }
        let tree = read(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])?;
        // Plumbing ignores `commit.gpgsign`, which the merge being replaced followed.
        let signs = self.settings().signing
            && read(&["config", "--type=bool", "--get", "commit.gpgsign"])
                .is_ok_and(|v| v == "true");
        let mut args = vec!["commit-tree", &tree, "-p", first, "-p", second];
        if signs {
            args.push("-S");
        }
        args.extend(["-F", "-"]);
        let who = Author {
            name: "SAIO".into(),
            email: "saio@saio.invalid".into(),
        };
        let opts = Opts {
            identity: Some(&who),
            input: Some(message),
            ..Opts::default()
        };
        let made = self
            .try_git(&self.root, &args, opts)
            .map_err(|_| "commit_failed")?;
        let new = made.stdout.trim();
        if !made.success() || !is_commit_id(new) {
            return Err("commit_failed");
        }
        // Refused if the branch moved meanwhile.
        read(&["update-ref", &reference, new, commit])?;
        Ok(true)
    }
}
