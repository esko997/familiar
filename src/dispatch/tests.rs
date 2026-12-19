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
