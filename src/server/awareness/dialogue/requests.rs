//! Composable local read tools for the Familiar inquiry harness.
//! Deliberately read-only: no writes, raw terminal input, or arbitrary RPCs.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(in crate::server) enum ScopeOfList {
    #[default]
    Active,
    Waiting,
    All,
    Previous,
    More,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(in crate::server) enum Kind {
    #[default]
    All,
    Progress,
    Decision,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(in crate::server) enum InspectDetail {
    #[default]
    All,
    Activity,
    Question,
    Options,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(in crate::server) enum Read {
    FleetOverview {
        #[serde(default)]
        scope: ScopeOfList,
        target: Option<String>,
    },
    InspectAgent {
        target: String,
        #[serde(default)]
        detail: InspectDetail,
    },
    SearchWork {
        target: Option<String>,
        #[serde(default)]
        kind: Kind,
        query: Option<String>,
    },
    WorkSource {},
    SearchHandbook {
        query: String,
    },
    SearchMemory {
        query: String,
    },
    RememberFact {
        fact: String,
        #[serde(default)]
        topic: Option<String>,
        #[serde(default)]
        kind: Option<String>,
    },
    RecallMemory {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        topic: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    ForgetFact {
        target: String,
    },
    McpCall {
        server: String,
        tool: String,
        arguments: String,
    },
    WebSearch {
        query: String,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        period: Option<String>,
    },
}

impl Read {
    pub fn name(&self) -> &'static str {
        match self {
            Self::FleetOverview { .. } => "fleet_overview",
            Self::InspectAgent { .. } => "inspect_agent",
            Self::SearchWork { .. } => "search_work",
            Self::WorkSource {} => "work_source",
            Self::SearchHandbook { .. } => "search_handbook",
            Self::SearchMemory { .. } => "search_memory",
            Self::RememberFact { .. } => "remember_fact",
            Self::RecallMemory { .. } => "recall_memory",
            Self::ForgetFact { .. } => "forget_fact",
            Self::McpCall { .. } => "mcp_call",
            Self::WebSearch { .. } => "web_search",
        }
    }

    pub(super) fn target(&self) -> Option<&str> {
        match self {
            Self::FleetOverview { target, .. } | Self::SearchWork { target, .. } => {
                target.as_deref()
            }
            Self::InspectAgent { target, .. } => Some(target),
            Self::WorkSource {}
            | Self::SearchHandbook { .. }
            | Self::SearchMemory { .. }
            | Self::RememberFact { .. }
            | Self::RecallMemory { .. }
            | Self::ForgetFact { .. }
            | Self::McpCall { .. }
            | Self::WebSearch { .. } => None,
        }
    }

    pub fn subject(&self) -> &'static str {
        fn numeric(s: &str) -> bool {
            s.parse::<usize>().is_ok()
        }
        match self {
            Self::WorkSource {} => "provenance",
            Self::SearchHandbook { .. } => "handbook",
            Self::SearchMemory { .. }
            | Self::RememberFact { .. }
            | Self::RecallMemory { .. }
            | Self::ForgetFact { .. } => "memory",
            Self::McpCall { .. } => "mcp",
            Self::WebSearch { .. } => "web",
            _ => match self.target() {
                None | Some("fleet") => "group",
                Some("focus") => "focus",
                Some(s) if s.strip_prefix('p').is_some_and(numeric) => "ordinal",
                Some(s) if s.strip_prefix('r').is_some_and(numeric) => "recent_subject",
                Some(s) if s.strip_prefix('a').is_some_and(numeric) => "live_id",
                Some(s)
                    if s.strip_prefix('h')
                        .and_then(|s| s.split_once('_'))
                        .is_some_and(|(i, j)| numeric(i) && numeric(j)) =>
                {
                    "history_id"
                }
                _ => "label",
            },
        }
    }

    // Diagnostic categories come from validated parameters. Never log model
    // prose or raw query text.
    pub fn purpose(&self) -> &'static str {
        match self {
            Self::FleetOverview {
                scope: ScopeOfList::Active,
                target: Some(_),
            } => "subject_lookup",
            Self::FleetOverview { scope, .. } => match scope {
                ScopeOfList::Active => "active_or_waiting",
                ScopeOfList::Waiting => "needs_input",
                ScopeOfList::All => "roster",
                ScopeOfList::Previous => "prior_subjects",
                ScopeOfList::More => "continue_list",
            },
            Self::InspectAgent { detail, .. } => match detail {
                InspectDetail::All => "agent_detail",
                InspectDetail::Activity => "recent_report",
                InspectDetail::Question => "open_question",
                InspectDetail::Options => "question_options",
            },
            Self::SearchWork {
                query: Some(_), ..
            } => "topic_search",
            Self::SearchWork { kind, .. } => match kind {
                Kind::All => "recorded_work",
                Kind::Decision => "decisions",
                Kind::Open => "unresolved",
                Kind::Progress => "progress",
            },
            Self::WorkSource {} => "provenance",
            Self::SearchHandbook { .. } => "handbook_lookup",
            Self::SearchMemory { .. } => "memory_lookup",
            Self::RememberFact { .. } => "memory_save",
            Self::RecallMemory { .. } => "memory_recall",
            Self::ForgetFact { .. } => "memory_forget",
            Self::McpCall { .. } => "mcp_read",
            Self::WebSearch { .. } => "web_search",
        }
    }
}
