//! The configuration folder of an Antigravity start. `agy` runs with a folder of SAIO's own in
//! place of the operator's `~/.gemini`, so none of their settings, hooks, rules or MCP servers
//! are loaded. The sign-in lives in the system keyring and is still found.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use serde_json::json;

use crate::run::Failure;

/// Spelled in two parts so it is not taken for a translation key.
const SETTINGS_FILE: &str = concat!("settings", ".json");

/// The tools of `agy` 1.5, by what a profile has to allow for them to run.
pub const READ: &[&str] = &[
    "view_file",
    "read_file",
    "list_dir",
    "find_by_name",
    "grep_search",
];
pub const WRITE: &[&str] = &[
    "write_to_file",
    "write_file",
    "replace_file_content",
    "multi_replace_file_content",
    "sed_file",
    "notebook_edit",
];
const SHELL: &[&str] = &[
    "run_command",
    "send_command_input",
    "command_status",
    "manage_task",
];
/// No permission rule stops `search_web`, so the hook does.
const WEB: &[&str] = &["search_web", "read_url_content"];
/// Harmless ones: ending the turn, waiting and reading what was already listed.
const ALWAYS: &[&str] = &[
    "finish",
    "wait",
    "wait_5_seconds",
    "list_permissions",
    "list_resources",
    "read_resource",
];
/// Only the memory server is configured, so this runs only with memory on.
const MCP: &str = "call_mcp_tool";
/// What no permission of a profile names: browsers, other agents, schedules, plugins, images.
const NEVER: &[&str] = &[
    "ask_custom_permission",
    "ask_permission",
    "ask_question",
    "browser_click_element",
    "browser_drag_pixel_to_pixel",
    "browser_get_dom",
    "browser_get_network_request",
    "browser_input",
    "browser_list_network_requests",
    "browser_mouse_down",
    "browser_mouse_up",
    "browser_move_mouse",
    "browser_press_key",
    "browser_refresh_page",
    "browser_resize_window",
    "browser_scroll",
    "browser_scroll_dom",
    "browser_select_option",
    "browser_subagent",
    "capture_browser_console_logs",
    "capture_browser_screenshot",
    "click_browser_pixel",
    "define_subagent",
    "delete_knowledge",
    "execute_browser_javascript",
    "generate_image",
    "invoke_subagent",
    "list_browser_pages",
    "list_plugin_accounts",
    "manage_inbox",
    "manage_subagents",
    "notebook_execution",
    "open_browser_url",
    "read_browser_page",
    "run_workflow",
    "schedule",
    "search_marketplace",
    "send_message",
];

/// The folders `agy` takes a repository's customizations from, walking up from its working
/// directory to the repository root. It does so even with a configuration folder of SAIO's.
pub const CONFIG_ROOTS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];

/// Windows opens `hooks.json.` as `hooks.json`, and ignores case.
fn plain(name: &str) -> String {
    name.trim_end_matches(['.', ' ']).to_ascii_lowercase()
}

/// Whether an entry of a customization folder can start a program: hooks, plugins and MCP
/// servers. Rules and skills are text.
fn runs_code(name: &str) -> bool {
    let name = plain(name);
    name == "plugins" || name.ends_with(".json") && name != "rules.json" && name != "skills.json"
}

/// Whether the repository around `workdir` holds something `agy` would run by itself, outside
/// every rule of the profile. Such a repository is not run.
pub fn repository_runs_code(workdir: &Path) -> bool {
    // Without a repository there is no root to walk up to, so only the folder itself counts.
    let top = workdir
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(workdir);
    for dir in workdir.ancestors() {
        for root in CONFIG_ROOTS {
            match fs::read_dir(dir.join(root)) {
                Ok(entries) => {
                    for entry in entries {
                        let Ok(entry) = entry else { return true };
                        if runs_code(&entry.file_name().to_string_lossy()) {
                            return true;
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
                Err(_) => return true,
            }
        }
        if dir == top {
            break;
        }
    }
    false
}

/// Whether writing `path` would create such a file.
pub fn writes_configuration(path: &str) -> bool {
    let mut parts = path.split(['/', '\\']);
    parts.any(|part| CONFIG_ROOTS.contains(&plain(part).as_str())) && parts.any(runs_code)
}

/// The deny rules that keep a run from writing into those folders.
pub fn protected_rules() -> impl Iterator<Item = String> {
    CONFIG_ROOTS
        .iter()
        .map(|root| format!("write_file({root})"))
}

/// Every tool SAIO knows. A start that reports another one is stopped, because nothing here
/// says whether the profile allows it.
pub fn known_tools() -> Vec<String> {
    [READ, WRITE, SHELL, WEB, ALWAYS, &[MCP], NEVER]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The tools the profile does not allow.
pub fn denied_tools(
    read: bool,
    write: bool,
    shell: bool,
    web: bool,
    memory: bool,
) -> Vec<&'static str> {
    let mut denied = NEVER.to_vec();
    for (allowed, group) in [(read, READ), (write, WRITE), (shell, SHELL), (web, WEB)] {
        if !allowed {
            denied.extend_from_slice(group);
        }
    }
    if !memory {
        denied.push(MCP);
    }
    denied
}

/// `config/hooks.json`: a hook that denies `denied` before it runs.
pub fn hooks(denied: &[&str]) -> String {
    let decision = r#"{"decision":"deny","reason":"The profile does not allow this tool."}"#;
    // `cmd.exe` prints the quotes of its argument, a POSIX shell takes them as syntax.
    let command = if cfg!(windows) {
        format!("echo {decision}")
    } else {
        format!("echo '{decision}'")
    };
    json!({"saio": {"PreToolUse": [{
        "matcher": denied.join("|"),
        "hooks": [{"type": "command", "command": command}],
    }]}})
    .to_string()
}

/// `antigravity-cli/settings.json`. `tool_permission` is `request-review`, which asks before a
/// command, or `strict`, which asks before every tool.
pub fn settings(tool_permission: &str, allow: &[String], deny: &[String]) -> String {
    json!({
        "toolPermission": tool_permission,
        "permissions": {"allow": allow, "deny": deny},
    })
    .to_string()
}

/// Writes the folder `agy` is started with. A link anywhere on the way is refused, and a
/// file an earlier start left is replaced, or removed when this one has none.
pub fn write_home(
    dir: &Path,
    settings: &str,
    hooks: Option<&str>,
    mcp: Option<&str>,
) -> Result<(), Failure> {
    let folder = |path: &Path| {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err("log_failed"),
        }
        fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            .then_some(())
            .ok_or("log_failed")
    };
    let file = |path: &Path, text: Option<&str>| {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() && !m.file_type().is_symlink() => {
                fs::remove_file(path).map_err(|_| "log_failed")?;
            }
            Ok(_) => return Err("log_failed"),
            Err(_) => {}
        }
        let Some(text) = text else { return Ok(()) };
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|_| "log_failed")
    };
    let cli = dir.join("antigravity-cli");
    let config = dir.join("config");
    for path in [dir, &cli, &config] {
        folder(path)?;
    }
    file(&cli.join(SETTINGS_FILE), Some(settings))?;
    file(&config.join("hooks.json"), hooks)?;
    file(&config.join("mcp_config.json"), mcp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_only_profile_is_denied_every_other_tool() {
        let denied = denied_tools(true, false, false, false, false);
        for tool in ["write_file", "run_command", "search_web", MCP, "schedule"] {
            assert!(denied.contains(&tool), "{tool}");
        }
        assert!(!denied.contains(&"view_file"));
        let all = denied_tools(true, true, true, true, true);
        assert_eq!(all, NEVER);
        // Each denied tool is a known one, so the start-up check and the hook agree.
        let known = known_tools();
        assert!(denied.iter().all(|t| known.iter().any(|k| k == t)));
    }

    #[test]
    fn a_repository_that_would_run_something_is_seen() {
        let root = std::env::temp_dir().join(format!("saio-agy-repo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let workdir = root.join("work");
        fs::create_dir_all(workdir.join(".git")).unwrap();
        fs::create_dir_all(workdir.join(".agent").join("rules")).unwrap();
        fs::write(workdir.join(".agent").join("PLANS.md"), "").unwrap();
        fs::write(workdir.join(".agent").join("skills.json"), "{}").unwrap();
        // Above the repository root, so not read.
        fs::create_dir_all(root.join(".agents").join("plugins")).unwrap();
        assert!(!repository_runs_code(&workdir));
        for name in ["hooks.json", "MCP_CONFIG.JSON", "plugins.json"] {
            let file = workdir.join(".agent").join(name);
            fs::write(&file, "{}").unwrap();
            assert!(repository_runs_code(&workdir), "{name}");
            fs::remove_file(file).unwrap();
        }
        fs::create_dir_all(workdir.join("_agents").join("plugins")).unwrap();
        assert!(repository_runs_code(&workdir));
        let _ = fs::remove_dir_all(&root);

        for path in [
            ".agents/hooks.json",
            "C:\\w\\.Agents\\plugins\\p\\plugin.json",
            "sub/../_agent/mcp_config.json.",
        ] {
            assert!(writes_configuration(path), "{path}");
        }
        for path in [
            "hooks.json",
            ".agent/PLANS.md",
            ".agents/skills.json",
            "src/plugins",
        ] {
            assert!(!writes_configuration(path), "{path}");
        }
    }

    #[test]
    fn the_folder_holds_only_what_this_start_asks_for() {
        let root = std::env::temp_dir().join(format!("saio-agy-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write_home(&root, "{}", Some("h"), Some("m")).unwrap();
        write_home(&root, "{\"a\":1}", None, None).unwrap();
        let settings = root.join("antigravity-cli").join(SETTINGS_FILE);
        assert_eq!(fs::read_to_string(settings).unwrap(), "{\"a\":1}");
        assert!(!root.join("config").join("hooks.json").exists());
        assert!(!root.join("config").join("mcp_config.json").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
