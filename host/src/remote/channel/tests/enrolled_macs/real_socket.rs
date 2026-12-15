//! Protocol 2 over a real WebSocket (NB-003): the production router (`api::router`, so the real `GET /channel`
//! handler and `serve_direct`) served the way `main` serves it, on an ephemeral `127.0.0.1` port inside this test
//! process, and dialed by the fake Mac of `enrolled_macs` through a WebSocket client.
//!
//! What this proves is the server's transport wiring: the upgrade, the clear `{"t":"ping"}` / `pong` that
//! `serve_direct` answers before the channel sees it, the signed handshake and sealed frames over a socket, a
//! step sent down `hub.nodes` and answered, and that nothing from a socket that closed settles a step on a later
//! one. It is real transport with a fake peer, and nothing more: the key is enrolled through the pairing helper
//! (no `deviceOffer`, which shells out to Tailscale), and there is no Electron `DeviceNode`, no helper, no signed
//! binary, no second computer and no minutes-long idle socket. The live-device release path is proven elsewhere.

use super::*;
use std::net::SocketAddr;
use tokio_tungstenite::tungstenite;

/// The longest any one wait here may take.
const WAIT: Duration = Duration::from_secs(5);

/// Every channel message a dialed socket sent, in order, so a test can send one again somewhere else.
type Sent = Arc<Mutex<Vec<Value>>>;

/// The production router on an ephemeral loopback port. It stops listening when dropped, also when a test fails.
struct Server {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    /// Serves `hub` exactly as `main` does: `api::router` with the peer's address attached.
    async fn start(hub: &Arc<Hub>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a loopback port is free");
        let addr = listener.local_addr().expect("a bound listener has an address");
        assert!(addr.ip().is_loopback(), "{addr} isn't loopback");
        let app = api::router(hub.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("the loopback server runs");
        });
        Self { addr, task }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Dials `GET /channel?v=1` and carries `Phone`'s pipes over that socket, so its handshake and sealing are the
/// ones every other channel test uses. Nothing is sent yet: `hello` is the caller's.
async fn dial(addr: SocketAddr, key: &SigningKey) -> (Phone, Sent) {
    let dialed = timeout(WAIT, tokio_tungstenite::connect_async(format!("ws://{addr}/channel?v=1"))).await;
    let (mut socket, _) = dialed.expect("the server answers in time").expect("`GET /channel?v=1` upgrades");
    let (tx, mut to_host) = mpsc::channel::<Value>(64);
    let (from_host, rx) = mpsc::channel(64);
    let sent = Sent::default();
    let log = sent.clone();
    let run = tokio::spawn(async move {
        loop {
            tokio::select! {
                out = to_host.recv() => {
                    // The test let go of its end: hang up.
                    let Some(v) = out else { break };
                    log.locked().push(v.clone());
                    let text = tungstenite::Message::Text(v.to_string().into());
                    if futures::SinkExt::send(&mut socket, text).await.is_err() {
                        break;
                    }
                }
                msg = futures::StreamExt::next(&mut socket) => match msg {
                    Some(Ok(tungstenite::Message::Text(t))) => {
                        let v = serde_json::from_str(t.as_str()).expect("the host sends JSON text");
                        if from_host.send(Out::Msg(v)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(tungstenite::Message::Close(frame))) => {
                        // 1005: a close that names no code.
                        let code = frame.map_or(1005, |f| u16::from(f.code));
                        let _ = from_host.send(Out::Close(code, "")).await;
                        break;
                    }
                    // WebSocket-level pings and pongs: the client library answers the host's keepalive itself.
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break,
                },
            }
        }
        let _ = futures::SinkExt::close(&mut socket).await;
    });
    (Phone { key: key.clone(), tx, rx, sealer: None, opener: None, run }, sent)
}

/// A fake Mac on `wire` that has subscribed to nothing yet.
fn peer(wire: Phone) -> Peer {
    Peer { wire, next_id: 0, sub: 0, step_session: String::new(), steps: 0, events: VecDeque::new(), ended: vec![] }
}

/// Sends the liveness probe in the clear and waits for its answer, in the clear too. Sealed traffic that arrives
/// first is opened in order and kept, as `Peer` keeps it.
async fn ping(mac: &mut Peer) {
    mac.wire.tx.send(json!({"t": "ping"})).await.expect("the socket is open");
    loop {
        match mac.wire.next().await {
            Out::Msg(f) if f["t"] == "f" => {
                let opener = mac.wire.opener.as_mut().expect("sealed frames only follow a welcome");
                if let Some(bytes) = opener.open(&f).expect("the frame opens") {
                    let v: Value = serde_json::from_slice(&bytes).expect("an inner message is JSON");
                    mac.keep(&v);
                }
            }
            Out::Msg(plain) => {
                assert_eq!(plain, json!({"t": "pong"}), "a ping is answered with a bare pong");
                return;
            }
            Out::Close(code, _) => panic!("the socket closed with {code} instead of answering a ping"),
        }
    }
}

/// Dials `addr` as the enrolled `key`, shakes hands, subscribes and reports ready: the Mac, what its socket sent,
/// and its session generation.
async fn ready_socket(hub: &Arc<Hub>, addr: SocketAddr, key: &SigningKey) -> (Peer, Sent, String) {
    let (mut wire, sent) = dial(addr, key).await;
    let welcome = wire.hello(hub, false).await;
    assert!(matches!(welcome, Out::Msg(v) if v["t"] == "welcome"), "an enrolled key gets a channel");
    let mut mac = peer(wire);
    mac.link(hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "nodeReady: {reply}");
    let generation = hub.nodes.generation(&node_target(&dk(key))).expect("a ready Mac has a session");
    (mac, sent, generation)
}

/// The sealed frames among what a socket sent, in order: `hello` and pings travel in the clear and aren't frames.
fn frames(sent: &Sent) -> Vec<Value> {
    sent.locked().iter().filter(|v| v["t"] == "f").cloned().collect()
}

/// Waits until the server has let go of the Mac's link, which it does once the Mac's socket is gone.
async fn offline(hub: &Hub, target: &str) {
    let gone = async {
        while hub.nodes.generation(target).is_ok() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(WAIT, gone).await.expect("the server notices a closed socket in time");
}

/// Closes the socket from the Mac's end, then waits for the server to notice.
async fn close_socket(mac: Peer, hub: &Hub, target: &str) {
    let Phone { tx, rx, run, .. } = mac.wire;
    drop((tx, rx));
    timeout(WAIT, run).await.expect("the socket closes in time").expect("the socket's task ended cleanly");
    offline(hub, target).await;
}

#[tokio::test]
async fn a_loopback_websocket_answers_ping_in_the_clear_and_carries_a_sealed_step_and_its_answer() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let server = Server::start(&hub).await;

    // This is the production route: without `v=1` it refuses the upgrade.
    let no_version = format!("ws://{}/channel", server.addr);
    let upgrade = timeout(WAIT, tokio_tungstenite::connect_async(no_version)).await;
    let Err(tungstenite::Error::Http(refusal)) = upgrade.expect("the server answers in time") else {
        panic!("`GET /channel` without `v=1` must be refused before any upgrade");
    };
    assert_eq!(refusal.status().as_u16(), 426);

    // A ping before `hello` gets its pong and never reaches the channel: there it would be a malformed `hello`
    // and close the socket (4002) instead of leaving the handshake to go on.
    let (wire, _) = dial(server.addr, &key).await;
    let mut mac = peer(wire);
    ping(&mut mac).await;
    // `hello` checks the server's signature over the transcript and derives this socket's keys from it.
    let welcome = mac.wire.hello(&hub, false).await;
    assert!(matches!(welcome, Out::Msg(v) if v["t"] == "welcome"), "an enrolled key gets a channel");

    // After the welcome a ping is still answered in the clear, and the sealed frames around it still open in
    // order: it took no place in the frame count. Had it reached the channel, that would be a bad frame (4002).
    ping(&mut mac).await;
    mac.link(&hub).await;
    ping(&mut mac).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "nodeReady: {reply}");
    let generation = hub.nodes.generation(&target).expect("a ready Mac has a session");

    // A step a bot asks for goes down the socket sealed and its answer comes back up it.
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let step = mac.step().await;
    assert_eq!(step["id"], format!("1.{}", mac.step_session), "{step}");
    assert_eq!((step["turn"].as_str(), step["tool"].as_str()), (Some("turn-1"), Some("click")), "{step}");
    assert_eq!(step["args"], json!({"x": 1}), "{step}");
    assert!(step["timeoutMs"].as_u64().is_some_and(|ms| ms > 0), "a step names its budget: {step}");
    // A ping while the step is in flight is answered and settles nothing.
    ping(&mut mac).await;
    assert!(!running.is_finished(), "a ping isn't an answer");
    let reply = mac.answer(&step, "clicked over a socket").await;
    assert!(reply["ok"].is_object(), "nodeResult: {reply}");
    let outcome = settled(running).await.expect("the step was sent");
    assert_eq!(outcome, json!({"content": [{"type": "text", "text": "clicked over a socket"}]}));

    // The same socket carries the next one, numbered on in the same stepSession.
    let step = round_trip(&hub, &mut mac, &target, &generation, "turn-1", "scroll").await;
    assert_eq!(step["id"], format!("2.{}", mac.step_session));

    // The Mac hanging up takes its link with it: nothing more can be sent there.
    close_socket(mac, &hub, &target).await;
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("isn't connected"), "{why}");
}

#[tokio::test]
async fn an_answer_from_a_closed_socket_settles_no_step_on_the_sockets_after_it() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let server = Server::start(&hub).await;

    // The first socket runs one step to its end and closes. Its sealed answer was its third frame (frame 2),
    // after the subscription and `nodeReady`, and there it counted: `round_trip` saw the step settle.
    let (mut first, sent, generation) = ready_socket(&hub, server.addr, &key).await;
    let closed = round_trip(&hub, &mut first, &target, &generation, "turn-1", "click").await;
    let sealed = frames(&sent);
    assert_eq!(sealed.len(), 3, "a subscription, a `nodeReady` and one answer: {sealed:?}");
    let answer = sealed[2].clone();
    assert_eq!(answer["c"], 2, "{answer}");
    close_socket(first, &hub, &target).await;

    // The second socket is the same Mac after a new handshake, with the same turn's step in flight. The closed
    // socket's answer arrives again byte for byte, and at the very place it had there (this socket's frame 2
    // too), so only this socket's own keys can be what turns it away. The socket closes; the step isn't
    // answered, it is lost with the socket.
    let (mut second, sent, generation) = ready_socket(&hub, server.addr, &key).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let lost = second.step().await;
    assert_eq!(frames(&sent).len(), 2, "the next frame this socket sends is its frame 2");
    second.wire.tx.send(answer).await.expect("the socket is open");
    let (code, _) = second.closed().await;
    assert_eq!(code, close::PROTOCOL, "a frame sealed for another socket is a bad frame");
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true, "{outcome}");
    assert_eq!(text(&outcome), DISCONNECTED, "the closed socket's answer was \"done\"");
    offline(&hub, &target).await;

    // The third socket: the server took no harm. What the Mac can still do is seal, with this socket's keys, an
    // answer that names a step of a socket that closed. All three were their subscription's step 1 of the same
    // turn, so only the stepSession tells the two dead ones from the one in flight.
    let (mut third, _, generation) = ready_socket(&hub, server.addr, &key).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let live = third.step().await;
    assert_eq!(live["id"], format!("1.{}", third.step_session));
    for stale in [&closed["id"], &lost["id"]] {
        assert_ne!(*stale, live["id"], "each socket's subscription names its own stepSession");
        assert!(stale.as_str().is_some_and(|id| id.starts_with("1.")), "{stale}");
        let content = json!([{"type": "text", "text": "from a closed socket"}]);
        let body = json!({"id": stale, "turn": "turn-1", "ok": true, "content": content});
        let reply = third.call("nodeResult", body).await;
        assert_eq!(reply["err"]["status"], 409, "{stale}: {reply}");
        let message = reply["err"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("no longer current"), "{stale}: {reply}");
    }
    assert!(!running.is_finished(), "neither settled the step in flight");

    // Its own answer still does, and only that one.
    let reply = third.answer(&live, "from the live socket").await;
    assert!(reply["ok"].is_object(), "nodeResult: {reply}");
    assert_eq!(text(&settled(running).await.expect("the step was sent")), "from the live socket");
    close_socket(third, &hub, &target).await;
}
