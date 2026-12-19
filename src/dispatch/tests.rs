use super::*;

pub(super) const LAUNCH: &str = "Please start a new agent shell under the orchid tools-lab tab, investigating the status of $FOOBAR";
const MESSAGE: &str = "Message agent garden-dev on hub saying Please check $FOOBAR: read only.";

pub(super) fn sample() -> Snapshot {
    Snapshot {
        host: "hub".into(),
        epoch: "42".into(),
        spaces: vec![api::Space {
            space_id: "3".into(),
            name: "orchid".into(),
            ..Default::default()
        }],
        tabs: vec![api::Tab {
            space_id: "3".into(),
            tab_id: "8".into(),
            title: "tools-lab".into(),
            ..Default::default()
        }],
        sessions: vec![api::Session {
            space_id: "3".into(),
            tab_id: "8".into(),
            session_id: "9".into(),
            session_ref: "not-for-display".into(),
            name: "garden-dev".into(),
            alive: true,
            harness: "codex".into(),
            state: "idle".into(),
            owned: true,
            can_message: true,
            ..Default::default()
        }],
        profiles: vec![api::Profile {
            harness: "codex".into(),
            profile_id: "review".into(),
            label: "Investigator".into(),
            space_ids: vec!["3".into()],
        }],
        ..Default::default()
    }
}

#[test]
fn explicit_commands_with_exact_destinations() {
    let sample = sample();
    let draft = select(&sample, parse(LAUNCH).unwrap(), None).unwrap();
    assert_eq!(draft.place.tab_id, "8");
    assert_eq!(draft.text(), Some("investigating the status of $FOOBAR"));
    assert!(draft.review().contains("hub / orchid / tools-lab"));
    assert!(draft.review().contains("Investigator"));
    let draft = select(&sample, parse(MESSAGE).unwrap(), None).unwrap();
    assert_eq!(draft.text(), Some("Please check $FOOBAR: read only."));
    assert!(!draft.review().contains("not-for-display"));
    assert!(!draft.summary().contains("FOOBAR"));
    let launch = "Dispatch an agent on hub to check the status of $FOOBAR.";
    assert!(matches!(
        select(&sample, parse(launch).unwrap(), None),
        Err(Problem::Place)
    ));
    let defaults = Destination {
        space: "orchid".into(),
        tab: "tools-lab".into(),
        profile: Some("review".into()),
        restrict: None,
    };
    let draft = select(&sample, parse(launch).unwrap(), Some(&defaults)).unwrap();
    assert_eq!(draft.text(), Some("check the status of $FOOBAR."));
    let full = "Start an agent on hub in orchid tab tools-lab using review to investigate a bug";
    let draft = select(&sample, parse(full).unwrap(), None).unwrap();
    assert!(matches!(&draft.intent,Intent::Launch{host:Some(host),..} if host=="hub"));
    assert_eq!(draft.text(), Some("investigate a bug"));
}

#[test]
fn unrelated_or_incomplete_commands_never_dispatch() {
    for text in [
        "Tell me about the agents",
        "How do you launch an agent?",
        "Don't dispatch an agent",
        "Start a new game",
        "“Message agent editor saying hi.”",
    ] {
        assert!(parse(text).is_none(), "{text}");
    }
    for text in [
        "Message agent garden-dev",
        "Message agent garden-dev: /approve",
        "Message agent garden-dev saying Hello\nEnter",
        "Start an agent in orchid",
        "Start an agent on unknown",
        "Launch an agent in orchid/tools-lab using unknown",
    ] {
        assert!(
            select(&sample(), parse(text).unwrap(), None).is_err(),
            "{text}"
        );
    }
}

#[test]
fn avoid_name_collisions_and_identity_changes() {
    let mut view = sample();
    let resolve = |s: &Snapshot| select(s, parse(MESSAGE).unwrap(), None);
    let first = resolve(&view).unwrap();
    view.sessions[0].session_ref = "replacement".into();
    assert!(first != resolve(&view).unwrap());
    view.sessions[0].state = "working".into();
    assert!(matches!(resolve(&view), Err(Problem::NotReady)));
    view.sessions[0].state = "idle".into();
    view.sessions[0].can_message = false;
    assert!(matches!(resolve(&view), Err(Problem::NotReady)));
    let mut another = sample().sessions.remove(0);
    another.session_id = "12".into();
    another.name = "garden dev".into();
    view.sessions.push(another);
    assert!(matches!(resolve(&view), Err(Problem::Ambiguous)));
    let mut duplicate = view.tabs[0].clone();
    duplicate.tab_id = "17".into();
    view.tabs.push(duplicate);
    assert!(matches!(
        select(&view, parse(LAUNCH).unwrap(), None),
        Err(Problem::Ambiguous)
    ));
}

#[test]
fn ownership_and_profile_grants_are_independent() {
    let mut s = sample();
    s.profiles[0].space_ids = vec!["15".into()];
    assert!(matches!(
        select(&s, parse(LAUNCH).unwrap(), None),
        Err(Problem::Profile)
    ));
    s.sessions[0].owned = false;
    assert!(matches!(
        select(&s, parse(MESSAGE).unwrap(), None),
        Err(Problem::NotReady)
    ));
    let msg = MESSAGE.replace("Message agent", "Message existing agent");
    assert!(select(&s, parse(&msg).unwrap(), None).unwrap().existing());
}

#[test]
fn configured_launch_destination_is_enforced_even_when_a_tab_was_named() {
    let mut d = Destination {
        space: "orchid".into(),
        tab: "tools-lab".into(),
        profile: Some("review".into()),
        restrict: Some(api::Restriction {
            space_id: "3".into(),
            tab_id: "8".into(),
            name: None,
            session_id: None,
        }),
    };
    assert!(select(&sample(), parse(LAUNCH).unwrap(), Some(&d)).is_ok());
    d.restrict.as_mut().unwrap().tab_id = "9".into();
    assert!(select(&sample(), parse(LAUNCH).unwrap(), Some(&d)).is_err());
}

#[test]
fn workspace_creation_and_naming_get_local_help() {
    for text in [
        "Can you please start a new space tab and shell on Studio Node 1 to check the build?",
        "Start a new space, tab, and shell on studio-node1",
        "Create a new Side2 tab",
        "Start an agent on hub in a new tab",
        "Agent name can be Garden.",
        "Can you create agents?",
        "Can you create an agent?",
    ] {
        assert!(matches!(parse(text), Some(Intent::LaunchHelp)), "{text}");
    }
    for text in [
        "Don't create an agent on hub",
        "Start a space adventure",
        "Create a tab in my browser",
    ] {
        assert!(parse(text).is_none(), "{text}");
    }
}

#[test]
fn spoken_hosts_require_one_distinct_route() {
    let names = [
        ("studio-node1", "studio-node1"),
        ("studio_node_1", "studio-node1"),
        ("desktop", "studio-node1"),
    ];
    let resolve = |s: &str| spoken::host(s, names.into_iter());
    for name in [
        "Studio Node One",
        "studio node 1",
        "Studio-Node1",
        "StudioNode1",
        "desk top",
    ] {
        assert_eq!(resolve(name).unwrap(), ("studio-node1", false));
    }
    for name in [
        "Studio Node Fun",
        "Studio Node Won",
        "Studio Node Fund",
        "Studyo node one",
        "desk tup",
    ] {
        assert_eq!(resolve(name).unwrap(), ("studio-node1", true));
    }
    for name in [
        "Studio Node 11",
        "studio node two",
        "studio node",
        "studio\nnode1",
        "unknown",
    ] {
        assert!(resolve(name).is_err(), "{name}");
    }
    let rivals = [("studio-node1", "a"), ("studio-node-fan", "b")];
    assert!(matches!(
        spoken::host("Studio Node Fun", rivals.into_iter()),
        Err(Problem::AmbiguousHost)
    ));
    let names = [("studio-node1", "a"), ("studio_node_1", "b")];
    for name in ["Studio Node One", "Studio Node Fun"] {
        assert!(matches!(
            spoken::host(name, names.into_iter()),
            Err(Problem::AmbiguousHost)
        ));
    }
    assert_eq!(
        spoken::host("Studio-Node1", names.into_iter()).unwrap(),
        ("a", false)
    );
}

#[test]
fn spoken_tabs_profiles_and_initials_review_the_actual_target() {
    let mut snapshot = sample();
    snapshot.tabs[0].title = "ESP32-LED-Matrix".into();
    for place in [
        "the Orchid E S P thirty-two L E D matrix tab",
        "ESP32 LED Matrix",
        "orchid e.s.p. 32 led matrix",
    ] {
        let text = format!("Create a new agent in {place} to check the README.");
        let draft = select(&snapshot, parse(&text).unwrap(), None).unwrap();
        assert!(!draft.close_match);
        assert_eq!(draft.text(), Some("check the README."));
    }
    let text = "Spin up a new agent under Orkid ESP 32 LED matrics using Investigatorr to Check LED-2, then STOP.";
    let draft = select(&snapshot, parse(text).unwrap(), None).unwrap();
    assert!(draft.close_match);
    let preview = draft.review();
    assert!(
        preview.contains("Investigator (review)") && preview.contains("orchid / ESP32-LED-Matrix")
    );
    assert!(preview.contains("Orkid") && preview.ends_with("Check LED-2, then STOP."));
    for place in ["ESP33 LED matrix", "ESP LED matrix", "kitchen"] {
        let text = format!("Launch an agent in {place}");
        assert!(matches!(
            select(&snapshot, parse(&text).unwrap(), None),
            Err(Problem::Place)
        ));
    }
    let mut other = snapshot.tabs[0].clone();
    other.tab_id = "17".into();
    other.title = "ESP32-LED-Matrics".into();
    snapshot.tabs.push(other);
    assert!(matches!(
        select(
            &snapshot,
            parse("Launch an agent in ESP32 LED matric").unwrap(),
            None
        ),
        Err(Problem::Ambiguous)
    ));
}

#[test]
fn fuzzy_names_do_not_override_identity_readiness_or_session_ids() {
    let mut s = sample();
    let text = "Message agent Gardin Dev saying Please use the old spelling, Gardin Dev.";
    let resolve = |s: &Snapshot| select(s, parse(text).unwrap(), None);
    let first = resolve(&s).unwrap();
    assert!(first.close_match && first.review().contains("garden-dev (session 9)"));
    assert_eq!(
        first.text(),
        Some("Please use the old spelling, Gardin Dev.")
    );
    s.sessions[0].session_ref = "other".into();
    assert!(resolve(&s).unwrap() != first);
    s.sessions[0].owned = false;
    assert!(matches!(resolve(&s), Err(Problem::NotReady)));
    s.sessions[0].owned = true;
    let mut similar = s.sessions[0].clone();
    similar.session_id = "10".into();
    similar.name = "garden-div".into();
    similar.can_message = false;
    s.sessions.push(similar);
    assert!(matches!(
        select(
            &s,
            parse("Message agent garden dav saying Hello").unwrap(),
            None
        ),
        Err(Problem::Ambiguous)
    ));
    assert!(matches!(
        select(
            &s,
            parse("Message agent garden div saying Hello").unwrap(),
            None
        ),
        Err(Problem::NotReady)
    ));
    assert!(
        select(
            &s,
            parse("Message agent Session 9 saying Hello").unwrap(),
            None
        )
        .is_ok()
    );
    assert!(matches!(
        select(
            &s,
            parse("Message agent Session 90 saying Hello").unwrap(),
            None
        ),
        Err(Problem::Agent)
    ));
}
