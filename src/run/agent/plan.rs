use super::controls::antigravity_destructive_rules;
use super::*;
use crate::memory::{self, Server};

// ---- Command line ----------------------------------------------------------

/// Where the client reads the files SAIO wrote for it, as the client is to
/// name them: relative to its working directory, and made of checked names.
pub struct Paths<'a> {
    pub settings: &'a str,
    pub schema: &'a str,
    /// The MCP configuration of the memory tool, which Claude Code reads.
    pub mcp: &'a str,
    /// Antigravity's own folder, absolute: it does not take a relative one.
    pub home: &'a str,
    /// The project memory tool the client is given. `None` when it is off.
    pub memory: Option<&'a Server>,
}

/// The question envelope and whether the backend has an owned session to keep or resume.
#[derive(Clone, Copy, Default)]
pub struct Ask<'a> {
    pub asking: bool,
    pub persist: bool,
    pub resume: Option<&'a str>,
    pub start_id: Option<&'a str>,
}

impl Ask<'_> {
    fn keeps_session(self) -> bool {
        self.persist || self.resume.is_some()
    }
}

/// How to start a client.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub args: Vec<String>,
    /// What to write to the settings file the arguments name, if they name one.
    pub settings: Option<String>,
    /// What to write to the schema file the arguments name, if they name one.
    pub schema: Option<String>,
    /// What to write to the MCP configuration file the arguments name, if they name one.
    pub mcp: Option<String>,
    /// Antigravity's hooks file, which its folder holds.
    pub hooks: Option<String>,
    /// What the client's own start-up event has to say, or it is stopped.
    pub expect: Option<Expect>,
}

/// What Claude Code or Antigravity reports about itself in its first event: the permission mode that came
/// from SAIO's settings file (so the file, and the rules in it, did load) and the tools.
#[derive(Clone, Debug, PartialEq)]
pub struct Expect {
    pub mode: &'static str,
    pub tools: Vec<String>,
    /// The operator's own client configuration is loaded, so MCP servers may be there.
    pub user_config: bool,
    /// The memory tool's server and tools are expected beside the planned tools.
    pub memory: bool,
}

/// The arguments of one run. Nothing the task or the project says is in them:
/// they are fixed flags, a checked model name, a number, and the names of files
/// SAIO writes. The prompt goes on standard input. `inline` allows the
/// schema as an argument, which only a program started directly can take.
pub fn plan(
    client: Client,
    controls: &Controls,
    profile: &AgentProfile,
    budget_usd: Option<f64>,
    paths: &Paths,
    inline: bool,
    ask: Ask,
) -> Result<Plan, &'static str> {
    let model = profile.model_policy.model.trim();
    if !safe_model(model)
        || ask.resume.is_some_and(|id| !safe_session(id))
        || ask.start_id.is_some_and(|id| {
            client != Client::ClaudeCode
                || !ask.persist
                || ask.resume.is_some()
                || !session_uuid(id)
        })
    {
        return Err("client_unsafe");
    }
    let name = profile.output_schema.trim();
    let schema = if ask.asking {
        Some(report::asking_schema(name))
    } else {
        report::schema(name)
    };
    let s = |text: &str| text.to_owned();
    let user_config = profile.permissions.load_user_config;
    let mut args: Vec<String> = Vec::new();
    let mut plan = Plan {
        args: Vec::new(),
        settings: None,
        schema: None,
        mcp: None,
        hooks: None,
        expect: None,
    };
    match client {
        Client::ClaudeCode => {
            let mut tools = Vec::new();
            if controls.read {
                tools.extend(["Read", "Grep", "Glob"]);
            }
            if controls.write {
                tools.extend(["Edit", "Write"]);
            }
            if controls.shell {
                tools.push("Bash");
            }
            if controls.web {
                tools.extend(["WebFetch", "WebSearch"]);
            }
            let expect_tools: Vec<String> = tools.iter().map(|t| (*t).to_owned()).collect();
            let tools = tools.join(",");
            // Edits inside the working directory need no one to say yes. Everything
            // else that would ask is refused, because no one is there to ask.
            let mode = if controls.write {
                "acceptEdits"
            } else {
                "dontAsk"
            };
            args.extend(
                [
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--model",
                    model,
                    "--permission-prompts",
                    "none",
                    "--tools",
                    tools.as_str(),
                    "--settings",
                    paths.settings,
                ]
                .map(s),
            );
            // The memory tool is an MCP server, not a built-in tool, so `--tools` does not
            // name it. The permission rules let its tools run, and the start-up check expects
            // exactly this server. The option takes several values, so a flag follows it.
            if let Some(server) = paths.memory {
                args.extend([s("--mcp-config"), s(paths.mcp)]);
                plan.mcp = Some(server.claude_config());
            }
            // Without the operator's configuration, no settings but SAIO's: not the user's
            // (allow rules, extra folders, hooks) and not the repository's. The empty value is
            // spelled so it is one plain argument. The mode comes from SAIO's file, not a flag,
            // so what the client reports as its mode shows that the file was read.
            if user_config {
                args.push(s("--setting-sources=user"));
            } else {
                args.extend(
                    [
                        "--setting-sources=",
                        "--strict-mcp-config",
                        "--disable-slash-commands",
                    ]
                    .map(s),
                );
            }
            // A start that may be continued keeps its session, the one place the client writes
            // the conversation outside the project.
            if !ask.keeps_session() {
                args.push(s("--no-session-persistence"));
            }
            if let Some(id) = ask.resume {
                args.extend([s("--resume"), s(id)]);
            }
            if let Some(id) = ask.start_id {
                args.extend([s("--session-id"), s(id)]);
            }
            if let Some(usd) = budget_usd {
                if !usd.is_finite() || usd <= 0.0 {
                    return Err("budget_exceeded");
                }
                args.extend([s("--max-budget-usd"), usd.to_string()]);
            }
            if let (true, Some(schema)) = (inline, &schema) {
                args.extend([s("--json-schema"), schema.to_string()]);
            }
            let mut deny = controls.deny.clone();
            // No one is there to ask, so what a guarded shell would destroy is denied.
            if controls.shell && profile.permissions.guarded_shell {
                deny.extend(destructive_rules());
            }
            let mut allow = controls.allow.clone();
            if paths.memory.is_some() {
                allow.extend(memory::claude_tools());
            }
            plan.settings = Some(
                json!({"permissions": {
                    "defaultMode": mode, "allow": allow, "deny": deny
                }})
                .to_string(),
            );
            plan.expect = Some(Expect {
                mode,
                tools: expect_tools,
                user_config,
                memory: paths.memory.is_some(),
            });
        }
        Client::Codex => {
            let sandbox = if controls.write {
                "workspace-write"
            } else {
                "read-only"
            };
            let web = controls.web.to_string();
            args.push(s("exec"));
            if ask.resume.is_some() {
                args.push(s("resume"));
            }
            args.push(s("--json"));
            // Without the operator's configuration, the user's (MCP servers among it) and the
            // repository's rules are not loaded. The sign-in is still found.
            if !user_config {
                args.extend(["--ignore-user-config", "--ignore-rules"].map(s));
            }
            args.extend(
                [
                    "--skip-git-repo-check",
                    "-c",
                    "approval_policy=never",
                    "-c",
                    if controls.web {
                        "web_search=live"
                    } else {
                        "web_search=disabled"
                    },
                ]
                .map(s),
            );
            if !ask.keeps_session() {
                args.push(s("--ephemeral"));
            }
            // `exec resume` has no `--sandbox`, the setting it stands for does the same.
            if ask.resume.is_some() {
                args.extend([s("-c"), format!("sandbox_mode={sandbox}")]);
            } else {
                args.extend([s("--sandbox"), s(sandbox)]);
            }
            if controls.write {
                args.extend([
                    s("-c"),
                    format!("sandbox_workspace_write.network_access={web}"),
                    s("-c"),
                    s("sandbox_workspace_write.exclude_slash_tmp=true"),
                    s("-c"),
                    s("sandbox_workspace_write.exclude_tmpdir_env_var=true"),
                ]);
                let roots: Vec<&str> = profile
                    .permissions
                    .writable_roots
                    .iter()
                    .map(|root| root.trim())
                    .filter(|root| !root.is_empty())
                    .collect();
                if !roots.is_empty() {
                    // A TOML array of literal strings, each a plain path a shim can take.
                    if !roots
                        .iter()
                        .all(|root| shim_safe(root) && !root.contains(['[', ']', '\'']))
                    {
                        return Err("client_unsafe");
                    }
                    let list: Vec<String> = roots.iter().map(|root| format!("'{root}'")).collect();
                    args.extend([
                        s("-c"),
                        format!(
                            "sandbox_workspace_write.writable_roots=[{}]",
                            list.join(",")
                        ),
                    ]);
                }
            }
            // What the client can do that no permission of the profile names: browsers, the
            // computer, apps and plugins, hooks, other agents, images, a background daemon.
            for feature in &controls.codex_off {
                args.extend([s("--disable"), s(feature)]);
            }
            if !controls.shell {
                // Only as far as the client lets it: it keeps `unified_exec` on whatever is
                // asked, so commands can still run, inside the sandbox.
                args.extend(["--disable", "shell_tool", "--disable", "unified_exec"].map(s));
            }
            if let Some(server) = paths.memory {
                args.extend(server.codex_overrides(!inline).ok_or("client_unsafe")?);
            }
            if model != "default" {
                args.extend([s("-m"), s(model)]);
            }
            if let Some(schema) = &schema {
                args.extend([s("--output-schema"), s(paths.schema)]);
                plan.schema = Some(schema.to_string());
            }
            // `exec resume` reads the session, then the prompt, after its options.
            if let Some(id) = ask.resume {
                args.push(s(id));
            }
            args.push(s("-"));
        }
        Client::Antigravity => {
            // No `-p`, which takes the next argument: the prompt comes on standard input.
            args.push(format!("--gemini_dir={}", paths.home));
            args.extend(
                [
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                ]
                .map(s),
            );
            if model != "default" {
                args.extend([s("--model"), s(model)]);
            }
            if let Some(schema) = &schema {
                args.extend([s("--json-schema"), s(paths.schema)]);
                plan.schema = Some(schema.to_string());
            }
            // The conversation is stored in the folder, which a later start is given again.
            if let Some(id) = ask.resume {
                args.extend([s("--conversation"), s(id)]);
            }
            let mut allow = controls.allow.clone();
            let mut deny = controls.deny.clone();
            deny.extend(antigravity::protected_rules());
            if controls.shell && profile.permissions.guarded_shell {
                deny.extend(antigravity_destructive_rules());
            }
            let memory = paths.memory.is_some();
            if let Some(server) = paths.memory {
                allow.push(format!("mcp({}/*)", memory::SERVER));
                plan.mcp = Some(server.antigravity_config());
            }
            plan.settings = Some(antigravity::settings("request-review", &allow, &deny));
            // Some tools run whatever the rules say (`search_web`), so a hook refuses them.
            plan.hooks = Some(antigravity::hooks(&antigravity::denied_tools(
                controls.read,
                controls.write,
                controls.shell,
                controls.web,
                memory,
            )));
            plan.expect = Some(Expect {
                mode: "request-review",
                tools: antigravity::known_tools(),
                user_config: false,
                memory,
            });
        }
    }
    plan.args = args;
    Ok(plan)
}

/// Whether `arg` is something the batch shim of an npm-installed client can be
/// given safely. `cmd.exe` reads `& | < > ^ % " ( ) !`, spaces and line breaks
/// as syntax, so an argument is let through only when it is plain. `[ ] '` are plain to it,
/// and spell a TOML list of literal strings.
pub fn shim_safe(arg: &str) -> bool {
    !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/=,+@-[]'".contains(&b))
}
