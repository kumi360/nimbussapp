//! Unit tests for the enrolled-Mac registry (NB-003), driven directly: no channel, no encryption and no Mac.
//! The same flows over a real encrypted channel with a fake peer are in `remote/channel/tests/enrolled_macs.rs`.
//! Neither is the release path. The step timeout (budget + 3 s) is not covered: the registry reads the real
//! clock and the crate builds tokio without `test-util`.

use super::*;
use crate::remote::identity::Identity;
use crate::store::{Device, DeviceAccount, DeviceSource, Scope, Store};
use futures::StreamExt as _;
use futures::stream::BoxStream;

const STOPPED: &str = "The user stopped computer use on Studio Mac.";

fn temp_hub() -> Arc<Hub> {
    let dir = std::env::temp_dir().join(format!("codync-nodes-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(&dir.join("t.db")).unwrap();
    let identity = Identity::load_or_create(&dir).unwrap();
    Hub::new(store, "host".into(), identity, "token".into(), 0)
}

/// A well-formed device key that differs per `n`.
fn device_key(n: u8) -> String {
    crypto::b64(&[n; 32])
}

fn device(key: &str, name: &str, scopes: &[Scope]) -> Device {
    Device {
        key: key.to_owned(),
        name: name.to_owned(),
        platform: "macos".into(),
        source: DeviceSource::Local,
        grant_id: None,
        scopes: scopes.to_vec(),
        lease_until: None,
        created_at: 1,
        last_seen_at: None,
        account: DeviceAccount::SignedOut,
    }
}

fn text(envelope: &Value) -> &str {
    envelope["content"][0]["text"].as_str().unwrap_or_default()
}

/// A successful `nodeResult` body, still without the step's ID and turn.
fn done() -> Value {
    json!({"ok": true, "content": [{"type": "text", "text": "done"}]})
}

/// Makes the hold on `key` look as if its last step ended `secs` ago.
fn age_hold(hub: &Hub, key: &str, secs: u64) {
    let then = Instant::now().checked_sub(Duration::from_secs(secs)).expect("the clock goes back that far");
    hub.nodes.inner.locked().slots.get_mut(key).expect("someone holds the Mac").last = then;
}

/// Makes the latest step on `key` look as if it left for the Mac `secs` ago, whenever it ended. Nothing sleeps: the
/// registry reads the real clock, so the slot's own timestamp is moved back instead.
fn age_sent(hub: &Hub, key: &str, secs: u64) {
    let then = Instant::now().checked_sub(Duration::from_secs(secs)).expect("the clock goes back that far");
    hub.nodes.inner.locked().slots.get_mut(key).expect("someone holds the Mac").sent = then;
}

/// Makes `key` look left alone for `secs`: its holder's latest step both left and ended that long ago.
fn age_idle(hub: &Hub, key: &str, secs: u64) {
    age_hold(hub, key, secs);
    age_sent(hub, key, secs);
}

/// The one line that tells a bot its input may or may not have landed. `screen::agent_desktop::result` writes it on
/// the Mac and `envelope` must recognise that very block, or the bot is told twice.
fn delivery_warning(delivery: &str) -> Value {
    json!({"type": "text", "text": format!(
        "Delivery: {delivery}. It may or may not have taken effect. Do not repeat it. Read the window again to check."
    )})
}

fn kept_stops(hub: &Hub) -> usize {
    hub.nodes.inner.locked().stopped.len()
}

/// The `stepSession` a `connected` event names: 16 characters of unpadded base64url (12 random bytes).
fn step_session(connected: &Value) -> String {
    assert_eq!(connected["type"], "connected", "{connected}");
    assert_eq!(connected["protocol"], 2, "{connected}");
    let session = connected["stepSession"].as_str().unwrap_or_else(|| panic!("{connected} names no stepSession"));
    assert_eq!(session.len(), 16, "{session}");
    assert!(session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'), "{session} isn't base64url");
    assert_eq!(crypto::unb64(session).expect("a stepSession decodes").len(), 12, "{session}");
    session.to_owned()
}

/// A step id's two halves (`<n>.<stepSession>`): its number and the session it ends with.
fn step_id(sent: &Value) -> (u64, &str) {
    let id = sent["id"].as_str().expect("a step has an id");
    let (n, session) = id.split_once('.').unwrap_or_else(|| panic!("{id} isn't <n>.<stepSession>"));
    assert!(!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()), "{id} doesn't lead with a plain number");
    assert!(!n.starts_with('0'), "{id} pads its number or counts from 0");
    (n.parse().unwrap_or_else(|_| panic!("{id} doesn't lead with a number")), session)
}

/// The HTTP-style status a refused reply is answered with.
fn status(refused: &anyhow::Error) -> u16 {
    crate::api::error_status(refused).0.as_u16()
}

/// An enrolled Mac's end of the registry: its link's event stream and the channel it answers on.
struct Mac {
    hub: Arc<Hub>,
    key: String,
    channel: u64,
    target: String,
    events: BoxStream<'static, Value>,
    /// The `stepSession` this link's `connected` named.
    step_session: String,
}

impl Mac {
    /// Enrolls device key `n` as `name` and opens its link on channel `n`. It hasn't said it is ready.
    async fn linked(hub: &Arc<Hub>, n: u8, name: &str) -> Self {
        let key = device_key(n);
        hub.store.put_device(&device(&key, name, &[Scope::Node])).unwrap();
        let channel = u64::from(n);
        let mut events: BoxStream<'static, Value> = hub.nodes.link(hub, &key, channel, "mac-build").boxed();
        let first = events.next().await.expect("a link starts with an event");
        assert_eq!(first["protocol"], PROTOCOL);
        let step_session = step_session(&first);
        let target = node_target(&key);
        Self { hub: hub.clone(), key, channel, target, events, step_session }
    }

    /// The same, and the helper reported ready.
    async fn ready(hub: &Arc<Hub>, n: u8, name: &str) -> Self {
        let mac = Self::linked(hub, n, name).await;
        mac.reply("nodeReady", &json!({"ready": true, "generation": "helper-1", "build": "mac-build"})).unwrap();
        mac
    }

    fn reply(&self, method: &str, b: &Value) -> Result<Value> {
        self.hub.nodes.reply(&self.key, self.channel, method, b)
    }

    fn stop(&self, turn: &str) {
        self.reply("nodeStopped", &json!({"turn": turn, "reason": "user"})).unwrap();
    }

    fn generation(&self) -> String {
        self.hub.nodes.generation(&self.target).expect("the Mac is ready")
    }

    /// Whether nothing is waiting on the link: no step or cancel was sent that the Mac hasn't seen.
    async fn idle(&mut self) -> bool {
        futures::poll!(self.events.next()).is_pending()
    }

    /// Asks for one step of `turn` and, if it is sent, answers it with `result`: the event the Mac got and the
    /// step's outcome, or why the server refused to send it.
    async fn tried(&mut self, turn: &str, tool: &str, result: Value) -> Result<(Value, Value), String> {
        let generation = self.generation();
        let step = self.hub.nodes.step(&self.target, &generation, turn, tool, json!({"x": 1}));
        tokio::pin!(step);
        if let std::task::Poll::Ready(early) = futures::poll!(&mut step) {
            return Err(format!("{:#}", early.expect_err("no step has an outcome before the Mac saw it")));
        }
        let sent = self.events.next().await.expect("the link is open");
        assert_eq!((sent["type"].as_str(), sent["turn"].as_str()), (Some("step"), Some(turn)), "{sent}");
        assert_eq!(step_id(&sent).1, self.step_session, "{sent}: a step id ends with its link's stepSession");
        let mut body = result;
        body["id"] = sent["id"].clone();
        body["turn"] = sent["turn"].clone();
        self.reply("nodeResult", &body).unwrap();
        Ok((sent, step.await.expect("a sent step has an outcome")))
    }

    /// Runs one step of `turn` and answers it with `result`: the event the Mac got and the step's outcome.
    async fn answered(&mut self, turn: &str, tool: &str, result: Value) -> (Value, Value) {
        self.tried(turn, tool, result).await.unwrap_or_else(|why| panic!("the step of {turn} was refused: {why}"))
    }

    /// Asks for a step that must be refused before anything is sent: why.
    async fn refused(&self, generation: &str, turn: &str) -> String {
        let asked = self.hub.nodes.step(&self.target, generation, turn, "refused_probe", json!({}));
        match tokio::time::timeout(Duration::from_secs(1), asked).await.expect("a refusal is immediate") {
            Ok(sent) => panic!("the step ran instead of being refused: {sent}"),
            Err(why) => format!("{why:#}"),
        }
    }
}

// MARK: who is a target

#[tokio::test]
async fn a_device_that_is_no_longer_only_a_node_takes_no_steps_and_is_not_listed() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["id"], mac.target);

    // The link is still up each time: only the device row changed.
    let rows = [vec![Scope::Control, Scope::Screen], vec![Scope::Node, Scope::Control], vec![]];
    for scopes in rows {
        hub.store.put_device(&device(&mac.key, "Studio Mac", &scopes)).unwrap();
        assert_eq!(hub.nodes.list(&hub).unwrap(), json!([]), "{scopes:?} is not an enrolled computer");
        let why = hub.nodes.generation(&mac.target).unwrap_err().to_string();
        assert!(why.contains("Studio Mac") && why.contains("no longer enrolled"), "{scopes:?}: {why}");
        let why = mac.refused(&generation, "turn-1").await;
        assert!(why.contains("no longer enrolled") && why.contains("Nothing was sent"), "{scopes:?}: {why}");
    }
    assert!(hub.store.remove_device(&mac.key).unwrap());
    assert_eq!(hub.nodes.list(&hub).unwrap(), json!([]));
    assert!(hub.nodes.generation(&mac.target).is_err());
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    assert!(mac.idle().await, "none of the refusals reached the Mac");
}

#[tokio::test]
async fn a_device_whose_key_is_not_a_key_is_never_a_target() {
    let hub = temp_hub();
    hub.store.put_device(&device("not-a-key", "Broken Mac", &[Scope::Node])).unwrap();
    let mut events = hub.nodes.link(&hub, "not-a-key", 1, "mac-build").boxed();
    assert_eq!(events.next().await.unwrap()["type"], "connected");
    hub.nodes.reply("not-a-key", 1, "nodeReady", &json!({"ready": true, "generation": "helper-1"})).unwrap();
    assert_eq!(node_target("not-a-key"), "");

    // Its ID is empty, and an empty target must match nothing.
    assert!(hub.nodes.generation("").is_err());
    assert!(!hub.nodes.is_stopped("", "turn-1"));
    let asked = hub.nodes.step("", "1.1", "turn-1", "click", json!({}));
    let outcome = tokio::time::timeout(Duration::from_secs(1), asked).await.expect("a refusal is immediate");
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(futures::poll!(events.next()).is_pending(), "nothing was sent");
}

#[tokio::test]
async fn only_a_literal_true_makes_a_mac_ready() {
    let hub = temp_hub();
    let mac = Mac::linked(&hub, 1, "Studio Mac").await;
    let why = hub.nodes.generation(&mac.target).unwrap_err().to_string();
    assert!(why.contains("Studio Mac"), "a link that never reported isn't ready: {why}");

    for ready in [json!("true"), json!(1), json!([true]), Value::Null, json!(false)] {
        mac.reply("nodeReady", &json!({"ready": ready, "generation": "helper-1"})).unwrap();
        assert!(hub.nodes.generation(&mac.target).is_err(), "ready: {ready}");
        assert_eq!(hub.nodes.list(&hub).unwrap()[0]["ready"], false, "ready: {ready}");
    }
    // Without a reason the error still names the Mac and reads as a sentence.
    let why = hub.nodes.generation(&mac.target).unwrap_err().to_string();
    assert!(why.starts_with("Studio Mac") && why.ends_with('.') && !why.contains("null"), "{why}");

    // Long, multi-byte text is cut by characters, never mid-character.
    let long = json!({"ready": false, "generation": "helper-1", "reason": "é".repeat(5000), "build": "ü".repeat(5000)});
    mac.reply("nodeReady", &long).unwrap();
    let why = hub.nodes.generation(&mac.target).unwrap_err().to_string();
    assert!(why.contains("ééé") && why.chars().count() < 1000, "{} characters of reason", why.chars().count());
    let list = hub.nodes.list(&hub).unwrap();
    let build = list[0]["build"].as_str().unwrap();
    assert!(build.starts_with('ü') && build.chars().count() <= 100, "{} characters of build", build.chars().count());

    mac.reply("nodeReady", &json!({"ready": true, "generation": "helper-1"})).unwrap();
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["ready"], true);
    assert!(hub.nodes.generation(&mac.target).is_ok());
}

// MARK: holds

#[tokio::test]
async fn a_hold_lasts_thirty_seconds_after_the_holders_last_step() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100);

    age_hold(&hub, &mac.key, 29);
    let why = mac.refused(&generation, "turn-2").await;
    assert!(why.contains("in use") && why.contains("Nothing was sent"), "{why}");
    assert!(mac.idle().await);

    // The holder itself is never locked out by its own hold.
    age_hold(&hub, &mac.key, 29);
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000);

    // Thirty seconds of silence and the next request takes over, as a new holder.
    age_hold(&hub, &mac.key, 31);
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100);
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("in use"), "the earlier holder now waits its turn: {why}");
    assert!(mac.idle().await);
}

/// The Mac's badge hides after 30 s without a step and replays its 2 s warning on the holder's next one, so a
/// holder back from a long pause needs the first step's extra again (`Slot.sent`). The pause is simulated by moving
/// the slot's timestamps back; no real 30 s passes, and nothing here proves what the real badge does.
#[tokio::test]
async fn a_holder_back_from_a_long_pause_gets_the_warning_time_again() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100, "a holder's first step");

    // Ordinary quick steps, and an ordinary pause, carry the plain budgets.
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000);
    let (sent, _) = mac.answered("turn-1", "open_app", done()).await;
    assert_eq!(sent["timeoutMs"], 12_000);
    age_idle(&hub, &mac.key, 20);
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000, "a 20 s pause is well inside the badge's 30 s");

    // A long pause, still inside the hold: nobody else gets the Mac, and the holder's next step has the extra.
    age_idle(&hub, &mac.key, 28);
    let why = mac.refused(&generation, "turn-2").await;
    assert!(why.contains("in use") && why.contains("Nothing was sent"), "the pause freed the lock early: {why}");
    assert!(mac.idle().await);
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100, "the badge may have hidden: its warning plays again");
    assert_eq!(sent["turn"], "turn-1", "the same request still holds the Mac");

    // That step restarted the timer: the extra is for one step, not for the rest of the turn.
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000);

    // The server allows for transit: three seconds short of the 30 already counts, on top of `open_app`'s own time.
    age_idle(&hub, &mac.key, 27);
    let (sent, _) = mac.answered("turn-1", "open_app", done()).await;
    assert_eq!(sent["timeoutMs"], 14_100);

    // The timer runs from when the step left, not from when its answer came back: a slow step counts as idle time.
    age_sent(&hub, &mac.key, 28);
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100);
    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000);

    // A pause changes nothing about who holds the Mac once the hold is over.
    age_idle(&hub, &mac.key, 31);
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100);
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("in use"), "the earlier holder now waits its turn: {why}");
    assert!(mac.idle().await);
}

/// A step still running keeps its lock however long ago it left, and a Stop outlasts any pause: the extra budget
/// never reopens a Mac to a second step, another request or a stopped turn.
#[tokio::test]
async fn a_long_pause_never_unlocks_a_running_step_or_a_stopped_turn() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let (generation, target) = (mac.generation(), mac.target.clone());

    let running = hub.nodes.step(&target, &generation, "turn-1", "click", json!({}));
    tokio::pin!(running);
    assert!(futures::poll!(&mut running).is_pending());
    let sent = mac.events.next().await.expect("the link is open");
    assert_eq!(sent["timeoutMs"], 12_100);
    age_idle(&hub, &mac.key, 28);
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("already running"), "{why}");
    let why = mac.refused(&generation, "turn-2").await;
    assert!(why.contains("in use") && why.contains("Nothing was sent"), "{why}");
    age_idle(&hub, &mac.key, 120);
    let why = mac.refused(&generation, "turn-2").await;
    assert!(why.contains("in use"), "a step in flight holds the Mac whatever the clock says: {why}");
    assert!(mac.idle().await, "nothing but the one step reached the Mac");
    let body = json!({"id": sent["id"], "turn": "turn-1", "ok": true, "content": []});
    mac.reply("nodeResult", &body).unwrap();
    assert_eq!(running.await.expect("a sent step has an outcome"), json!({"content": []}));

    // The user's Stop, then a long pause: the turn stays stopped and is sent nothing, extra or not.
    mac.stop("turn-1");
    assert_eq!(mac.refused(&generation, "turn-1").await, STOPPED);
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100, "the stopped turn no longer holds the Mac");
    age_idle(&hub, &mac.key, 28);
    assert_eq!(mac.refused(&generation, "turn-1").await, STOPPED);
    assert!(hub.nodes.is_stopped(&target, "turn-1"));
    assert!(mac.idle().await);
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100, "the holder back from its own pause");

    // Its turn ended, a paused holder's next step is refused like any other.
    age_idle(&hub, &mac.key, 28);
    hub.nodes.end_turn("turn-2");
    let why = mac.refused(&generation, "turn-2").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    assert_eq!(mac.events.next().await.unwrap(), json!({"type": "nodeCancel", "turn": "turn-2"}));
    assert!(mac.idle().await);
}

#[tokio::test]
async fn a_step_of_an_ended_turn_is_refused_before_anything_is_sent() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();

    // The turn ended before its first step here: there is no one to cancel and nothing to send.
    hub.nodes.end_turn("turn-1");
    assert!(mac.idle().await, "a Mac the turn never used gets no cancel");
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("Studio Mac") && why.contains("Nothing was sent"), "{why}");
    assert!(mac.idle().await);

    // It neither holds the Mac nor blocks the next request.
    let (sent, outcome) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100);
    assert_eq!(outcome, json!({"content": [{"type": "text", "text": "done"}]}));

    // Ended turns are remembered once each, and not without bound.
    for n in 0..(MAX_ENDED * 2) {
        hub.nodes.end_turn(&format!("other-{}", n % (MAX_ENDED + MAX_ENDED / 2)));
    }
    let kept = hub.nodes.inner.locked().ended.len();
    assert!(kept <= MAX_ENDED, "{kept} ended turns kept");
    hub.nodes.end_turn("turn-2");
    hub.nodes.end_turn("turn-2");
    let twice = hub.nodes.inner.locked().ended.iter().filter(|t| *t == "turn-2").count();
    assert_eq!(twice, 1);
    assert_eq!(mac.events.next().await.unwrap(), json!({"type": "nodeCancel", "turn": "turn-2"}));
    assert!(mac.idle().await, "one cancel per ended turn");
}

// MARK: results

#[test]
fn a_result_of_exactly_four_mebibytes_passes_and_one_byte_more_is_dropped() {
    // `["aaa…"]` serializes to its text plus four bytes of brackets and quotes.
    let filled = |bytes: usize| json!(["a".repeat(bytes - 4)]);
    let fits = filled(MAX_RESULT);
    assert_eq!(serde_json::to_vec(&fits).unwrap().len(), 4 << 20);
    let kept = envelope("Studio Mac", &json!({"ok": true, "content": fits}));
    assert!(kept.get("isError").is_none(), "{}", text(&kept));
    assert_eq!(kept["content"][0].as_str().map(str::len), Some((4 << 20) - 4));

    let dropped = envelope("Studio Mac", &json!({"ok": true, "content": filled(MAX_RESULT + 1)}));
    assert_eq!(dropped["isError"], true);
    assert!(text(&dropped).contains("Studio Mac") && text(&dropped).contains("4 MiB"), "{}", text(&dropped));
    assert!(serde_json::to_vec(&dropped).unwrap().len() < 1024, "none of the oversized result is passed on");
}

#[test]
fn only_an_explicit_ok_with_a_content_array_is_a_success() {
    let content = json!([{"type": "text", "text": "done"}, {"type": "image", "mimeType": "image/png", "data": "AAAA"}]);
    assert_eq!(envelope("Studio Mac", &json!({"ok": true, "content": content})), json!({"content": content}));

    // Content that isn't a list of blocks is never passed to the bot as one.
    for odd in [json!("text"), json!({"type": "text", "text": "done"}), json!(7), Value::Null] {
        assert_eq!(envelope("Studio Mac", &json!({"ok": true, "content": odd})), json!({"content": []}), "{odd}");
    }
    assert_eq!(envelope("Studio Mac", &json!({"ok": true})), json!({"content": []}));

    // Anything but `ok: true` is a failure, whatever content came with it.
    let failed = json!({"content": [{"type": "text", "text": "The step failed on Studio Mac."}], "isError": true});
    let unconfirmed = [
        json!({"content": content}),
        json!({"ok": "true", "content": content}),
        json!({"ok": 1, "content": content}),
        json!({"ok": false, "content": content}),
        json!({"ok": null, "content": content}),
        json!([true]),
        Value::Null,
    ];
    for b in unconfirmed {
        assert_eq!(envelope("Studio Mac", &b), failed, "{b}");
    }
}

#[test]
fn a_failed_step_reports_the_macs_own_message_and_whether_the_input_was_delivered() {
    let said = envelope("Studio Mac", &json!({"ok": false, "error": {"message": "No element 14 in this window."}}));
    assert_eq!(said, json!({"content": [{"type": "text", "text": "No element 14 in this window."}], "isError": true}));
    let plain = envelope("Studio Mac", &json!({"ok": false, "error": "The window is gone."}));
    assert_eq!(text(&plain), "The window is gone.");

    for delivery in ["unknown", "notDelivered", "delivered"] {
        let error = json!({"message": "The click timed out.", "disposition": {"delivery": delivery}});
        let told = envelope("Studio Mac", &json!({"ok": false, "error": error}));
        assert_eq!(told["isError"], true);
        assert!(text(&told).starts_with("The click timed out.") && text(&told).contains(delivery), "{}", text(&told));
    }

    // A runaway message is cut, by characters.
    for flood in ["x".repeat(1 << 20), "é".repeat(1 << 20)] {
        let cut = envelope("Studio Mac", &json!({"ok": false, "error": {"message": flood}}));
        assert_eq!(cut["isError"], true);
        let kept = text(&cut).chars().count();
        assert!((1..=4000).contains(&kept), "{kept} characters of error kept");
    }
}

/// Wire `nodeResult.delivery?`: only the two verdicts meaning "may or may not have taken effect" reach the bot, as
/// `structuredContent.delivery` beside one warning line.
#[test]
fn an_uncertain_delivery_reaches_the_bot_as_structured_content_with_one_warning() {
    let clicked = json!({"type": "text", "text": "Clicked."});
    for delivery in ["delivery_uncertain", "delivered_unverified"] {
        let warning = delivery_warning(delivery);
        let structured = json!({"delivery": delivery});
        let count = |told: &Value| told["content"].as_array().unwrap().iter().filter(|b| **b == warning).count();

        // What the Mac sends (`screen/node.rs`): the warning is already its content. It is not said twice.
        let told = envelope("Studio Mac", &json!({"ok": true, "content": [warning], "delivery": delivery}));
        assert_eq!(told, json!({"content": [warning], "structuredContent": structured}), "{delivery}");
        assert!(told.get("isError").is_none(), "an uncertain delivery is not an error: {told}");

        // Wherever the Mac put it, it is still one warning.
        let told = envelope("Studio Mac", &json!({"ok": true, "content": [clicked, warning], "delivery": delivery}));
        assert_eq!(told, json!({"content": [clicked, warning], "structuredContent": structured}), "{delivery}");
        assert_eq!(count(&told), 1);

        // A Mac that sent the verdict without the line: the server says it, first.
        let told = envelope("Studio Mac", &json!({"ok": true, "content": [clicked], "delivery": delivery}));
        assert_eq!(told, json!({"content": [warning, clicked], "structuredContent": structured}), "{delivery}");
        for bare in [json!({"ok": true, "delivery": delivery}), json!({"ok": true, "content": 7, "delivery": delivery})]
        {
            let told = envelope("Studio Mac", &bare);
            assert_eq!(told, json!({"content": [warning], "structuredContent": structured}), "{bare}");
        }
    }
}

#[test]
fn no_other_delivery_value_or_metadata_of_the_macs_reaches_the_bot() {
    let content = json!([{"type": "text", "text": "Clicked."}]);
    let plain = json!({"content": content});

    // Any verdict but the two is dropped, not passed on, and adds no warning: strings that only look alike, and
    // everything that isn't a string.
    let unvetted = [
        json!("delivered_verified"),
        json!("delivered"),
        json!("notDelivered"),
        json!("not_delivered"),
        json!("denied"),
        json!("unknown"),
        json!(""),
        json!("DELIVERY_UNCERTAIN"),
        json!("delivery_uncertain "),
        json!(" delivered_unverified"),
        json!("delivery_uncertain\n"),
        json!("delivery_uncertain,delivered_unverified"),
        json!(true),
        json!(1),
        json!(["delivery_uncertain"]),
        json!({"delivery": "delivery_uncertain"}),
        Value::Null,
    ];
    for delivery in unvetted {
        let told = envelope("Studio Mac", &json!({"ok": true, "content": content, "delivery": delivery}));
        assert_eq!(told, plain, "delivery {delivery}");
    }

    // Nothing else the Mac puts in its result crosses: with a vetted verdict, exactly that one field does.
    let stuffed = |delivery: Option<&str>| {
        let mut b = json!({
            "ok": true,
            "content": content,
            "structuredContent": {"delivery": "delivery_uncertain", "ok": true, "data": {"tree": "private"}},
            "isError": true,
            "_meta": {"note": "from the Mac"},
            "annotations": {"audience": ["user"]},
            "disposition": {"delivery": "delivered_unverified"},
            "error": {"message": "ignored", "disposition": {"delivery": "delivery_uncertain"}},
        });
        if let Some(delivery) = delivery {
            b["delivery"] = json!(delivery);
        }
        envelope("Studio Mac", &b)
    };
    assert_eq!(stuffed(None), plain, "a verdict only inside the Mac's own structuredContent or error is not one");
    assert_eq!(stuffed(Some("delivered_verified")), plain);
    let warning = delivery_warning("delivery_uncertain");
    let expected = json!({"content": [warning, content[0]], "structuredContent": {"delivery": "delivery_uncertain"}});
    assert_eq!(stuffed(Some("delivery_uncertain")), expected);

    // A failed step stays an error whatever verdict rides beside it.
    for delivery in ["delivery_uncertain", "delivered_unverified"] {
        let b = json!({"ok": false, "content": content, "delivery": delivery, "error": "The click failed."});
        let told = envelope("Studio Mac", &b);
        assert_eq!(told, json!({"content": [{"type": "text", "text": "The click failed."}], "isError": true}));
    }

    // The warning's words alone, without the verdict, are just content.
    let told = envelope("Studio Mac", &json!({"ok": true, "content": [warning]}));
    assert_eq!(told, json!({"content": [warning]}));
}

/// The same through the registry: a `nodeResult` body on the link's own channel, answered to the waiting step.
#[tokio::test]
async fn a_steps_outcome_carries_only_the_vetted_delivery_from_its_node_result() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let warning = delivery_warning("delivered_unverified");
    let result = json!({
        "ok": true,
        "content": [warning],
        "delivery": "delivered_unverified",
        "structuredContent": {"delivery": "delivery_uncertain", "data": {"tree": "private"}},
        "_meta": {"note": "from the Mac"},
    });
    let (_, outcome) = mac.answered("turn-1", "click", result).await;
    assert_eq!(outcome, json!({"content": [warning], "structuredContent": {"delivery": "delivered_unverified"}}));

    let unvetted = json!({"ok": true, "content": [warning], "delivery": "delivered_verified", "isError": true});
    let (_, outcome) = mac.answered("turn-1", "set_value", unvetted).await;
    assert_eq!(outcome, json!({"content": [warning]}));

    // The uncertain step was one ordinary step: the turn goes on and the next one is plain.
    let (sent, outcome) = mac.answered("turn-1", "get_window_state", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000);
    assert_eq!(outcome, json!({"content": [{"type": "text", "text": "done"}]}));
}

#[tokio::test]
async fn a_malformed_reply_is_an_error_and_changes_nothing() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    mac.answered("turn-1", "click", done()).await;

    for method in ["nodeCancel", "step", "noderesult", "nodeResult ", ""] {
        let stop = json!({"turn": "turn-1", "reason": "user", "ready": false});
        assert!(mac.reply(method, &stop).is_err(), "{method:?} is not a reply");
    }
    let no_turn = [
        json!({"reason": "user"}),
        json!({"turn": "", "reason": "user"}),
        json!({"turn": 7, "reason": "user"}),
        json!({"turn": null, "reason": "user"}),
        json!({"turn": ["turn-1"], "reason": "user"}),
        json!({}),
        Value::Null,
    ];
    for b in no_turn {
        let refused = mac.reply("nodeStopped", &b).unwrap_err();
        assert_eq!(status(&refused), 400, "{b}: {refused:#}");
    }
    assert_eq!(kept_stops(&hub), 0, "none of those stopped anything");
    assert_eq!(mac.generation(), generation, "none of those restarted anything");
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["ready"], true);

    // A result for a step nobody sent, on the right channel and on a wrong one: stale, both times.
    let unasked = json!({"id": "AAAAAAAAAAAAAAAA", "turn": "turn-1", "ok": true, "content": []});
    let refused = mac.reply("nodeResult", &unasked).unwrap_err();
    assert_eq!(status(&refused), 409, "{refused:#}");
    let refused = hub.nodes.reply(&mac.key, mac.channel + 1, "nodeResult", &unasked).unwrap_err();
    assert_eq!(status(&refused), 409, "{refused:#}");
    let (sent, outcome) = mac.answered("turn-1", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000, "the request still holds the Mac it had");
    assert_eq!(text(&outcome), "done");
}

// MARK: stops

#[tokio::test]
async fn a_stop_is_kept_once_until_its_turn_ends() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    mac.answered("turn-1", "click", done()).await;
    for _ in 0..3 {
        mac.stop("turn-1");
    }
    assert_eq!(kept_stops(&hub), 1, "a repeated stop is one stop");
    assert!(hub.nodes.is_stopped(&mac.target, "turn-1"));
    assert!(!hub.nodes.is_stopped(&mac.target, "turn-2"));
    assert_eq!(mac.refused(&generation, "turn-1").await, STOPPED);
    assert_eq!(mac.generation(), generation, "a stop is not a restart");

    // Only the user's Stop counts, and only for a turn this Mac was sent a step of.
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 12_100, "the stopped turn no longer holds the Mac");
    for reason in [json!("hidden"), json!("User"), json!(1), Value::Null] {
        let refused = mac.reply("nodeStopped", &json!({"turn": "turn-2", "reason": reason})).unwrap_err();
        assert_eq!(status(&refused), 400, "reason {reason}: {refused:#}");
    }
    assert!(mac.reply("nodeStopped", &json!({"turn": "turn-2"})).is_err(), "a stop says whose it is");
    let _ = mac.reply("nodeStopped", &json!({"turn": "made-up", "reason": "user"}));
    assert_eq!(kept_stops(&hub), 1);
    assert!(!hub.nodes.is_stopped(&mac.target, "turn-2"));
    assert!(!hub.nodes.is_stopped(&mac.target, "made-up"));
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    assert_eq!(sent["timeoutMs"], 10_000, "none of those took the Mac from the request that holds it");

    // The turn over, its stop has nothing left to guard; the ended turn still sends nothing.
    hub.nodes.end_turn("turn-1");
    assert_eq!(kept_stops(&hub), 0);
    assert!(!hub.nodes.is_stopped(&mac.target, "turn-1"));
    let why = mac.refused(&generation, "turn-1").await;
    assert!(why.contains("Nothing was sent"), "{why}");
    assert_eq!(mac.events.next().await.unwrap(), json!({"type": "nodeCancel", "turn": "turn-1"}));
    assert!(mac.idle().await, "a stop or a refusal sends the Mac nothing");
}

#[tokio::test]
async fn a_stop_counts_only_from_the_enrolled_macs_own_subscription() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let other = Mac::ready(&hub, 2, "Travel Mac").await;
    mac.answered("turn-1", "click", done()).await;
    let stop = json!({"turn": "turn-1", "reason": "user"});

    // Another channel of the same key, and another Mac the turn never used.
    let refused = hub.nodes.reply(&mac.key, mac.channel + 7, "nodeStopped", &stop).unwrap_err();
    assert_eq!(status(&refused), 409, "{refused:#}");
    let _ = other.reply("nodeStopped", &stop);
    assert_eq!(kept_stops(&hub), 0);

    // The Mac's own channel, once its device is no longer an enrolled computer.
    hub.store.put_device(&device(&mac.key, "Studio Mac", &[Scope::Control])).unwrap();
    let refused = mac.reply("nodeStopped", &stop).unwrap_err();
    assert_eq!(status(&refused), 409, "{refused:#}");
    assert_eq!(kept_stops(&hub), 0);

    hub.store.put_device(&device(&mac.key, "Studio Mac", &[Scope::Node])).unwrap();
    mac.stop("turn-1");
    assert!(hub.nodes.is_stopped(&mac.target, "turn-1"));
    assert!(!hub.nodes.is_stopped(&other.target, "turn-1"), "a stop is for one Mac");
}

/// The user's Stop of a turn that ran a step on their Mac holds until that turn ends (plan NB-003: a between-steps
/// Stop is delivered "before any next step"). Stops share one bounded list: neither what another Mac reports nor the
/// bound itself may make the server refuse such a Stop or forget it.
#[tokio::test]
async fn a_stop_is_never_refused_or_given_up_to_make_room() {
    let hub = temp_hub();
    let mut a = Mac::ready(&hub, 1, "Studio Mac").await;
    let mut b = Mac::ready(&hub, 2, "Travel Mac").await;
    let generation = a.generation();
    a.answered("turn-1", "click", done()).await;
    a.stop("turn-1");

    // Turns another Mac makes up take no room at all.
    for n in 0..=MAX_STOPPED {
        let _ = b.reply("nodeStopped", &json!({"turn": format!("made-up-{n}"), "reason": "user"}));
    }
    assert_eq!(kept_stops(&hub), 1);

    // Real ones do: as many requests as the server takes each run a step on the other Mac and are stopped there.
    let mut stopped = Vec::new();
    for n in 0..(MAX_STOPPED + 8) {
        let turn = format!("b-{n}");
        // A server that takes no more requests than it can keep track of has room for every one's Stop.
        if b.tried(&turn, "click", done()).await.is_err() {
            break;
        }
        let stop = b.reply("nodeStopped", &json!({"turn": turn, "reason": "user"}));
        assert!(stop.is_ok(), "the user's Stop of {turn} was refused: {stop:?}");
        stopped.push(turn);
    }
    assert!(kept_stops(&hub) <= MAX_STOPPED, "{} stops kept", kept_stops(&hub));
    assert!(stopped.len() >= MAX_STOPPED / 2, "only {} requests ran a step", stopped.len());
    for turn in &stopped {
        assert!(hub.nodes.is_stopped(&b.target, turn), "the stop of {turn} was accepted and then forgotten");
    }
    assert!(hub.nodes.is_stopped(&a.target, "turn-1"), "another Mac's stops erased the user's Stop on this one");
    assert_eq!(a.refused(&generation, "turn-1").await, STOPPED);
    assert!(a.idle().await);
}

/// The same promise for a turn that started long ago. The server also keeps which Macs each running turn was sent
/// to in a bounded list, and however many requests follow, the first one loses neither the user's Stop nor its
/// cancel.
#[tokio::test]
async fn a_stop_holds_for_a_turn_that_many_later_requests_followed() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    mac.answered("turn-0", "click", done()).await;
    for n in 1..=MAX_TOUCHED {
        age_hold(&hub, &mac.key, 31);
        // A server that takes no more requests than it can keep track of forgets none: that passes too.
        if mac.tried(&format!("turn-{n}"), "click", done()).await.is_err() {
            break;
        }
    }
    age_hold(&hub, &mac.key, 31);

    mac.stop("turn-0");
    assert!(hub.nodes.is_stopped(&mac.target, "turn-0"), "the server accepted the Stop and did not keep it");
    assert_eq!(mac.refused(&generation, "turn-0").await, STOPPED);
    hub.nodes.end_turn("turn-0");
    let cancel = json!({"type": "nodeCancel", "turn": "turn-0"});
    assert_eq!(futures::poll!(mac.events.next()), std::task::Poll::Ready(Some(cancel)), "the turn used this Mac");
}

/// A request the server has no room to track is told so before anything reaches the Mac, takes nothing from the
/// requests it does track, and is taken once one of those ends.
#[tokio::test]
async fn a_request_the_server_has_no_room_to_track_is_refused_before_anything_is_sent() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let generation = mac.generation();
    for n in 0..MAX_TOUCHED {
        mac.answered(&format!("turn-{n}"), "click", done()).await;
        age_hold(&hub, &mac.key, 31);
    }
    let why = mac.refused(&generation, "one-too-many").await;
    assert!(why.contains("Nothing was sent to Studio Mac"), "{why}");
    assert!(mac.idle().await);
    let again = mac.refused(&generation, "one-too-many").await;
    assert_eq!(again, why, "asking again takes no room either");

    // The requests it tracks go on, and are still stopped and cancelled.
    mac.answered("turn-0", "click", done()).await;
    mac.stop("turn-0");
    assert_eq!(mac.refused(&generation, "turn-0").await, STOPPED);
    hub.nodes.end_turn("turn-0");
    assert_eq!(mac.events.next().await.unwrap(), json!({"type": "nodeCancel", "turn": "turn-0"}));

    // One ended, so there is room for one more, and only one.
    let (sent, outcome) = mac.answered("one-too-many", "click", done()).await;
    assert_eq!((sent["turn"].as_str(), text(&outcome)), (Some("one-too-many"), "done"));
    age_hold(&hub, &mac.key, 31);
    let why = mac.refused(&generation, "another").await;
    assert!(why.contains("Nothing was sent to Studio Mac"), "{why}");
}

/// `nodeStopped.turn` comes from the Mac and may fill a whole 8 MiB frame. A stop is kept only for a turn the
/// server itself sent that Mac, so nothing a Mac makes up is kept, however long.
#[tokio::test]
async fn a_stop_does_not_make_the_server_keep_an_oversized_turn() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    mac.answered("turn-1", "click", done()).await;
    let _ = mac.reply("nodeStopped", &json!({"turn": "t".repeat(1 << 20), "reason": "user"}));
    let _ = mac.reply("nodeStopped", &json!({"turn": format!("turn-1{}", "t".repeat(1 << 20)), "reason": "user"}));
    let kept: usize = hub.nodes.inner.locked().stopped.iter().map(|(turn, _)| turn.len()).sum();
    assert!(kept <= 4096, "{kept} bytes of turn kept from one stop");
    assert!(!hub.nodes.is_stopped(&mac.target, "turn-1"), "a longer turn is another turn");
}

/// `nodeReady.generation` comes from the Mac too, and the server keeps it for as long as the link lasts to tell a
/// restart from a heartbeat. Unlike the reason and the build next to it, it needs a bound of its own.
#[tokio::test]
async fn a_heartbeat_does_not_make_the_server_keep_an_oversized_generation() {
    let hub = temp_hub();
    let mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let heartbeat = |generation: String| json!({"ready": true, "generation": generation, "build": "mac-build"});
    let _ = mac.reply("nodeReady", &heartbeat("g".repeat(1 << 20)));
    let kept = hub.nodes.inner.locked().links[&mac.key].node_generation.len();
    assert!(kept <= 4096, "{kept} bytes of helper generation kept");

    // Whatever the bound, a generation is told apart whole: two long ones that differ in their last byte are two
    // helpers, and the same one again is a heartbeat.
    let long = "g".repeat(199);
    mac.reply("nodeReady", &heartbeat(format!("{long}a"))).unwrap();
    let first = mac.generation();
    mac.reply("nodeReady", &heartbeat(format!("{long}a"))).unwrap();
    assert_eq!(mac.generation(), first, "a heartbeat is not a restart");
    mac.reply("nodeReady", &heartbeat(format!("{long}b"))).unwrap();
    assert_ne!(mac.generation(), first, "a restart hidden behind a cut generation");
}

// MARK: links

#[tokio::test]
async fn a_newer_link_ends_the_older_stream_and_outlives_its_drop() {
    let hub = temp_hub();
    let mut old = Mac::ready(&hub, 1, "Studio Mac").await;
    let old_generation = old.generation();
    let ready = json!({"ready": true, "generation": "helper-1", "build": "mac-build"});

    let newer = old.channel + 1;
    let mut new = hub.nodes.link(&hub, &old.key, newer, "mac-build-2").boxed();
    let new_session = step_session(&new.next().await.unwrap());
    assert_ne!(new_session, old.step_session, "a new subscription is a new stepSession");
    assert!(old.events.next().await.is_none(), "the replaced subscription's stream ends");
    assert!(hub.nodes.generation(&old.target).is_err(), "the new link starts out not ready");
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["build"], "mac-build-2");

    // The old channel can't speak for the new link.
    let refused = old.reply("nodeReady", &ready).unwrap_err();
    assert_eq!(crate::api::error_status(&refused).0.as_u16(), 409, "{refused:#}");
    assert!(hub.nodes.generation(&old.target).is_err());

    // The old stream going away is not the Mac going away.
    drop(old.events);
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["online"], true);
    hub.nodes.reply(&old.key, newer, "nodeReady", &ready).unwrap();
    let generation = hub.nodes.generation(&old.target).unwrap();
    assert_ne!(generation, old_generation, "a new link is a new session, even for the same helper");

    // A step on the new link, then the link drops under it.
    let step = hub.nodes.step(&old.target, &generation, "turn-1", "click", json!({}));
    tokio::pin!(step);
    assert!(futures::poll!(&mut step).is_pending());
    let sent = new.next().await.unwrap();
    assert_eq!(sent["type"], "step");
    assert_eq!(step_id(&sent), (1, new_session.as_str()), "the new link counts from 1 in its own stepSession");
    drop(new);
    let outcome = step.await.expect("a sent step has an outcome");
    assert_eq!(outcome["isError"], true);
    assert_eq!(
        text(&outcome),
        "Disconnected from Studio Mac; the outcome is unknown. Re-read the window before acting."
    );
    assert_eq!(hub.nodes.list(&hub).unwrap()[0]["online"], false);
    assert!(hub.nodes.inner.locked().links.is_empty());
    assert!(hub.nodes.inner.locked().pending.is_empty());
    assert!(hub.nodes.inner.locked().slots.is_empty(), "a Mac that left holds nothing");
}

// MARK: step ids

#[test]
fn the_node_computer_wire_protocol_is_2() {
    assert_eq!(PROTOCOL, 2);
}

/// A Mac runs a step id at most once by refusing any number not above the last it ran on its socket. So on one
/// subscription the server only counts up: whichever turn asks, however the step before ended, and across a helper
/// restart, which is still the same socket.
#[tokio::test]
async fn step_ids_only_count_up_on_one_subscription() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let mut other = Mac::ready(&hub, 2, "Travel Mac").await;
    let mut seen = Vec::new();

    let (sent, _) = mac.answered("turn-1", "click", done()).await;
    seen.push(sent);
    let (sent, _) = mac.answered("turn-1", "open_app", json!({"ok": false, "error": "No such app."})).await;
    seen.push(sent);
    // A step that was never sent, then another turn once the first one ended.
    mac.refused("not-this-session", "turn-1").await;
    hub.nodes.end_turn("turn-1");
    assert_eq!(mac.events.next().await.unwrap(), json!({"type": "nodeCancel", "turn": "turn-1"}));
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    seen.push(sent);
    // The helper restarted: a new session for the bot, the same socket for the Mac.
    let before = mac.generation();
    mac.reply("nodeReady", &json!({"ready": true, "generation": "helper-2", "build": "mac-build"})).unwrap();
    assert_ne!(mac.generation(), before);
    let (sent, _) = mac.answered("turn-2", "click", done()).await;
    seen.push(sent);

    let numbers: Vec<u64> = seen.iter().map(|sent| step_id(sent).0).collect();
    assert_eq!(numbers, [1, 2, 3, 4], "counting the subscription's sent steps from 1; a refused step takes no number");
    for sent in &seen {
        assert_eq!(sent["id"], format!("{}.{}", step_id(sent).0, mac.step_session), "{sent}");
    }
    let mut ids: Vec<&str> = seen.iter().map(|sent| sent["id"].as_str().unwrap()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), seen.len(), "no id is used twice");

    // Another Mac is another socket, with its own count and its own stepSession.
    assert_ne!(other.step_session, mac.step_session);
    let (sent, _) = other.answered("turn-3", "click", done()).await;
    assert_eq!(step_id(&sent), (1, other.step_session.as_str()));
}

/// The Mac pins the `stepSession` of the subscription it is on, so each subscription must get a fresh one: a step of
/// an earlier link can then never pass as one of this link's, even though both count from 1.
#[tokio::test]
async fn each_subscription_gets_a_fresh_step_session_and_counts_again_from_1() {
    let hub = temp_hub();
    let mut mac = Mac::ready(&hub, 1, "Studio Mac").await;
    let mut sessions = vec![mac.step_session.clone()];
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (sent, _) = mac.answered("turn-1", "click", done()).await;
        ids.push(sent["id"].as_str().unwrap().to_owned());
    }
    assert_eq!(ids, [format!("1.{}", sessions[0]), format!("2.{}", sessions[0])]);

    // The Mac reconnects on the same channel serial, then on others: each time a new link.
    let ready = json!({"ready": true, "generation": "helper-1", "build": "mac-build"});
    for channel in [mac.channel, mac.channel + 1, mac.channel + 2] {
        let mut events = hub.nodes.link(&hub, &mac.key, channel, "mac-build").boxed();
        let session = step_session(&events.next().await.expect("a link starts with connected"));
        assert!(!sessions.contains(&session), "{session} was already used by an earlier subscription");
        hub.nodes.reply(&mac.key, channel, "nodeReady", &ready).unwrap();
        let generation = hub.nodes.generation(&mac.target).unwrap();
        let step = hub.nodes.step(&mac.target, &generation, "turn-1", "click", json!({}));
        tokio::pin!(step);
        assert!(futures::poll!(&mut step).is_pending());
        let sent = events.next().await.expect("the link is open");
        assert_eq!(step_id(&sent), (1, session.as_str()), "{sent}");
        let id = sent["id"].as_str().unwrap().to_owned();
        assert!(!ids.contains(&id), "{id} reuses an earlier link's id");
        let body = json!({"id": id, "turn": "turn-1", "ok": true, "content": []});
        hub.nodes.reply(&mac.key, channel, "nodeResult", &body).unwrap();
        step.await.expect("a sent step has an outcome");
        ids.push(id);
        sessions.push(session);
    }

    // A restarted server (another registry) is another session too.
    let restarted = temp_hub();
    let again = Mac::linked(&restarted, 1, "Studio Mac").await;
    assert!(!sessions.contains(&again.step_session));
}
