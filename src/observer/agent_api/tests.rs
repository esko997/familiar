use super::*;
use tokio::io::{DuplexStream, duplex};
use tokio_tungstenite::tungstenite::protocol::Role;

fn config() -> Value {
    json!({
        "url":"wss://hub.test/v2","host":"hub","peers":{"lab":"peer-f0af"},
        "defaults":{"lab":{"space":"misc","tab":"esp32-stuff","profile":"review"}}
    })
}

fn routes(v: Value) -> anyhow::Result<Routes> {
    Routes::new(serde_json::from_value(v)?)
}

#[test]
fn exact_host_routes_and_defaults() {
    let r = routes(config()).unwrap();
    assert_eq!(r.names["hub"], "hub");
    assert_eq!(r.names["lab"], "peer-f0af");
    assert_eq!(r.names["peer-f0af"], "peer-f0af");
    assert_eq!(r.defaults["peer-f0af"].tab, "esp32-stuff");
    assert!(!r.defaults.contains_key("hub"));
    for peers in [
        json!({"HUB":"peer-f0af"}),
        json!({"lab":"peer-f0af","PEER-F0AF":"other"}),
        json!({"lab":"peer-f0af","LAB":"other"}),
        json!({"lab":"a/b"}),
    ] {
        let mut v = config();
        v["peers"] = peers;
        assert!(routes(v).is_err());
    }
    let mut v = config();
    v["defaults"]["hub2"] = v["defaults"]["lab"].clone();
    assert!(routes(v).is_err());
}

pub(super) fn snapshot() -> Value {
    json!({
        "host":"peer-f0af","daemon_id":"22","epoch":"80","cursor":"0",
        "spaces":[{"space_id":"5","name":"misc","active_tab_id":"9"}],
        "tabs":[{"space_id":"5","tab_id":"9","title":"esp32-stuff","cwd":"/private"}],
        "profiles":[{"profile_id":"review","space_ids":["5"],"label":"Review","argv":["private"]}],
        "sessions":[{"space_id":"5","tab_id":"9","session_id":"18446744073709551615",
            "session_ref":"80.1","name":"review","alive":true,"state":"idle",
            "harness":"codex","needs_input":false,"round_id":"3","round_state":"ended",
            "round_source":"reported","outcome":"completed","owned":true,"can_message":true,
            "detail":"private","prompt":"private"}]
    })
}

#[test]
fn allowlisted_metadata_preserves_exact_ids_and_drops_unplaced_sessions() {
    let mut data = snapshot();
    let mut second = data["sessions"][0].clone();
    second["space_id"] = Value::Null;
    second["tab_id"] = Value::Null;
    second["harness"] = Value::Null;
    second["session_id"] = json!("2");
    second["session_ref"] = json!("80.2");
    second["can_message"] = json!(false);
    data["sessions"].as_array_mut().unwrap().push(second);
    let s = Snapshot::parse("peer-f0af", data).unwrap();
    assert_eq!(s.sessions.len(), 1);
    assert_eq!(s.sessions[0].session_id, u64::MAX.to_string());
    assert!(s.sessions[0].owned && s.sessions[0].can_message);
    assert!(!format!("{s:?}").contains("private"));
}

#[test]
fn suspicious_labels_unknown_state_and_prompts_cannot_create_ready_targets() {
    let mut data = snapshot();
    data["sessions"][0]["name"] = json!("unsafe\nlabel");
    data["sessions"][0]["state"] = json!("completed");
    data["profiles"][0]["label"] = json!("click <here>");
    let s = Snapshot::parse("peer-f0af", data).unwrap();
    assert_eq!(s.sessions[0].name, "");
    assert_eq!(s.sessions[0].state, "unknown");
    assert_eq!(s.profiles[0].label, "");
    assert!(!s.sessions[0].can_message);
    let mut data = snapshot();
    data["sessions"][0]["needs_input"] = json!(true);
    let s = Snapshot::parse("peer-f0af", data).unwrap();
    assert!(!s.sessions[0].can_message);
}

#[test]
fn invalid_identity_or_duplicate_rows_invalidate_snapshot() {
    assert!(Snapshot::parse("hub", snapshot()).is_err());
    for (field, value) in [
        ("session_id", json!(7)),
        ("session_id", json!("00")),
        ("session_ref", json!("")),
        ("tab_id", json!("8")),
        ("space_id", json!("6")),
    ] {
        let mut data = snapshot();
        data["sessions"][0][field] = value;
        assert!(Snapshot::parse("peer-f0af", data).is_err());
    }
    for field in ["spaces", "tabs", "sessions", "profiles"] {
        let mut data = snapshot();
        let duplicate = data[field][0].clone();
        data[field].as_array_mut().unwrap().push(duplicate);
        assert!(Snapshot::parse("peer-f0af", data).is_err());
    }
}

#[test]
fn only_correlated_receipts_are_conclusive() {
    let ok = json!({"host":"hub", "request_id":"message-1", "status":"submitted",
        "session_id":"1", "session_ref":"80.1"});
    let parse = |v| {
        Receipt::parse(
            "hub",
            "message-1",
            Some("submitted"),
            Some(("1", "80.1")),
            v,
        )
    };
    assert!(parse(ok.clone()).is_ok());
    assert!(Receipt::parse("hub", "message-1", None, None, ok.clone()).is_ok());
    for (field, value) in [
        ("host", "peer-f0af"),
        ("status", "launched"),
        ("status", "uncertain"),
        ("session_id", "2"),
        ("session_ref", "80.2"),
        ("request_id", "message-2"),
    ] {
        let mut receipt = ok.clone();
        receipt[field] = json!(value);
        assert_eq!(parse(receipt).unwrap_err(), Problem::Uncertain);
    }
    assert_eq!(parse(Value::Null).unwrap_err(), Problem::Uncertain);
}

pub(super) type Socket = WebSocketStream<DuplexStream>;

pub(super) async fn sockets() -> (Socket, Socket) {
    let (client, server) = duplex(16384);
    (
        WebSocketStream::from_raw_socket(client, Role::Client, None).await,
        WebSocketStream::from_raw_socket(server, Role::Server, None).await,
    )
}

fn welcome() -> Value {
    json!({"type":"welcome", "protocol":"side2.v2","peer_id":"hub","capabilities":["agent.v1"]})
}

pub(super) async fn write(socket: &mut Socket, v: Value) {
    socket
        .send(Message::Text(v.to_string().into()))
        .await
        .unwrap();
}

#[tokio::test]
async fn wrong_hub_or_missing_capability_stops_before_writing() {
    for (key, value, expected) in [
        ("peer_id", json!("other"), Problem::Invalid),
        ("capabilities", json!(["agent.list"]), Problem::Unsupported),
    ] {
        let (mut client, mut server) = sockets().await;
        let mut data = welcome();
        data[key] = value;
        write(&mut server, data).await;
        let result = exchange(
            &mut client,
            "hub",
            "peer-f0af",
            json!({"type":"agent.launch"}),
            true,
        )
        .await;
        assert_eq!(result.unwrap_err(), expected);
        drop(client);
        assert!(protocol::receive(&mut server).await.is_err());
    }
}

#[tokio::test]
async fn one_request_to_exact_host_or_local_hub() {
    for host in ["hub", "peer-f0af"] {
        let (mut client, mut server) = sockets().await;
        let request = json!({"type":"agent.request.get","request_id":"launch-1"});
        let peer = async {
            write(&mut server, welcome()).await;
            let req = protocol::receive(&mut server).await.unwrap();
            let mut expected = request.clone();
            expected["id"] = req["id"].clone();
            assert!(id(req["id"].as_str().unwrap()));
            if host != "hub" {
                expected["host"] = json!(host);
            }
            assert_eq!(req, expected);
            write(&mut server, json!({"type":"event"})).await;
            write(
                &mut server,
                json!({"type":"response","ok":true,"id":req["id"],
                "payload":{"host":host,"request_id":"launch-1","status":"launched"}}),
            )
            .await;
        };
        let ((), reply) = tokio::join!(
            peer,
            exchange(&mut client, "hub", host, request.clone(), false)
        );
        assert_eq!(reply.unwrap()["host"], host);
    }
}

#[tokio::test]
async fn post_write_loss_and_mismatched_replies_are_uncertain() {
    for (code, expected) in [
        ("lost", Problem::Uncertain),
        ("wrong_id", Problem::Uncertain),
        ("permission_denied", Problem::Denied),
        ("request_conflict", Problem::Conflict),
        ("outcome_unknown", Problem::Uncertain),
    ] {
        let (mut client, mut server) = sockets().await;
        let peer = async move {
            write(&mut server, welcome()).await;
            let req = protocol::receive(&mut server).await.unwrap();
            if code == "lost" {
                return;
            }
            let id = if code == "wrong_id" {
                json!("wrong")
            } else {
                req["id"].clone()
            };
            write(
                &mut server,
                json!({"type":"response","id":id,"ok":false,
                  "error":{"code":code,"message":"private"}}),
            )
            .await;
        };
        let ((), result) = tokio::join!(
            peer,
            exchange(
                &mut client,
                "hub",
                "hub",
                json!({"type":"agent.launch","request_id":"launch-1"}),
                true
            )
        );
        assert_eq!(result.unwrap_err(), expected);
        assert!(!expected.message().contains("private"));
    }
}

#[test]
fn preflight_rejects_terminal_controls_commands_and_hidden_lines() {
    for text in [
        "",
        " /help",
        "!send",
        "/model",
        "A\nB",
        "A\x1b[2J",
        "A\u{202e}C",
        "A\u{00a0}B",
        "A\u{2028}C",
    ] {
        assert!(!valid_text(text));
    }
    assert!(valid_text("Please inspect $FOOBAR, read only."));
    assert!(valid_text(&"é".repeat(1024)));
    assert!(!valid_text(&"é".repeat(1025)));
}

#[test]
fn rejected_is_conclusive_only_for_the_matching_lookup() {
    let r = json!({"host":"hub","request_id":"launch-1","status":"rejected","error":"private"});
    assert_eq!(
        Receipt::parse("hub", "launch-1", None, None, r.clone())
            .unwrap()
            .status,
        "rejected"
    );
    assert_eq!(
        Receipt::parse("hub", "launch-1", Some("launched"), None, r).unwrap_err(),
        Problem::Uncertain
    );
}
