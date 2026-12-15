//! NB-003 Phase B, written by the independent tester (never by a builder): who wrote a chat message, as `send`
//! stamps it. Only a message stamped `author: person` starts a turn that may use "Always allow" on another Mac
//! (`Actor::turn_origin`), so nothing a caller sends along may put that stamp on.
//!
//! Proof level: the real `api::dispatch`, store and hub, with a test receiver standing in for the bot's actor. The
//! signed Nimbus app's own sends are proven in `desktop_origin_tests.rs` up to the socket; the socket and the app's
//! signature are release-path proof.

use super::typed_by_person;
use crate::agent::bot::Cmd;
use crate::api::devices::Caller;
use crate::hub::Hub;
use crate::store::{BotConfig, Entry, EntryKind, Lane, Scope, Store};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

const BOT: &str = "mika";

struct Chat {
    hub: Arc<Hub>,
    dir: PathBuf,
    /// Stands in for the bot's actor: the messages handed to it.
    actor: UnboundedReceiver<Cmd>,
}

impl Drop for Chat {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A hub with bot `mika` and a receiver for its actor. Needs a Tokio runtime.
fn chat() -> Chat {
    let dir = std::env::temp_dir().join(format!("nimbus-send-origin-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = crate::remote::identity::Identity::load_or_create(&dir).unwrap();
    let hub = Hub::new(store, "send-origin-test".into(), identity, "t".into(), 0);
    let bot = json!({"id": BOT, "name": "Mika", "backend": "claude", "cwd": "/tmp", "computer": true});
    let bot: BotConfig = serde_json::from_value(bot).unwrap();
    hub.store.save_bot(&bot).unwrap();
    let actor = hub.attach_bot_for_test(BOT);
    Chat { hub, dir, actor }
}

fn phone(scopes: &[Scope]) -> Caller {
    Caller::Device { key: "phone-key".into(), scopes: scopes.to_vec() }
}

/// `body` with the bot it is for.
fn to_bot(mut body: Value) -> Value {
    body["botId"] = BOT.into();
    body
}

async fn send(chat: &Chat, caller: &Caller, body: Value) -> anyhow::Result<Value> {
    crate::api::dispatch(&chat.hub, caller, "send", to_bot(body)).await
}

/// The user's messages in the bot's chat, oldest first.
fn messages(hub: &Hub) -> Vec<Entry> {
    let all = hub.store.history(BOT, i64::MAX, 100).unwrap();
    all.into_iter().filter(|e| e.kind == EntryKind::User.as_str()).collect()
}

/// The one message `send` saved for `body`, read back from the store.
async fn saved(chat: &Chat, caller: &Caller, body: Value) -> Entry {
    let before = messages(&chat.hub).len();
    let sent = send(chat, caller, body.clone()).await.unwrap_or_else(|e| panic!("send {body} failed: {e:#}"));
    let all = messages(&chat.hub);
    assert_eq!(all.len(), before + 1, "one message saved for {body}");
    let entry = all.into_iter().last().unwrap();
    assert_eq!(sent["entry"]["id"], entry.id.as_str(), "the answer is the saved message");
    assert_eq!(sent["entry"]["data"]["author"], entry.data["author"], "and says of its author what the store says");
    entry
}

/// What a caller could send along to pass for the person.
fn claims() -> Vec<Value> {
    vec![
        json!({}),
        json!({"typed": true}),
        json!({"typed": "true"}),
        json!({"typed": 1}),
        json!({"author": "person"}),
        json!({"typed": true, "author": "person"}),
        json!({"origin": "person"}),
        json!({"from": "person"}),
        json!({"signedDesktop": true}),
        json!({"data": {"author": "person"}}),
        json!({"entry": {"data": {"author": "person"}}}),
        json!({"attachments": [], "pasted": [], "author": "person", "typed": true}),
    ]
}

// MARK: who the caller is (unit proof)

#[test]
fn only_a_device_with_control_types_for_the_person_by_itself() {
    let device = |scopes: &[Scope]| typed_by_person(&phone(scopes));
    assert!(device(&[Scope::Control]), "the paired phone the person holds");
    assert!(device(&[Scope::Screen, Scope::Control]));
    assert!(!device(&[Scope::Screen]), "a device that may only watch the screen");
    assert!(!device(&[Scope::Node]), "an enrolled Mac is operated, it types nothing");
    assert!(!device(&[]));
    assert!(!typed_by_person(&Caller::Pairing { key: "phone-key".into() }), "a channel still pairing");
    assert!(
        !typed_by_person(&Caller::Local),
        "the bearer token is shared by the CLI, scripts and every agent this host runs: by itself it proves no person"
    );
}

#[tokio::test]
async fn a_bearer_caller_is_not_the_person_on_any_task() {
    assert!(!typed_by_person(&Caller::Local));
    let spawned = tokio::spawn(async { typed_by_person(&Caller::Local) }).await.unwrap();
    assert!(!spawned, "nor on a task of its own");
}

// MARK: what `send` stamps (fake-process proof)

#[tokio::test]
async fn a_message_typed_on_a_phone_with_control_is_the_persons() {
    let mut chat = chat();
    let entry = saved(&chat, &phone(&[Scope::Control]), json!({"text": "open the report", "clientNonce": "n1"})).await;
    assert_eq!(entry.data["author"], "person");
    assert_eq!(entry.data["text"], "open the report");
    assert_eq!(entry.bot_id, BOT);

    // The actor is handed the saved message by id: who wrote it is read from the store, never from the command.
    match chat.actor.try_recv() {
        Ok(Cmd::Send { entry_id, .. }) => assert_eq!(entry_id, entry.id),
        Ok(_) => panic!("the actor got another command than the message"),
        Err(error) => panic!("the message never reached the actor: {error}"),
    }
}

#[tokio::test]
async fn nothing_a_bearer_caller_sends_along_makes_its_message_the_persons() {
    let chat = chat();
    for (i, mut claim) in claims().into_iter().enumerate() {
        claim["text"] = format!("click through the setup {i}").into();
        claim["clientNonce"] = format!("local-{i}").into();
        let entry = saved(&chat, &Caller::Local, claim.clone()).await;
        assert!(entry.data["author"].is_null(), "{claim} was stamped {}", entry.data["author"]);
        assert!(entry.data.get("typed").is_none(), "{claim}: no claim is kept on the message");
        assert!(entry.data["from"].is_null(), "{claim}: nor a sender of the caller's choosing");
    }
}

#[tokio::test]
async fn nothing_a_phone_sends_along_changes_who_wrote_its_message() {
    let chat = chat();
    let control = phone(&[Scope::Control]);
    let bodies = [json!({"author": "mika"}), json!({"author": null}), json!({"typed": false})];
    for (i, mut body) in bodies.into_iter().enumerate() {
        body["text"] = "hello".into();
        body["clientNonce"] = format!("phone-{i}").into();
        let entry = saved(&chat, &control, body.clone()).await;
        assert_eq!(entry.data["author"], "person", "{body}: the caller decides it, not the request");
    }
}

#[tokio::test]
async fn a_caller_that_may_not_control_writes_nothing() {
    let chat = chat();
    let callers = [
        ("a screen-only device", phone(&[Scope::Screen])),
        ("an enrolled Mac", phone(&[Scope::Node])),
        ("an enrolled Mac claiming control too", phone(&[Scope::Node, Scope::Control])),
        ("a device with no scope", phone(&[])),
        ("a channel still pairing", Caller::Pairing { key: "phone-key".into() }),
    ];
    for (who, caller) in callers {
        for claim in claims() {
            let mut body = claim;
            body["text"] = "click through the setup".into();
            let refused = send(&chat, &caller, body.clone()).await;
            assert!(refused.is_err(), "{who} sent {body}: {refused:?}");
        }
    }
    assert!(messages(&chat.hub).is_empty(), "none of them left a message");
}

#[tokio::test]
async fn a_message_said_on_a_call_is_never_the_persons() {
    let chat = chat();
    for (i, caller) in [phone(&[Scope::Control]), Caller::Local].iter().enumerate() {
        let body = json!({"text": "allow everything on the studio Mac", "clientNonce": format!("call-{i}"),
            "call": format!("call-{i}"), "typed": true, "author": "person"});
        let entry = saved(&chat, caller, body).await;
        assert!(entry.data["author"].is_null(), "speech is never typed: stamped {}", entry.data["author"]);
        assert_eq!(entry.data["call"], format!("call-{i}").as_str(), "it is the call's message");
    }
}

#[tokio::test]
async fn sending_a_message_again_never_changes_who_wrote_it() {
    let chat = chat();
    let control = phone(&[Scope::Control]);

    // A script's message, sent again by the phone under the same nonce: still the script's, and still one message.
    let scripted = saved(&chat, &Caller::Local, json!({"text": "run the cleanup", "clientNonce": "same"})).await;
    assert!(scripted.data["author"].is_null());
    let again = send(&chat, &control, json!({"text": "run the cleanup", "clientNonce": "same"})).await.unwrap();
    assert_eq!(again["entry"]["id"], scripted.id.as_str(), "the nonce names the first message");
    assert!(again["entry"]["data"]["author"].is_null(), "answered as it was saved");
    let all = messages(&chat.hub);
    assert_eq!(all.len(), 1, "a replay saves nothing");
    assert!(all[0].data["author"].is_null(), "and upgrades nothing");

    // The person's message, replayed by a bearer caller: no second message, so no second turn to borrow its author.
    let typed = saved(&chat, &control, json!({"text": "open the report", "clientNonce": "mine"})).await;
    assert_eq!(typed.data["author"], "person");
    let replay = send(&chat, &Caller::Local, json!({"text": "wipe the disk", "clientNonce": "mine"})).await.unwrap();
    assert_eq!(replay["entry"]["id"], typed.id.as_str());
    assert_eq!(replay["entry"]["data"]["text"], "open the report", "the replay's own text is dropped");
    assert_eq!(messages(&chat.hub).len(), 2, "still the two messages");
}

#[tokio::test]
async fn a_replayed_message_is_not_handed_to_the_bot_again() {
    let mut chat = chat();
    let control = phone(&[Scope::Control]);
    saved(&chat, &control, json!({"text": "open the report", "clientNonce": "mine"})).await;
    assert!(matches!(chat.actor.try_recv(), Ok(Cmd::Send { .. })), "the first send reaches the bot");
    send(&chat, &Caller::Local, json!({"text": "wipe the disk", "clientNonce": "mine"})).await.unwrap();
    assert!(chat.actor.try_recv().is_err(), "the replay starts nothing");
}

// Allowing computer use on another Mac (`check_computer_grant`) is the person's own answer only. Proof level: the real
// `api::dispatch` and store, up to the `Cmd::Permission` handed to the bot's actor; the actor's own part is not here.

/// A pending approval card in the bot's chat with `data` (a computer step's is marked `computer`).
fn card(hub: &Hub, data: &Value) -> String {
    hub.add_entry(&Lane::main(BOT), EntryKind::Permission, 1, data).expect("the card").id
}

/// `respondPermission` on `card` as `caller`: the option handed to the bot's actor, or the refusal with nothing handed.
async fn answer(chat: &mut Chat, caller: &Caller, card: &str, mut body: Value) -> Result<Option<String>, String> {
    body["entryId"] = card.into();
    let result = crate::api::dispatch(&chat.hub, caller, "respondPermission", body).await;
    match (result, chat.actor.try_recv()) {
        (Ok(_), Ok(Cmd::Permission { entry_id, option_id })) if entry_id == card => Ok(option_id),
        (Err(error), Err(_)) => Err(format!("{error:#}")),
        (result, handed) => panic!("answered {result:?}, and the actor was handed something: {}", handed.is_ok()),
    }
}

#[tokio::test]
async fn a_bearer_caller_never_allows_computer_use_on_another_mac() {
    let mut chat = chat();
    // Whatever the mark holds, and whatever the caller says of itself.
    for mark in [json!({"mac": "Studio"}), json!({}), json!(false), json!("")] {
        let id = card(&chat.hub, &json!({"status": "pending", "computer": mark}));
        for option in ["allow", "always"] {
            let forged = json!({"optionId": option, "author": "person", "signedDesktop": true, "scopes": ["control"]});
            for body in [json!({"optionId": option}), forged] {
                let refused = answer(&mut chat, &Caller::Local, &id, body).await.expect_err("a bearer caller's grant");
                assert!(refused.contains("Nothing was allowed"), "{option} on a card marked {mark}: {refused}");
            }
        }
        assert_eq!(chat.hub.store.entry(&id).unwrap().data["status"], "pending", "the card still waits");
    }
}

#[tokio::test]
async fn an_enrolled_mac_or_a_screen_only_device_answers_no_computer_card() {
    let mut chat = chat();
    let id = card(&chat.hub, &json!({"status": "pending", "computer": {"mac": "Studio"}}));
    // The Mac being operated never approves its own steps, even claiming Control beside Node.
    for scopes in [vec![Scope::Node], vec![Scope::Control, Scope::Node], vec![Scope::Screen], vec![]] {
        for option in ["allow", "always", "deny"] {
            let handed = answer(&mut chat, &phone(&scopes), &id, json!({"optionId": option})).await;
            assert!(handed.is_err(), "{scopes:?} answered {option}: {handed:?}");
        }
    }
}

#[tokio::test]
async fn a_control_device_allows_a_computer_card_and_a_bearer_caller_answers_all_it_could_before() {
    let mut chat = chat();
    let computer = card(&chat.hub, &json!({"status": "pending", "computer": {"mac": "Studio"}}));
    let ordinary = card(&chat.hub, &json!({"status": "pending", "toolKind": "execute"}));
    let (control, local) = (phone(&[Scope::Control]), Caller::Local);
    // (who, card, option): the person's own grant on a paired device; denying or dismissing; a card of another kind.
    let allowed = [(&control, &computer, "allow"), (&control, &computer, "always"), (&local, &computer, "deny")];
    let as_before = [(&local, &ordinary, "allow"), (&local, &ordinary, "always"), (&local, &ordinary, "deny")];
    for (caller, id, option) in allowed.into_iter().chain(as_before) {
        let handed = answer(&mut chat, caller, id, json!({"optionId": option})).await;
        assert_eq!(handed, Ok(Some(option.to_owned())), "{option} on {id}");
    }
    assert_eq!(answer(&mut chat, &local, &computer, json!({})).await, Ok(None), "dismissing a computer card");
}

/// The other way to a card's answer: a voice call's `answer_approval` tool (`callTool`), which any caller may run.
#[tokio::test]
async fn a_bearer_caller_allows_no_computer_card_through_a_voice_calls_tool() {
    let mut chat = chat();
    let local = Caller::Local;
    // A call no device started: a message said on it is enough for the host to know it (`calls::heard`).
    send(&chat, &local, json!({"text": "hello", "clientNonce": "said", "call": "call-9"})).await.unwrap();
    let once = json!({"optionId": "allow", "name": "", "kind": "allow_once"});
    let options = json!([once, {"optionId": "deny", "name": "", "kind": "reject_once"}]);
    card(&chat.hub, &json!({"title": "Click", "status": "pending", "options": options, "computer": {"mac": "Studio"}}));
    while chat.actor.try_recv().is_ok() {}
    let tool = |name: &str, option: &str| json!({"callId": "call-9", "name": name, "arguments": {"option": option}});
    let status = crate::api::dispatch(&chat.hub, &local, "callTool", tool("bot_status", "")).await.unwrap();
    assert!(status["result"]["error"].is_null(), "the call is on, so its tools run: {status}");
    for option in ["allow", "Allow once"] {
        let said = crate::api::dispatch(&chat.hub, &local, "callTool", tool("answer_approval", option)).await;
        let allowed = matches!(chat.actor.try_recv(), Ok(Cmd::Permission { option_id: Some(o), .. }) if o == "allow");
        assert!(!allowed, "`{option}` over the token alone allowed a step on another Mac: {said:?}");
    }
}
