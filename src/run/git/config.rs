use super::*;

pub(super) fn config_args(pairs: &[(String, String)]) -> Vec<OsString> {
    let mut args = Vec::new();
    for (key, value) in pairs {
        args.push("-c".into());
        args.push(format!("{key}={value}").into());
    }
    args
}

pub(super) fn is_helper_key(key: &str) -> bool {
    key == "credential.helper" || (key.starts_with("credential.") && key.ends_with(".helper"))
}

/// What replaces the repository's own `merge.<name>.driver`: `git merge-file`,
/// the same three-way text merge Git does itself. A blank driver is not that,
/// it is a command that cannot start, and every merge would "conflict".
pub(super) fn safe_driver(git: &Path) -> Result<String, Why> {
    let path = git.to_string_lossy().replace('\\', "/");
    if path.contains(['\'', '"', '%', '\n']) {
        return Err(Why::Unsafe);
    }
    Ok(format!(
        "'{path}' merge-file -L ours -L base -L theirs --marker-size=%L %A %O %B"
    ))
}

/// The settings that stop the programs a repository's own configuration names,
/// from the keys it defines: filters (blank, so nothing is run and the file is
/// kept as it is) and merge drivers (replaced by `driver`). A remote's programs are not
/// here: `remote.<name>.uploadpack` cannot be overridden by a later setting, so SAIO names
/// the remote by its URL and passes the programs itself, see `remote_url`.
pub(super) fn repo_pairs(keys: &[String], driver: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for key in keys {
        let k = key.as_str();
        let value = if k.starts_with("filter.") {
            if k.ends_with(".required") {
                "false"
            } else if [".clean", ".smudge", ".process"]
                .iter()
                .any(|s| k.ends_with(s))
            {
                ""
            } else {
                continue;
            }
        } else if k.starts_with("merge.") && k.ends_with(".driver") {
            driver
        } else if k.starts_with("branch.") && k.ends_with(".mergeoptions") {
            ""
        } else {
            continue;
        };
        pairs.push((key.clone(), value.to_owned()));
    }
    pairs
}

/// `gh pr list` answers with a JSON array, empty when there is no pull request.
pub(super) fn parse_pull_requests(output: &str) -> Option<bool> {
    let list: Vec<serde_json::Value> = serde_json::from_str(output.trim()).ok()?;
    Some(!list.is_empty())
}

pub(super) fn pr_list_args(branch: &str) -> Vec<String> {
    [
        "pr", "list", "--head", branch, "--state", "open", "--json", "number", "--limit", "1",
    ]
    .map(String::from)
    .to_vec()
}

/// The head commits of the merged pull requests of `branch`.
pub(super) fn pr_merged_args(branch: &str) -> Vec<String> {
    [
        "pr",
        "list",
        "--head",
        branch,
        "--state",
        "merged",
        "--json",
        "headRefOid",
        "--limit",
        "20",
    ]
    .map(String::from)
    .to_vec()
}

/// Whether one of them was merged at `tip`. A branch that went on after a merge was not.
pub(super) fn parse_merged_at(output: &str, tip: &str) -> Option<bool> {
    let list: Vec<serde_json::Value> = serde_json::from_str(output.trim()).ok()?;
    Some(list.iter().any(|pr| pr["headRefOid"] == tip))
}

pub(super) fn pr_merge_lookup_args(branch: &str) -> Vec<String> {
    ["pr", "view", branch, "--json", "number,url"]
        .map(String::from)
        .to_vec()
}

pub(super) fn parse_merge_target(output: &str) -> Option<(u64, String)> {
    let pr: serde_json::Value = serde_json::from_str(output.trim()).ok()?;
    let number = pr["number"].as_u64().filter(|number| *number > 0)?;
    let url = pr["url"].as_str()?.strip_prefix("https://")?;
    let (host, _) = url.split_once('/')?;
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return None;
    }
    Some((number, host.to_owned()))
}

/// The synchronous endpoint refuses a merge queue instead of scheduling a later merge.
pub(super) fn pr_merge_args(number: u64, host: &str, tip: &str) -> Vec<String> {
    vec![
        "api".into(),
        "--hostname".into(),
        host.into(),
        "--method".into(),
        "PUT".into(),
        format!("repos/{{owner}}/{{repo}}/pulls/{number}/merge"),
        "--raw-field".into(),
        "merge_method=merge".into(),
        "--raw-field".into(),
        format!("sha={tip}"),
    ]
}

/// The title is one `--title=` argument, so it can never be read as an option.
/// The body goes on standard input.
pub(super) fn pr_create_args(branch: &str, title: &str) -> Vec<String> {
    let title = one_line(title, 200);
    let title = if title.is_empty() {
        "SAIO run".into()
    } else {
        title
    };
    vec![
        "pr".into(),
        "create".into(),
        "--head".into(),
        branch.into(),
        format!("--title={title}"),
        "--body-file".into(),
        "-".into(),
    ]
}

impl Git {
    /// `gh <args>` from the project folder, with the same Git overrides in the
    /// environment for the `git` that `gh` starts.
    pub(super) fn gh(&self, args: &[String], input: Option<&str>) -> Option<Done> {
        let program = self.find("gh")?;
        let git = self.find("git")?;
        let base = self.base(None, None)?;
        let mut pairs = base.pairs.clone();
        let keys = self
            .local_keys(&git, &self.root, &base.pairs, &base.env)
            .ok()?;
        pairs.extend(repo_pairs(&keys, &safe_driver(&git).ok()?));
        let mut env = base.env;
        env.push(("GH_PROMPT_DISABLED".into(), "1".into()));
        env.push(("GH_NO_UPDATE_NOTIFIER".into(), "1".into()));
        env.push(("GIT_CONFIG_COUNT".into(), pairs.len().to_string().into()));
        for (i, (key, value)) in pairs.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}").into(), key.into()));
            env.push((format!("GIT_CONFIG_VALUE_{i}").into(), value.into()));
        }
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        self.exec(&program, &self.root, &args, &env, input, NETWORK_TIMEOUT)
            .ok()
    }
}
