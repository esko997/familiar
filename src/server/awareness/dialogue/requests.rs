//! The closed set of model-requestable SIDE2 reads. Deliberately no write,
//! raw transcript or arbitrary RPC variant.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(in crate::server) enum ScopeOfList {
    #[default]
    Active,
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(in crate::server) enum Read {
    ListAgents {
        #[serde(default)]
        scope: ScopeOfList,
        target: Option<String>,
    },
    ListWaitingAgents {
        target: Option<String>,
    },
    #[serde(rename = "read_agent_activity")]
    Activity {
        target: String,
    },
    SearchWorkHistory {
        target: Option<String>,
        #[serde(default)]
        kind: Kind,
        query: Option<String>,
    },
}

impl Read {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ListAgents { .. } => "list_agents",
            Self::ListWaitingAgents { .. } => "list_waiting_agents",
            Self::Activity { .. } => "read_agent_activity",
            Self::SearchWorkHistory { .. } => "search_work_history",
        }
    }

    pub(super) fn target(&self) -> Option<&str> {
        match self {
            Self::ListAgents { target, .. }
            | Self::ListWaitingAgents { target }
            | Self::SearchWorkHistory { target, .. } => target.as_deref(),
            Self::Activity { target } => Some(target),
        }
    }

    pub fn subject(&self) -> &'static str {
        fn numeric(s: &str) -> bool {
            s.parse::<usize>().is_ok()
        }
        match self.target() {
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
        }
    }

    // Diagnostic categories come from validated parameters. Never log model
    // prose (including its explanation for choosing a tool).
    pub fn purpose(&self) -> &'static str {
        match self {
            Self::ListAgents {
                scope: ScopeOfList::Active,
                target: Some(_),
            } => "subject_lookup",
            Self::ListAgents { scope, .. } => match scope {
                ScopeOfList::Active => "active_or_waiting",
                ScopeOfList::All => "roster",
                ScopeOfList::Previous => "prior_subjects",
                ScopeOfList::More => "continue_list",
            },
            Self::ListWaitingAgents { .. } => "needs_input",
            Self::Activity { .. } => "recent_report",
            Self::SearchWorkHistory {
                query: Some(_), ..
            } => "topic_search",
            Self::SearchWorkHistory { kind, .. } => match kind {
                Kind::All => "recorded_work",
                Kind::Decision => "decisions",
                Kind::Open => "unresolved",
                Kind::Progress => "progress",
            },
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(in crate::server) enum DetailOfQuestion {
    #[default]
    Question,
    Options,
}

#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(in crate::server) enum Exact {
    ReadQuestion {
        target: Option<String>,
        #[serde(default)]
        detail: DetailOfQuestion,
    },
    WorkSource {},
}
