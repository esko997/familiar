//! A single reviewed plan for workspace creation and optional agent startup.
//! Existing profile launches retain ownership and receipt-based messaging.
//! Other launches use only the operator's fixed per-host executable and cwd.
mod execute;
mod intent;
#[cfg(test)]
mod tests;
pub use execute::{execute, lookup, migrate};
pub use intent::{Request, parse};

use super::{Client, Problem, Query, Snapshot, api, choose, key, launch_place, readable, spoken};
use api::Workspace;

const DUPLICATE: &str = "That name is already in use there. Please choose a different name.";
const CHANGED: &str = "The Side2 destination changed. Please review a fresh request.";
const NO_AGENT: &str = "That agent type isn't configured on this host. Nothing was started.";

#[derive(Clone, PartialEq, Eq)]
struct Location {
    name: String,
    id: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
enum Launch {
    Profile { id: String, label: String },
    Direct { cwd: String },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Plan {
    request: Request,
    host: String,
    epoch: String,
    daemon: String,
    space: Location,
    tab: Option<Location>,
    launch: Option<Launch>,
    close: bool,
}

impl Plan {
    pub fn summary(&self) -> String {
        if self.close || self.request.heard_harness.is_some() {
            "I found a close match. Check the destination and each step before confirming."
        } else {
            "Review the Side2 workspace changes before confirming."
        }
        .into()
    }

    pub fn review(&self) -> String {
        let mut out = format!("Host {}", self.host);
        if self.close || self.request.heard_harness.is_some() {
            let heard = [
                &self.request.heard_harness,
                &self.request.host,
                &self.request.in_space,
                &self.request.in_tab,
            ]
            .into_iter()
            .filter_map(|s| s.as_deref())
            .collect::<Vec<_>>()
            .join(" / ");
            out.push_str(&format!("\nHeard {heard}"));
        }
        for (key, dst) in [("space", Some(&self.space)), ("tab", self.tab.as_ref())] {
            if let Some(dst) = dst {
                let op = if dst.id.is_some() { "Use" } else { "Create" };
                out.push_str(&format!("\n{op} {key} {}", dst.name));
            }
        }
        if let Some(h) = self.request.harness {
            out.push_str(&format!("\nLaunch {h}"));
            if let Some(name) = &self.request.name {
                out.push_str(&format!(" as {name}"));
            }
            match &self.launch {
                Some(Launch::Profile { id, label }) => {
                    out.push_str(&format!("\n{label} ({id})"));
                    if self.request.task.is_some() {
                        out.push_str("\nMessage once if ready");
                    }
                }
                Some(Launch::Direct { cwd }) => {
                    out.push_str(&format!("\nIn {cwd}"));
                    if self.request.task.is_some() {
                        out.push_str("\nTask visible in process list");
                        if self.tab.as_ref().is_some_and(|t| t.id.is_some()) {
                            out.push_str(" and Side2 tab settings");
                        }
                    }
                }
                None => unreachable!(),
            }
        }
        if let Some(text) = &self.request.task {
            out.push_str("\n\n");
            out.push_str(text);
        }
        out
    }
}

fn existing_space(view: &Snapshot, name: &str) -> Result<(Location, bool), Problem> {
    let q = Query::new(name)?;
    let (found, close) = choose(
        view.spaces
            .iter()
            .filter_map(|s| Some((s, q.score(&s.name)?))),
        Problem::Place,
    )?;
    Ok((
        Location {
            name: found.name.clone(),
            id: Some(found.space_id.clone()),
        },
        close,
    ))
}

fn select_place(
    view: &Snapshot,
    r: &Request,
    default: Option<&api::Destination>,
) -> Result<(Location, Option<Location>, bool), &'static str> {
    if let Some(name) = r.space.as_deref() {
        if view.spaces.iter().any(|s| key(&s.name) == key(name)) {
            return Err(DUPLICATE);
        }
        let tab = r.tab.clone().or_else(|| r.harness.map(|_| "Tasks".into()));
        return Ok((
            Location {
                name: name.into(),
                id: None,
            },
            tab.map(|name| Location { name, id: None }),
            false,
        ));
    }
    if r.in_tab.is_some() || (r.tab.is_none() && default.is_some()) {
        let (dst, close) =
            launch_place(view, r.in_tab.as_deref(), default).map_err(|e| e.message())?;
        if r.in_tab.is_none()
            && let Some(rule) = default.and_then(|d| d.restrict.as_ref())
            && (rule.space_id != dst.space_id || rule.tab_id != dst.tab_id)
        {
            return Err(CHANGED);
        }
        return Ok((
            Location {
                name: dst.space,
                id: Some(dst.space_id),
            },
            Some(Location {
                name: dst.tab,
                id: Some(dst.tab_id),
            }),
            close,
        ));
    }
    let (space, close) = if let Some(s) = &r.in_space {
        existing_space(view, s).map_err(|e| e.message())?
    } else if let Some(d) = default {
        let (dst, _) = existing_space(view, &d.space).map_err(|e| e.message())?;
        if dst.name != d.space
            || d.restrict
                .as_ref()
                .is_none_or(|rule| Some(&rule.space_id) != dst.id.as_ref())
        {
            return Err(CHANGED);
        }
        (dst, false)
    } else {
        // A peer without hub defaults gets a clearly displayed destination.
        let mut matches = view.spaces.iter().filter(|s| key(&s.name) == "familiar");
        let space = matches.next();
        if matches.next().is_some() {
            return Err(Problem::Ambiguous.message());
        }
        (
            Location {
                name: space.map_or("Familiar", |s| &s.name).into(),
                id: space.map(|s| s.space_id.clone()),
            },
            false,
        )
    };
    let used = |name: &str| {
        view.tabs
            .iter()
            .any(|t| Some(&t.space_id) == space.id.as_ref() && key(&t.title) == key(name))
    };
    let name = if let Some(name) = &r.tab {
        if used(name) {
            return Err(DUPLICATE);
        }
        name.clone()
    } else {
        let base = r.name.as_deref().unwrap_or("Tasks");
        let mut name = base.to_string();
        for n in 2.. {
            if !used(&name) {
                break;
            }
            name = format!("{base} {n}");
        }
        name
    };
    Ok((space, Some(Location { name, id: None }), close))
}

pub async fn prepare(ws: &Workspace, api: &Client, r: Request) -> Result<Plan, &'static str> {
    if [&r.host, &r.space, &r.in_space, &r.tab, &r.in_tab, &r.name]
        .into_iter()
        .flatten()
        .any(|name| !intent::valid_name(name))
        || r.harness
            .is_some_and(|h| !matches!(h, "codex" | "claude" | "agy"))
        || r.space.is_some() && r.in_space.is_some()
        || r.in_tab.is_some() && (r.space.is_some() || r.tab.is_some() || r.in_space.is_some())
        || r.in_space.is_some() && r.tab.is_none()
        || r.harness.is_none()
            && (r.task.is_some() || r.name.is_some() || r.space.is_none() && r.tab.is_none())
        || r.task.as_deref().is_some_and(|t| !api::valid_text(t))
    {
        return Err(intent::HELP);
    }
    let (host, mut close) = spoken::host(r.host.as_deref().unwrap_or(api.host()), ws.names())
        .map_err(|e| e.message())?;
    let view = ws.snapshot(host).await.map_err(|e| e.message())?;
    let default = api.destination(host);
    let (space, tab, near) = select_place(&view, &r, default)?;
    close |= near;
    let launch = if let Some(harness) = r.harness {
        let target = tab.as_ref().ok_or(intent::HELP)?;
        if let (Some(tid), Some(name)) = (&target.id, &r.name)
            && view
                .sessions
                .iter()
                .any(|s| s.alive && &s.tab_id == tid && key(&s.name) == key(name))
        {
            return Err(DUPLICATE);
        }
        let profile = default
            .filter(|d| {
                host == api.host()
                    && d.space == space.name
                    && d.restrict
                        .as_ref()
                        .is_some_and(|rule| Some(&rule.space_id) == space.id.as_ref())
                    && harness == "codex"
            })
            .and_then(|d| d.profile.as_deref());
        if let Some(id) = profile {
            let grants = api.snapshot(host).await.map_err(|e| e.message())?;
            if grants.daemon_id != view.daemon_id || grants.epoch != view.epoch {
                return Err(CHANGED);
            }
            let p = grants
                .profiles
                .iter()
                .find(|p| {
                    p.profile_id == id
                        && p.harness == harness
                        && readable(&p.label)
                        && p.space_ids.iter().any(|sid| Some(sid) == space.id.as_ref())
                })
                .ok_or(NO_AGENT)?;
            Some(Launch::Profile {
                id: id.into(),
                label: p.label.clone(),
            })
        } else {
            if !ws.supports(host, harness) {
                return Err(NO_AGENT);
            }
            Some(Launch::Direct {
                cwd: ws.cwd(host).ok_or(NO_AGENT)?.into(),
            })
        }
    } else {
        None
    };
    Ok(Plan {
        request: r,
        host: host.into(),
        epoch: view.epoch,
        daemon: view.daemon_id,
        space,
        tab,
        launch,
        close,
    })
}

pub fn route_via_workspace(ws: &Workspace, api: &Client, host: &str) -> bool {
    !matches!(spoken::host(host,ws.names()),Ok((id,_)) if id==api.host())
}
