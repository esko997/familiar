use super::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{DuplexStream, duplex};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

#[test]
fn secure_url_only() {
    assert!(parse_url("wss://hub.test:8786/v2").is_ok());
    for invalid in [
        "ws://hub.test/v2",
        "https://hub.test/v2",
        "wss://user@hub.test/v2",
        "wss://hub.test/v2?token=x",
        "wss://hub.test/v2#hello",
        "wss://hub.test:0/v2",
        "wss://hub.test/v1",
    ] {
        assert!(parse_url(invalid).is_err());
    }
}

#[test]
fn disconnected_or_stale_is_unavailable() {
    let snapshot = Snapshot {
        agents: vec![],
        hosts: vec![],
        at: Instant::now() - TTL,
    };
    assert!(!snapshot.fresh());
}

type Server = WebSocketStream<DuplexStream>;

async fn fixture() -> (Server, watch::Receiver<Option<Snapshot>>) {
    let (tx, rx) = watch::channel(None);
    let (client, server) = duplex(16384);
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    tokio::spawn(async move {
        let _ = protocol::follow(client, "hub", &tx).await;
        tx.send_replace(None);
    });
    (server, rx)
}

async fn write(server: &mut Server, msg: Value) {
    server
        .send(Message::Text(msg.to_string().into()))
        .await
        .unwrap();
}

async fn request(server: &mut Server, method: &str, peer: Option<&str>) -> Value {
    let msg = timeout(Duration::from_secs(1), server.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let req: Value = serde_json::from_slice(&msg.into_data()).unwrap();
    let tag = req["id"].clone();
    assert!(tag.is_string());
    let mut expected = json!({"type":method,"id":tag});
    if let Some(p) = peer {
        expected["host"] = json!(p);
    }
    assert_eq!(req, expected);
    tag
}

async fn read(rx: &mut watch::Receiver<Option<Snapshot>>) -> Option<Snapshot> {
    timeout(Duration::from_secs(1), rx.changed())
        .await
        .unwrap()
        .unwrap();
    rx.borrow_and_update().clone()
}

fn welcome() -> Value {
    json!({"type":"welcome","protocol":"side2.v2","peer_id":"hub",
        "epoch":"4","daemon_id":"5","hosts":[]})
}

#[tokio::test]
async fn identity_mismatches_invalidate_the_connection() {
    for incorrect in ["protocol", "epoch", "peer_id", "daemon_id"] {
        let (mut ws, mut rx) = fixture().await;
        let mut w = welcome();
        w[incorrect] = json!("invalid");
        write(&mut ws, w).await;
        assert!(read(&mut rx).await.is_none());
    }
    let (mut ws, mut rx) = fixture().await;
    write(&mut ws, welcome()).await;
    let id = request(&mut ws, "workspace.get", Some("hub")).await;
    write(&mut ws,json!({"type":"response","id":id,"ok":true,"payload":{"host":"wrong","spaces":[],"tabs":[]}})).await;
    assert!(read(&mut rx).await.is_none());
}

#[tokio::test]
async fn isolated_fleet_metadata_and_live_changes() {
    let (mut ws, mut rx) = fixture().await;
    let hosts = json!([
        {"id":"hub","daemon_id":"5","state":"connected","local":true},
        {"id":"peer","daemon_id":"7","state":"connected","local":false},
        {"id":"away","daemon_id":"0","state":"disconnected","local":false}
    ]);
    let mut w = welcome();
    w["hosts"] = hosts.clone();
    write(&mut ws, w).await;
    let id = request(&mut ws, "fleet.status", None).await;
    write(
        &mut ws,
        json!({"type":"response","id":id,"ok":true,"payload":{"local":"hub","hosts":hosts}}),
    )
    .await;
    let sid = "18446744073709551615";
    for peer in ["hub", "peer"] {
        let id = request(&mut ws, "workspace.get", Some(peer)).await;
        let layout = json!({"host":peer,"spaces":[{"name":"misc","space_id":"1","cwd":"/private"}],
            "tabs":[{"space_id":"1","tab_id":"2","title":"esp32","meta_json":"private",
                "shells":[{"kind":"terminal","session_id":sid,
                          "pane_name":if peer=="hub" {"familiar-dev"} else {"/private/path"},
                          "keep":{"argv":["private"]}}]}]});
        write(
            &mut ws,
            json!({"type":"response","id":id,"ok":true,"payload":layout}),
        )
        .await;
        let id = request(&mut ws, "terminal.list", Some(peer)).await;
        if peer == "peer" {
            write(
                &mut ws,
                json!({"type":"event","epoch":"4","host":"hub","event":"terminal.status",
                "payload":{"session_id":sid,"agent_state":"blocked","detail":"private"}}),
            )
            .await;
        }
        let terms = json!({"host":peer,"terminals":[{"host":peer,"session_id":sid,"alive":true,
            "agent_state":"working","harness":"codex","detail":"private","external_session_id":"private"}]});
        write(
            &mut ws,
            json!({"type":"response","id":id,"ok":true,"payload":terms}),
        )
        .await;
    }
    let view = read(&mut rx).await.unwrap();
    assert!(view.fresh());
    assert_eq!(view.hosts, ["hub", "peer"]);
    assert_eq!(view.agents.len(), 2);
    let agent = &view.agents[0];
    assert_eq!(agent.task, "familiar-dev");
    assert_eq!(agent.identity.session_id, sid);
    assert_eq!(agent.state, "blocked");
    assert_eq!(view.agents[1].task, "esp32");
    assert_ne!(agent.identity, view.agents[1].identity);
    assert!(!json!(view.agents).to_string().contains("private"));
    write(
        &mut ws,
        json!({"type":"event","epoch":"4","host":"peer","event":"terminal.status",
        "payload":{"session_id":sid,"agent_state":"idle"}}),
    )
    .await;
    let view = read(&mut rx).await.unwrap();
    assert_eq!(view.agents[0].state, "blocked");
    assert_eq!(view.agents[1].state, "idle");
    write(
        &mut ws,
        json!({"type":"event","epoch":"4","host":"hub","event":"fleet.updated",
        "payload":{"id":"peer","state":"connected","daemon_id":"9"}}),
    )
    .await;
    assert!(read(&mut rx).await.is_none());
}

#[test]
fn named_question_resolves_fresh_agent_and_does_not_guess_between_hosts() {
    let a = Agent {
        identity: Identity {
            peer: "lab".into(),
            daemon_id: "1".into(),
            session_id: "5".into(),
        },
        host: "lab".into(),
        task: "pocket-dev".into(),
        project: "misc".into(),
        tab: "esp32".into(),
        tab_id: "4".into(),
        state: "working".into(),
        harness: "codex".into(),
        round_end: None,
    };
    let mut s = Snapshot {
        hosts: vec!["lab".into()],
        agents: vec![a.clone()],
        at: Instant::now(),
    };
    let q = "What's going on with the agent shell pocket-dev?";
    let feed = crate::agents::Feed::default();
    assert!(
        feed.local_status(Some(&s), q, &[], true)
            .unwrap()
            .text
            .contains("working on lab")
    );
    assert!(
        feed.local_status(Some(&s), "Is it still working?", &[q], true)
            .unwrap()
            .text
            .contains("esp32")
    );
    assert!(
        feed.local_status(Some(&s), "Tell the pocket dev agent to stop", &[], true)
            .unwrap()
            .focus
            .is_none()
    );
    let selected = feed
        .quick_answer(Some(&s), "How is the Side 2 pocket-dev agent?", &[])
        .unwrap();
    assert_eq!(selected.focus.as_ref(), Some(&a.identity));
    s.agents.push(Agent {
        host: "workshop".into(),
        identity: Identity {
            peer: "workshop".into(),
            ..a.identity.clone()
        },
        ..a
    });
    assert!(feed.quick_answer(Some(&s), q, &[]).unwrap().focus.is_none());
    assert!(
        feed.local_status(Some(&s), q, &[], true)
            .unwrap()
            .text
            .contains("2 matching")
    );
    assert!(
        feed.local_status(
            Some(&s),
            "How is the pocket-dev agent on workshop?",
            &[],
            true
        )
        .unwrap()
        .text
        .contains("on workshop")
    );
}
