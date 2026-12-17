//! The device node's stops, against a fake screen helper held in memory (no socket, no helper process, no app):
//! what the node and the screen do, not what the real helper or its driver then does.
use super::*;
use crate::screen::helper::Link;
use std::sync::atomic::AtomicI64;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// The holder of server `s1`'s turn `A`.
const A: &str = "node:s1:A";

/// A fake screen helper: the requests the host sent it, answered by hand.
struct Helper {
    link: Arc<Link>,
    lines: mpsc::UnboundedReceiver<String>,
}

impl Helper {
    /// Connects as helper link `id`, as `run_link` does.
    fn connect(screen: &Screen, id: u64) -> Self {
        let (tx, lines) = mpsc::unbounded_channel();
        let link = Arc::new(Link { id, tx, pending: Mutex::default(), next_id: AtomicI64::new(1) });
        *screen.link.locked() = Some(link.clone());
        screen.helper_generation.send_replace(id);
        Self { link, lines }
    }

    fn parse(line: &str) -> (i64, String, Value) {
        let request: Value = serde_json::from_str(line).unwrap();
        (request["id"].as_i64().unwrap(), request["method"].as_str().unwrap().to_owned(), request["params"].clone())
    }

    /// The id of the next request, which must be `method`.
    async fn expect(&mut self, method: &str) -> i64 {
        let line = timeout(Duration::from_secs(2), self.lines.recv()).await.expect("a request in time").unwrap();
        let (id, asked, _) = Self::parse(&line);
        assert_eq!(asked, method);
        id
    }

    fn reply(&self, id: i64, result: Result<Value, String>) {
        let waiting = self.link.pending.locked().remove(&id).expect("a pending request");
        let _ = waiting.send(result);
    }

    /// Confirms every request not read yet: their methods and holders.
    fn drain(&mut self) -> Vec<(String, String)> {
        let mut asked = Vec::new();
        while let Ok(line) = self.lines.try_recv() {
            let (id, method, params) = Self::parse(&line);
            let waiting = self.link.pending.locked().remove(&id);
            if let Some(waiting) = waiting {
                let _ = waiting.send(Ok(json!({})));
            }
            asked.push((method, params["holder"].as_str().unwrap_or_default().to_owned()));
        }
        asked
    }
}

/// A node and what it pushes to the app.
fn fixture() -> (Arc<Node>, mpsc::UnboundedReceiver<String>) {
    let (events, _) = broadcast::channel(8);
    let (out, pushed) = mpsc::unbounded_channel();
    (Arc::new(Node { screen: Arc::new(Screen::new(Some(true), events)), turns: Mutex::default(), out }), pushed)
}

fn request(turn: &str, tool: &str, args: &Value) -> Value {
    json!({"type":"step","server":"s1","id":1,"turn":turn,"tool":tool,"args":args,"timeoutMs":5000})
}

fn list_apps(turn: &str) -> Value {
    request(turn, "list_apps", &json!({}))
}

fn start(node: &Arc<Node>, turn: &str) -> JoinHandle<Value> {
    let (node, request) = (node.clone(), list_apps(turn));
    tokio::spawn(async move { step(&node, &request).await })
}

/// A step of `turn` left running in the helper, after its badge: the id of its `computer` request.
async fn in_flight(node: &Arc<Node>, helper: &mut Helper, turn: &str) -> (JoinHandle<Value>, i64) {
    let running = start(node, turn);
    let badge = helper.expect("deviceBegin").await;
    helper.reply(badge, Ok(json!({})));
    (running, helper.expect("computer").await)
}

/// One whole step of `turn`; `badge` is whether it must ask for the badge (and its warning) first.
async fn finish(node: &Arc<Node>, helper: &mut Helper, turn: &str, badge: bool) -> Value {
    let running = start(node, turn);
    if badge {
        let begin = helper.expect("deviceBegin").await;
        helper.reply(begin, Ok(json!({})));
    }
    let action = helper.expect("computer").await;
    helper.reply(
        action,
        Ok(json!({"content":[{"type":"text","text":"ok"}],"isError":false,"structuredContent":{"ok":true}})),
    );
    running.await.unwrap()
}

fn user_stop(holder: &str) -> Value {
    json!({"holder":holder,"reason":"user"})
}

fn node_stopped() -> Value {
    json!({"type":"nodeStopped","server":"s1","turn":"A","reason":"user"})
}

fn sent(pushed: &mut mpsc::UnboundedReceiver<String>) -> Vec<Value> {
    std::iter::from_fn(|| pushed.try_recv().ok()).map(|line| serde_json::from_str(&line).unwrap()).collect()
}

fn refused(reply: &Value, stop: Stop) {
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"], stop.refusal());
}

#[tokio::test]
async fn a_user_stop_between_steps_refuses_the_next_step_and_tells_the_server_once() {
    let (node, mut pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    assert_eq!(finish(&node, &mut helper, "A", true).await["ok"], true);
    let (listener, users) = (node.clone(), node.screen.user_stops());
    tokio::spawn(async move { user_stops(&listener, users).await });
    node.screen.computer_stopped(&user_stop(A));
    let told = timeout(Duration::from_secs(2), pushed.recv()).await.expect("`nodeStopped` before any step").unwrap();
    assert_eq!(serde_json::from_str::<Value>(&told).unwrap(), node_stopped());
    helper.drain();
    refused(&step(&node, &list_apps("A")).await, Stop::User);
    assert!(helper.drain().is_empty(), "a step of a stopped turn reached the helper");
    assert!(sent(&mut pushed).is_empty(), "the server hears of one Stop once");
}

#[tokio::test]
async fn a_user_stop_mid_step_fails_it_and_refuses_the_step_already_sent() {
    let (node, mut pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let (running, action) = in_flight(&node, &mut helper, "A").await;
    node.screen.computer_stopped(&user_stop(A));
    // Step N+1 was sent before the server heard of the Stop, and arrives while step N still runs in the helper.
    refused(&step(&node, &list_apps("A")).await, Stop::User);
    assert_eq!(sent(&mut pushed), [node_stopped()], "`nodeStopped` is pushed before the result of either step");
    helper.reply(action, Err("The driver was killed.".into()));
    refused(&running.await.unwrap(), Stop::User);
    refused(&step(&node, &list_apps("A")).await, Stop::User);
    assert!(helper.drain().is_empty(), "a step of a stopped turn reached the helper");
    assert!(sent(&mut pushed).is_empty(), "the server hears of one Stop once");
    assert!(node.screen.control.locked().agent.is_none(), "the stopped turn still holds this Mac");
}

#[tokio::test]
async fn a_chat_cancel_stops_the_step_in_flight_at_once_and_is_not_a_user_stop() {
    let (node, mut pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let (running, action) = in_flight(&node, &mut helper, "A").await;
    cancel(&node, &json!({"type":"nodeCancel","server":"s1","turn":"A"}));
    // Nothing was awaited: the badge is forgotten and the helper already told to kill that holder's driver.
    assert!(node.screen.control.locked().badge.is_none());
    let (end, method, params) = Helper::parse(&helper.lines.try_recv().expect("the helper is told at once"));
    assert_eq!((method.as_str(), &params), ("deviceEnd", &json!({"holder":A,"forget":false})));
    helper.reply(end, Ok(json!({})));
    helper.reply(action, Err("The driver was killed.".into()));
    refused(&running.await.unwrap(), Stop::Cancel);
    refused(&step(&node, &list_apps("A")).await, Stop::Cancel);
    assert!(helper.drain().is_empty(), "a step of a cancelled turn reached the helper");
    assert!(sent(&mut pushed).is_empty(), "a cancel was reported as the user's Stop");
    assert!(node.screen.control.locked().agent.is_none(), "the cancelled turn still holds this Mac");
}

#[tokio::test]
async fn a_hidden_badge_fails_only_the_step_it_interrupted_and_is_never_a_user_stop() {
    let (node, mut pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let mut users = node.screen.user_stops();
    let (running, action) = in_flight(&node, &mut helper, "A").await;
    for not_a_stop in [
        json!({"holder":A,"reason":"hidden"}),
        json!({"holder":A,"reason":"occluded"}),
        json!({"holder":A}),
        json!({"reason":"user"}),
        json!({"holder":"","reason":"user"}),
        json!({"holder":"h".repeat(301),"reason":"user"}),
    ] {
        node.screen.computer_stopped(&not_a_stop);
    }
    helper.reply(action, Err("The badge stopped showing.".into()));
    let failed = running.await.unwrap();
    assert_eq!(failed["ok"], false);
    assert!(![Stop::User, Stop::Cancel].into_iter().any(|stop| failed["error"] == stop.refusal()));
    assert!(node.stop_of(A).is_none() && users.try_recv().is_err() && sent(&mut pushed).is_empty());
    // The turn goes on, in flight or between steps: its next step asks for the badge (and its warning) again.
    assert_eq!(finish(&node, &mut helper, "A", true).await["ok"], true);
    node.screen.computer_stopped(&json!({"holder":A,"reason":"hidden"}));
    assert_eq!(finish(&node, &mut helper, "A", true).await["ok"], true);
    assert!(node.stop_of(A).is_none() && users.try_recv().is_err() && sent(&mut pushed).is_empty());
}

#[tokio::test]
async fn a_full_node_refuses_a_new_turn_and_forgets_no_live_or_running_one() {
    let (node, _pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let held = node.begin("node:s1:t0").unwrap();
    for i in 1..TURNS {
        drop(node.begin(&format!("node:s1:t{i}")).unwrap());
    }
    cancel(&node, &json!({"server":"s1","turn":"t0"}));
    // 63 live turns and a cancelled one whose step still runs: none may make room.
    assert_eq!(step(&node, &list_apps("new")).await["ok"], false);
    assert!((0..TURNS).all(|i| node.turns.locked().contains_key(&format!("node:s1:t{i}"))));
    drop(held);
    // Only the stopped turn makes room once its step ended, and the screen still refuses it.
    drop(node.begin("node:s1:new").unwrap());
    assert!((1..TURNS).all(|i| node.live(&format!("node:s1:t{i}"))), "a live turn was forgotten");
    assert_eq!(node.screen.stop_of("node:s1:t0"), Some(Stop::Cancel));
    assert_eq!(step(&node, &list_apps("t0")).await["ok"], false);
    assert!(helper.drain().iter().all(|(method, _)| method == "deviceEnd"), "a refused step reached the helper");
}

#[tokio::test]
async fn a_users_stop_outlives_the_cancels_of_64_other_turns() {
    let (node, _pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    assert_eq!(finish(&node, &mut helper, "A", true).await["ok"], true);
    node.screen.computer_stopped(&user_stop(A));
    node.stopped_by_user(A);
    for i in 0..TURNS {
        cancel(&node, &json!({"server":"s1","turn":format!("x{i}")}));
    }
    helper.drain();
    // Turn A never ended: whatever was forgotten to make room, its steps stay refused.
    let reply = timeout(Duration::from_secs(2), start(&node, "A")).await;
    assert!(helper.drain().is_empty(), "a turn the user stopped reached the helper again");
    refused(&reply.expect("a stopped turn is refused at once").unwrap(), Stop::User);
}

#[tokio::test]
async fn stopping_one_turn_leaves_every_other_holder_alone() {
    let (node, mut pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let (running, action) = in_flight(&node, &mut helper, "B").await;
    cancel(&node, &json!({"server":"s1","turn":"A"}));
    for other in ["node:s2:B", "local-bot"] {
        node.screen.computer_stopped(&user_stop(other));
        node.stopped_by_user(other);
    }
    assert_eq!(helper.drain(), [("deviceEnd".to_owned(), A.to_owned())], "only the cancelled turn's driver is stopped");
    {
        let c = node.screen.control.locked();
        assert!(c.agent.as_ref().is_some_and(|h| h.session() == "node:s1:B" && !h.released()));
        assert!(c.badge.as_ref().is_some_and(|(holder, _)| holder == "node:s1:B"));
    }
    assert!(node.stop_of("node:s1:B").is_none() && sent(&mut pushed).is_empty());
    helper.reply(action, Ok(json!({"content":[],"isError":false,"structuredContent":{"ok":true}})));
    assert_eq!(running.await.unwrap()["ok"], true);
    assert_eq!(finish(&node, &mut helper, "B", false).await["ok"], true, "its badge did not stay up");
}

#[tokio::test]
async fn a_new_helper_generation_gets_no_stale_input() {
    let (node, mut pushed) = fixture();
    let mut old = Helper::connect(&node.screen, 1);
    let reporter = node.clone();
    tokio::spawn(async move { ready(&reporter).await });
    let generation = |line: String| serde_json::from_str::<Value>(&line).unwrap()["generation"].clone();
    let first = timeout(Duration::from_secs(3), pushed.recv()).await.expect("`nodeReady` at once").unwrap();
    assert_eq!(generation(first), node.screen.generation(1));
    assert_eq!(finish(&node, &mut old, "A", true).await["ok"], true);
    let refs = HashMap::from([("@s1:e2".to_owned(), None)]);
    node.screen.refs.locked().remember(A, &node.screen.generation(1), "driver-1", "window:TextEdit:7".to_owned(), refs);
    assert!(node.screen.refs.locked().check(A, &node.screen.generation(1), "@s1:e2").is_ok());
    // The helper restarts between two steps: a new link, a new generation.
    let mut new = Helper::connect(&node.screen, 2);
    let second = timeout(Duration::from_secs(3), pushed.recv()).await.expect("`nodeReady` on the change").unwrap();
    assert_eq!(generation(second), node.screen.generation(2));
    assert!(node.screen.control.locked().badge.is_none(), "the old helper's badge still counts as shown");
    assert_eq!(step(&node, &request("A", "click", &json!({"ref_id":"@s1:e2"}))).await["ok"], false);
    assert!(new.drain().is_empty(), "a ref of the old generation reached the new helper");
    assert_eq!(finish(&node, &mut new, "A", true).await["ok"], true);
    assert!(old.drain().is_empty(), "the old helper was asked again");
}

#[tokio::test]
async fn a_helper_that_never_confirms_a_stop_is_cut_off_after_3_s() {
    let (node, _pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 7);
    let mut link = node.screen.helper_generation.subscribe();
    cancel(&node, &json!({"server":"s1","turn":"A"}));
    assert_eq!(helper.drain().len(), 1, "one `deviceEnd`, confirmed");
    cancel(&node, &json!({"server":"s1","turn":"B"}));
    let asked = Instant::now();
    timeout(Duration::from_secs(4), link.changed()).await.expect("the silent helper is cut off").unwrap();
    assert_eq!(*link.borrow(), 0);
    assert!(asked.elapsed() >= Duration::from_millis(2_500), "a helper that confirmed, or still had time, was cut off");
    assert!(helper.link.pending.locked().is_empty(), "the unconfirmed stop is still awaited");
}

// MARK: delivery

/// The one line a `click` or `set_value` that may or may not have landed is reported with.
fn delivery_warning(delivery: &str) -> Value {
    json!({"type":"text","text":format!(
        "Delivery: {delivery}. It may or may not have taken effect. Do not repeat it. Read the window again to check."
    )})
}

/// What the helper answers for an action its driver gave the verdict `delivery`: in the result's disposition when
/// the driver said `ok`, in the error's when it didn't, with more beside it that is no one else's business.
fn driver_reply(ok: bool, delivery: &str) -> Value {
    let disposition = json!({"delivery": delivery, "attempts": 3});
    let structured = if ok {
        json!({"ok": true, "data": {"disposition": disposition, "tree": "private"}})
    } else {
        json!({"ok": false, "error": {"message": "driver detail", "disposition": disposition}})
    };
    json!({
        "content": [{"type":"text","text":"driver text"}],
        "isError": !ok,
        "structuredContent": structured,
        "_meta": {"note": "from the driver"},
    })
}

/// One whole step of turn `A` that the fake helper answers with `answer`: the node's `nodeResult`, and the
/// `computer` request the helper got. The badge is confirmed when the step asks for it.
async fn acted(node: &Arc<Node>, helper: &mut Helper, tool: &str, args: &Value, answer: Value) -> (Value, Value) {
    let (stepping, message) = (node.clone(), request("A", tool, args));
    let running = tokio::spawn(async move { step(&stepping, &message).await });
    loop {
        let line = timeout(Duration::from_secs(2), helper.lines.recv()).await.expect("a request in time").unwrap();
        let (id, method, params) = Helper::parse(&line);
        match method.as_str() {
            "deviceBegin" => helper.reply(id, Ok(json!({}))),
            "computer" => {
                helper.reply(id, Ok(answer));
                return (running.await.unwrap(), params);
            }
            other => panic!("the helper was asked for {other}"),
        }
    }
}

/// Turn `A` reads `TextEdit`'s window 7 through the helper, so `@s1:e2` is a ref of its latest read.
async fn read_window(node: &Arc<Node>, helper: &mut Helper) {
    let tree = json!({"role":"window","children":[{"role":"button","ref_id":"@s1:e2"}]});
    let window = json!({
        "content": [{"type":"text","text":"window"}],
        "isError": false,
        "structuredContent": {"ok": true, "data": {"tree": tree}},
        "nimbusDriver": "driver-1",
    });
    let args = json!({"app":"TextEdit","window_id":"7"});
    let (reply, _) = acted(node, helper, "get_window_state", &args, window).await;
    assert_eq!(reply["ok"], true, "the window read: {reply}");
}

/// Wire `nodeResult.delivery?`, the Mac's half: what `remote/nodes.rs` then turns into the bot's
/// `structuredContent.delivery` (its own tests start from exactly this `nodeResult`).
#[tokio::test]
async fn only_an_uncertain_click_or_set_value_sends_a_delivery_and_nothing_else_of_the_drivers() {
    let (node, _pushed) = fixture();
    let mut helper = Helper::connect(&node.screen, 1);
    let click = json!({"ref_id":"@s1:e2"});
    let typed = json!({"ref_id":"@s1:e2","value":"hello"});
    let result = |ok: bool| json!({"type":"nodeResult","server":"s1","id":1,"turn":"A","ok":ok});

    // May or may not have landed, whether the driver called that an error or not: the step is not an error, says so
    // in one line and names the verdict. None of the driver's own text, structure or metadata goes with it.
    let uncertain = [
        (false, "delivery_uncertain"),
        (true, "delivery_uncertain"),
        (false, "delivered_unverified"),
        (true, "delivered_unverified"),
    ];
    for (tool, args) in [("click", &click), ("set_value", &typed)] {
        for (ok, delivery) in uncertain {
            read_window(&node, &mut helper).await;
            let (reply, asked) = acted(&node, &mut helper, tool, args, driver_reply(ok, delivery)).await;
            let mut expected = result(true);
            expected["content"] = json!([delivery_warning(delivery)]);
            expected["delivery"] = json!(delivery);
            assert_eq!(reply, expected, "{tool}, {delivery}, driver ok {ok}");
            assert_eq!(asked["name"], format!("desktop_{tool}"), "the action itself reached the helper: {asked}");
        }
    }

    // It landed and was seen to: the driver's content, and no verdict.
    read_window(&node, &mut helper).await;
    let (reply, _) = acted(&node, &mut helper, "click", &click, driver_reply(true, "delivered_verified")).await;
    let mut expected = result(true);
    expected["content"] = json!([{"type":"text","text":"driver text"}]);
    assert_eq!(reply, expected);

    // Any other verdict is a failed step and stays one: the plain failure, no `delivery`, no content.
    let mut failed = result(false);
    failed["error"] = json!("Computer action failed. Inspect the window before taking another action.");
    let others = [
        (false, "delivered_verified"),
        (false, "not_delivered"),
        (true, "not_delivered"),
        (false, "notDelivered"),
        (false, "denied"),
        (false, "timeout"),
        (false, "unknown"),
        (true, "DELIVERY_UNCERTAIN"),
        (true, "delivery_uncertain "),
        (false, " delivered_unverified"),
        (false, ""),
    ];
    for (ok, delivery) in others {
        read_window(&node, &mut helper).await;
        let (reply, _) = acted(&node, &mut helper, "set_value", &typed, driver_reply(ok, delivery)).await;
        assert_eq!(reply, failed, "{delivery:?}, driver ok {ok}");
    }

    // A verdict the helper's reply carries anywhere but the driver's disposition is not one.
    let misplaced = json!({
        "content": [{"type":"text","text":"driver text"}],
        "isError": false,
        "delivery": "delivery_uncertain",
        "structuredContent": {
            "ok": true,
            "delivery": "delivery_uncertain",
            "disposition": {"delivery": "delivered_unverified"},
        },
    });
    read_window(&node, &mut helper).await;
    let (reply, _) = acted(&node, &mut helper, "click", &click, misplaced).await;
    assert!(reply.get("delivery").is_none(), "{reply}");
    assert!(!reply.to_string().contains("Delivery:"), "no warning without the driver's verdict: {reply}");

    // A read is never uncertain, whatever its reply claims.
    let claims = json!({
        "content": [{"type":"text","text":"apps"}],
        "isError": false,
        "structuredContent": {
            "ok": true,
            "delivery": "delivery_uncertain",
            "data": {"disposition": {"delivery": "delivery_uncertain"}},
        },
    });
    let (reply, _) = acted(&node, &mut helper, "list_apps", &json!({}), claims).await;
    let mut expected = result(true);
    expected["content"] = json!([{"type":"text","text":"apps"}]);
    assert_eq!(reply, expected);
}
