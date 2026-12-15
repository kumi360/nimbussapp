//! NB-003 pass/fail #21 and Decided 14 to 16 (macOS): one computer lock for a local session's turn and for a server's
//! turn on this Mac (`node:<server>:<turn>`), what keeps and what ends a hold, and what a Stop leaves behind.
//!
//! Proof level: unit tests on a `Screen` of this process. The helper is a channel that records what the host sends and
//! never answers, so nothing here shows what the real helper, badge or driver do: that is the release path's proof.
use super::*;
use crate::screen::agent_desktop::step;
use crate::screen::helper::Link;
use crate::screen::stops::Stop;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::AtomicI64;
use tokio::sync::{broadcast, mpsc};

const NODE: &str = "node:server-1:turn-1";
const OTHER: &str = "node:server-2:turn-7";
const REF: &str = "@s1zqvtjk9yzbsv:e4";
const USER_STOP: &str = "The user stopped computer use on this Mac.";
const CANCELLED: &str = "This turn was stopped.";
const TAKEOVER: &str =
    "The user has taken over the screen from their phone. Wait until they hand it back, or ask them what to do.";

fn screen() -> Arc<Screen> {
    let (events, _) = broadcast::channel(8);
    Arc::new(Screen::new(Some(true), events))
}

/// A local session's turn as the lock holds it between two of its calls.
fn local(session: &str) -> Holder {
    Holder {
        session: session.into(),
        bot: "mika".into(),
        name: format!("Mika in {session}"),
        at: Instant::now(),
        calls: 0,
        released: false,
    }
}

/// Connects a helper link that records what the host sends and never answers.
fn silent_link(screen: &Screen, id: u64) -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    *screen.link.locked() = Some(Arc::new(Link { id, tx, pending: Mutex::default(), next_id: AtomicI64::new(1) }));
    rx
}

/// Every line the host sent the helper since the last look.
fn sent(lines: &mut mpsc::UnboundedReceiver<String>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(line) = lines.try_recv() {
        out.push(serde_json::from_str(&line).expect("a JSON line"));
    }
    out
}

fn with_method<'a>(lines: &'a [Value], method: &str) -> Vec<&'a Value> {
    lines.iter().filter(|line| line["method"] == method).collect()
}

fn refusal(taken: Result<Call<'_>>) -> String {
    match taken {
        Ok(_) => panic!("the computer was taken"),
        Err(error) => error.to_string(),
    }
}

fn held_by(screen: &Screen) -> Option<String> {
    screen.control.locked().agent.as_ref().map(|h| h.session.clone())
}

fn badge_of(screen: &Screen) -> Option<String> {
    screen.control.locked().badge.as_ref().map(|(holder, _)| holder.clone())
}

/// The holder's badge as its last step left it showing.
fn show_badge(screen: &Screen, holder: &str) {
    screen.control.locked().badge = Some((holder.to_owned(), Instant::now()));
}

/// `holder` read a window on helper link 1 and got [`REF`].
fn read_window(screen: &Screen, holder: &str) {
    let generation = screen.generation(1);
    let refs = HashMap::from([(REF.to_owned(), None)]);
    screen.refs.locked().remember(holder, &generation, "driver-1", "window:TextEdit:w-1".into(), refs);
}

fn can_press(screen: &Screen, holder: &str) -> bool {
    screen.refs.locked().check(holder, &screen.generation(1), REF).is_ok()
}

/// Moves the holder's last call `by` further into the past.
fn idle_for(screen: &Screen, by: Duration) {
    screen.control.locked().agent.as_mut().expect("held").at -= by;
}

fn user_stop(holder: &str) -> Value {
    json!({"holder": holder, "reason": "user"})
}

#[test]
fn a_servers_turn_never_waits_for_a_local_session_and_is_told_who_uses_this_mac() {
    let s = screen();
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    let asked = Instant::now();
    for read_only in [false, true] {
        let error = refusal(s.take_node(NODE, "Nimbus", read_only, |_| true));
        assert_eq!(error, "This Mac is in use by Mika in chat.", "read only: {read_only}");
    }
    assert!(asked.elapsed() < RECHECK, "a server's turn is refused at once, it never waits its turn");
    assert_eq!(held_by(&s).as_deref(), Some("chat"), "the local session is undisturbed");
    assert_eq!(s.state()["agentBot"], "mika");
}

#[test]
fn a_local_session_and_another_server_meet_a_servers_turn_by_its_name() {
    let s = screen();
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    assert_eq!(s.state()["agentBot"], NODE);
    for read_only in [false, true] {
        assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", read_only, |_| true)), "This Mac is in use by Nimbus.");
        assert_eq!(s.claim(local("chat"), read_only, |_| true).unwrap(), Claim::Busy("Nimbus".into()));
    }
    // Between two steps of the same turn it stays that turn's.
    drop(call);
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| true)), "This Mac is in use by Nimbus.");
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Busy("Nimbus".into()));
    // Its own next step takes nothing anew.
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    // Given back, it is the next one's at once.
    s.release(NODE);
    assert_eq!(held_by(&s), None);
    assert!(s.state()["agentBot"].is_null());
    drop(s.take_node(OTHER, "Nimbus Two", false, |_| true).unwrap());
    assert_eq!(held_by(&s).as_deref(), Some(OTHER));
}

#[test]
fn a_sixteen_second_gap_between_steps_keeps_the_hold_and_thirty_idle_seconds_is_the_badges_life() {
    // The plan's numbers, written out so a changed constant fails here.
    assert_eq!(BADGE_IDLE, Duration::from_secs(30));
    let (hold, idle) = (AGENT_HOLD, BADGE_IDLE);
    assert!(hold > Duration::from_secs(16), "a 16 s gap must never lapse a hold");
    assert!(hold <= idle, "a hold never outlives its badge");

    let s = screen();
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    idle_for(&s, Duration::from_secs(16));
    // Whatever is known of its turn: still running, or not known to run.
    for live in [true, false] {
        assert_eq!(s.drop_if_dead(NODE, live), Hold::Held, "live: {live}");
        assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| live)), "This Mac is in use by Nimbus.");
    }
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    // Its next step starts the gap again.
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    idle_for(&s, Duration::from_secs(16));
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Held);
}

#[test]
fn a_running_turn_keeps_this_mac_however_long_it_is_quiet() {
    let s = screen();
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    idle_for(&s, AGENT_HOLD * 3);
    assert_eq!(s.drop_if_dead(NODE, true), Hold::Held);
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| true)), "This Mac is in use by Nimbus.");
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Busy("Nimbus".into()));
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
}

#[test]
fn a_turn_that_is_gone_frees_this_mac_once_idle_but_never_while_its_step_runs() {
    let s = screen();
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    idle_for(&s, AGENT_HOLD * 3);
    // A step that still runs is the hold, even of a turn nobody knows to be alive.
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Held);
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| false)), "This Mac is in use by Nimbus.");
    // The idle time runs from the end of its last step.
    drop(call);
    idle_for(&s, AGENT_HOLD.checked_sub(Duration::from_secs(1)).expect("the hold outlasts a second"));
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Held);
    idle_for(&s, Duration::from_secs(2));
    assert_eq!(s.drop_if_dead(OTHER, false), Hold::Gone, "another holder's watch drops nothing");
    assert_eq!(s.drop_if_dead(NODE, true), Hold::Held, "a turn that runs is never dropped");
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Dropped);
    assert_eq!(held_by(&s), None);
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Gone);
}

#[test]
fn a_lapsed_hold_gives_way_to_the_next_turn_and_does_not_come_back() {
    let s = screen();
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    idle_for(&s, AGENT_HOLD + Duration::from_secs(1));
    let call = s.take_node(OTHER, "Nimbus Two", false, |_| false).unwrap();
    assert_eq!(held_by(&s).as_deref(), Some(OTHER));
    assert_eq!(s.state()["agentBot"], OTHER);
    // The turn that lapsed is now the one refused, and its watch finds nothing of it.
    assert_eq!(refusal(s.take_node(NODE, "Nimbus", false, |_| true)), "This Mac is in use by Nimbus Two.");
    assert_eq!(s.drop_if_dead(NODE, false), Hold::Gone);
    // Its late end of turn takes nothing from the new holder.
    s.release(NODE);
    assert_eq!(held_by(&s).as_deref(), Some(OTHER));
    drop(call);
    assert_eq!(held_by(&s).as_deref(), Some(OTHER));
}

#[test]
fn a_turn_that_ends_during_its_step_frees_this_mac_when_that_step_ends() {
    let s = screen();
    let first = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    let second = s.take_node(NODE, "Nimbus", true, |_| true).unwrap();
    s.release(NODE);
    assert_eq!(held_by(&s).as_deref(), Some(NODE), "its steps still run");
    assert!(s.control.locked().agent.as_ref().is_some_and(Holder::released), "but no new action of it may start");
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| true)), "This Mac is in use by Nimbus.");
    drop(first);
    assert_eq!(held_by(&s).as_deref(), Some(NODE), "the last of its steps frees it");
    drop(second);
    assert_eq!(held_by(&s), None);
    drop(s.take_node(OTHER, "Nimbus Two", false, |_| true).unwrap());
}

#[test]
fn the_user_who_took_over_the_screen_stops_a_servers_actions_but_not_its_looking() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    s.takeover("phone", true);
    assert!(with_method(&sent(&mut lines), "cancelComputer").is_empty(), "nothing runs: nothing to cancel");
    assert_eq!(refusal(s.take_node(NODE, "Nimbus", false, |_| true)), TAKEOVER);
    assert_eq!(held_by(&s), None, "a refused action holds nothing");
    drop(s.take_node(NODE, "Nimbus", true, |_| true).unwrap());
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    assert_eq!(refusal(s.take_node(NODE, "Nimbus", false, |_| true)), TAKEOVER, "holding it changes nothing");
    s.takeover("phone", false);
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    // Taking over while a server's turn holds this Mac cancels what the helper runs for it.
    s.takeover("phone", true);
    assert_eq!(with_method(&sent(&mut lines), "cancelComputer").len(), 1);
    assert_eq!(s.state()["userControl"], true);
    assert_eq!(s.state()["agentBot"], NODE);
}

#[test]
fn the_users_stop_ends_a_servers_turn_on_this_mac_and_only_that_turn() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    show_badge(&s, NODE);
    read_window(&s, NODE);
    assert!(can_press(&s, NODE));
    let mut heard = s.user_stops();

    s.computer_stopped(&user_stop(NODE));
    assert_eq!(s.stop_of(NODE), Some(Stop::User));
    assert_eq!(heard.try_recv().ok().as_deref(), Some(NODE), "whoever runs the turn hears of it");
    assert_eq!(s.stopped_by_user(), [NODE]);
    assert_eq!(held_by(&s), None, "the computer is given back");
    assert!(s.state()["agentBot"].is_null());
    assert_eq!(badge_of(&s), None);
    assert!(!can_press(&s, NODE), "nothing it read stays usable");
    // Not even to look, and a refused take holds nothing.
    for read_only in [false, true] {
        assert_eq!(refusal(s.take_node(NODE, "Nimbus", read_only, |_| true)), USER_STOP, "read only: {read_only}");
    }
    assert_eq!(held_by(&s), None);
    // The same Stop again is one Stop.
    s.computer_stopped(&user_stop(NODE));
    assert!(heard.try_recv().is_err());
    assert_eq!(s.stopped_by_user(), [NODE]);
    // Another turn, another server and a local session use this Mac as before.
    assert_eq!(s.stop_of(OTHER), None);
    drop(s.take_node(OTHER, "Nimbus Two", false, |_| true).unwrap());
    s.release(OTHER);
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    s.release("chat");
    drop(s.take_node("node:server-1:turn-2", "Nimbus", false, |_| true).unwrap());
    // Nothing of the stopped turn was sent to the helper after its Stop.
    let lines = sent(&mut lines);
    assert!(with_method(&lines, "computer").is_empty() && with_method(&lines, "deviceBegin").is_empty(), "{lines:?}");
    // Its turn is over: the Stop is forgotten, once.
    assert_eq!(s.forget_stop(NODE), Some(Stop::User));
    assert_eq!(s.forget_stop(NODE), None);
    assert_eq!(s.stop_of(NODE), None);
    assert_eq!(s.stopped_by_user(), [] as [String; 0]);
}

#[tokio::test]
async fn the_users_stop_during_a_step_refuses_every_later_step_before_the_helper_hears_of_it() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    show_badge(&s, NODE);
    read_window(&s, NODE);
    s.computer_stopped(&user_stop(NODE));
    assert_eq!(held_by(&s).as_deref(), Some(NODE), "the step it interrupted still runs");
    assert!(s.control.locked().agent.as_ref().is_some_and(Holder::released));
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| true)), "This Mac is in use by Nimbus.");
    let steps = [
        ("open_app", json!({"app": "TextEdit"})),
        ("get_window_state", json!({"app": "TextEdit", "window_id": "w-1"})),
        ("get_window_state", json!({"app": "TextEdit", "surface": "menubar"})),
        ("click", json!({"ref_id": REF})),
    ];
    for (tool, args) in steps {
        let error = step(&s, NODE, tool, args, None).await.expect_err(tool).to_string();
        assert_eq!(error, USER_STOP, "{tool}");
    }
    assert!(sent(&mut lines).is_empty(), "a stopped turn reaches the helper no more");
    drop(call);
    assert_eq!(held_by(&s), None, "the interrupted step ended: the computer is free");
    assert!(step(&s, NODE, "open_app", json!({"app": "TextEdit"}), None).await.is_err());
    assert_eq!(sent(&mut lines), [] as [Value; 0]);
    drop(s.take_node(OTHER, "Nimbus Two", false, |_| true).unwrap());
}

#[tokio::test]
async fn a_servers_cancel_stops_what_the_helper_runs_and_the_rest_of_the_turn() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    show_badge(&s, NODE);
    read_window(&s, NODE);
    let mut heard = s.user_stops();

    assert!(s.stop(NODE, Stop::Cancel), "its first stop");
    let lines_sent = sent(&mut lines);
    let ends = with_method(&lines_sent, "deviceEnd");
    assert!(!ends.is_empty(), "the helper is told to stop it at once, while its step still runs: {lines_sent:?}");
    for end in &ends {
        assert_eq!(end["params"]["holder"], NODE);
        assert_ne!(end["params"]["forget"], true, "a cancel never erases the helper's record of the user's Stop");
    }
    assert_eq!(s.stop_of(NODE), Some(Stop::Cancel));
    assert!(heard.try_recv().is_err(), "a cancel isn't the user's Stop");
    assert_eq!(s.stopped_by_user(), [] as [String; 0]);
    assert_eq!(badge_of(&s), None);
    assert!(!can_press(&s, NODE));
    assert_eq!(held_by(&s).as_deref(), Some(NODE), "until the step it interrupted ends");
    for read_only in [false, true] {
        assert_eq!(refusal(s.take_node(NODE, "Nimbus", read_only, |_| true)), CANCELLED, "read only: {read_only}");
    }
    let error = step(&s, NODE, "open_app", json!({"app": "TextEdit"}), None).await.expect_err("stopped").to_string();
    assert_eq!(error, CANCELLED);
    assert!(!s.stop(NODE, Stop::Cancel), "stopped already");
    drop(call);
    assert_eq!(held_by(&s), None);
    let later = sent(&mut lines);
    assert!(with_method(&later, "computer").is_empty() && with_method(&later, "deviceBegin").is_empty(), "{later:?}");
    drop(s.take_node(OTHER, "Nimbus Two", false, |_| true).unwrap());
}

#[test]
fn a_stop_of_a_turn_that_does_not_hold_this_mac_leaves_its_holder_alone() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    show_badge(&s, NODE);
    read_window(&s, NODE);
    s.computer_stopped(&user_stop(OTHER));
    assert_eq!(s.stop_of(OTHER), Some(Stop::User));
    assert_eq!(s.stop_of(NODE), None);
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    assert!(!s.control.locked().agent.as_ref().is_some_and(Holder::released));
    assert_eq!(badge_of(&s).as_deref(), Some(NODE));
    assert!(can_press(&s, NODE));
    assert!(with_method(&sent(&mut lines), "deviceEnd").is_empty(), "the holder's badge and driver stay");
    drop(call);
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    s.release(NODE);
    assert_eq!(refusal(s.take_node(OTHER, "Nimbus Two", false, |_| true)), USER_STOP);
}

#[test]
fn a_badge_that_stopped_showing_and_a_stop_nobody_can_read_stop_no_turn() {
    let s = screen();
    let _lines = silent_link(&s, 1);
    let call = s.take_node(NODE, "Nimbus", false, |_| true).unwrap();
    let mut heard = s.user_stops();
    let unreadable = [
        json!({"reason": "user"}),
        json!({"holder": "", "reason": "user"}),
        json!({"holder": 7, "reason": "user"}),
        json!({"holder": [NODE], "reason": "user"}),
        json!({"holder": "n".repeat(301), "reason": "user"}),
        json!({"holder": NODE}),
        json!({"holder": NODE, "reason": "User"}),
        json!({"holder": NODE, "reason": "stop"}),
        json!({"holder": NODE, "reason": true}),
        json!(null),
        json!([NODE, "user"]),
    ];
    for params in &unreadable {
        show_badge(&s, NODE);
        s.computer_stopped(params);
        assert_eq!(s.stop_of(NODE), None, "{params}");
        assert_eq!(badge_of(&s).as_deref(), Some(NODE), "{params}");
        assert!(!s.control.locked().agent.as_ref().is_some_and(Holder::released), "{params}");
    }
    assert_eq!(s.stopped_by_user(), [] as [String; 0]);
    // Hidden: only its badge is gone, so its next step shows it (and plays the warning) again.
    s.computer_stopped(&json!({"holder": OTHER, "reason": "hidden"}));
    assert_eq!(badge_of(&s).as_deref(), Some(NODE), "another holder's badge isn't this one's");
    s.computer_stopped(&json!({"holder": NODE, "reason": "hidden"}));
    assert_eq!(badge_of(&s), None);
    assert_eq!(s.stop_of(NODE), None);
    assert!(heard.try_recv().is_err());
    assert_eq!(held_by(&s).as_deref(), Some(NODE));
    drop(call);
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
}

#[test]
fn a_badge_and_its_refs_end_with_their_holder_and_the_helper_hides_it_once() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    show_badge(&s, NODE);
    read_window(&s, NODE);
    s.end_badge(OTHER);
    s.release(OTHER);
    assert_eq!(badge_of(&s).as_deref(), Some(NODE));
    assert!(can_press(&s, NODE));
    assert!(sent(&mut lines).is_empty(), "another holder's end hides nothing");

    s.release(NODE);
    assert_eq!(held_by(&s), None);
    assert_eq!(badge_of(&s), None);
    assert!(!can_press(&s, NODE), "refs end with the hold");
    let lines_sent = sent(&mut lines);
    let ends = with_method(&lines_sent, "deviceEnd");
    assert_eq!(ends.len(), 1, "{lines_sent:?}");
    assert_eq!(ends[0]["params"]["holder"], NODE);
    s.release(NODE);
    s.end_badge(NODE);
    assert!(sent(&mut lines).is_empty(), "hidden once");
}

#[test]
fn a_hold_that_ends_without_a_helper_still_voids_its_refs() {
    let s = screen();
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
    show_badge(&s, NODE);
    read_window(&s, NODE);
    s.release(NODE);
    assert_eq!((held_by(&s), badge_of(&s), can_press(&s, NODE)), (None, None, false));
}

#[tokio::test]
async fn a_local_turn_that_ends_gives_back_the_computer_its_badge_and_its_refs() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    show_badge(&s, "chat");
    read_window(&s, "chat");
    s.end_turn("thread");
    assert_eq!((held_by(&s).as_deref(), badge_of(&s).as_deref()), (Some("chat"), Some("chat")), "another's turn");
    assert!(can_press(&s, "chat"));
    assert_eq!(sent(&mut lines), [] as [Value; 0]);

    s.end_turn("chat");
    assert_eq!((held_by(&s), badge_of(&s), can_press(&s, "chat")), (None, None, false));
    let lines_sent = sent(&mut lines);
    let ends = with_method(&lines_sent, "deviceEnd");
    assert_eq!(ends.len(), 1, "{lines_sent:?}");
    assert_eq!(ends[0]["params"]["holder"], "chat");
    s.end_turn("chat");
    assert_eq!(sent(&mut lines), [] as [Value; 0]);
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
}

#[tokio::test]
async fn a_local_turn_stopped_during_its_action_stops_the_helper_at_once_and_starts_no_other() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    assert_eq!(s.claim(Holder { calls: 1, ..local("chat") }, false, |_| true).unwrap(), Claim::Fresh);
    show_badge(&s, "chat");
    read_window(&s, "chat");
    s.end_turn("chat");
    let lines_sent = sent(&mut lines);
    let ends = with_method(&lines_sent, "deviceEnd");
    assert!(!ends.is_empty(), "the running action is stopped on the helper before it ends: {lines_sent:?}");
    assert!(ends.iter().all(|end| end["params"]["holder"] == "chat"), "{lines_sent:?}");
    assert_eq!(held_by(&s).as_deref(), Some("chat"), "its action still runs");
    assert!(s.control.locked().agent.as_ref().is_some_and(Holder::released));
    assert_eq!(refusal(s.take_node(NODE, "Nimbus", false, |_| true)), "This Mac is in use by Mika in chat.");
    // No new action of the ended turn starts: the helper hears no `computer`.
    assert!(step(&s, "mika", "open_app", json!({"app": "TextEdit"}), None).await.is_err());
    assert_eq!(with_method(&sent(&mut lines), "computer"), [] as [&Value; 0]);
    s.call_ended("chat");
    assert_eq!((held_by(&s), badge_of(&s), can_press(&s, "chat")), (None, None, false));
    drop(s.take_node(NODE, "Nimbus", false, |_| true).unwrap());
}

#[tokio::test]
async fn the_users_stop_of_a_local_turn_lasts_until_that_turn_ends() {
    let s = screen();
    let mut lines = silent_link(&s, 1);
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    show_badge(&s, "chat");
    read_window(&s, "chat");
    s.computer_stopped(&user_stop("chat"));
    assert_eq!((held_by(&s), badge_of(&s), can_press(&s, "chat")), (None, None, false));
    for read_only in [false, true] {
        let error = s.claim(local("chat"), read_only, |_| true).expect_err("stopped").to_string();
        assert_eq!(error, USER_STOP, "read only: {read_only}");
    }
    // A thread of the same bot is another turn.
    assert_eq!(s.claim(local("thread"), false, |_| true).unwrap(), Claim::Fresh);
    s.release("thread");
    let _ = sent(&mut lines);
    // Its turn ends: the helper is told to forget the Stop, and its next turn uses the computer again.
    s.end_turn("chat");
    assert_eq!(s.stop_of("chat"), None);
    let lines_sent = sent(&mut lines);
    let forgotten = with_method(&lines_sent, "deviceEnd");
    assert!(
        forgotten.iter().any(|end| end["params"] == json!({"holder": "chat", "forget": true})),
        "the helper keeps the user's Stop until told the turn is over: {lines_sent:?}"
    );
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
}

#[tokio::test]
async fn a_turn_ended_through_the_hub_leaves_no_badge_no_refs_and_no_stop() {
    let dir = std::env::temp_dir().join(format!("nimbus-lock-node-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = crate::remote::identity::Identity::load_or_create(&dir).unwrap();
    let hub = Hub::new(store, "lock-node-test".into(), identity, "t".into(), 0);
    let s = &hub.screen;
    let mut lines = silent_link(s, 1);

    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    show_badge(s, "chat");
    read_window(s, "chat");
    hub.end_turn("chat");
    assert_eq!((held_by(s), badge_of(s), can_press(s, "chat")), (None, None, false));
    assert_eq!(with_method(&sent(&mut lines), "deviceEnd").len(), 1);

    // The user's Stop of a turn is over with that turn.
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    s.computer_stopped(&user_stop("chat"));
    assert_eq!(s.claim(local("chat"), true, |_| true).expect_err("stopped").to_string(), USER_STOP);
    hub.end_turn("chat");
    assert_eq!(s.stop_of("chat"), None);
    assert_eq!(s.claim(local("chat"), false, |_| true).unwrap(), Claim::Fresh);
    std::fs::remove_dir_all(&dir).unwrap();
}
