//! Typed data, ports, taint labels, and configuration structs for loop, file, transform,
//! command, HTTP, GitHub, and Discord webhook workflow nodes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Type of a value carried by a workflow node port or stored in `NodeState::outputs`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Text,
    Number,
    Boolean,
    Json,
    List,
    File,
    Branch,
    Pr,
    CiStatus,
    #[default]
    Any,
}

impl ValueType {
    pub fn key(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Json => "json",
            Self::List => "list",
            Self::File => "file",
            Self::Branch => "branch",
            Self::Pr => "pr",
            Self::CiStatus => "ci_status",
            Self::Any => "any",
        }
    }

    pub fn is_compatible_with(self, expected: Self) -> bool {
        self == expected
            || self == Self::Any
            || expected == Self::Any
            || (self == Self::Json && expected == Self::Text)
            || (self == Self::Branch && expected == Self::Text)
            || (self == Self::CiStatus && expected == Self::Text)
    }
}

/// Declared input or output port on a workflow node.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortSpec {
    pub name: String,
    pub label: String,
    pub value_type: ValueType,
    #[serde(default)]
    pub required: bool,
}

/// Data connection mapping a typed output port of `from_node` to an input port of `to_node`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DataEdge {
    pub from_node: String,
    pub from_port: String,
    pub to_node: String,
    pub to_port: String,
}

/// Provenance label controlling which sinks a value may enter.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Taint {
    #[default]
    Trusted,
    UntrustedAgent,
    UntrustedExternal,
    Secret,
}

impl Taint {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Secret, _) | (_, Self::Secret) => Self::Secret,
            (Self::UntrustedAgent, _) | (_, Self::UntrustedAgent) => Self::UntrustedAgent,
            (Self::UntrustedExternal, _) | (_, Self::UntrustedExternal) => Self::UntrustedExternal,
            _ => Self::Trusted,
        }
    }

    pub fn is_untrusted(self) -> bool {
        matches!(self, Self::UntrustedAgent | Self::UntrustedExternal)
    }
}

/// Typed runtime output value carrying provenance metadata.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct TypedValue {
    #[serde(default)]
    pub value_type: ValueType,
    #[serde(default)]
    pub value: serde_json::Value,
    #[serde(default)]
    pub taint: Taint,
}

impl TypedValue {
    pub fn new(value_type: ValueType, value: serde_json::Value, taint: Taint) -> Self {
        Self {
            value_type,
            value,
            taint,
        }
    }
}

fn default_loop_max() -> u32 {
    20
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LoopConfig {
    /// Expression evaluating to a list (e.g. `{{transform.rows}}` or `{{review.findings}}`).
    pub items_expr: String,
    /// Hard upper bound on iterations (`1..=500`).
    #[serde(default = "default_loop_max")]
    pub max_iterations: u32,
    /// Optional target step id inside the loop (informational / canvas annotation).
    pub target_node: String,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self {
            items_expr: String::new(),
            max_iterations: default_loop_max(),
            target_node: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileOp {
    #[default]
    Read,
    Write,
    List,
}

impl FileOp {
    pub const ALL: [Self; 3] = [Self::Read, Self::Write, Self::List];

    pub fn key(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::List => "list",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    #[default]
    Auto,
    Json,
    Csv,
    Tsv,
    Text,
    Markdown,
}

impl FileFormat {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Json,
        Self::Csv,
        Self::Tsv,
        Self::Text,
        Self::Markdown,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Text => "text",
            Self::Markdown => "markdown",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FileNodeConfig {
    pub op: FileOp,
    /// Relative path inside the workspace (e.g. `data/input.csv`).
    pub path: String,
    pub format: FileFormat,
    /// Template rendered when `op == FileOp::Write`.
    pub content_template: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransformOp {
    #[default]
    ParseJson,
    ParseCsv,
    FormatJson,
    FormatCsv,
    Filter,
    MapFields,
    Template,
    Aggregate,
}

impl TransformOp {
    pub const ALL: [Self; 8] = [
        Self::ParseJson,
        Self::ParseCsv,
        Self::FormatJson,
        Self::FormatCsv,
        Self::Filter,
        Self::MapFields,
        Self::Template,
        Self::Aggregate,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::ParseJson => "parse_json",
            Self::ParseCsv => "parse_csv",
            Self::FormatJson => "format_json",
            Self::FormatCsv => "format_csv",
            Self::Filter => "filter",
            Self::MapFields => "map_fields",
            Self::Template => "template",
            Self::Aggregate => "aggregate",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TransformNodeConfig {
    pub op: TransformOp,
    /// Source expression (e.g. `{{read.text}}` or `{{parse.data}}`).
    pub input_expr: String,
    /// Field name used by `Filter`, `MapFields`, or `Aggregate`.
    pub field: String,
    /// Comparison value for `Filter`, or comma-separated `dst=src` list for `MapFields`.
    pub value: String,
    /// Output template for `Template` (rendered safely with `{{...}}`).
    pub template: String,
    /// Delimiter for CSV/TSV (`","` default or `"\t"`).
    pub delimiter: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommandNodeConfig {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub const ALL: [Self; 5] = [Self::Get, Self::Post, Self::Put, Self::Patch, Self::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HttpNodeConfig {
    /// Project destination id (`ProjectDestination`) authorizing this request's host/method.
    pub destination_id: String,
    pub method: HttpMethod,
    /// Relative path appended to the destination's `base_url` (must not escape origin).
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body_template: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GitHubOp {
    #[default]
    GetIssue,
    CreateIssue,
    UpdateIssue,
    AddComment,
    CreateBranch,
    OpenPr,
    GetPrChecks,
    MergePr,
}

impl GitHubOp {
    pub const ALL: [Self; 8] = [
        Self::GetIssue,
        Self::CreateIssue,
        Self::UpdateIssue,
        Self::AddComment,
        Self::CreateBranch,
        Self::OpenPr,
        Self::GetPrChecks,
        Self::MergePr,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::GetIssue => "get_issue",
            Self::CreateIssue => "create_issue",
            Self::UpdateIssue => "update_issue",
            Self::AddComment => "add_comment",
            Self::CreateBranch => "create_branch",
            Self::OpenPr => "open_pr",
            Self::GetPrChecks => "get_pr_checks",
            Self::MergePr => "merge_pr",
        }
    }

    pub fn requires_git(self) -> bool {
        matches!(self, Self::CreateBranch | Self::OpenPr | Self::MergePr)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GitHubNodeConfig {
    pub op: GitHubOp,
    /// Issue or PR number (optional template resolving to an integer).
    pub number: String,
    pub title_template: String,
    pub body_template: String,
    pub branch: String,
    pub labels: Vec<String>,
    /// Optional issue state (`open` / `closed`) for `UpdateIssue`.
    pub state: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DiscordNodeConfig {
    /// Project destination id (`DestinationKind::DiscordWebhook`).
    pub destination_id: String,
    /// Message template supporting `{{step.field}}` placeholders (max 2000 chars).
    pub message_template: String,
}
