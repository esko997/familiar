use super::super::tests::sample;
use super::*;

fn parsed(text: &str) -> Request {
    parse(text)
        .unwrap_or_else(|| panic!("missed {text}"))
        .unwrap_or_else(|_| panic!("invalid {text}"))
}

#[test]
fn speech_clauses_are_scoped_and_task_is_opaque() {
    let p = parsed(
        "Create a new space called \"hardware experiments\" on Studio Node 1, with a tab called \"LED Matrix\" and a codex agent named \"MatrixDev\". Have it investigate ESP32 display drivers.",
    );
    assert_eq!(p.host.as_deref(), Some("Studio Node 1"));
    assert_eq!(p.space.as_deref(), Some("hardware experiments"));
    assert_eq!(p.tab.as_deref(), Some("LED Matrix"));
    assert_eq!(p.harness, Some("codex"));
    assert_eq!(p.name.as_deref(), Some("MatrixDev"));
    assert_eq!(
        p.task.as_deref(),
        Some("investigate ESP32 display drivers.")
    );
    let p = parsed(
        "Create a new space called Garden on Studio Two with a tab called Sensors and a Claude Agent name Scout to Check the build and create a new space on TEST.",
    );
    assert_eq!(p.name.as_deref(), Some("Scout"));
    assert_eq!(
        p.task.as_deref(),
        Some("Check the build and create a new space on TEST.")
    );
    let p = parsed("Please start a new space tab and shell on Studio Node One to check the build.");
    assert_eq!(p.harness, Some("codex"));
    assert_eq!(p.space.as_deref(), Some("Familiar"));
    assert_eq!(p.tab.as_deref(), Some("Tasks"));
    assert_eq!(
        parsed("Create an agent on desk named Ranger")
            .name
            .as_deref(),
        Some("Ranger")
    );
}

#[test]
fn dictated_article_before_agy_does_not_consume_the_location() {
    for heard in ["in a GY", "on A G Y", "an A.G.Y.", "an agy"] {
        let p = parsed(&format!(
            "Launch {heard} agent named Scout on Peer Two to check sensors."
        ));
        assert_eq!(p.harness, Some("agy"));
        assert_eq!(p.host.as_deref(), Some("Peer Two"));
        assert_eq!(p.name.as_deref(), Some("Scout"));
        assert_eq!(p.task.as_deref(), Some("check sensors."));
    }
    assert!(parse("Launch in a garden on Peer Two").is_none());
}

#[test]
fn harness_variants_are_visible_and_unrelated_speech_is_ignored() {
    for (line, h) in [
        (
            "Launch on a GY agent named Scout on lab to check sensors.",
            "agy",
        ),
        (
            "Launch an A G Y agent named Scout on lab to check sensors.",
            "agy",
        ),
        (
            "Create a cloud agent named Scout on desktop to check the build.",
            "claude",
        ),
        (
            "Create a code x agent named Scout in a new tab called Bench on lab",
            "codex",
        ),
    ] {
        let r = parsed(line);
        assert_eq!(r.harness, Some(h));
        assert!(r.heard_harness.is_some());
    }
    for line in [
        "Create a cloud backup",
        "Tell me about Claude agents",
        "Don't create a space called X",
        "How do I create a tab called X?",
        "Create an agent on lab to create an agent named Fox",
        "Start a new game",
    ] {
        assert!(parse(line).is_none(), "{line}");
    }
    for line in [
        "Create a tab called Fox and delete my workspace",
        "Launch a Gemini agent named Mystery",
        "Create a Claude agent named A on east on west",
        "Create a new tab called X and a tab called Y",
        "Create a tab called Foo to do something",
        "Create a tab named Bad\nName",
        "Create a new space called Alpha and a Claude agent named Alpha and a Codex agent named Beta",
    ] {
        assert!(matches!(parse(line), Some(Err(_))), "{line}");
    }
}

#[test]
fn duplicates_are_not_reused_and_near_existing_labels_are_reviewed() {
    let v = sample();
    for s in [
        "Create a space named ORCHID",
        "Create a tab named Tools Lab in Orchid",
    ] {
        assert!(matches!(select_place(&v, &parsed(s), None), Err(DUPLICATE)));
    }
    let plan = parsed("Create a tab called Lights in Orkid with a Claude agent named Dawn");
    // Short labels with multiple errors should resolve only when sufficiently clear.
    assert!(select_place(&v, &plan, None).is_err());
    let plan = parsed("Create a tab called Lights in Orchyd with a Claude agent named Dawn");
    let (space, tab, close) = select_place(&v, &plan, None).unwrap();
    assert!(close);
    assert_eq!(space.id.as_deref(), Some("3"));
    assert_eq!(tab.unwrap().id, None);
}
