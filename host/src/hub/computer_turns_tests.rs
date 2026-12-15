//! NB-003 Phase B, written by the independent tester (never by a builder): a bot's turn as computer use on another
//! Mac sees it, and the consent gate in front of every step (`screen::computer` with a `target`).
//!
//! Proof levels. The `ComputerTurns` tests are unit proof. The gate tests are fake-process proof: the real gate, hub,
//! store and `remote::nodes`, with a test receiver standing in for the bot's actor and a test stream standing in for
//! the enrolled Mac. Neither replaces the release path (a signed Nimbus app, a real enrolled Mac, the card in the UI).

use super::*;
use crate::agent::bot::{Approval, Cmd};
use crate::chat::own_action::Approved;
use crate::hub::BotStatus;
use crate::store::{BotConfig, Device, DeviceAccount, DeviceSource, Scope, Store, node_target};
use futures::{Stream, StreamExt};
use serde_json::{Value, json};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

const BOT: &str = "mika";
/// Longest any one wait in a test takes before it fails.
const WAIT: Duration = Duration::from_secs(5);
/// How long a Mac is watched to show that nothing reached it.
const QUIET: Duration = Duration::from_millis(150);

// MARK: the turn record (unit proof)

fn allowed(generation: &str) -> Decision {
    Decision::Allowed { generation: generation.to_owned() }
}

#[test]
fn a_turn_keeps_who_started_it_under_a_key_of_its_own() {
    let turns = ComputerTurns::default();
    assert!(turns.current(BOT).is_none(), "no turn before one begins");
    assert_eq!(turns.begin(BOT, TurnOrigin::Person), None, "nothing to replace");
    let turn = turns.current(BOT).expect("the turn runs");
    assert_eq!(turn.origin, TurnOrigin::Person);
    assert!(!turn.key.is_empty() && !*turn.ended.borrow());
    assert!(turns.is_current(BOT, &turn.key));
    assert!(!turns.is_current(BOT, "another"), "a key nobody gave is no turn");
    assert!(!turns.is_current("other-bot", &turn.key), "a turn is its bot's only");
    assert!(turns.current("other-bot").is_none());
}

#[test]
fn a_new_turn_ends_the_one_before_it_and_takes_none_of_its_decisions() {
    let turns = ComputerTurns::default();
    turns.begin(BOT, TurnOrigin::Person);
    let old = turns.current(BOT).unwrap();
    assert!(turns.same_session(BOT, &old.key, "mac-a", "g1"));
    assert!(turns.decide(BOT, &old.key, "mac-a", allowed("g1")));

    assert_eq!(turns.begin(BOT, TurnOrigin::Other).as_deref(), Some(old.key.as_str()), "the replaced turn's key");
    let new = turns.current(BOT).unwrap();
    assert_ne!(new.key, old.key, "every turn has its own key");
    assert_eq!(new.origin, TurnOrigin::Other, "the person's turn before it lends it nothing");
    assert!(*old.ended.borrow(), "a call waiting on the old turn's card gives up");
    assert!(!*new.ended.borrow());
    assert!(!turns.is_current(BOT, &old.key));
    assert_eq!(turns.decision(BOT, &new.key, "mac-a"), None, "consent is per request");
    assert_eq!(turns.decision(BOT, &old.key, "mac-a"), None, "an ended turn's consent is gone");
    assert!(!turns.decide(BOT, &old.key, "mac-a", allowed("g1")), "a late answer for the old turn is dropped");
    assert_eq!(turns.decision(BOT, &new.key, "mac-a"), None, "and it never lands on the new turn");
    assert!(!turns.same_session(BOT, &old.key, "mac-a", "g1"), "the old turn has no session anymore");
}

#[test]
fn an_ended_turn_holds_nothing_and_takes_no_late_answer() {
    let turns = ComputerTurns::default();
    turns.begin(BOT, TurnOrigin::Person);
    let turn = turns.current(BOT).unwrap();
    assert!(turns.decide(BOT, &turn.key, "mac-a", allowed("g1")));

    assert_eq!(turns.end(BOT).as_deref(), Some(turn.key.as_str()));
    assert!(*turn.ended.borrow(), "waiting calls give up");
    assert!(turns.current(BOT).is_none());
    assert!(!turns.is_current(BOT, &turn.key));
    assert_eq!(turns.decision(BOT, &turn.key, "mac-a"), None);
    assert!(!turns.decide(BOT, &turn.key, "mac-a", allowed("g1")), "a late Allow is dropped");
    assert!(!turns.decide(BOT, &turn.key, "mac-a", Decision::Denied), "a late Deny is dropped too");
    assert!(!turns.same_session(BOT, &turn.key, "mac-a", "g1"));
    assert_eq!(turns.end(BOT), None, "ending twice ends nothing");
}

#[test]
fn a_decision_is_for_one_mac_in_one_bots_turn() {
    let turns = ComputerTurns::default();
    turns.begin(BOT, TurnOrigin::Other);
    turns.begin("other-bot", TurnOrigin::Other);
    let (mine, theirs) = (turns.current(BOT).unwrap(), turns.current("other-bot").unwrap());

    assert!(turns.decide(BOT, &mine.key, "mac-a", allowed("g1")));
    assert_eq!(turns.decision(BOT, &mine.key, "mac-a"), Some(allowed("g1")), "the session it was allowed on");
    assert_eq!(turns.decision(BOT, &mine.key, "mac-b"), None, "another Mac asks for itself");
    assert_eq!(turns.decision("other-bot", &theirs.key, "mac-a"), None, "another bot asks for itself");
    assert_eq!(turns.decision("other-bot", &mine.key, "mac-a"), None, "a key opens only its own bot's turn");
    assert!(!turns.decide("other-bot", &mine.key, "mac-a", allowed("g1")), "nor records under another bot");
    assert!(!turns.decide(BOT, &theirs.key, "mac-b", allowed("g1")), "another bot's key is not this bot's turn");
    assert_eq!(turns.decision(BOT, &mine.key, "mac-b"), None);
}

#[test]
fn a_denial_stands_for_the_turn() {
    let turns = ComputerTurns::default();
    turns.begin(BOT, TurnOrigin::Person);
    let turn = turns.current(BOT).unwrap();

    assert!(turns.decide(BOT, &turn.key, "mac-a", Decision::Denied));
    turns.decide(BOT, &turn.key, "mac-a", allowed("g1"));
    assert_eq!(turns.decision(BOT, &turn.key, "mac-a"), Some(Decision::Denied), "a later Allow doesn't lift it");

    assert!(turns.decide(BOT, &turn.key, "mac-b", allowed("g1")));
    assert!(turns.decide(BOT, &turn.key, "mac-b", Decision::Denied));
    assert_eq!(turns.decision(BOT, &turn.key, "mac-b"), Some(Decision::Denied), "a Deny after an Allow takes it back");
}

#[test]
fn a_turn_knows_one_session_per_mac() {
    let turns = ComputerTurns::default();
    turns.begin(BOT, TurnOrigin::Person);
    let turn = turns.current(BOT).unwrap();

    assert!(turns.same_session(BOT, &turn.key, "mac-a", "g1"), "the first use notes the session");
    assert!(turns.same_session(BOT, &turn.key, "mac-a", "g1"));
    assert!(!turns.same_session(BOT, &turn.key, "mac-a", "g2"), "the Mac reconnected or restarted");
    assert!(!turns.same_session(BOT, &turn.key, "mac-a", "g2"), "and stays void for the turn");
    assert!(!turns.same_session(BOT, &turn.key, "mac-a", "g3"));
    assert!(turns.same_session(BOT, &turn.key, "mac-b", "g9"), "another Mac has its own session");
    assert!(!turns.same_session(BOT, "another", "mac-a", "g1"), "only the running turn");

    turns.begin(BOT, TurnOrigin::Person);
    let next = turns.current(BOT).unwrap();
    assert!(turns.same_session(BOT, &next.key, "mac-a", "g2"), "the next request starts on the Mac's session then");
}

// MARK: the hub's view of a turn (unit proof over a real hub)

struct Fixture {
    hub: Arc<Hub>,
    dir: PathBuf,
    /// Stands in for the bot's actor: what the gate sends it.
    actor: UnboundedReceiver<Cmd>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A hub with bot `mika` (computer use on, in `mode`) and a receiver for its actor. Needs a Tokio runtime.
fn fixture(mode: Option<&str>) -> Fixture {
    let dir = std::env::temp_dir().join(format!("nimbus-computer-turns-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = crate::remote::identity::Identity::load_or_create(&dir).unwrap();
    let hub = Hub::new(store, "computer-turns-test".into(), identity, "t".into(), 0);
    hub.store.save_bot(&bot_config(mode)).unwrap();
    let actor = hub.attach_bot_for_test(BOT);
    Fixture { hub, dir, actor }
}

fn bot_config(mode: Option<&str>) -> BotConfig {
    serde_json::from_value(
        json!({"id": BOT, "name": "Mika", "backend": "claude", "cwd": "/tmp", "computer": true, "mode": mode}),
    )
    .unwrap()
}

#[tokio::test]
async fn a_bot_whose_turn_does_not_run_has_no_computer_turn() {
    let f = fixture(None);
    assert!(f.hub.computer_turn(BOT).is_none(), "an idle bot");
    assert!(f.hub.computer_turns.current(BOT).is_none(), "asking records nothing");
    assert!(f.hub.computer_turn("nobody").is_none(), "an unknown bot");
}

/// A bot can show as working with no turn its actor began: one adopted from before a restart, or a background task's.
/// Nobody recorded who started it, so it is no turn for computer use at all, and never the person's.
#[tokio::test]
async fn a_running_turn_nobody_recorded_is_never_the_persons() {
    let f = fixture(None);
    f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
    let turn = f.hub.computer_turn(BOT);
    assert!(
        turn.as_ref().is_none_or(|t| t.origin != TurnOrigin::Person),
        "an adopted or background turn never auto-approves"
    );
    assert!(turn.is_none(), "a working bot nobody began a turn for has no turn for computer use");
    assert!(f.hub.computer_turn(BOT).is_none(), "asked twice, it still has none");
    assert!(f.hub.computer_turns.current(BOT).is_none(), "and asking made none up");
}

#[tokio::test]
async fn a_recorded_turn_keeps_its_origin_and_ends_with_the_bots_turn() {
    let f = fixture(None);
    f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let turn = f.hub.computer_turn(BOT).expect("the turn runs");
    assert_eq!(turn.origin, TurnOrigin::Person);
    assert_eq!(f.hub.computer_turn(BOT).map(|t| t.key), Some(turn.key.clone()), "reading it changes nothing");
    assert!(f.hub.computer_turns.decide(BOT, &turn.key, "mac-a", allowed("g1")));

    f.hub.end_turn(BOT);
    assert!(*turn.ended.borrow(), "Stop, or the turn's own end, ends it for computer use");
    assert!(!f.hub.computer_turns.is_current(BOT, &turn.key));
    assert_eq!(f.hub.computer_turns.decision(BOT, &turn.key, "mac-a"), None, "its consent goes with it");
    assert!(!f.hub.computer_turns.decide(BOT, &turn.key, "mac-a", allowed("g1")), "a late answer is dropped");
}

/// Regression for D3. `Actor::stop` ends the turn first while the bot still shows as working until its agent stops.
/// A late call from the stopped turn must find no turn: none is made up for it, so the stopped request can raise no
/// new card and nothing approves it again.
#[tokio::test]
async fn a_stopped_turn_is_not_given_a_new_computer_turn_while_its_agent_winds_down() {
    let f = fixture(None);
    f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let stopped = f.hub.computer_turn(BOT).unwrap();

    f.hub.end_turn(BOT);
    let after = f.hub.computer_turn(BOT);
    assert!(
        after.as_ref().is_none_or(|t| t.origin == TurnOrigin::Other && t.key != stopped.key),
        "whatever stands after Stop is never the stopped turn nor the person's"
    );
    assert!(after.is_none(), "after Stop the bot has no turn for computer use until its next one begins");
    assert!(f.hub.computer_turn(BOT).is_none(), "asking again makes none up either");
    assert!(*stopped.ended.borrow() && !f.hub.computer_turns.is_current(BOT, &stopped.key), "the stopped turn is over");
}

// MARK: the consent gate (fake-process proof)

/// An enrolled Mac as the server sees it: its device row, its `nodeComputer` link and what the server sends down it.
struct FakeMac {
    key: String,
    /// What a bot passes as `target`.
    target: String,
    channel: u64,
    events: Pin<Box<dyn Stream<Item = Value> + Send>>,
}

fn enroll_device(hub: &Hub, key: &str, name: &str, created_at: i64) {
    hub.store
        .put_device(&Device {
            key: key.to_owned(),
            name: name.to_owned(),
            platform: "macos".to_owned(),
            source: DeviceSource::Local,
            grant_id: None,
            scopes: vec![Scope::Node],
            lease_until: None,
            created_at,
            last_seen_at: None,
            account: DeviceAccount::SignedOut,
        })
        .unwrap();
}

/// The device key of the test install `label`, as enrollment stores one: canonical base64url of 32 bytes. The same
/// label is always the same install, another label another one.
fn device_key(label: &str) -> String {
    let mut raw = [0u8; 32];
    assert!(label.len() <= raw.len(), "`{label}` is too long to tell installs apart");
    raw[..label.len()].copy_from_slice(label.as_bytes());
    crate::remote::crypto::b64(&raw)
}

impl FakeMac {
    /// Enrolls the install `label` ([`device_key`]) as a Mac, connects it and has it report ready.
    fn enroll(hub: &Arc<Hub>, label: &str, name: &str, channel: u64) -> Self {
        let key = device_key(label);
        let target = node_target(&key);
        assert!(crate::store::is_node_target(&target), "`{label}` is an install the server has an id for: `{target}`");
        enroll_device(hub, &key, name, i64::try_from(channel).unwrap());
        let events = Box::pin(hub.nodes.link(hub, &key, channel, "test"));
        let mac = Self { key, target, channel, events };
        mac.ready(hub, "boot-1");
        mac
    }

    /// The Mac's helper reports ready as `generation`: another one than before means it restarted.
    fn ready(&self, hub: &Hub, generation: &str) {
        let body = json!({"ready": true, "generation": generation, "build": "test"});
        hub.nodes.reply(&self.key, self.channel, "nodeReady", &body).unwrap();
    }

    /// The Mac's link drops and comes back on a new channel.
    fn reconnect(&mut self, hub: &Arc<Hub>) {
        self.relink(hub);
        self.ready(hub, "boot-1");
    }

    /// The Mac's link drops and a new one opens on a new channel: the Mac has said nothing on it yet.
    fn relink(&mut self, hub: &Arc<Hub>) {
        self.channel += 1000;
        self.events = Box::pin(hub.nodes.link(hub, &self.key, self.channel, "test"));
    }

    /// The Mac's link drops and stays down.
    fn disconnect(&mut self) {
        self.events = Box::pin(futures::stream::empty());
    }

    /// The user pressed Stop on the Mac's badge for `turn`: `nodeStopped{turn, reason}` as the plan's wire has it.
    fn badge_stop(&self, hub: &Hub, turn: &str) {
        hub.nodes.reply(&self.key, self.channel, "nodeStopped", &json!({"turn": turn, "reason": "user"})).unwrap();
    }

    /// Everything the server sent the Mac until it stays quiet.
    async fn drain(&mut self) -> Vec<Value> {
        let mut seen = Vec::new();
        while let Ok(Some(event)) = tokio::time::timeout(QUIET, self.events.next()).await {
            seen.push(event);
        }
        seen
    }

    /// Fails when a step reached the Mac.
    async fn assert_no_step(&mut self, when: &str) {
        let steps: Vec<Value> = self.drain().await.into_iter().filter(|e| e["type"] == "step").collect();
        assert!(steps.is_empty(), "{when}: a step reached the Mac: {steps:?}");
    }

    /// The next step the server sends the Mac.
    async fn step(&mut self) -> Value {
        loop {
            let next = tokio::time::timeout(WAIT, self.events.next()).await;
            let event = next.expect("a step reaches the Mac in time").expect("the Mac's link is open");
            if event["type"] == "step" {
                return event;
            }
        }
    }

    /// The Mac ran `step`.
    fn answer(&self, hub: &Hub, step: &Value) {
        let body = json!({"id": step["id"], "turn": step["turn"], "ok": true,
            "content": [{"type": "text", "text": "done"}]});
        hub.nodes.reply(&self.key, self.channel, "nodeResult", &body).unwrap();
    }
}

fn click(mac: &FakeMac) -> Value {
    json!({"target": mac.target, "ref_id": "w1:e1"})
}

fn auto_approve(hub: &Hub, mac: &FakeMac) -> bool {
    hub.store.device_auto_approve(&mac.key)
}

/// Runs `call` until a computer card reaches the bot's actor: the Mac it names and where its answer goes.
async fn until_card(
    call: &mut (impl Future<Output = anyhow::Result<Value>> + Unpin),
    actor: &mut UnboundedReceiver<Cmd>,
) -> (String, oneshot::Sender<Approval>) {
    let cmd = tokio::select! {
        biased;
        cmd = actor.recv() => cmd,
        done = &mut *call => panic!("the call ended before any card: {done:?}"),
        () = tokio::time::sleep(WAIT) => panic!("no card showed in time"),
    };
    match cmd {
        Some(Cmd::ApproveComputer { mac, reply, .. }) => (mac, reply),
        Some(_) => panic!("the actor got another command, not a computer card"),
        None => panic!("the actor's channel closed"),
    }
}

/// Runs `call` until its step reaches `mac`.
async fn until_step(call: &mut (impl Future<Output = anyhow::Result<Value>> + Unpin), mac: &mut FakeMac) -> Value {
    tokio::select! {
        biased;
        step = mac.step() => step,
        done = &mut *call => panic!("the call ended before its step reached the Mac: {done:?}"),
    }
}

async fn finish(call: impl Future<Output = anyhow::Result<Value>>) -> anyhow::Result<Value> {
    tokio::time::timeout(WAIT, call).await.expect("the call ends in time")
}

/// One `click` on `mac` that must ask first. The card is answered with `answer`, the Mac runs the step if one
/// reaches it: the call's result.
async fn asked(f: &mut Fixture, mac: &mut FakeMac, answer: Approval) -> anyhow::Result<Value> {
    let call = crate::screen::computer(&f.hub, BOT, "click", click(mac));
    tokio::pin!(call);
    let (named, reply) = until_card(&mut call, &mut f.actor).await;
    assert!(!named.is_empty(), "the card names the Mac");
    mac.assert_no_step("before the card is answered").await;
    reply.send(answer).expect("the call still waits on its card");
    tokio::select! {
        biased;
        done = &mut call => return done,
        step = mac.step() => mac.answer(&f.hub, &step),
    }
    finish(&mut call).await
}

/// One `click` on `mac` that must go ahead with no card: the call's result.
async fn unasked(f: &mut Fixture, mac: &mut FakeMac) -> anyhow::Result<Value> {
    let call = crate::screen::computer(&f.hub, BOT, "click", click(mac));
    tokio::pin!(call);
    tokio::select! {
        biased;
        done = &mut call => return done,
        step = mac.step() => mac.answer(&f.hub, &step),
        _ = f.actor.recv() => panic!("a card showed where none was due"),
    }
    finish(&mut call).await
}

/// One `click` on `mac` that must be refused with no card and no step: why it was refused.
async fn refused(f: &mut Fixture, mac: &mut FakeMac) -> String {
    let call = crate::screen::computer(&f.hub, BOT, "click", click(mac));
    tokio::pin!(call);
    let out = tokio::select! {
        biased;
        done = &mut call => done,
        _ = f.actor.recv() => panic!("a card showed for a call that must be refused"),
        () = tokio::time::sleep(WAIT) => panic!("the call neither ended nor asked"),
    };
    mac.assert_no_step("a refused call").await;
    assert!(f.actor.try_recv().is_err(), "a refused call shows no card");
    out.expect_err("the call is refused").to_string()
}

fn text(out: &anyhow::Result<Value>) -> String {
    match out {
        Ok(value) => value["content"][0]["text"].as_str().unwrap_or_default().to_owned(),
        Err(error) => format!("refused: {error:#}"),
    }
}

#[tokio::test]
async fn the_first_step_of_a_request_asks_and_its_later_steps_do_not() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);
    let turn = f.hub.computer_turn(BOT).unwrap().key;

    // The call holds a hub of its own, so the fixture is free for the calls after it.
    let hub = f.hub.clone();
    let call = crate::screen::computer(&hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let (named, reply) = until_card(&mut call, &mut f.actor).await;
    assert_eq!(named, "Studio", "the card names the Mac the step is for");
    mac.assert_no_step("before the card is answered").await;
    reply.send(Approval::Once).unwrap();
    let step = until_step(&mut call, &mut mac).await;
    assert_eq!((step["turn"].as_str(), step["tool"].as_str()), (Some(turn.as_str()), Some("click")));
    assert_eq!(step["args"], json!({"ref_id": "w1:e1"}), "the target picks the Mac; it isn't sent to it");
    mac.answer(&f.hub, &step);
    assert_eq!(text(&finish(&mut call).await), "done");
    assert!(!auto_approve(&f.hub, &mac), "Allow once is for this request only");

    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done", "the request was approved on this Mac");
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done");
}

#[tokio::test]
async fn every_request_asks_again() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);

    for origin in [TurnOrigin::Other, TurnOrigin::Person, TurnOrigin::Other] {
        f.hub.begin_computer_turn(BOT, origin);
        assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "{origin:?}: a card, then the step");
        assert_eq!(text(&unasked(&mut f, &mut mac).await), "done", "{origin:?}: approved for the request");
    }
    assert!(!auto_approve(&f.hub, &mac), "Allow once never turns Always allow on");
}

#[tokio::test]
async fn approval_on_one_mac_is_not_approval_on_another() {
    let mut f = fixture(None);
    let mut studio = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    let mut laptop = FakeMac::enroll(&f.hub, "key-b", "Laptop", 2);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);

    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done");
    let hub = f.hub.clone();
    let call = crate::screen::computer(&hub, BOT, "click", click(&laptop));
    tokio::pin!(call);
    let (named, reply) = until_card(&mut call, &mut f.actor).await;
    assert_eq!(named, "Laptop", "the other Mac asks for itself");
    reply.send(Approval::Deny).unwrap();
    let declined = finish(&mut call).await.expect_err("declined").to_string();
    assert!(declined.contains("declined"), "{declined}");
    laptop.assert_no_step("a declined Mac").await;
    studio.assert_no_step("the other Mac's card").await;
    assert_eq!(text(&unasked(&mut f, &mut studio).await), "done", "the denial is the other Mac's only");
}

#[tokio::test]
async fn always_allow_is_kept_per_mac_and_only_a_request_the_person_typed_uses_it() {
    let mut f = fixture(None);
    let mut studio = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    let mut laptop = FakeMac::enroll(&f.hub, "key-b", "Laptop", 2);

    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Always).await), "done");
    assert!(auto_approve(&f.hub, &studio), "Always allow is remembered for that Mac");
    assert!(!auto_approve(&f.hub, &laptop), "and for no other");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut studio).await), "done", "the person's own request goes ahead there");
    assert_eq!(text(&asked(&mut f, &mut laptop, Approval::Once).await), "done", "the other Mac still asks");

    // A voice relay, a routine, a room, another bot, an MCP app, a decision answer, a resumed turn: all `Other`.
    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done", "nobody typed this request: it asks");

    f.hub.store.set_device_auto_approve(&studio.target, false).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done", "switched off, it asks again");
}

#[tokio::test]
async fn enrolling_a_mac_again_starts_without_always_allow() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    assert!(auto_approve(&f.hub, &mac));

    enroll_device(&f.hub, &mac.key, "Studio", 1);
    assert!(!auto_approve(&f.hub, &mac), "an install enrolled again is a new install to approve");

    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    assert!(auto_approve(&f.hub, &mac), "switched on again for the same install");
    assert!(f.hub.store.remove_device(&mac.key).unwrap());
    enroll_device(&f.hub, &mac.key, "Studio", 1);
    assert_eq!(node_target(&mac.key), mac.target, "the same install has the same id");
    assert!(!auto_approve(&f.hub, &mac), "removed and enrolled again, likewise");

    mac.reconnect(&f.hub);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "so the person's request asks again");
}

#[tokio::test]
async fn a_mode_that_asks_nothing_still_asks_for_another_mac() {
    let mut f = fixture(Some("bypassPermissions"));
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    assert!(
        matches!(f.hub.ceilings.own_action(&bot_config(Some("bypassPermissions"))), Approved::Mode),
        "the bot's own actions need no card in this mode: the case under test"
    );

    for origin in [TurnOrigin::Person, TurnOrigin::Other] {
        f.hub.begin_computer_turn(BOT, origin);
        let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
        tokio::pin!(call);
        let (named, reply) = until_card(&mut call, &mut f.actor).await;
        assert_eq!(named, "Studio", "{origin:?}: bypass still asks");
        mac.assert_no_step("bypass, before the card is answered").await;
        reply.send(Approval::Deny).unwrap();
        let declined = finish(&mut call).await.expect_err("declined").to_string();
        assert!(declined.contains("declined"), "{declined}");
        mac.assert_no_step("bypass, declined").await;
    }
    assert!(!auto_approve(&f.hub, &mac), "bypass never turns Always allow on by itself");
}

#[tokio::test]
async fn a_denial_sends_nothing_and_stands_for_the_request() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);

    let declined = asked(&mut f, &mut mac, Approval::Deny).await.expect_err("declined").to_string();
    assert!(declined.contains("declined") && declined.contains("Nothing was sent"), "{declined}");
    mac.assert_no_step("a declined step").await;
    assert!(!auto_approve(&f.hub, &mac));

    let again = refused(&mut f, &mut mac).await;
    assert!(again.contains("declined"), "the rest of the request is refused without asking again: {again}");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "the next request may ask again");
}

#[tokio::test]
async fn a_later_allow_on_another_card_does_not_lift_a_denial() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);

    let first = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    let second = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    tokio::pin!(first, second);
    let (_, deny) = until_card(&mut first, &mut f.actor).await;
    let (_, allow) = until_card(&mut second, &mut f.actor).await;
    deny.send(Approval::Deny).unwrap();
    finish(&mut first).await.expect_err("declined");
    allow.send(Approval::Once).unwrap();
    finish(&mut second).await.expect_err("the denial stands over the second card");
    mac.assert_no_step("a denied request").await;
}

/// Finding D4, held as a gate: the second card's "Always" is refused for this request, as it must be, and so it is
/// not saved for the Mac either.
#[tokio::test]
async fn an_always_that_a_denial_overrules_is_not_kept_for_the_mac() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);

    let first = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    let second = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    tokio::pin!(first, second);
    let (_, deny) = until_card(&mut first, &mut f.actor).await;
    let (_, always) = until_card(&mut second, &mut f.actor).await;
    deny.send(Approval::Deny).unwrap();
    finish(&mut first).await.expect_err("declined");
    always.send(Approval::Always).unwrap();
    finish(&mut second).await.expect_err("the denial stands over the second card");
    mac.assert_no_step("a denied request").await;
    assert!(!auto_approve(&f.hub, &mac), "an answer that allowed nothing left Always allow on for the Mac");
}

#[tokio::test]
async fn a_card_that_closes_unanswered_sends_nothing_and_approves_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);

    let hub = f.hub.clone();
    let call = crate::screen::computer(&hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let (_, reply) = until_card(&mut call, &mut f.actor).await;
    drop(reply); // the actor had no turn to show it in, or the card was cancelled
    let closed = finish(&mut call).await.expect_err("unanswered").to_string();
    assert!(closed.contains("Nothing was sent"), "{closed}");
    mac.assert_no_step("an unanswered card").await;

    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "nothing was decided: it asks again");
}

#[tokio::test]
async fn stop_while_a_card_waits_ends_the_call_and_a_late_answer_does_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);

    let hub = f.hub.clone();
    let call = crate::screen::computer(&hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let (_, reply) = until_card(&mut call, &mut f.actor).await;
    f.hub.end_turn(BOT);
    let ended = finish(&mut call).await.expect_err("the request ended").to_string();
    assert!(ended.contains("Nothing was sent"), "{ended}");
    let _ = reply.send(Approval::Always); // the user answers the stale card
    mac.assert_no_step("a card answered after Stop").await;
    assert!(!auto_approve(&f.hub, &mac), "a stale card turns nothing on");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "the next request asks for itself");
}

#[tokio::test]
async fn an_answer_that_arrives_with_the_turns_end_sends_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);

    // The card is answered, and the turn ends (Stop) or is replaced (a new request) before the call wakes.
    for replaced in [false, true] {
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
        tokio::pin!(call);
        let (_, reply) = until_card(&mut call, &mut f.actor).await;
        reply.send(Approval::Always).unwrap();
        if replaced {
            f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        } else {
            f.hub.end_turn(BOT);
        }
        finish(&mut call).await.expect_err("the turn the card was for is over");
        mac.assert_no_step("an answer for a turn that is over").await;
        assert!(!auto_approve(&f.hub, &mac), "replaced: {replaced}: a late Always allow turns nothing on");
        if let Some(now) = f.hub.computer_turns.current(BOT) {
            assert_eq!(f.hub.computer_turns.decision(BOT, &now.key, &mac.target), None, "nor approves the new turn");
        }
    }
}

#[tokio::test]
async fn a_mac_that_restarted_voids_the_requests_approval_there() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done");

    mac.ready(&f.hub, "boot-2");
    let void = refused(&mut f, &mut mac).await;
    assert!(void.contains("reconnected or restarted"), "{void}");
    let still = refused(&mut f, &mut mac).await;
    assert!(still.contains("reconnected or restarted"), "void for the rest of the request: {still}");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "a new request asks on the new session");
}

#[tokio::test]
async fn a_mac_that_reconnected_voids_the_requests_approval_there() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done", "Always allow, in the person's request");

    mac.reconnect(&f.hub);
    let void = refused(&mut f, &mut mac).await;
    assert!(void.contains("reconnected or restarted"), "even with Always allow on: {void}");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done", "the next request starts on the new session");
}

#[tokio::test]
async fn a_mac_that_restarts_while_its_card_waits_gets_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);

    let hub = f.hub.clone();
    let call = crate::screen::computer(&hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let (_, reply) = until_card(&mut call, &mut f.actor).await;
    mac.ready(&f.hub, "boot-2");
    reply.send(Approval::Once).unwrap();
    let changed = finish(&mut call).await.expect_err("the Mac changed under the card").to_string();
    assert!(changed.contains("Nothing was sent"), "{changed}");
    mac.assert_no_step("approved for a session that is gone").await;
    refused(&mut f, &mut mac).await;
}

#[tokio::test]
async fn a_disconnected_mac_gets_nothing_and_asks_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done");

    mac.disconnect();
    let offline = refused(&mut f, &mut mac).await;
    assert!(offline.contains("isn't connected"), "{offline}");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let offline = refused(&mut f, &mut mac).await;
    assert!(offline.contains("isn't connected"), "a new request can't ask for a Mac that is away: {offline}");
}

#[tokio::test]
async fn a_mac_removed_from_the_server_gets_nothing_even_while_it_is_still_linked() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done");

    assert!(f.hub.store.remove_device(&mac.key).unwrap(), "Disconnect / Remove on the server");
    refused(&mut f, &mut mac).await;
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    refused(&mut f, &mut mac).await;
}

#[tokio::test]
async fn a_mac_removed_while_its_card_waits_gets_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Other);

    let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let (_, reply) = until_card(&mut call, &mut f.actor).await;
    assert!(f.hub.store.remove_device(&mac.key).unwrap());
    reply.send(Approval::Always).unwrap();
    finish(&mut call).await.expect_err("the Mac is no longer enrolled");
    mac.assert_no_step("a Mac removed under its card").await;
    assert!(!auto_approve(&f.hub, &mac));
}

#[tokio::test]
async fn outside_a_running_turn_nothing_is_asked_or_sent() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();

    let idle = refused(&mut f, &mut mac).await;
    assert!(idle.contains("only while this bot's turn runs"), "{idle}");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done");
    f.hub.end_turn(BOT);
    let over = refused(&mut f, &mut mac).await;
    assert!(over.contains("only while this bot's turn runs"), "a call after the turn's end is stale: {over}");
}

#[tokio::test]
async fn a_bot_under_a_ceiling_asks_nothing_and_sends_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    f.hub.ceilings.set(BOT, codync_network::Access::Ask);

    let held = refused(&mut f, &mut mac).await;
    assert!(held.contains("isn't available in this turn"), "{held}");
}

#[tokio::test]
async fn a_bot_with_computer_use_off_asks_nothing_and_sends_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let mut off = bot_config(None);
    off.computer = false;
    f.hub.store.save_bot(&off).unwrap();

    let refusal = refused(&mut f, &mut mac).await;
    assert!(refusal.contains("turned off"), "{refusal}");
}

#[tokio::test]
async fn stop_on_the_macs_badge_ends_the_request_there_only() {
    let mut f = fixture(None);
    let mut studio = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    let mut laptop = FakeMac::enroll(&f.hub, "key-b", "Laptop", 2);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let turn = f.hub.computer_turn(BOT).unwrap().key;
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done");
    assert_eq!(text(&asked(&mut f, &mut laptop, Approval::Once).await), "done");

    studio.badge_stop(&f.hub, &turn);
    let stopped = refused(&mut f, &mut studio).await;
    assert!(stopped.contains("stopped"), "{stopped}");
    assert_eq!(text(&unasked(&mut f, &mut laptop).await), "done", "the other Mac goes on");

    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done", "the next request may ask again");
}

#[tokio::test]
async fn stop_on_the_macs_badge_ends_a_step_that_is_running() {
    let f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let turn = f.hub.computer_turn(BOT).unwrap().key;

    let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
    tokio::pin!(call);
    let step = until_step(&mut call, &mut mac).await;
    mac.badge_stop(&f.hub, &turn);
    let out = finish(&mut call).await.expect("sent, so it answers as a tool result");
    assert_eq!(out["isError"], true, "{out}");
    let late = json!({"id": step["id"], "turn": step["turn"], "ok": true, "content": []});
    assert!(f.hub.nodes.reply(&mac.key, mac.channel, "nodeResult", &late).is_err(), "its late result is stale");
}

#[tokio::test]
async fn chat_stop_cancels_the_request_on_every_mac_it_touched_and_on_no_other() {
    let mut f = fixture(None);
    let mut studio = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    let mut laptop = FakeMac::enroll(&f.hub, "key-b", "Laptop", 2);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let turn = f.hub.computer_turn(BOT).unwrap().key;
    assert_eq!(text(&asked(&mut f, &mut studio, Approval::Once).await), "done");
    studio.drain().await;
    laptop.drain().await;

    f.hub.end_turn(BOT);
    let cancel = json!({"type": "nodeCancel", "turn": turn});
    assert_eq!(studio.drain().await, [cancel], "the Mac the request used is told to stop it");
    assert_eq!(laptop.drain().await, Vec::<Value>::new(), "a Mac it never used hears nothing");
}

#[tokio::test]
async fn chat_stop_ends_a_step_that_is_running_and_a_new_request_cancels_the_old_one() {
    let f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();

    for replaced in [false, true] {
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        let turn = f.hub.computer_turn(BOT).unwrap().key;
        let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
        tokio::pin!(call);
        let step = until_step(&mut call, &mut mac).await;
        if replaced {
            f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        } else {
            f.hub.end_turn(BOT);
        }
        let out = finish(&mut call).await.expect("sent, so it answers as a tool result");
        assert_eq!(out["isError"], true, "replaced: {replaced}: {out}");
        let cancel = json!({"type": "nodeCancel", "turn": turn});
        assert!(mac.drain().await.contains(&cancel), "replaced: {replaced}: the Mac is told to stop the old turn");
        let late = json!({"id": step["id"], "turn": step["turn"], "ok": true, "content": []});
        assert!(f.hub.nodes.reply(&mac.key, mac.channel, "nodeResult", &late).is_err(), "its late result is stale");
    }
}

#[tokio::test]
async fn after_stop_a_late_call_never_reaches_the_mac_by_itself() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.store.set_device_auto_approve(&mac.target, true).unwrap();
    f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done");

    // Stop: the turn is over for computer use, while the bot shows as working until its agent has stopped.
    f.hub.end_turn(BOT);
    mac.drain().await;
    // Refused outright, with no card and no step: Always allow answers for no request that was stopped.
    let late = refused(&mut f, &mut mac).await;
    assert!(late.contains("only while this bot's turn runs"), "Always allow on: {late}");
    assert!(f.hub.computer_turn(BOT).is_none(), "the late call began no turn Always allow could answer for");
    assert!(auto_approve(&f.hub, &mac), "Stop leaves Always allow as it was");
}

/// Regression for D3 at the gate: the stopped request's late call is refused, and raises no new card in the chat the
/// user just pressed Stop in, however often it tries.
#[tokio::test]
async fn after_stop_a_late_call_is_refused_without_a_new_card() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done");

    f.hub.end_turn(BOT);
    for attempt in 1..=2 {
        let stale = refused(&mut f, &mut mac).await;
        assert!(stale.contains("only while this bot's turn runs"), "attempt {attempt}: {stale}");
    }
    assert!(f.hub.computer_turn(BOT).is_none(), "the late calls began no turn");
    assert!(!auto_approve(&f.hub, &mac), "and the stopped request's Allow once became nothing more");
}

/// D3 for a turn the bot's actor never began: a bot adopted as working (after a restart, or on a background task)
/// has no request to ask for, so the gate refuses with no card and no step, Always allow on or off.
#[tokio::test]
async fn a_working_bot_nobody_began_a_turn_for_asks_nothing_and_sends_nothing() {
    for always in [false, true] {
        let mut f = fixture(None);
        let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
        f.hub.store.set_device_auto_approve(&mac.target, always).unwrap();
        f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);

        let adopted = refused(&mut f, &mut mac).await;
        assert!(adopted.contains("only while this bot's turn runs"), "Always allow {always}: {adopted}");
        assert!(f.hub.computer_turns.current(BOT).is_none(), "Always allow {always}: the call made no turn up");
        assert_eq!(auto_approve(&f.hub, &mac), always, "Always allow {always}: and changed nothing for the Mac");
    }
}

/// Only the user's own Stop, said on the link the Mac has now, stops a request: anything else is turned away and
/// leaves the request as it was.
#[tokio::test]
async fn a_stop_that_is_not_the_users_or_comes_on_another_link_stops_nothing() {
    let mut f = fixture(None);
    let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
    f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
    let turn = f.hub.computer_turn(BOT).unwrap().key;
    assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done");

    for body in [json!({"turn": turn}), json!({"turn": turn, "reason": "timeout"})] {
        let told = f.hub.nodes.reply(&mac.key, mac.channel, "nodeStopped", &body);
        assert!(told.is_err(), "not the user's Stop: {body}");
    }
    let stop = json!({"turn": turn, "reason": "user"});
    assert!(f.hub.nodes.reply(&mac.key, mac.channel + 1, "nodeStopped", &stop).is_err(), "not the Mac's link");
    assert!(!f.hub.nodes.is_stopped(&mac.target, &turn), "none of them stopped the request");
    assert_eq!(text(&unasked(&mut f, &mut mac).await), "done", "the approved request goes on");

    mac.badge_stop(&f.hub, &turn);
    assert!(f.hub.nodes.is_stopped(&mac.target, &turn), "the user's Stop on the Mac's link does");
    let stopped = refused(&mut f, &mut mac).await;
    assert!(stopped.contains("stopped"), "{stopped}");
}

// MARK: a stopped request once its Mac is back (fake-process proof)
//
// The owner's rule: a request the user stopped never goes on by itself when the Mac reconnects or restarts, with
// Always allow on or off, and the next request still works. Stop and the Mac's return are taken together here; each
// alone is above.

/// The first `click` of the running request on `mac`: unasked when Always allow is on there (`always`) in a request
/// the person typed, else asked and allowed once. What it returned.
async fn first_step(f: &mut Fixture, mac: &mut FakeMac, always: bool) -> String {
    let out = if always { unasked(f, mac).await } else { asked(f, mac, Approval::Once).await };
    text(&out)
}

/// A late `click` of `turn` on `mac`, after that request was stopped. The gate must refuse it with no card and no
/// step, and so must the place steps leave from, handed the session the Mac is in now: why each refused.
async fn late_call(f: &mut Fixture, mac: &mut FakeMac, turn: &str) -> (String, String) {
    let gate = refused(f, mac).await;
    let now = f.hub.nodes.generation(&mac.target).expect("the Mac is back and ready");
    let step = f.hub.nodes.step(&mac.target, &now, turn, "click", json!({"ref_id": "w1:e1"}));
    let sent = tokio::time::timeout(QUIET, step).await.expect("the step left and waits for the Mac's answer");
    mac.assert_no_step("a late step of a stopped request").await;
    (gate, sent.expect_err("a stopped request's step is refused where steps leave").to_string())
}

/// [`late_call`] for a request the user stopped on `mac`'s badge: that Stop still stands on the server.
async fn assert_stays_stopped(f: &mut Fixture, mac: &mut FakeMac, turn: &str, when: &str) {
    let (gate, sent) = late_call(f, mac, turn).await;
    assert!(gate.contains("stopped") || gate.contains("reconnected or restarted"), "{when}: {gate}");
    assert!(f.hub.nodes.is_stopped(&mac.target, turn), "{when}: the Stop no longer stands for the request");
    assert!(sent.contains("stopped"), "{when}: {sent}");
}

/// [`late_call`] for a request stopped in the chat: it has no turn any more, and its steps are known as ended.
async fn assert_stays_ended(f: &mut Fixture, mac: &mut FakeMac, turn: &str, when: &str) {
    let (gate, sent) = late_call(f, mac, turn).await;
    assert!(gate.contains("only while this bot's turn runs"), "{when}: {gate}");
    assert!(sent.contains("ended"), "{when}: {sent}");
}

#[tokio::test]
async fn a_request_stopped_on_the_badge_stays_stopped_when_the_mac_reconnects_or_restarts() {
    // `offline`: the link was down when the user pressed Stop, so the Mac says so first thing on its new link.
    for (always, offline) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("Always allow {always}, Stop while offline {offline}");
        let mut f = fixture(None);
        let mut studio = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
        let mut twin = FakeMac::enroll(&f.hub, "key-b", "Studio", 2);
        f.hub.store.set_device_auto_approve(&studio.target, always).unwrap();
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        let turn = f.hub.computer_turn(BOT).unwrap().key;
        assert_eq!(first_step(&mut f, &mut studio, always).await, "done", "{case}");
        assert_eq!(text(&asked(&mut f, &mut twin, Approval::Once).await), "done", "{case}: the Mac of the same name");

        if offline {
            studio.relink(&f.hub);
            studio.badge_stop(&f.hub, &turn);
        } else {
            studio.badge_stop(&f.hub, &turn);
            assert_stays_stopped(&mut f, &mut studio, &turn, &format!("{case}: after Stop")).await;
            studio.reconnect(&f.hub);
            assert_stays_stopped(&mut f, &mut studio, &turn, &format!("{case}: after Stop and a reconnect")).await;
        }
        studio.ready(&f.hub, "boot-2");
        assert_stays_stopped(&mut f, &mut studio, &turn, &format!("{case}: once the Mac restarted too")).await;
        assert_eq!(auto_approve(&f.hub, &studio), always, "{case}: Stop leaves Always allow as it was");

        assert!(!f.hub.nodes.is_stopped(&twin.target, &turn), "{case}: Stop on one Mac is not Stop on its namesake");
        assert_eq!(text(&unasked(&mut f, &mut twin).await), "done", "{case}: the Mac of the same name goes on");
        assert!(!auto_approve(&f.hub, &twin), "{case}: and was given no Always allow");

        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        assert_eq!(first_step(&mut f, &mut studio, always).await, "done", "{case}: the next request works there");
        assert_eq!(text(&unasked(&mut f, &mut studio).await), "done", "{case}: and goes on");
        assert_eq!(text(&asked(&mut f, &mut twin, Approval::Once).await), "done", "{case}: the namesake asks anew");
    }
}

#[tokio::test]
async fn a_request_stopped_in_the_chat_stays_stopped_when_the_mac_reconnects_or_restarts() {
    for always in [false, true] {
        let case = format!("Always allow {always}");
        let mut f = fixture(None);
        let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
        f.hub.store.set_device_auto_approve(&mac.target, always).unwrap();
        // As after a real Stop: the bot shows as working until its agent has stopped.
        f.hub.set_runtime(BOT, |rt| rt.status = BotStatus::Working);
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        let turn = f.hub.computer_turn(BOT).unwrap().key;
        assert_eq!(first_step(&mut f, &mut mac, always).await, "done", "{case}");

        f.hub.end_turn(BOT);
        mac.reconnect(&f.hub);
        assert_stays_ended(&mut f, &mut mac, &turn, &format!("{case}: after Stop and a reconnect")).await;
        mac.ready(&f.hub, "boot-2");
        assert_stays_ended(&mut f, &mut mac, &turn, &format!("{case}: once the Mac restarted too")).await;
        assert_eq!(auto_approve(&f.hub, &mac), always, "{case}: Stop leaves Always allow as it was");

        // A turn nobody typed, such as one resumed after Stop, is no way around the card, Always allow or not.
        f.hub.begin_computer_turn(BOT, TurnOrigin::Other);
        assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done", "{case}: a resumed turn asks");
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        assert_eq!(first_step(&mut f, &mut mac, always).await, "done", "{case}: the person's next request works");
    }
}

/// What happens to the Mac while its card waits.
#[derive(Debug)]
enum Meanwhile {
    Restarted,
    Reconnected,
    Stopped,
}

/// Finding D7 (reported to the builder), held as a gate: an answer that is discarded leaves nothing behind. "Always"
/// on a card whose Mac restarted, reconnected or was stopped under it sends nothing, and so it is not saved for the
/// Mac either: the next request there asks again.
#[tokio::test]
async fn an_always_answered_after_the_mac_changed_or_was_stopped_is_not_kept_for_the_mac() {
    let mut kept = Vec::new();
    for meanwhile in [Meanwhile::Restarted, Meanwhile::Reconnected, Meanwhile::Stopped] {
        let mut f = fixture(None);
        let mut mac = FakeMac::enroll(&f.hub, "key-a", "Studio", 1);
        f.hub.begin_computer_turn(BOT, TurnOrigin::Person);
        let turn = f.hub.computer_turn(BOT).unwrap().key;
        if matches!(meanwhile, Meanwhile::Stopped) {
            // A badge has a request to stop only where one of its steps ran. So one runs, then a message nobody
            // typed joins the turn and takes that allowance back: the next step asks again.
            assert_eq!(text(&asked(&mut f, &mut mac, Approval::Once).await), "done");
            f.hub.computer_turns.join(BOT, TurnOrigin::Other);
        }

        let call = crate::screen::computer(&f.hub, BOT, "click", click(&mac));
        tokio::pin!(call);
        let (_, reply) = until_card(&mut call, &mut f.actor).await;
        match meanwhile {
            Meanwhile::Restarted => mac.ready(&f.hub, "boot-2"),
            Meanwhile::Reconnected => mac.reconnect(&f.hub),
            Meanwhile::Stopped => mac.badge_stop(&f.hub, &turn),
        }
        // The call may have given up on its card already: the answer is late either way.
        let _ = reply.send(Approval::Always);
        finish(&mut call).await.expect_err("nothing runs on an answer for a Mac that changed or was stopped");
        mac.assert_no_step("an answer for a Mac that changed or was stopped").await;
        if auto_approve(&f.hub, &mac) {
            kept.push(meanwhile);
        }
    }
    assert!(kept.is_empty(), "Always allow was kept for the Mac though the answer allowed nothing: {kept:?}");
}
