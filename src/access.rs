//! The original token retains its history. Additional identities are opt-in,
//! loaded at startup, and have no implied permission to publish snapshots.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::HashSet, path::Path};
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Chat,
    Awareness,
    Search,
    History,
    Agents,
    Publish,
    Dashboard,
    Images,
    Notes,
    Dispatch,
    Assistants,
    Questions,
    Workspace,
    Memory,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: String,
    scopes: HashSet<Scope>,
    #[serde(default)]
    pub history_for: Vec<String>,
    #[serde(default)]
    pub link_owner: bool,
    #[serde(default)]
    pub recent_with: Option<String>,
    #[serde(default)]
    pub images_for: Vec<String>,
}
impl Identity {
    pub fn group(&self) -> &str {
        if self.link_owner { "owner" } else { &self.id }
    }
    pub fn can(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    token: String,
    identity: Identity,
}
pub struct Access(Vec<Entry>);
impl Access {
    pub fn load(owner: String, file: Option<&Path>) -> Result<Self> {
        use Scope::*;
        let mut entries = vec![Entry {
            token: owner,
            identity: Identity {
                id: "owner".into(),
                scopes: [
                    Chat, Search, History, Agents, Images, Notes, Dispatch, Workspace, Memory,
                    Assistants, Questions, Awareness,
                ]
                .into(),
                history_for: vec![],
                link_owner: false,
                recent_with: None,
                images_for: vec![],
            },
        }];
        if let Some(file) = file {
            // Never include serde's diagnostic (possibly a secret) in logs.
            let devices: Vec<Entry> = serde_json::from_slice(&std::fs::read(file)?)
                .map_err(|_| anyhow::anyhow!("invalid devices file"))?;
            for entry in devices {
                let client = &entry.identity;
                ensure!(
                    (1..=48).contains(&client.id.len())
                        && client
                            .id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                        && (32..=256).contains(&entry.token.len())
                        && entry.token.bytes().all(|b| b.is_ascii_graphic())
                        && !client.scopes.is_empty()
                        && (!(client.can(Publish) || client.can(Dashboard))
                            || client.scopes.len() == 1)
                        && ((client.history_for.is_empty() && client.images_for.is_empty())
                            || client.can(Dashboard))
                        && client.recent_with.as_deref().is_none_or(|peer| {
                            client.can(Chat)
                                && peer != client.id
                                && peer != "owner"
                                && (1..=48).contains(&peer.len())
                                && peer
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                        })
                        && (!client.link_owner
                            || (client.can(Memory)
                                && client.can(Agents)
                                && !entries.iter().any(|e| e.identity.link_owner)))
                        && (!client.can(Awareness) || client.can(Chat))
                        && (!client.can(Memory) || client.can(Chat))
                        && (!client.can(Dispatch) || client.can(Chat))
                        && (!client.can(Questions) || (client.link_owner && client.can(Chat)))
                        && (!client.can(Assistants) || (client.can(Chat) && client.link_owner))
                        && (!client.can(Workspace) || client.can(Dispatch))
                        && (!client.can(Notes) || client.can(Chat))
                        && (!client.can(Images) || client.can(Chat))
                        && (!client.can(Search) || client.can(Chat))
                        && entries
                            .iter()
                            .all(|e| e.identity.id != client.id && e.token != entry.token),
                    "invalid or duplicate device"
                );
                entries.push(entry);
            }
        }
        for entry in &entries {
            for (owners, scope) in [
                (&entry.identity.history_for, Chat),
                (&entry.identity.images_for, Images),
            ] {
                ensure!(
                    owners.len() <= 32
                        && owners
                            .iter()
                            .enumerate()
                            .all(|(i, id)| !owners[..i].contains(id)
                                && entries
                                    .iter()
                                    .any(|e| e.identity.id == *id && e.identity.can(scope))),
                    "invalid dashboard grant"
                );
            }
        }
        Ok(Self(entries))
    }
    // A chat-only pairing never changes group(), owner privileges or the scope
    // used by the recent-list API. A missing or unilateral grant is inert.
    pub fn companion(&self, client: &Identity) -> Option<&str> {
        let peer = client.recent_with.as_deref()?;
        self.0
            .iter()
            .map(|e| &e.identity)
            .find(|other| peer == other.id && other.recent_with.as_deref() == Some(&client.id))
            .map(|other| other.id.as_str())
    }
    pub fn partner(&self, client: &Identity) -> Option<&str> {
        if client.link_owner {
            return Some("owner");
        }
        if client.id == "owner" {
            self.0
                .iter()
                .find(|e| e.identity.link_owner)
                .map(|e| e.identity.id.as_str())
        } else {
            None
        }
    }
    pub fn companions(&self) -> Vec<&str> {
        self.0
            .iter()
            .filter(|e| e.identity.can(Scope::Awareness))
            .map(|e| e.identity.id.as_str())
            .collect()
    }

    pub fn identify(&self, token: &str) -> Option<Identity> {
        let mut found = None;
        for entry in &self.0 {
            if bool::from(entry.token.as_bytes().ct_eq(token.as_bytes())) {
                found = Some(entry.identity.clone());
            }
        }
        found
    }
}
