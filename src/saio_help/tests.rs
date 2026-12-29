use std::path::Path;

use crate::app::{AgentsHubTab, GlobalView, Tab};
use crate::model::{
    ChatMode, Escalation, ExecutionLocation, FileOutputPolicy, MergeMethod, NetworkMode, NodeKind,
    PermissionMode, Priority, Project, ProviderKind, ReasoningEffort, SkillActivation, TaskStatus,
    TriggerSpec,
};
use crate::project::{Registry, ThemePreference};
use crate::run::redact::Redactor;
use crate::store::tests::memory as memory_store;
use crate::ui::app_settings::Section as AppSettingsSection;

use super::{HELP_PREAMBLE, SAIO_HELP_GUIDE, build_help_context, topic_section};

fn assert_guide_mentions(label: &str, keyword: &str) {
    assert!(
        SAIO_HELP_GUIDE
            .to_ascii_lowercase()
            .contains(&keyword.to_ascii_lowercase()),
        "SAIO_HELP_GUIDE is missing documentation for {label} (expected keyword {keyword:?})"
    );
}

#[test]
fn anti_drift_node_kinds_documented() {
    for kind in NodeKind::ALL {
        let keyword = match kind {
            NodeKind::Agent => "`agent`",
            NodeKind::HumanApproval => "`human_approval`",
            NodeKind::TestPipeline => "`test_pipeline`",
            NodeKind::OrchestratorDecision => "`orchestrator_decision`",
            NodeKind::Condition => "`condition`",
            NodeKind::Loop => "`loop`",
            NodeKind::File => "`file`",
            NodeKind::Transform => "`transform`",
            NodeKind::Command => "`command`",
            NodeKind::HttpRequest => "`http_request`",
            NodeKind::GitHub => "`github`",
            NodeKind::DiscordWebhook => "`discord_webhook`",
            NodeKind::Integration => "`integration`",
            NodeKind::SourceControl => "`source_control`",
            NodeKind::DynamicFanout => "`dynamic_fanout`",
            NodeKind::TaskPicker => "`task_picker`",
            NodeKind::Join => "`join`",
        };
        assert_guide_mentions(&format!("NodeKind::{kind:?}"), keyword);
    }
}

#[test]
fn anti_drift_trigger_specs_documented() {
    let specs = [
        TriggerSpec::Schedule {
            interval_seconds: 60,
        },
        TriggerSpec::FileWatch {
            directory: String::new(),
            pattern: String::new(),
            debounce_ms: 500,
        },
        TriggerSpec::TaskEvent {
            event: "any".into(),
        },
        TriggerSpec::GitEvent {
            event: "any".into(),
        },
        TriggerSpec::FlowCompleted {
            source_flow_id: String::new(),
            on_status: "any".into(),
        },
    ];
    for spec in specs {
        let keyword = match spec {
            TriggerSpec::Schedule { .. } => "`schedule`",
            TriggerSpec::FileWatch { .. } => "`file_watch`",
            TriggerSpec::TaskEvent { .. } => "`task_event`",
            TriggerSpec::GitEvent { .. } => "`git_event`",
            TriggerSpec::FlowCompleted { .. } => "`flow_completed`",
        };
        assert_guide_mentions(&format!("TriggerSpec::{}", spec.kind_key()), keyword);
    }
}

#[test]
fn anti_drift_provider_kinds_documented() {
    let kinds = [
        ProviderKind::Api,
        ProviderKind::NativeClient,
        ProviderKind::LocalServer,
    ];
    for kind in kinds {
        let keyword = match kind {
            ProviderKind::Api => "`Api`",
            ProviderKind::NativeClient => "`NativeClient`",
            ProviderKind::LocalServer => "`LocalServer`",
        };
        assert_guide_mentions(&format!("ProviderKind::{kind:?}"), keyword);
    }
}

#[test]
fn anti_drift_permission_modes_documented() {
    for mode in PermissionMode::ALL {
        let keyword = match mode {
            PermissionMode::ReadOnly => "`ReadOnly`",
            PermissionMode::Plan => "`Plan`",
            PermissionMode::Ask => "`Ask`",
            PermissionMode::Auto => "`Auto`",
        };
        assert_guide_mentions(&format!("PermissionMode::{mode:?}"), keyword);
    }
}

#[test]
fn anti_drift_execution_locations_documented() {
    for loc in ExecutionLocation::ALL {
        let keyword = match loc {
            ExecutionLocation::Worktree => "`Worktree`",
            ExecutionLocation::Local => "`Local`",
        };
        assert_guide_mentions(&format!("ExecutionLocation::{loc:?}"), keyword);
    }
}

#[test]
fn anti_drift_chat_modes_documented() {
    for mode in ChatMode::ALL {
        let keyword = match mode {
            ChatMode::Project => "`Project`",
            ChatMode::Config => "`Config`",
            ChatMode::Help => "`Help`",
        };
        assert_guide_mentions(&format!("ChatMode::{mode:?}"), keyword);
    }
}

#[test]
fn anti_drift_theme_preferences_documented() {
    for pref in ThemePreference::ALL {
        let keyword = match pref {
            ThemePreference::System => "`System`",
            ThemePreference::Light => "`Light`",
            ThemePreference::Dark => "`Dark`",
        };
        assert_guide_mentions(&format!("ThemePreference::{pref:?}"), keyword);
    }
}

#[test]
fn anti_drift_network_modes_documented() {
    for mode in NetworkMode::ALL {
        let keyword = match mode {
            NetworkMode::Disabled => "`Disabled`",
            NetworkMode::Allowlist => "`Allowlist`",
            NetworkMode::Restricted => "`Restricted`",
            NetworkMode::Unrestricted => "`Unrestricted`",
        };
        assert_guide_mentions(&format!("NetworkMode::{mode:?}"), keyword);
    }
}

#[test]
fn anti_drift_escalations_documented() {
    for esc in Escalation::ALL {
        let keyword = match esc {
            Escalation::AutoDeny => "`AutoDeny`",
            Escalation::AutoAllow => "`AutoAllow`",
            Escalation::HumanApproval => "`HumanApproval`",
        };
        assert_guide_mentions(&format!("Escalation::{esc:?}"), keyword);
    }
}

#[test]
fn anti_drift_skill_activations_documented() {
    let activations = [
        SkillActivation::Global,
        SkillActivation::ByRole { roles: Vec::new() },
        SkillActivation::Assigned,
    ];
    for act in activations {
        let keyword = match act {
            SkillActivation::Global => "`Global`",
            SkillActivation::ByRole { .. } => "`ByRole`",
            SkillActivation::Assigned => "`Assigned`",
        };
        assert_guide_mentions(&format!("SkillActivation::{}", act.key()), keyword);
    }
}

#[test]
fn anti_drift_task_priorities_and_statuses_documented() {
    for priority in Priority::ALL {
        let keyword = match priority {
            Priority::Low => "`Low`",
            Priority::Medium => "`Medium`",
            Priority::High => "`High`",
            Priority::Critical => "`Critical`",
        };
        assert_guide_mentions(&format!("Priority::{priority:?}"), keyword);
    }

    for status in TaskStatus::ALL {
        let keyword = match status {
            TaskStatus::Open => "`Open`",
            TaskStatus::InProgress => "`In progress`",
            TaskStatus::Blocked => "`Blocked`",
            TaskStatus::Done => "`Done`",
        };
        assert_guide_mentions(&format!("TaskStatus::{status:?}"), keyword);
    }
}

#[test]
fn anti_drift_merge_methods_and_file_output_policies_documented() {
    for method in MergeMethod::ALL {
        let keyword = match method {
            MergeMethod::Merge => "`Merge`",
            MergeMethod::Squash => "`Squash`",
            MergeMethod::Rebase => "`Rebase`",
        };
        assert_guide_mentions(&format!("MergeMethod::{method:?}"), keyword);
    }

    for policy in FileOutputPolicy::ALL {
        let keyword = match policy {
            FileOutputPolicy::RunOnly => "`RunOnly`",
            FileOutputPolicy::AutoWrite => "`AutoWrite`",
            FileOutputPolicy::AwaitDiffReview => "`AwaitDiffReview`",
        };
        assert_guide_mentions(&format!("FileOutputPolicy::{policy:?}"), keyword);
    }
}

#[test]
fn anti_drift_reasoning_efforts_documented() {
    for effort in ReasoningEffort::ALL {
        let keyword = format!("`{}`", effort.key());
        assert_guide_mentions(&format!("ReasoningEffort::{effort:?}"), &keyword);
    }
}

#[test]
fn anti_drift_ui_navigation_enums_documented() {
    let sections = [
        AppSettingsSection::Appearance,
        AppSettingsSection::Conversations,
        AppSettingsSection::Providers,
        AppSettingsSection::Updates,
    ];
    for section in sections {
        let keyword = match section {
            AppSettingsSection::Appearance => "**Appearance**",
            AppSettingsSection::Conversations => "**Conversations**",
            AppSettingsSection::Providers => "**Providers**",
            AppSettingsSection::Updates => "**Updates**",
        };
        assert_guide_mentions(&format!("AppSettingsSection::{section:?}"), keyword);
    }

    let views = [
        GlobalView::Project,
        GlobalView::Inbox,
        GlobalView::AgentsHub,
        GlobalView::Workflows,
        GlobalView::Settings,
        GlobalView::ReleaseNotes,
    ];
    for view in views {
        let keyword = match view {
            GlobalView::Project => "**Projects list**",
            GlobalView::Inbox => "**Inbox**",
            GlobalView::AgentsHub => "**Agents**",
            GlobalView::Workflows => "**Workflows**",
            GlobalView::Settings => "**Settings**",
            GlobalView::ReleaseNotes => "**Release Notes**",
        };
        assert_guide_mentions(&format!("GlobalView::{view:?}"), keyword);
    }

    let tabs = [Tab::Threads, Tab::Tasks, Tab::Runs, Tab::Settings];
    for tab in tabs {
        let keyword = match tab {
            Tab::Threads => "**New conversation**",
            Tab::Tasks => "**Tasks**",
            Tab::Runs => "**Automations**",
            Tab::Settings => "**Project settings**",
        };
        assert_guide_mentions(&format!("Tab::{tab:?}"), keyword);
    }

    let hub_tabs = [
        AgentsHubTab::Agents,
        AgentsHubTab::Roles,
        AgentsHubTab::Skills,
        AgentsHubTab::Instructions,
    ];
    for tab in hub_tabs {
        let keyword = match tab {
            AgentsHubTab::Agents => "**Agents**:",
            AgentsHubTab::Roles => "**Roles**:",
            AgentsHubTab::Skills => "**Skills**:",
            AgentsHubTab::Instructions => "**Instructions**:",
        };
        assert_guide_mentions(&format!("AgentsHubTab::{tab:?}"), keyword);
    }
}

#[test]
fn topic_section_returns_full_guide_when_empty_or_none() {
    assert_eq!(topic_section(None), SAIO_HELP_GUIDE);
    assert_eq!(topic_section(Some("   ")), SAIO_HELP_GUIDE);
}

#[test]
fn topic_section_matches_heading_case_insensitively() {
    let workflows = topic_section(Some("workflows"));
    assert!(workflows.starts_with("## Workflows & Step Kinds"));
    assert!(!workflows.contains("## Keyboard Shortcuts & Where Is Index"));

    let shortcuts = topic_section(Some("SHORTCUTS"));
    assert!(shortcuts.starts_with("## Keyboard Shortcuts & Where Is Index"));
    assert!(shortcuts.contains("Ctrl+K"));
}

#[test]
fn topic_section_falls_back_to_body_match_and_then_full_guide() {
    let codex = topic_section(Some("llama.cpp"));
    assert!(codex.contains("## Providers & Native Clients"));

    let unknown = topic_section(Some("nonexistent_feature_xyz_123"));
    assert!(unknown.contains("No specific section matched"));
    assert!(unknown.contains(SAIO_HELP_GUIDE));
}

#[test]
fn build_help_context_includes_nonce_delimiters_live_summary_and_redacts_secrets() {
    let app_store = memory_store();
    let project_store = memory_store();
    let secret = "sk-proj-supersecretvalue1234567890";
    project_store
        .set_project(&Project {
            id: "proj-1".into(),
            name: format!("Demo {secret}"),
            description: String::new(),
            path: "/tmp/demo".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
        })
        .expect("set project");

    let mut registry = Registry::default();
    registry.theme = ThemePreference::Dark;
    registry.zoom = 110;
    registry.project_memory = false;
    let redactor = Redactor::new([secret.to_owned()]);
    let ctx = build_help_context(
        Some(&app_store),
        &project_store,
        &registry,
        Path::new("/tmp/demo"),
        &redactor,
    );

    let first_line = ctx.lines().next().expect("begin line");
    let last_line = ctx.lines().last().expect("end line");
    assert!(first_line.starts_with("-----BEGIN SAIO HELP REFERENCE "));
    assert!(first_line.ends_with("-----"));
    let nonce = first_line
        .trim_start_matches("-----BEGIN SAIO HELP REFERENCE ")
        .trim_end_matches("-----");
    assert_eq!(nonce.len(), 32);
    assert_eq!(
        last_line,
        format!("-----END SAIO HELP REFERENCE {nonce}-----")
    );

    assert!(ctx.contains("theme=dark"));
    assert!(ctx.contains("zoom=110%"));
    assert!(ctx.contains("project_memory=false"));
    assert!(ctx.contains("Demo [redacted]"));
    assert!(!ctx.contains(secret));
    assert!(HELP_PREAMBLE.contains("/config"));
    assert!(HELP_PREAMBLE.contains("/build"));
}

#[test]
fn chat_mode_helpers_and_serde() {
    assert_eq!(ChatMode::default(), ChatMode::Project);
    assert_eq!(ChatMode::Project.key(), "project");
    assert_eq!(ChatMode::Config.key(), "config");
    assert_eq!(ChatMode::Help.key(), "help");
    assert!(!ChatMode::Project.is_saio_assistant());
    assert!(ChatMode::Config.is_saio_assistant());
    assert!(ChatMode::Help.is_saio_assistant());

    let json = serde_json::to_string(&ChatMode::Config).unwrap();
    assert_eq!(json, "\"config\"");
    let parsed: ChatMode = serde_json::from_str("\"help\"").unwrap();
    assert_eq!(parsed, ChatMode::Help);
}
