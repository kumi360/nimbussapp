//! Enrolled client Macs over the real encrypted channel (NB-003): enrollment with a key-bound code, the node
//! scope, the `nodeComputer` subscription, steps and their answers, stops, restarts, removal and disconnects.
//!
//! Both ends run in this process: the "Mac" is a fake peer on in-memory pipes that does the real handshake and
//! seals real frames. That is fake-process proof of the server's wiring, not the release path: no WebSocket
//! (so no `{"t":"ping"}` / `pong`, which `serve_direct` answers before the channel), no Tailscale, no SSH
//! `deviceOffer`, no Electron `DeviceNode` and no helper. The one exception is the transport: `real_socket` runs
//! this same fake Mac over a loopback WebSocket through the production router, still in this process.

mod real_socket;

use super::*;
use crate::api::devices::NodeOffer;
use crate::store::node_target;
use std::collections::VecDeque;

const DISCONNECTED: &str = "Disconnected from Studio Mac; the outcome is unknown. Re-read the window before acting.";
const STOPPED: &str = "The user stopped computer use on Studio Mac.";

type Running = tokio::task::JoinHandle<anyhow::Result<Value>>;

fn new_key() -> SigningKey {
    SigningKey::from_bytes(&crypto::random())
}

fn dk(key: &SigningKey) -> String {
    crypto::b64(key.verifying_key().as_bytes())
}

/// A direct channel from its own address, so each `pair` attempt counts against its own limit.
fn peer_at(n: u8) -> ChannelKind {
    ChannelKind::Direct { peer: IpAddr::from([10, 0, 7, n]) }
}

/// What `deviceOffer` leaves behind once the owner's SSH connection named the Mac: a code only `key` can use.
fn offer(hub: &Hub, key: &SigningKey, name: &str) -> String {
    hub.pairing.locked().issue_node(NodeOffer { key: dk(key), name: name.to_owned() }).code
}

/// The `pair` body Nimbus on a Mac sends. The name is only the peer's claim: the offer's name is the one kept.
fn enroll_body(code: &str) -> Value {
    json!({"code": code, "name": "What the peer calls itself", "platform": "macos"})
}

/// Sends `body` as `pair` on a pairing channel from address `n`: the answer (or the plaintext `reject`) and the
/// close code.
async fn pair(hub: &Arc<Hub>, key: &SigningKey, n: u8, body: Value) -> (Value, u16) {
    let mut p = Phone::connect(hub, key.clone(), peer_at(n));
    let welcome = p.hello(hub, true).await;
    assert!(matches!(welcome, Out::Msg(v) if v["t"] == "welcome"), "pairing is open");
    p.send(json!({"id": 1, "m": "pair", "b": body})).await;
    match p.recv().await {
        Ok(reply) => {
            let (close, _) = p.recv().await.expect_err("a pairing channel closes after its answer");
            (reply, close)
        }
        Err((close, reject)) => (reject, close),
    }
}

/// Enrolls `key` as `name` from address `n`, the way Nimbus on a Mac does after `deviceOffer`.
async fn enroll(hub: &Arc<Hub>, key: &SigningKey, name: &str, n: u8) {
    let code = offer(hub, key, name);
    let (reply, close) = pair(hub, key, n, enroll_body(&code)).await;
    assert_eq!(reply["ok"]["computerId"], hub.identity.computer_id(), "enrolling {name}: {reply}");
    assert_eq!(close, close::PAIRED);
}

/// The `stepSession` the first event of a `nodeComputer` subscription names: `connected`, in protocol 2, with 16
/// characters of unpadded base64url (12 random bytes).
fn step_session(first: &Value) -> String {
    let connected = &first["ev"];
    assert_eq!(connected["type"], "connected", "{first}");
    assert_eq!(connected["protocol"], 2, "{first}");
    let session = connected["stepSession"].as_str().unwrap_or_else(|| panic!("{first} names no stepSession"));
    assert_eq!(session.len(), 16, "{session}");
    assert!(session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{session} isn't base64url");
    assert_eq!(crypto::unb64(session).expect("a stepSession decodes").len(), 12, "{session}");
    session.to_owned()
}

/// One end of an authorized channel that keeps what arrives out of turn: a fake Mac, or a phone trying to pass
/// for one.
struct Peer {
    wire: Phone,
    next_id: u64,
    /// The `nodeComputer` subscription's ID, once it is open.
    sub: u64,
    /// The `stepSession` that subscription's `connected` named.
    step_session: String,
    /// How many steps arrived on that subscription.
    steps: u64,
    /// Subscription events not yet looked at, oldest first.
    events: VecDeque<Value>,
    /// Subscriptions the host ended.
    ended: Vec<u64>,
}

impl Peer {
    async fn open(hub: &Arc<Hub>, key: &SigningKey) -> Self {
        let mut wire = Phone::direct(hub, key.clone());
        let welcome = wire.hello(hub, false).await;
        assert!(matches!(welcome, Out::Msg(v) if v["t"] == "welcome"), "an authorized key gets a channel");
        Self {
            wire,
            next_id: 0,
            sub: 0,
            step_session: String::new(),
            steps: 0,
            events: VecDeque::new(),
            ended: Vec::new(),
        }
    }

    fn keep(&mut self, v: &Value) {
        if v["end"] == true {
            self.ended.extend(v["id"].as_u64());
        } else if let Some(ev) = v.get("ev") {
            self.events.push_back(ev.clone());
        }
    }

    async fn inner(&mut self) -> Value {
        self.wire.recv().await.expect("the channel stays open")
    }

    /// Sends one request without waiting for its answer.
    async fn post(&mut self, m: &str, b: Value) -> u64 {
        self.next_id += 1;
        self.wire.send(json!({"id": self.next_id, "m": m, "b": b})).await;
        self.next_id
    }

    /// One request and its answer; subscription traffic that arrives first is kept.
    async fn call(&mut self, m: &str, b: Value) -> Value {
        let id = self.post(m, b).await;
        loop {
            let v = self.inner().await;
            if v["id"] == id && (v.get("ok").is_some() || v.get("err").is_some()) {
                return v;
            }
            self.keep(&v);
        }
    }

    /// Subscribes to `kind`: the refusal, or the subscription's first event.
    async fn subscribe(&mut self, kind: &str, b: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.wire.send(json!({"id": id, "sub": kind, "b": b})).await;
        loop {
            let v = self.inner().await;
            if v["id"] == id {
                if kind == "nodeComputer" && v.get("ev").is_some() {
                    self.sub = id;
                }
                return v;
            }
            self.keep(&v);
        }
    }

    /// Opens the `nodeComputer` subscription the way Nimbus on a Mac does.
    async fn link(&mut self, hub: &Hub) {
        let first = self.subscribe("nodeComputer", json!({"protocol": 2, "build": "mac-build"})).await;
        assert_eq!(first["ev"]["server"], hub.identity.computer_id(), "the Mac learns which server this is");
        self.step_session = step_session(&first);
        self.steps = 0;
    }

    /// The next subscription event.
    async fn event(&mut self) -> Value {
        loop {
            if let Some(ev) = self.events.pop_front() {
                return ev;
            }
            let v = self.inner().await;
            self.keep(&v);
        }
    }

    /// The next subscription event, which must be a step: the subscription's next one, in its `stepSession`.
    async fn step(&mut self) -> Value {
        let ev = self.event().await;
        assert_eq!(ev["type"], "step", "expected a step, got {ev}");
        self.steps += 1;
        assert_eq!(ev["id"], format!("{}.{}", self.steps, self.step_session), "a step id is <n>.<stepSession>: {ev}");
        ev
    }

    /// Reports the helper ready under its own generation `generation`, as the Mac's heartbeat does.
    async fn ready(&mut self, generation: &str) -> Value {
        self.call("nodeReady", json!({"ready": true, "generation": generation, "build": "mac-build"})).await
    }

    /// Answers `step` with one line of text.
    async fn answer(&mut self, step: &Value, text: &str) -> Value {
        let content = json!([{"type": "text", "text": text}]);
        self.call("nodeResult", json!({"id": step["id"], "turn": step["turn"], "ok": true, "content": content})).await
    }

    /// Waits until the host ends this peer's `nodeComputer` subscription.
    async fn ended(&mut self) {
        while !self.ended.contains(&self.sub) {
            let v = self.inner().await;
            self.keep(&v);
        }
    }

    /// Waits for the host to close the channel: the close code and the plaintext messages before it.
    async fn closed(mut self) -> (u16, Vec<Value>) {
        let mut plain = Vec::new();
        loop {
            match self.wire.next().await {
                Out::Msg(frame) if frame["t"] == "f" => {}
                Out::Msg(v) => plain.push(v),
                Out::Close(code, _) => return (code, plain),
            }
        }
    }

    /// Hangs up and waits for the host's side of the channel to finish.
    async fn hang_up(self) {
        let Phone { tx, rx, run, .. } = self.wire;
        drop((tx, rx));
        let done = timeout(Duration::from_secs(5), run).await;
        done.expect("the host lets go of a closed channel").expect("the channel task ended cleanly");
    }
}

/// Enrolls `key` as `name`, connects it, subscribes and reports ready: the Mac, its target ID and its session
/// generation.
async fn ready_mac(hub: &Arc<Hub>, key: &SigningKey, name: &str, n: u8) -> (Peer, String, String) {
    enroll(hub, key, name, n).await;
    let mut mac = Peer::open(hub, key).await;
    mac.link(hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "nodeReady: {reply}");
    let target = node_target(&dk(key));
    let generation = hub.nodes.generation(&target).expect("a ready Mac has a session");
    (mac, target, generation)
}

/// Starts one step the way a bot's tool call does.
fn start(hub: &Arc<Hub>, target: &str, generation: &str, turn: &str, tool: &str) -> Running {
    let hub = hub.clone();
    let (target, generation, turn, tool) = (target.to_owned(), generation.to_owned(), turn.to_owned(), tool.to_owned());
    tokio::spawn(async move { hub.nodes.step(&target, &generation, &turn, &tool, json!({"x": 1})).await })
}

/// The outcome of a step that must be over within a second.
async fn settled(step: Running) -> anyhow::Result<Value> {
    let done = timeout(Duration::from_secs(1), step).await;
    done.expect("the step settles within a second").expect("the step task ended cleanly")
}

/// Asks for one more step, which must be refused before anything is sent: why.
async fn refused(hub: &Hub, target: &str, generation: &str, turn: &str) -> String {
    let asked = hub.nodes.step(target, generation, turn, "refused_probe", json!({}));
    match timeout(Duration::from_secs(1), asked).await.expect("a refusal is immediate") {
        Ok(sent) => panic!("the step ran instead of being refused: {sent}"),
        Err(why) => format!("{why:#}"),
    }
}

fn text(envelope: &Value) -> &str {
    envelope["content"][0]["text"].as_str().unwrap_or_default()
}

/// Runs one whole step of `turn` on `mac`: what the Mac was sent. A step refused earlier would have reached the
/// Mac first, so the caller's check of `tool` on the result also proves nothing else was sent in between.
async fn round_trip(hub: &Arc<Hub>, mac: &mut Peer, target: &str, generation: &str, turn: &str, tool: &str) -> Value {
    let running = start(hub, target, generation, turn, tool);
    let step = mac.step().await;
    assert_eq!((step["turn"].as_str(), step["tool"].as_str()), (Some(turn), Some(tool)), "nothing else was sent");
    let reply = mac.answer(&step, "done").await;
    assert!(reply["ok"].is_object(), "nodeResult: {reply}");
    let outcome = settled(running).await.expect("the step was sent");
    assert_eq!(outcome, json!({"content": [{"type": "text", "text": "done"}]}));
    step
}

// MARK: enrollment

#[tokio::test]
async fn enrolling_records_a_signed_out_computer_without_asking_and_spends_its_code() {
    let hub = unowned_hub();
    let key = new_key();
    let phone_code = hub.pairing.locked().issue().code;
    let code = offer(&hub, &key, "Studio Mac");
    // The peer may claim any name or platform: the owner's offer decides.
    let body = json!({"code": code, "name": "Kevin's iPhone", "platform": "ios"});
    let (reply, close) = pair(&hub, &key, 1, body).await;
    assert_eq!(reply["ok"]["computerId"], hub.identity.computer_id(), "{reply}");
    assert_eq!(close, close::PAIRED);

    let device = hub.store.device(&dk(&key)).expect("the Mac is enrolled");
    assert_eq!(device.scopes, [Scope::Node], "a computer gets the node scope and nothing else");
    assert_eq!(device.name, "Studio Mac", "the name the owner offered, not the one the peer sent");
    assert_eq!(device.platform, "macos");
    assert_eq!(device.source, DeviceSource::Local);
    assert_eq!(device.account, DeviceAccount::SignedOut);
    assert!(device.grant_id.is_none() && device.lease_until.is_none());
    assert!(hub.pairing_requests.json().is_empty(), "enrollment never asks at the server");
    assert!(!hub.store.device_auto_approve(&dk(&key)), "Always allow starts off");
    assert!(!hub.pairing.locked().is_node_code(&code), "the enrollment code is spent");
    assert!(hub.pairing.locked().valid(&phone_code), "a phone's code is untouched");

    // The same code again, from the Mac itself and from someone else: refused with a status, nothing changes.
    let other = new_key();
    for (n, who) in [(2, &key), (3, &other)] {
        let (reply, close) = pair(&hub, who, n, enroll_body(&code)).await;
        assert_eq!(reply["err"]["status"], 403, "a spent code is refused with a status: {reply}");
        assert_eq!(close, close::UNAUTHORIZED);
    }
    assert!(hub.store.device(&dk(&other)).is_none());
    assert_eq!(hub.store.device(&dk(&key)).expect("still enrolled").scopes, [Scope::Node]);
    assert_eq!(hub.store.node_devices().unwrap().len(), 1);
    assert!(hub.pairing.locked().valid(&phone_code));
    assert_eq!(hub.pairing_requests.json(), [] as [Value; 0]);
}

#[tokio::test]
async fn an_enrollment_code_admits_only_the_key_it_was_offered_to() {
    let hub = unowned_hub();
    let (owner, thief) = (new_key(), new_key());
    let code = offer(&hub, &owner, "Studio Mac");
    let bodies = [enroll_body(&code), json!({"code": code, "node": true, "name": "Studio Mac", "platform": "macos"})];
    for (n, body) in (1..).zip(bodies) {
        let (reply, close) = pair(&hub, &thief, n, body).await;
        assert_eq!(reply["err"]["status"], 403, "another key's code: {reply}");
        assert_eq!(close, close::UNAUTHORIZED);
        assert!(hub.store.device(&dk(&thief)).is_none());
    }
    assert!(hub.store.node_devices().unwrap().is_empty());
    assert!(hub.pairing_requests.json().is_empty(), "a wrong key doesn't turn into a question at the server");

    // Someone else's failed tries don't lock the Mac out of the code it was offered.
    let (reply, close) = pair(&hub, &owner, 3, enroll_body(&code)).await;
    assert_eq!(reply["ok"]["computerId"], hub.identity.computer_id(), "{reply}");
    assert_eq!(close, close::PAIRED);
    let enrolled: Vec<String> = hub.store.node_devices().unwrap().into_iter().map(|d| d.key).collect();
    assert_eq!(enrolled, [dk(&owner)]);
}

#[tokio::test]
async fn a_phone_cannot_use_an_enrollment_code_and_a_phone_code_enrolls_nothing() {
    // In `user_1`'s account, so that account's phones would pair here without anyone being asked.
    let hub = temp_hub();
    let (mac_key, phone_key) = (new_key(), new_key());
    let code = offer(&hub, &mac_key, "Studio Mac");
    // Signed in like a phone, with the offered key and with the phone's own.
    for (n, key) in [(1, &mac_key), (2, &phone_key)] {
        let certificate = crate::remote::certificate::test_certificate(&dk(key), "user_1");
        let body = json!({"code": code, "name": "Kevin's iPhone", "platform": "ios", "certificate": certificate});
        let (reply, close) = pair(&hub, key, n, body).await;
        assert_eq!(reply["err"]["status"], 403, "an account never comes in on an enrollment code: {reply}");
        assert_eq!(close, close::UNAUTHORIZED);
        assert!(hub.store.device(&dk(key)).is_none());
    }

    // A phone's code never enrolls a computer, and trying doesn't spend it.
    let phone_code = hub.pairing.locked().issue().code;
    let body = json!({"code": phone_code, "node": true, "name": "Studio Mac", "platform": "macos"});
    let (reply, close) = pair(&hub, &mac_key, 3, body).await;
    assert_eq!(reply["err"]["status"], 403, "{reply}");
    assert_eq!(close, close::UNAUTHORIZED);
    assert!(hub.store.device(&dk(&mac_key)).is_none());
    assert!(hub.pairing.locked().valid(&phone_code));
    assert!(hub.store.devices().unwrap().is_empty(), "none of the refusals left a device behind");

    // None of it stands in the Mac's way: a fresh offer enrolls it, as a node and nothing more.
    enroll(&hub, &mac_key, "Studio Mac", 4).await;
    assert_eq!(hub.store.device(&dk(&mac_key)).expect("enrolled").scopes, [Scope::Node]);
}

#[tokio::test]
async fn enrollment_tries_count_against_the_pairing_attempt_limit() {
    let hub = unowned_hub();
    let (owner, thief) = (new_key(), new_key());
    let code = offer(&hub, &owner, "Studio Mac");
    for _ in 0..3 {
        let (reply, close) = pair(&hub, &thief, 9, enroll_body(&code)).await;
        assert_eq!(reply["err"]["status"], 403, "{reply}");
        assert_eq!(close, close::UNAUTHORIZED);
    }
    let guess = json!({"code": crypto::b64(&crypto::random::<16>()), "node": true});
    let (reject, close) = pair(&hub, &thief, 9, guess).await;
    assert_eq!((reject["t"].as_str(), reject["code"].as_str()), (Some("reject"), Some("rateLimited")), "{reject}");
    assert_eq!(close, RejectCode::RateLimited.close_code());
    assert!(hub.store.node_devices().unwrap().is_empty());
}

// MARK: what each side may do

#[tokio::test]
async fn an_enrolled_computer_may_only_subscribe_answer_and_leave() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let mut mac = Peer::open(&hub, &key).await;
    let methods = [
        "hello",
        "send",
        "bots",
        "devices",
        "revokeDevice",
        "networkView",
        "installHostUpdate",
        "joinAccount",
        "mcpClients",
        "mcpClientRevoke",
        "agentCall",
        "setAccessRules",
        "screenStatus",
        "screenPrepare",
        "screenOffer",
        "screenCandidate",
        "deviceOffer",
        "setDeviceAutoApprove",
        "pair",
        "aMethodAddedLater",
    ];
    for m in methods {
        let reply = mac.call(m, json!({})).await;
        assert_eq!(reply["err"]["status"], 403, "{m} is not for an enrolled computer: {reply}");
    }
    let subscriptions = [
        ("events", json!({"since": 0})),
        ("term", json!({"term": "t"})),
        ("screenCandidates", json!({"session": "s"})),
    ];
    for (kind, b) in subscriptions {
        let reply = mac.subscribe(kind, b).await;
        assert_eq!(reply["err"]["status"], 403, "{kind} is not for an enrolled computer: {reply}");
    }
    assert_eq!(hub.store.device(&dk(&key)).expect("still enrolled").scopes, [Scope::Node]);

    // What it is for still works on the same channel after all those refusals.
    mac.link(&hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let target = node_target(&dk(&key));
    let generation = hub.nodes.generation(&target).unwrap();
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "click").await;
}

#[tokio::test]
async fn a_phone_cannot_subscribe_as_a_computer_or_answer_its_steps() {
    let hub = temp_hub();
    let phone_key = paired_phone(&hub).await;
    let mac_key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &mac_key, "Studio Mac", 1).await;
    let mut phone = Peer::open(&hub, &phone_key).await;

    let reply = phone.subscribe("nodeComputer", json!({"protocol": 2, "build": "mac-build"})).await;
    assert_eq!(reply["err"]["status"], 403, "a phone is not a computer to operate: {reply}");

    let running = start(&hub, &target, &generation, "turn-1", "click");
    let step = mac.step().await;
    let spoofed = json!([{"type": "text", "text": "spoofed"}]);
    let spoofs = [
        ("nodeResult", json!({"id": step["id"], "turn": "turn-1", "ok": true, "content": spoofed})),
        ("nodeStopped", json!({"turn": "turn-1", "reason": "user"})),
        ("nodeReady", json!({"ready": false, "generation": "spoofed", "reason": "spoofed"})),
    ];
    for (m, b) in spoofs {
        let reply = phone.call(m, b).await;
        assert_eq!(reply["err"]["status"], 403, "{m} from a phone: {reply}");
    }
    assert!(!running.is_finished(), "the step still waits for the Mac it went to");
    assert!(!hub.nodes.is_stopped(&target, "turn-1"));
    assert_eq!(hub.nodes.generation(&target).unwrap(), generation, "the Mac's session is untouched");

    let reply = mac.answer(&step, "from the Mac").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let outcome = settled(running).await.unwrap();
    assert_eq!(outcome, json!({"content": [{"type": "text", "text": "from the Mac"}]}));

    // The phone is still a phone, and never shows up as a computer.
    let reply = phone.call("hello", json!({})).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let list = hub.nodes.list(&hub).unwrap();
    let ids: Vec<&str> = list.as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
    assert_eq!(ids, [target.as_str()]);
}

#[tokio::test]
async fn another_protocol_is_refused_with_426_and_links_nothing() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let mut mac = Peer::open(&hub, &key).await;
    let bodies = [
        // Too new, then everything that isn't the number 2 at all.
        json!({"protocol": 3, "build": "mac-build"}),
        json!({"protocol": 0, "build": "mac-build"}),
        json!({"protocol": "2", "build": "mac-build"}),
        json!({"protocol": 2.5, "build": "mac-build"}),
        json!({"protocol": -2, "build": "mac-build"}),
        json!({"build": "mac-build"}),
        Value::Null,
    ];
    for b in bodies {
        let asked = b.to_string();
        let reply = mac.subscribe("nodeComputer", b).await;
        assert_eq!(reply["err"]["status"], 426, "{asked}: {reply}");
        assert!(reply["err"]["message"].as_str().is_some_and(|m| !m.is_empty()), "the Mac can say why: {reply}");
        assert!(reply.get("ev").is_none(), "{asked}: a refusal names no stepSession: {reply}");
    }
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!(list[0]["online"], false, "a refused subscription is not a connection");
    assert!(hub.nodes.generation(&target).is_err());

    // The channel itself is fine: the right protocol connects on it.
    mac.link(&hub).await;
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["online"], true);
}

/// A Mac still on protocol 1 knows nothing of `stepSession`, so a protocol 2 server must not link it: it would run
/// step ids it cannot pin to this subscription.
#[tokio::test]
async fn a_protocol_1_mac_is_refused_with_426_by_a_protocol_2_server() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let mut mac = Peer::open(&hub, &key).await;

    let reply = mac.subscribe("nodeComputer", json!({"protocol": 1, "build": "mac-build"})).await;
    assert_eq!(reply["err"]["status"], 426, "{reply}");
    assert!(reply["err"]["message"].as_str().is_some_and(|m| !m.is_empty()), "the Mac can say why: {reply}");
    assert!(reply.get("ev").is_none(), "no `connected`, so no stepSession: {reply}");

    // Nothing was linked: it can't say it is ready, isn't online and is sent no step.
    let reply = mac.ready("helper-1").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!((&list[0]["online"], &list[0]["ready"]), (&json!(false), &json!(false)), "{list}");
    assert!(hub.nodes.generation(&target).is_err());
    let why = refused(&hub, &target, "1.1", "turn-1").await;
    assert!(why.contains("isn't connected"), "{why}");
    assert!(mac.events.is_empty(), "nothing reached the refused Mac: {:?}", mac.events);

    // Still enrolled: the same Mac on protocol 2 connects on the same channel.
    assert_eq!(hub.store.device(&dk(&key)).expect("still enrolled").scopes, [Scope::Node]);
    mac.link(&hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let generation = hub.nodes.generation(&target).unwrap();
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "click").await;
}

/// A `426` tells the Mac's user which machine to update: the one that is behind. A Mac ahead of its server must not
/// be told to update itself, nor a Mac behind it to update the server.
#[tokio::test]
async fn a_426_names_the_side_that_is_behind() {
    const MAC: &str = "Update Nimbus on this Mac";
    const SERVER: &str = "Update the Nimbus server";
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let mut mac = Peer::open(&hub, &key).await;
    let asks = [
        // Behind this server, or from before the protocol had a number.
        (json!({"protocol": 1, "build": "mac-build"}), MAC, SERVER),
        (json!({"protocol": 0, "build": "mac-build"}), MAC, SERVER),
        (json!({"build": "mac-build"}), MAC, SERVER),
        (json!({}), MAC, SERVER),
        (Value::Null, MAC, SERVER),
        // Ahead of it, by one or by any distance.
        (json!({"protocol": 3, "build": "mac-build"}), SERVER, MAC),
        (json!({"protocol": 99, "build": "mac-build"}), SERVER, MAC),
        (json!({"protocol": u64::MAX, "build": "mac-build"}), SERVER, MAC),
    ];
    for (b, behind, other) in asks {
        let asked = b.to_string();
        let reply = mac.subscribe("nodeComputer", b).await;
        assert_eq!(reply["err"]["status"], 426, "{asked}: {reply}");
        let message = reply["err"]["message"].as_str().unwrap_or_default();
        assert!(message.starts_with(behind), "{asked} must be told \"{behind}\": {message}");
        assert!(!message.contains(other), "{asked} is told to update one side only: {message}");
        assert!(message.contains("protocol 2"), "{asked} is told what this server speaks: {message}");
        assert!(reply.get("ev").is_none(), "{asked}: a refusal names no stepSession: {reply}");
    }

    // Whichever side was named, nothing was linked.
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["online"], false);
    assert!(hub.nodes.generation(&target).is_err());
    let why = refused(&hub, &target, "1.1", "turn-1").await;
    assert!(why.contains("isn't connected"), "{why}");
    assert!(mac.events.is_empty(), "nothing reached the refused Mac: {:?}", mac.events);
}

/// A pre-NB-003 app still asks for its old `deviceActions` subscription. It is told to update this Mac, with the
/// status it already shows, and is never served: no stream, no link, no step.
#[tokio::test]
async fn the_old_device_actions_subscription_is_refused_with_426_and_runs_nothing() {
    const MAC: &str = "Update Nimbus on this Mac";
    let hub = temp_hub();
    let phone_key = paired_phone(&hub).await;
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let target = node_target(&dk(&key));
    let mut mac = Peer::open(&hub, &key).await;

    // Whatever it sends along, even what a current Mac sends to `nodeComputer`.
    let bodies = [json!({}), json!({"protocol": 2, "build": "mac-build"}), json!({"protocol": 1}), Value::Null];
    for b in bodies {
        let asked = b.to_string();
        let reply = mac.subscribe("deviceActions", b).await;
        assert_eq!(reply["err"]["status"], 426, "{asked}: {reply}");
        let message = reply["err"]["message"].as_str().unwrap_or_default();
        assert!(message.starts_with(MAC), "{asked}: the old app is what must change: {message}");
        assert!(!message.contains("Update the Nimbus server"), "{asked}: {message}");
        assert!(reply.get("ev").is_none() && reply.get("ok").is_none(), "{asked}: nothing is served: {reply}");
    }

    // Nothing was linked by asking: it can't say it is ready, isn't online and is sent no step.
    let reply = mac.ready("helper-1").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!((&list[0]["online"], &list[0]["ready"]), (&json!(false), &json!(false)), "{list}");
    assert!(hub.nodes.generation(&target).is_err());
    let why = refused(&hub, &target, "1.1", "turn-1").await;
    assert!(why.contains("isn't connected"), "{why}");
    assert!(mac.events.is_empty(), "nothing reached the old app: {:?}", mac.events);
    assert!(mac.ended.is_empty(), "there was no subscription to end: {:?}", mac.ended);

    // The old app paired as an ordinary device, not as an enrolled computer. It is told the same thing rather than
    // only that it is forbidden, which would not say what to do.
    let mut phone = Peer::open(&hub, &phone_key).await;
    let reply = phone.subscribe("deviceActions", json!({})).await;
    assert_eq!(reply["err"]["status"], 426, "{reply}");
    assert!(reply["err"]["message"].as_str().is_some_and(|m| m.starts_with(MAC)), "{reply}");
    assert!(reply.get("ev").is_none() && reply.get("ok").is_none(), "nothing is served: {reply}");
    assert!(hub.nodes.generation(&target).is_err(), "and it linked no Mac");

    // A current Mac is not disturbed by the old subscription on its own channel: its link, session and steps stay.
    mac.link(&hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let generation = hub.nodes.generation(&target).unwrap();
    let reply = mac.subscribe("deviceActions", json!({})).await;
    assert_eq!(reply["err"]["status"], 426, "{reply}");
    assert_eq!(hub.nodes.generation(&target).unwrap(), generation, "the refusal relinked nothing");
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "click").await;
    assert!(mac.events.is_empty(), "the one step was all that was sent: {:?}", mac.events);
    assert!(mac.ended.is_empty(), "the Mac's subscription is still open: {:?}", mac.ended);
}

// MARK: steps

#[tokio::test]
async fn a_step_carries_its_budget_down_the_subscription_and_its_answer_back() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let mut ids = Vec::new();
    // A holder's first step also shows the badge (+2.1 s); `open_app` waits for a launch (12 s).
    for (tool, budget) in [("click", 12_100_u64), ("click", 10_000), ("open_app", 12_000)] {
        let running = start(&hub, &target, &generation, "turn-1", tool);
        let step = mac.step().await;
        let id = step["id"].as_str().expect("a step has an ID").to_owned();
        let expected =
            json!({"type": "step", "id": id, "turn": "turn-1", "tool": tool, "args": {"x": 1}, "timeoutMs": budget});
        assert_eq!(step, expected);
        let reply = mac.answer(&step, tool).await;
        assert!(reply["ok"].is_object(), "{reply}");
        let outcome = settled(running).await.unwrap();
        assert_eq!(outcome, json!({"content": [{"type": "text", "text": tool}]}));
        ids.push(id);
    }
    // One stepSession for the whole subscription, counting its steps from 1.
    let session = mac.step_session.clone();
    assert_eq!(ids, [format!("1.{session}"), format!("2.{session}"), format!("3.{session}")]);

    // The next request is a new holder: both extras on a first `open_app`. It is the same subscription, so the same
    // stepSession and the next number.
    hub.nodes.end_turn("turn-1");
    assert_eq!(mac.event().await, json!({"type": "nodeCancel", "turn": "turn-1"}));
    let step = round_trip(&hub, &mut mac, &target, &generation, "turn-2", "open_app").await;
    assert_eq!(step["timeoutMs"], 14_100);
    assert_eq!(step["id"], format!("4.{session}"));

    // So is a helper restart: a new session for the bot, the same socket and stepSession for the Mac.
    let reply = mac.ready("helper-2").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let restarted = hub.nodes.generation(&target).unwrap();
    assert_ne!(restarted, generation);
    let step = round_trip(&hub, &mut mac, &target, &restarted, "turn-2", "click").await;
    assert_eq!(step["id"], format!("5.{session}"));
}

#[tokio::test]
async fn losing_the_mac_mid_step_reports_an_unknown_outcome_within_a_second() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let lost = mac.step().await;
    let old_session = mac.step_session.clone();
    drop(mac);
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert_eq!(text(&outcome), DISCONNECTED);

    // Still enrolled, just not here: nothing more goes anywhere, and nothing is replayed later.
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("isn't connected"), "{why}");
    assert!(hub.nodes.generation(&target).is_err());
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!(list[0]["name"], "Studio Mac");
    assert_eq!(list[0]["online"], false);
    assert_eq!(list[0]["ready"], false);

    // Back on a new channel it starts clean: the first thing it is sent is a new step, not the lost one.
    let mut mac = Peer::open(&hub, &key).await;
    mac.link(&hub).await;
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let fresh = hub.nodes.generation(&target).unwrap();
    assert_ne!(fresh, generation, "a reconnect is a new session even when the helper never restarted");
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    // The reconnect is a new subscription: a new stepSession, counting again from 1, so the lost step's id (also
    // number 1) can't be taken for this one.
    assert_ne!(mac.step_session, old_session, "a reconnect names a new stepSession");
    let step = round_trip(&hub, &mut mac, &target, &fresh, "turn-1", "screenshot").await;
    assert_eq!(step["id"], format!("1.{}", mac.step_session));
    assert_eq!(lost["id"], format!("1.{old_session}"));
    assert_ne!(step["id"], lost["id"]);
}

#[tokio::test]
async fn removing_a_mac_at_the_server_ends_its_step_and_closes_its_channel() {
    let hub = unowned_hub();
    let (key, other_key) = (new_key(), new_key());
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let (mut other, other_target, other_generation) = ready_mac(&hub, &other_key, "Travel Mac", 2).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let _ = mac.step().await;

    assert!(hub.revoke_device(&dk(&key)).unwrap());
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert!(text(&outcome).contains("outcome is unknown"), "{outcome}");
    let (close, plain) = mac.closed().await;
    assert_eq!(close, RejectCode::Revoked.close_code());
    assert!(plain.iter().any(|v| v["t"] == "reject" && v["code"] == "revoked"), "{plain:?}");

    assert!(hub.nodes.generation(&target).is_err());
    let _ = refused(&hub, &target, &generation, "turn-2").await;
    let list = hub.nodes.list(&hub).unwrap();
    let names: Vec<&str> = list.as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
    assert_eq!(names, ["Travel Mac"], "a removed Mac is not offered to bots");

    // Its key is no way back in without enrolling again.
    let mut again = Phone::direct(&hub, key.clone());
    let out = again.hello(&hub, false).await;
    assert!(matches!(&out, Out::Msg(v) if v["t"] == "reject" && v["code"] == "unauthorized"));
    assert_eq!(closed(&again.next().await), close::UNAUTHORIZED);

    // The other Mac never noticed.
    assert_eq!(hub.nodes.generation(&other_target).unwrap(), other_generation);
    round_trip(&hub, &mut other, &other_target, &other_generation, "turn-1", "click").await;
}

#[tokio::test]
async fn a_mac_removes_only_itself() {
    let hub = unowned_hub();
    let (a_key, b_key) = (new_key(), new_key());
    let (mut a, a_target, _) = ready_mac(&hub, &a_key, "Studio Mac", 1).await;
    let (mut b, b_target, b_generation) = ready_mac(&hub, &b_key, "Travel Mac", 2).await;

    // Whatever it names, a Mac's `forgetDevice` is about itself. The channel may close before the answer.
    let named = json!({"key": dk(&b_key), "device": dk(&b_key), "deviceKey": dk(&b_key), "id": b_target});
    a.post("forgetDevice", named).await;
    let (close, _) = a.closed().await;
    assert_eq!(close, RejectCode::Revoked.close_code());
    assert!(hub.store.device(&dk(&a_key)).is_none(), "it left");
    assert!(hub.nodes.generation(&a_target).is_err());

    assert_eq!(hub.store.device(&dk(&b_key)).expect("the Mac it named stays enrolled").scopes, [Scope::Node]);
    assert_eq!(hub.nodes.generation(&b_target).unwrap(), b_generation);
    round_trip(&hub, &mut b, &b_target, &b_generation, "turn-1", "click").await;
}

// MARK: readiness and generations

#[tokio::test]
async fn a_mac_that_is_unknown_offline_or_not_ready_takes_no_steps() {
    let hub = unowned_hub();
    let key = new_key();
    let target = node_target(&dk(&key));

    // Never enrolled: not listed, no channel, no steps.
    assert_eq!(hub.nodes.list(&hub).unwrap(), json!([]));
    assert!(hub.nodes.generation(&target).is_err());
    let _ = refused(&hub, &target, "1.0", "turn-1").await;
    let mut stranger = Phone::direct(&hub, key.clone());
    let out = stranger.hello(&hub, false).await;
    assert!(matches!(&out, Out::Msg(v) if v["t"] == "reject" && v["code"] == "unauthorized"));
    assert_eq!(closed(&stranger.next().await), close::UNAUTHORIZED);

    // Enrolled, not connected.
    enroll(&hub, &key, "Studio Mac", 1).await;
    let offline = json!({
        "id": target,
        "name": "Studio Mac",
        "online": false,
        "ready": false,
        "build": null,
        "autoApprove": false,
    });
    assert_eq!(hub.nodes.list(&hub).unwrap(), json!([offline]), "exactly what list_computers shows for it");
    assert!(hub.nodes.generation(&target).is_err());
    let _ = refused(&hub, &target, "1.0", "turn-1").await;

    // A channel without the subscription is not a connection, and can't declare one ready.
    let mut mac = Peer::open(&hub, &key).await;
    let reply = mac.ready("helper-1").await;
    assert_eq!(reply["err"]["status"], 409, "nodeReady before subscribing: {reply}");
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["online"], false);

    // Subscribed, helper not yet ready.
    mac.link(&hub).await;
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!(list[0]["online"], true);
    assert_eq!(list[0]["ready"], false);
    assert_eq!(list[0]["build"], "mac-build");
    let why = hub.nodes.generation(&target).unwrap_err().to_string();
    assert!(why.contains("Studio Mac"), "{why}");
    let _ = refused(&hub, &target, "1.0", "turn-1").await;

    // Not ready, and it says why.
    let off =
        json!({"ready": false, "generation": "helper-1", "reason": "Screen Recording is off", "build": "mac-build"});
    let reply = mac.call("nodeReady", off.clone()).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let why = hub.nodes.generation(&target).unwrap_err().to_string();
    assert!(why.contains("Studio Mac") && why.contains("Screen Recording is off"), "{why}");

    // Ready, then not, then ready again: what the bot saw before is gone, so the old session is too.
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let generation = hub.nodes.generation(&target).unwrap();
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["ready"], true);
    let reply = mac.call("nodeReady", off).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let fresh = hub.nodes.generation(&target).unwrap();
    assert_ne!(fresh, generation);
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");

    // Every refusal above sent nothing: the first step this Mac ever sees is this one.
    round_trip(&hub, &mut mac, &target, &fresh, "turn-1", "screenshot").await;
}

#[tokio::test]
async fn a_restarted_helper_starts_a_new_session_and_its_late_answers_are_refused() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let step = mac.step().await;

    // The heartbeat repeats the same helper generation: nothing changes and the step keeps waiting.
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert!(!running.is_finished());
    assert_eq!(hub.nodes.generation(&target).unwrap(), generation);

    // The helper restarted.
    let reply = mac.ready("helper-2").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert!(text(&outcome).contains("Studio Mac") && text(&outcome).contains("outcome is unknown"), "{outcome}");
    let fresh = hub.nodes.generation(&target).unwrap();
    assert_ne!(fresh, generation);

    // An answer from before the restart no longer counts, and the old session takes no steps.
    let reply = mac.answer(&step, "late").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    let step = round_trip(&hub, &mut mac, &target, &fresh, "turn-1", "screenshot").await;
    assert_eq!(step["timeoutMs"], 12_100, "the restart ended the hold, so the badge shows again");
}

#[tokio::test]
async fn a_new_subscription_replaces_the_old_one_and_the_old_channel_stops_counting() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut old, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let lost = old.step().await;

    // The Mac reconnects before the server noticed the old socket was dead.
    let mut new = Peer::open(&hub, &key).await;
    new.link(&hub).await;
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert_eq!(text(&outcome), DISCONNECTED);
    assert!(hub.nodes.generation(&target).is_err(), "the new link isn't ready until it says so");

    // The old channel's subscription is over and nothing it says counts.
    old.ended().await;
    let reply = old.answer(&lost, "late").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    let reply = old.ready("helper-1").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    assert!(hub.nodes.generation(&target).is_err(), "the old channel can't declare the new link ready");

    let reply = new.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let fresh = hub.nodes.generation(&target).unwrap();
    assert_ne!(fresh, generation);
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");

    // Steps go down the new subscription only, and only the new channel can answer them.
    let running = start(&hub, &target, &fresh, "turn-1", "screenshot");
    let step = new.step().await;
    assert_eq!(step["tool"], "screenshot");
    // Both are their subscription's first step: only the stepSession tells the lost one from this one.
    assert_ne!(new.step_session, old.step_session, "the new subscription names its own stepSession");
    assert_eq!(lost["id"], format!("1.{}", old.step_session));
    assert_eq!(step["id"], format!("1.{}", new.step_session));
    let reply = old.answer(&step, "from the stale channel").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    assert!(!running.is_finished());

    // The old socket finally closing doesn't take the new link down with it.
    old.hang_up().await;
    tokio::task::yield_now().await;
    assert!(!running.is_finished());
    assert_eq!(hub.nodes.generation(&target).unwrap(), fresh);
    let reply = new.answer(&step, "from the new channel").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(text(&settled(running).await.unwrap()), "from the new channel");
}

#[tokio::test]
async fn only_the_mac_that_was_asked_can_answer_a_step_with_its_exact_id_and_turn() {
    let hub = unowned_hub();
    let (a_key, b_key) = (new_key(), new_key());
    let (mut a, a_target, a_generation) = ready_mac(&hub, &a_key, "Studio Mac", 1).await;
    let (mut b, b_target, b_generation) = ready_mac(&hub, &b_key, "Studio Mac", 2).await;
    let running = start(&hub, &a_target, &a_generation, "turn-1", "click");
    let step = a.step().await;
    let wrong = json!([{"type": "text", "text": "wrong"}]);
    let result = |id: &Value, turn: &str| json!({"id": id, "turn": turn, "ok": true, "content": wrong});

    // Another enrolled Mac, even one with the same name.
    let reply = b.call("nodeResult", result(&step["id"], "turn-1")).await;
    assert_eq!(reply["err"]["status"], 409, "another Mac's answer: {reply}");
    // The right Mac with the wrong turn, an ID nobody was sent, no ID, and no turn.
    let mistaken = [
        result(&step["id"], "turn-2"),
        result(&json!(crypto::b64(&crypto::random::<12>())), "turn-1"),
        json!({"turn": "turn-1", "ok": true, "content": []}),
        json!({"id": step["id"], "ok": true, "content": []}),
    ];
    for body in mistaken {
        let sent = body.to_string();
        let reply = a.call("nodeResult", body).await;
        assert_eq!(reply["err"]["status"], 409, "{sent}: {reply}");
    }
    assert!(!running.is_finished(), "none of those settled the step");

    let reply = a.answer(&step, "right").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(text(&settled(running).await.unwrap()), "right");
    let reply = a.answer(&step, "twice").await;
    assert_eq!(reply["err"]["status"], 409, "a step is answered once: {reply}");

    // The other Mac was sent nothing in all this, and both sessions are as they were.
    assert_eq!(hub.nodes.generation(&a_target).unwrap(), a_generation);
    round_trip(&hub, &mut b, &b_target, &b_generation, "turn-1", "scroll").await;
}

#[tokio::test]
async fn a_three_mebibyte_result_passes_and_more_than_four_is_dropped() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let image = |bytes: usize| json!([{"type": "image", "mimeType": "image/png", "data": "a".repeat(bytes)}]);

    let running = start(&hub, &target, &generation, "turn-1", "screenshot");
    let step = mac.step().await;
    let whole = json!({"id": step["id"], "turn": "turn-1", "ok": true, "content": image(3 << 20)});
    let reply = mac.call("nodeResult", whole).await;
    assert!(reply["ok"].is_object(), "{}", reply["err"]);
    let outcome = settled(running).await.unwrap();
    assert!(outcome.get("isError").is_none());
    assert_eq!(outcome["content"][0]["data"].as_str().map(str::len), Some(3 << 20), "3 MiB arrives whole");

    let running = start(&hub, &target, &generation, "turn-1", "screenshot");
    let step = mac.step().await;
    let huge = json!({"id": step["id"], "turn": "turn-1", "ok": true, "content": image((4 << 20) + 1)});
    let _ = mac.call("nodeResult", huge).await;
    let outcome = settled(running).await.expect("the step ran, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert!(text(&outcome).contains("Studio Mac") && text(&outcome).contains("4 MiB"), "{}", text(&outcome));
    assert!(serde_json::to_vec(&outcome).unwrap().len() < 1024, "none of the oversized result is passed on");

    // The link survives it.
    assert_eq!(hub.nodes.generation(&target).unwrap(), generation);
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "click").await;
}

#[tokio::test]
async fn the_build_a_mac_reports_when_subscribing_is_cut_to_size() {
    let hub = unowned_hub();
    let key = new_key();
    enroll(&hub, &key, "Studio Mac", 1).await;
    let mut mac = Peer::open(&hub, &key).await;
    let first = mac.subscribe("nodeComputer", json!({"protocol": 2, "build": "b".repeat(100_000)})).await;
    assert_eq!(first["ev"]["type"], "connected", "{first}");
    let list = hub.nodes.list(&hub).unwrap();
    let build = list[0]["build"].as_str().expect("the Mac's build is listed");
    assert!(!build.is_empty() && build.len() <= 100, "{} bytes of build kept", build.len());

    // `nodeReady` repeats the build on every heartbeat, and is cut the same way, like its reason.
    let long =
        json!({"ready": false, "generation": "helper-1", "build": "c".repeat(100_000), "reason": "r".repeat(100_000)});
    let reply = mac.call("nodeReady", long).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let list = hub.nodes.list(&hub).unwrap();
    let build = list[0]["build"].as_str().expect("the Mac's build is listed");
    assert!(build.starts_with('c') && build.len() <= 100, "{} bytes of build kept", build.len());
    let why = hub.nodes.generation(&node_target(&dk(&key))).unwrap_err().to_string();
    assert!(why.contains("rrr") && why.len() < 1000, "{} bytes of reason kept", why.len());
}

// MARK: stops

#[tokio::test]
async fn stop_on_the_mac_ends_the_step_in_flight_and_refuses_that_turns_next_step() {
    let hub = unowned_hub();
    let (a_key, b_key) = (new_key(), new_key());
    let (mut a, a_target, a_generation) = ready_mac(&hub, &a_key, "Studio Mac", 1).await;
    let (mut b, b_target, b_generation) = ready_mac(&hub, &b_key, "Travel Mac", 2).await;
    let running = start(&hub, &a_target, &a_generation, "turn-1", "click");
    let step = a.step().await;

    let reply = a.call("nodeStopped", json!({"turn": "turn-1", "reason": "user"})).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert_eq!(text(&outcome), STOPPED);
    let reply = a.answer(&step, "late").await;
    assert_eq!(reply["err"]["status"], 409, "a stopped step's answer no longer counts: {reply}");

    // That turn gets nothing more on that Mac, however often it asks.
    for _ in 0..2 {
        assert_eq!(refused(&hub, &a_target, &a_generation, "turn-1").await, STOPPED);
    }
    assert!(hub.nodes.is_stopped(&a_target, "turn-1"));
    assert_eq!(hub.nodes.generation(&a_target).unwrap(), a_generation, "a stop is not a restart");

    // The stop is for one turn on one Mac: the same turn still has the other Mac...
    assert!(!hub.nodes.is_stopped(&b_target, "turn-1"));
    round_trip(&hub, &mut b, &b_target, &b_generation, "turn-1", "click").await;
    // ...and another request gets the stopped Mac at once. It is also the first thing that Mac is sent since.
    let step = round_trip(&hub, &mut a, &a_target, &a_generation, "turn-2", "scroll").await;
    assert_eq!(step["timeoutMs"], 12_100, "the stopped turn no longer holds the Mac");
    assert!(!hub.nodes.is_stopped(&a_target, "turn-2"));
}

#[tokio::test]
async fn a_stop_between_steps_or_sent_first_after_reconnecting_still_blocks_the_turn() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "click").await;

    // Between steps: nothing is in flight, the next step is what gets refused.
    let reply = mac.call("nodeStopped", json!({"turn": "turn-1", "reason": "user"})).await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(refused(&hub, &target, &generation, "turn-1").await, STOPPED);

    // A stop with no turn says nothing; it is refused with a status and stops nobody.
    let no_turn =
        [json!({"reason": "user"}), json!({"turn": "", "reason": "user"}), json!({"turn": 7, "reason": "user"})];
    for b in no_turn {
        let reply = mac.call("nodeStopped", b).await;
        assert_eq!(reply["err"]["status"], 400, "{reply}");
    }
    assert!(!hub.nodes.is_stopped(&target, ""));

    // Only the user's own Stop is a stop: anything else is refused out loud and stops nobody.
    round_trip(&hub, &mut mac, &target, &generation, "turn-5", "click").await;
    for reason in [json!("hidden"), json!("User"), json!(true), Value::Null] {
        let reply = mac.call("nodeStopped", json!({"turn": "turn-5", "reason": reason})).await;
        assert_eq!(reply["err"]["status"], 400, "reason {reason}: {reply}");
    }
    let reply = mac.call("nodeStopped", json!({"turn": "turn-5"})).await;
    assert_eq!(reply["err"]["status"], 400, "{reply}");
    assert!(!hub.nodes.is_stopped(&target, "turn-5"));

    // A turn this Mac was never sent a step of has nothing to stop here, and is not blocked by a made-up stop.
    let _ = mac.call("nodeStopped", json!({"turn": "turn-9", "reason": "user"})).await;
    assert!(!hub.nodes.is_stopped(&target, "turn-9"));
    hub.nodes.end_turn("turn-5");
    assert_eq!(mac.event().await, json!({"type": "nodeCancel", "turn": "turn-5"}));
    round_trip(&hub, &mut mac, &target, &generation, "turn-9", "click").await;
    hub.nodes.end_turn("turn-9");
    assert_eq!(mac.event().await, json!({"type": "nodeCancel", "turn": "turn-9"}));

    // The link drops while turn-2 runs a step; the user presses Stop on the Mac while it is down.
    round_trip(&hub, &mut mac, &target, &generation, "turn-2", "click").await;
    let running = start(&hub, &target, &generation, "turn-2", "click");
    let _ = mac.step().await;
    mac.hang_up().await;
    assert_eq!(text(&settled(running).await.unwrap()), DISCONNECTED);

    // Back up, Nimbus sends the queued stop first, then says it is ready. Sent before the new channel has its
    // subscription, the stop is refused with a status (never dropped in silence), so the Mac knows to send it again.
    let mut mac = Peer::open(&hub, &key).await;
    let reply = mac.call("nodeStopped", json!({"turn": "turn-2", "reason": "user"})).await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");
    mac.link(&hub).await;
    let reply = mac.call("nodeStopped", json!({"turn": "turn-2", "reason": "user"})).await;
    assert!(reply["ok"].is_object(), "{reply}");
    let reply = mac.ready("helper-1").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let fresh = hub.nodes.generation(&target).unwrap();
    for turn in ["turn-1", "turn-2"] {
        assert_eq!(refused(&hub, &target, &fresh, turn).await, STOPPED, "{turn} stays stopped across the reconnect");
    }
    round_trip(&hub, &mut mac, &target, &fresh, "turn-3", "screenshot").await;
}

/// Plan NB-003, Chat Stop and the Stop trap: "`hidden` fails one step" and "only `user` poisons a turn". Whether
/// the Mac reports a hidden window as a `nodeStopped` with that reason, as a failed `nodeResult` or as both, the
/// turn goes on.
#[tokio::test]
async fn a_hidden_window_fails_one_step_without_stopping_the_turn() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let step = mac.step().await;
    let _ = mac.call("nodeStopped", json!({"turn": "turn-1", "reason": "hidden"})).await;
    // However the server treats that, the Mac's own failure for the step ends it if it is still waiting.
    let failed =
        json!({"id": step["id"], "turn": "turn-1", "ok": false, "error": {"message": "The window is hidden."}});
    let _ = mac.call("nodeResult", failed).await;
    let outcome = settled(running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true, "that one step fails");

    assert!(!hub.nodes.is_stopped(&target, "turn-1"), "only the user's Stop stops a turn");
    round_trip(&hub, &mut mac, &target, &generation, "turn-1", "screenshot").await;
}

// MARK: turns and holds

#[tokio::test]
async fn ending_a_turn_cancels_only_the_macs_it_touched() {
    let hub = unowned_hub();
    let (a_key, b_key) = (new_key(), new_key());
    let (mut a, a_target, a_generation) = ready_mac(&hub, &a_key, "Studio Mac", 1).await;
    let (mut b, b_target, b_generation) = ready_mac(&hub, &b_key, "Travel Mac", 2).await;
    let b_running = start(&hub, &b_target, &b_generation, "turn-2", "click");
    let b_step = b.step().await;
    let a_running = start(&hub, &a_target, &a_generation, "turn-1", "click");
    let a_step = a.step().await;

    // Chat Stop, or the turn simply ending.
    hub.nodes.end_turn("turn-1");
    assert_eq!(a.event().await, json!({"type": "nodeCancel", "turn": "turn-1"}));
    let outcome = settled(a_running).await.expect("the step was sent, so it has an outcome");
    assert_eq!(outcome["isError"], true);
    assert!(text(&outcome).contains("Studio Mac") && text(&outcome).contains("outcome is unknown"), "{outcome}");
    let reply = a.answer(&a_step, "late").await;
    assert_eq!(reply["err"]["status"], 409, "{reply}");

    // The other turn's step on the other Mac is untouched.
    assert!(!b_running.is_finished());
    let reply = b.answer(&b_step, "done").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(text(&settled(b_running).await.unwrap()), "done");

    // A call of the ended turn that was still on its way sends nothing, here or on the Mac it never used.
    let why = refused(&hub, &a_target, &a_generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    let why = refused(&hub, &b_target, &b_generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");

    // The Mac is free for the next request at once, with no second cancel on the way.
    hub.nodes.end_turn("turn-1");
    hub.nodes.end_turn("a turn that used no Mac");
    let step = round_trip(&hub, &mut a, &a_target, &a_generation, "turn-3", "scroll").await;
    assert_eq!(step["timeoutMs"], 12_100);

    // The other Mac's first event since its step is its own turn's cancel: `turn-1` never reached it.
    hub.nodes.end_turn("turn-2");
    assert_eq!(b.event().await, json!({"type": "nodeCancel", "turn": "turn-2"}));
    hub.nodes.end_turn("turn-3");
    assert_eq!(a.event().await, json!({"type": "nodeCancel", "turn": "turn-3"}));
}

#[tokio::test]
async fn one_request_holds_a_mac_and_runs_one_step_at_a_time() {
    let hub = unowned_hub();
    let key = new_key();
    let (mut mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    let running = start(&hub, &target, &generation, "turn-1", "click");
    let step = mac.step().await;

    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("already running") && why.contains("Studio Mac"), "{why}");
    let why = refused(&hub, &target, &generation, "turn-2").await;
    assert!(why.contains("in use") && why.contains("Nothing was sent"), "{why}");
    assert!(!running.is_finished(), "the refusals left the running step alone");
    let reply = mac.answer(&step, "done").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(text(&settled(running).await.unwrap()), "done");

    // Between its steps the holder keeps the Mac (30 s; the expiry is unit-tested in `remote/nodes/tests.rs`).
    let why = refused(&hub, &target, &generation, "turn-2").await;
    assert!(why.contains("in use"), "{why}");
    let step = round_trip(&hub, &mut mac, &target, &generation, "turn-1", "scroll").await;
    assert_eq!(step["timeoutMs"], 10_000, "the holder's later steps don't show the badge again");

    // Its turn over, the next request gets the Mac.
    hub.nodes.end_turn("turn-1");
    assert_eq!(mac.event().await, json!({"type": "nodeCancel", "turn": "turn-1"}));
    let step = round_trip(&hub, &mut mac, &target, &generation, "turn-2", "click").await;
    assert_eq!(step["timeoutMs"], 12_100);
}

// MARK: identity

#[tokio::test]
async fn two_macs_with_one_name_are_told_apart_by_install_id() {
    let hub = unowned_hub();
    let (a_key, b_key) = (new_key(), new_key());
    let (mut a, a_target, a_generation) = ready_mac(&hub, &a_key, "Kevin's MacBook Pro", 1).await;
    let (mut b, b_target, b_generation) = ready_mac(&hub, &b_key, "Kevin's MacBook Pro", 2).await;
    assert_eq!(a_target, crypto::computer_id(a_key.verifying_key().as_bytes()), "the Mac's own install ID");
    assert_ne!(a_target, b_target);
    assert_ne!(a_generation, b_generation);

    let list = hub.nodes.list(&hub).unwrap();
    let mut listed: Vec<(&str, &str)> =
        list.as_array().unwrap().iter().filter_map(|m| m["id"].as_str().zip(m["name"].as_str())).collect();
    listed.sort_unstable();
    let mut expected = [(a_target.as_str(), "Kevin's MacBook Pro"), (b_target.as_str(), "Kevin's MacBook Pro")];
    expected.sort_unstable();
    assert_eq!(listed, expected);

    // One turn, both Macs at once: each step reaches the Mac it named and only that one.
    let a_running = start(&hub, &a_target, &a_generation, "turn-1", "click");
    let b_running = start(&hub, &b_target, &b_generation, "turn-1", "scroll");
    let (a_step, b_step) = (a.step().await, b.step().await);
    assert_eq!((a_step["tool"].as_str(), b_step["tool"].as_str()), (Some("click"), Some("scroll")));
    let reply = b.answer(&b_step, "from b").await;
    assert!(reply["ok"].is_object(), "{reply}");
    let reply = a.answer(&a_step, "from a").await;
    assert!(reply["ok"].is_object(), "{reply}");
    assert_eq!(text(&settled(a_running).await.unwrap()), "from a");
    assert_eq!(text(&settled(b_running).await.unwrap()), "from b");

    // One session's generation is no pass for the other Mac.
    let why = refused(&hub, &b_target, &a_generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");

    // One going away says nothing about the other.
    a.hang_up().await;
    let online = |target: &str| {
        let list = hub.nodes.list(&hub).unwrap();
        list.as_array().unwrap().iter().find(|m| m["id"] == target).map(|m| m["online"] == true)
    };
    for _ in 0..200 {
        if online(&a_target) == Some(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!((online(&a_target), online(&b_target)), (Some(false), Some(true)));
    round_trip(&hub, &mut b, &b_target, &b_generation, "turn-1", "screenshot").await;
}

#[tokio::test]
async fn enrolling_again_starts_a_new_session_with_always_allow_off() {
    let hub = unowned_hub();
    let key = new_key();
    let (mac, target, generation) = ready_mac(&hub, &key, "Studio Mac", 1).await;
    hub.store.set_device_auto_approve(&target, true).unwrap();
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["autoApprove"], true);

    // Removed at the server, then enrolled again: the same Mac, a new session, and the owner is asked again.
    assert!(hub.revoke_device(&dk(&key)).unwrap());
    let (close, _) = mac.closed().await;
    assert_eq!(close, RejectCode::Revoked.close_code());
    assert!(!hub.store.device_auto_approve(&dk(&key)));
    let (mut mac, again, fresh) = ready_mac(&hub, &key, "Studio Mac", 2).await;
    assert_eq!(again, target, "the same Mac keeps its ID");
    assert_ne!(fresh, generation);
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["autoApprove"], false, "Always allow doesn't outlive the enrollment");
    let why = refused(&hub, &target, &generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    round_trip(&hub, &mut mac, &target, &fresh, "turn-1", "click").await;

    // Connect run again while still enrolled: one row, the new name, still only a node, and Always allow is off.
    hub.store.set_device_auto_approve(&target, true).unwrap();
    enroll(&hub, &key, "Studio Mac (desk)", 3).await;
    let enrolled = hub.store.node_devices().unwrap();
    assert_eq!(enrolled.len(), 1);
    assert_eq!(enrolled[0].name, "Studio Mac (desk)");
    assert_eq!(enrolled[0].scopes, [Scope::Node]);
    assert!(!hub.store.device_auto_approve(&dk(&key)), "enrolling again always resets Always allow");
    let list = hub.nodes.list(&hub).unwrap();
    assert_eq!(list[0]["id"], target);
    assert_eq!(list[0]["autoApprove"], false);
}
