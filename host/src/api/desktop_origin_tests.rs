//! NB-003 Phase B, written by the independent tester (never by a builder): the person's own chat on this computer.
//! A `Caller::Local` send is the person's only while it runs inside the scope `serve` opens for a verified Nimbus
//! app peer; the mark reaches no other task and no other request.
//!
//! Proof level: the real mark, `api::dispatch`, store and hub, with the scope opened by the test in place of
//! `serve`. That `serve` opens it only for the signed app (`mac_peer::verify_app` on `desktop.sock`), and that the
//! app sends there, is release-path proof this file does not give.

use super::{SIGNED_DESKTOP, signed_desktop};
use crate::agent::bot::Cmd;
use crate::api::devices::Caller;
use crate::hub::Hub;
use crate::store::{BotConfig, Device, DeviceAccount, DeviceSource, EntryKind, Lane, Scope, Store, node_target};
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
    let dir = std::env::temp_dir().join(format!("nimbus-desktop-origin-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = crate::remote::identity::Identity::load_or_create(&dir).unwrap();
    let hub = Hub::new(store, "desktop-origin-test".into(), identity, "t".into(), 0);
    let bot = json!({"id": BOT, "name": "Mika", "backend": "claude", "cwd": "/tmp", "computer": true});
    let bot: BotConfig = serde_json::from_value(bot).unwrap();
    hub.store.save_bot(&bot).unwrap();
    let actor = hub.attach_bot_for_test(BOT);
    Chat { hub, dir, actor }
}

/// A bearer caller's `send` of `text`, as `serve` and the HTTP API both make it: the author it was stamped with.
async fn author(hub: &Arc<Hub>, text: &str, more: Value) -> Value {
    let mut body = more;
    body["botId"] = BOT.into();
    body["text"] = text.into();
    body["clientNonce"] = text.into();
    let sent = crate::api::dispatch(hub, &Caller::Local, "send", body).await.unwrap();
    let id = sent["entry"]["id"].as_str().unwrap().to_owned();
    let all = hub.store.history(BOT, i64::MAX, 100).unwrap();
    let entry = all.into_iter().find(|e| e.id == id && e.kind == EntryKind::User.as_str()).expect("the saved message");
    entry.data["author"].clone()
}

#[tokio::test]
async fn the_mark_holds_inside_the_signed_apps_send_and_nowhere_else() {
    assert!(!signed_desktop(), "before it");
    assert!(SIGNED_DESKTOP.scope((), async { signed_desktop() }).await, "inside it");
    assert!(!signed_desktop(), "after it");

    let spawned = SIGNED_DESKTOP.scope((), async { tokio::spawn(async { signed_desktop() }).await.unwrap() }).await;
    assert!(!spawned, "a task started inside it is not the app's send");
    let blocking = SIGNED_DESKTOP.scope((), async { tokio::task::spawn_blocking(signed_desktop).await.unwrap() }).await;
    assert!(!blocking, "nor a blocking one");

    let (inside, beside) = tokio::join!(SIGNED_DESKTOP.scope((), async { signed_desktop() }), async {
        tokio::task::yield_now().await;
        signed_desktop()
    });
    assert!(inside && !beside, "a request running beside it on the same task is not marked");
}

#[tokio::test]
async fn the_signed_apps_send_is_the_persons_and_the_same_send_over_the_token_is_not() {
    let chat = chat();
    let hub = &chat.hub;

    assert!(author(hub, "from a script", json!({})).await.is_null(), "the bearer token alone");
    let typed = SIGNED_DESKTOP.scope((), author(hub, "typed in the app", json!({}))).await;
    assert_eq!(typed, "person", "the signed app's own send");
    assert!(author(hub, "from a script again", json!({})).await.is_null(), "the app's send left nothing behind");

    let forged = json!({"typed": true, "author": "person", "signedDesktop": true});
    assert!(author(hub, "forged", forged).await.is_null(), "no request says it for itself");
}

#[tokio::test]
async fn two_sends_at_once_keep_their_own_authors() {
    let chat = chat();
    let hub = &chat.hub;
    let (app, script) = tokio::join!(
        SIGNED_DESKTOP.scope((), author(hub, "typed in the app", json!({}))),
        author(hub, "from a script", json!({"typed": true}))
    );
    assert_eq!(app, "person");
    assert!(script.is_null(), "the script's send, made while the app's ran: stamped {script}");
}

#[tokio::test]
async fn what_the_signed_app_heard_on_a_call_is_not_typed() {
    let chat = chat();
    let said = SIGNED_DESKTOP.scope((), author(&chat.hub, "said aloud", json!({"call": "call-1"}))).await;
    assert!(said.is_null(), "speech is never the person's typing: stamped {said}");
}

// Allowing computer use on another Mac from this computer, at the same proof level: the test opens the scope `serve`
// opens. The same answers over the token alone, and a device's, are in `bots_tests.rs`.

#[tokio::test]
async fn the_signed_app_allows_a_computer_card() {
    let mut chat = chat();
    let hub = chat.hub.clone();
    let card = json!({"title": "Click in Safari", "status": "pending", "computer": {"mac": "Studio"}});
    let id = hub.add_entry(&Lane::main(BOT), EntryKind::Permission, 1, &card).expect("the card").id;
    let local = Caller::Local;
    for option in ["allow", "always"] {
        let body = json!({"entryId": id, "optionId": option});
        let signed = SIGNED_DESKTOP.scope((), crate::api::dispatch(&hub, &local, "respondPermission", body));
        signed.await.expect("the person's own answer in the app");
        let handed = chat.actor.try_recv();
        assert!(matches!(handed, Ok(Cmd::Permission { option_id: Some(o), .. }) if o == option), "{option} handed on");
    }
}

#[tokio::test]
async fn only_the_signed_app_turns_always_allow_on_and_a_bearer_caller_may_turn_it_off() {
    let chat = chat();
    let hub = &chat.hub;
    let key = crate::remote::crypto::b64(&[7u8; 32]);
    let mac = Device {
        key: key.clone(),
        name: "Studio".into(),
        platform: "macos".into(),
        source: DeviceSource::Local,
        grant_id: None,
        scopes: vec![Scope::Node],
        lease_until: None,
        created_at: 1,
        last_seen_at: None,
        account: DeviceAccount::SignedOut,
    };
    hub.store.put_device(&mac).unwrap();
    let set = |caller: Caller, body: Value| async move {
        crate::api::dispatch(hub, &caller, "setDeviceAutoApprove", body).await.map_err(|e| format!("{e:#}"))
    };
    let on = json!({"id": node_target(&key), "on": true});
    let forged = json!({"id": node_target(&key), "on": true, "signedDesktop": true, "author": "person"});
    for body in [on.clone(), forged] {
        let refused = set(Caller::Local, body).await.expect_err("a bearer caller turned Always allow on");
        assert!(refused.contains("Nothing changed"), "{refused}");
    }
    // A paired phone and the Mac itself never set it, inside the app's scope or not.
    for (device, scope) in [("phone-key", Scope::Control), (key.as_str(), Scope::Node)] {
        let caller = || Caller::Device { key: device.to_owned(), scopes: vec![scope] };
        assert!(set(caller(), on.clone()).await.is_err(), "{scope:?} set it");
        assert!(SIGNED_DESKTOP.scope((), set(caller(), on.clone())).await.is_err(), "{scope:?} set it in the scope");
    }
    assert!(!hub.store.device_auto_approve(&key), "nothing changed");
    SIGNED_DESKTOP.scope((), set(Caller::Local, on)).await.expect("the person's own act in the app");
    assert!(hub.store.device_auto_approve(&key), "Always allow is on for that Mac");
    set(Caller::Local, json!({"id": node_target(&key), "on": false})).await.expect("turning it off needs no proof");
    assert!(!hub.store.device_auto_approve(&key), "and off again");
}

/// Structural only: the listener is private and reads a live, signature-checked socket, so this pins its source.
#[test]
fn the_app_socket_lists_the_persons_three_acts_and_dispatches_nothing_else() {
    let source = include_str!("desktop_origin.rs");
    let list = source.split("const SIGNED_METHODS").nth(1).and_then(|rest| rest.split_once('='));
    let (list, _) = list.and_then(|(_, rest)| rest.split_once("];")).expect("the method list");
    let methods: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    assert_eq!(methods, ["send", "respondPermission", "setDeviceAutoApprove"]);
    assert_eq!(source.matches("crate::api::dispatch(").count(), 1, "one dispatch, of a listed method only");
}
