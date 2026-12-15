//! `codync-host device-node`: this Mac as a device a server drives. No hub, no port, no agents: only the screen
//! helper's socket, and newline JSON with the signed Nimbus app that spawned it (its only way in).
//!
//! - app → node: `step {server, id, turn, tool, args, timeoutMs}`, `nodeCancel {server, turn}`
//! - node → app: first and on every change `nodeReady {ready, reason?, build, generation}`; then
//!   `nodeResult {server, id, turn, ok, content? | error?}` (`content`: MCP content) and
//!   `nodeStopped {server, turn, reason}`
//!
//! A server's turn holds this Mac as `node:<server>:<turn>` (never waiting: another holder refuses it) until it is
//! cancelled or [`BADGE_IDLE`] passes without a step. `nodeStopped` (`reason: "user"`) only reports the user's Stop on
//! the badge: that turn's step in flight fails and its later ones are refused. A `nodeCancel` stops the turn's step in
//! flight without an answer of its own (the step's `nodeResult` says it was stopped).
use super::{Screen, agent_desktop, lock::BADGE_IDLE, mac_peer, stops::Stop};
use crate::LockExt;
use crate::service;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc};

/// The longest line read from the app; longer ones are skipped.
const MAX_LINE: usize = 1 << 20;
/// The largest result sent back; a larger one is refused.
const MAX_RESULT: usize = 4 << 20;
/// The longest step: the server's 15 s cap plus the badge warning on a turn's first step.
const MAX_TIMEOUT_MS: u64 = 17_100;
const READY_EVERY: Duration = Duration::from_secs(1);
const SWEEP_EVERY: Duration = Duration::from_secs(2);
/// How long an ended turn is remembered (its late steps refused) before it is forgotten; never one the user stopped
/// before its `nodeCancel`.
const FORGET: Duration = Duration::from_mins(10);
/// What the badge and other holders are told is using this Mac.
const DRIVER: &str = "Nimbus";
/// How many turns are remembered; one with a step running, or that the user stopped before its `nodeCancel`, is never
/// the one forgotten (a new turn is refused instead).
const TURNS: usize = 64;

struct Turn {
    last: Instant,
    /// Why it stopped (the user's Stop, a cancel): its steps are refused.
    stop: Option<Stop>,
    /// Its hold lapsed after [`BADGE_IDLE`] without a step: the next step takes this Mac again.
    idle: bool,
    /// Its steps running now.
    running: usize,
}

impl Turn {
    fn new(stop: Option<Stop>) -> Self {
        Self { last: Instant::now(), stop, idle: stop.is_some(), running: 0 }
    }
}

struct Node {
    screen: Arc<Screen>,
    turns: Mutex<HashMap<String, Turn>>,
    out: mpsc::UnboundedSender<String>,
}

/// A step of a turn running: the turn is kept while it lasts.
struct Running<'a> {
    node: &'a Node,
    holder: String,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Some(turn) = self.node.turns.locked().get_mut(&self.holder) {
            turn.running = turn.running.saturating_sub(1);
            turn.last = Instant::now();
        }
    }
}

impl Node {
    fn send(&self, message: &Value) {
        // The writer only stops when the app's pipe closed, which ends the node anyway.
        let _ = self.out.send(message.to_string());
    }

    /// Whether `holder`'s turn still runs: not stopped, and a step within [`BADGE_IDLE`].
    fn live(&self, holder: &str) -> bool {
        self.turns.locked().get(holder).is_some_and(|t| t.stop.is_none() && t.last.elapsed() < BADGE_IDLE)
    }

    /// Why `holder`'s turn stopped, here or on the screen (the user's Stop not heard yet).
    fn stop_of(&self, holder: &str) -> Option<Stop> {
        let own = self.turns.locked().get(holder).and_then(|t| t.stop);
        own.or_else(|| self.screen.stop_of(holder))
    }

    /// Starts a step of `holder`'s turn, unless it stopped or no turn can be forgotten to remember it.
    fn begin(&self, holder: &str) -> Result<Running<'_>> {
        let mut turns = self.turns.locked();
        if !turns.contains_key(holder) {
            ensure!(make_room(&mut turns), "This Mac is busy with other turns. Try again in a moment.");
            turns.insert(holder.to_owned(), Turn::new(None));
        }
        let turn = turns.get_mut(holder).context("turn not remembered")?;
        if let Some(stop) = turn.stop {
            bail!("{}", stop.refusal());
        }
        turn.last = Instant::now();
        turn.idle = false;
        turn.running += 1;
        Ok(Running { node: self, holder: holder.to_owned() })
    }

    /// The user stopped `holder` on the badge: a turn of this node not stopped before is, and its server hears it.
    fn stopped_by_user(&self, holder: &str) {
        let Some((server, turn)) = holder.strip_prefix("node:").and_then(|rest| rest.split_once(':')) else { return };
        {
            let mut turns = self.turns.locked();
            let Some(t) = turns.get_mut(holder).filter(|t| t.stop.is_none()) else { return };
            t.stop = Some(Stop::User);
            t.idle = true;
        }
        self.send(&json!({"type":"nodeStopped","server":server,"turn":turn,"reason":"user"}));
    }
}

/// Whether `turn` must be remembered whatever its age: the user stopped it and its own `nodeCancel` hasn't ended it.
fn pinned(turn: &Turn) -> bool {
    turn.running > 0 || turn.stop == Some(Stop::User)
}

/// Forgets one turn to remember another past [`TURNS`]: never a pinned one or one still live, a turn not stopped
/// before a cancelled one, the oldest first. False when none can be: the new turn is refused, not a stop forgotten.
fn make_room(turns: &mut HashMap<String, Turn>) -> bool {
    if turns.len() < TURNS {
        return true;
    }
    let oldest = turns
        .iter()
        .filter(|(_, t)| !pinned(t) && (t.stop.is_some() || t.last.elapsed() >= BADGE_IDLE))
        .min_by_key(|(_, t)| (t.stop.is_some(), t.last))
        .map(|(holder, _)| holder.clone());
    oldest.is_some_and(|holder| turns.remove(&holder).is_some())
}

/// Runs the device node until the app closes its pipe or a signal arrives. Exits at once unless this Mac is set up
/// as a device (`$CODYNC_HOME/role`) and the parent is the signed Nimbus app.
pub async fn device_node() -> Result<()> {
    service::role::require_device_home()?;
    mac_peer::verify_parent()?;
    let _lock = tokio::task::spawn_blocking(service::lock_host).await??;
    tokio::task::spawn_blocking(service::capture_binary_identity).await??;
    let (events, _) = broadcast::channel(16);
    let screen = Arc::new(Screen::new(Some(true), events));
    let (out, lines) = mpsc::unbounded_channel();
    let node = Arc::new(Node { screen: screen.clone(), turns: Mutex::default(), out });
    let users = screen.user_stops();
    let outcome = tokio::select! {
        () = super::serve_helpers(screen.clone()) => Ok(()),
        () = write(lines) => Ok(()),
        result = read(&node) => result,
        () = ready(&node) => Ok(()),
        () = sweep(&node) => Ok(()),
        () = user_stops(&node, users) => Ok(()),
        () = crate::shutdown_signal() => Ok(()),
    };
    // Nothing a server started outlives the node: its driver and badge go (the helper's links run on their own).
    let holders = {
        let c = screen.control.locked();
        let mut holders: Vec<String> = c.badge.iter().map(|(holder, _)| holder.clone()).collect();
        if let Some(agent) = c.agent.as_ref().map(|h| h.session().to_owned())
            && !holders.contains(&agent)
        {
            holders.push(agent);
        }
        holders
    };
    for holder in holders {
        screen.halt_now(&holder).await;
    }
    outcome
}

/// Tells each turn's server of the user's Stop as it happens; one that fell behind looks at every Stop again.
async fn user_stops(node: &Node, mut users: broadcast::Receiver<String>) {
    loop {
        match users.recv().await {
            Ok(holder) => node.stopped_by_user(&holder),
            Err(broadcast::error::RecvError::Lagged(_)) => {
                for holder in node.screen.stopped_by_user() {
                    node.stopped_by_user(&holder);
                }
            }
            // The screen keeps its sender while it lives.
            Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
        }
    }
}

async fn write(mut lines: mpsc::UnboundedReceiver<String>) {
    let mut stdout = tokio::io::stdout();
    while let Some(mut line) = lines.recv().await {
        line.push('\n');
        if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
            return;
        }
    }
}

async fn read(node: &Arc<Node>) -> Result<()> {
    let mut stdin = BufReader::new(tokio::io::stdin());
    while let Some(line) = next_line(&mut stdin).await? {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        match message["type"].as_str() {
            Some("step") => {
                let node = node.clone();
                tokio::spawn(async move {
                    let reply = step(&node, &message).await;
                    node.send(&reply);
                });
            }
            Some("nodeCancel") => cancel(node, &message),
            _ => {}
        }
    }
    Ok(())
}

/// The next line, `None` at the end; an overlong one comes back empty (skipped).
async fn next_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let limit = u64::try_from(MAX_LINE).unwrap_or(u64::MAX);
    let mut line = Vec::new();
    if (&mut *reader).take(limit + 1).read_until(b'\n', &mut line).await? == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') || line.len() <= MAX_LINE {
        return Ok(Some(line));
    }
    loop {
        let mut rest = Vec::new();
        if (&mut *reader).take(limit).read_until(b'\n', &mut rest).await? == 0 {
            return Ok(None);
        }
        if rest.last() == Some(&b'\n') {
            return Ok(Some(Vec::new()));
        }
    }
}

/// A server or turn ID as part of a holder: short, printable, without the separator.
fn part<'a>(message: &'a Value, key: &str) -> Result<&'a str> {
    let value = message[key].as_str().with_context(|| format!("missing {key}"))?;
    ensure!(
        (1..=128).contains(&value.len()) && !value.contains(':') && !value.contains(char::is_control),
        "invalid {key}"
    );
    Ok(value)
}

async fn step(node: &Node, message: &Value) -> Value {
    let (server, turn) = (message["server"].clone(), message["turn"].clone());
    let id = message["id"].clone();
    let outcome = match run(node, message).await {
        Ok(mut done) => {
            let content = done["content"].take();
            let mut reply =
                json!({"type":"nodeResult","server":server,"id":id,"turn":turn,"ok":true,"content":content});
            // Wire `nodeResult.delivery?`: only a non-error `click`/`set_value` verdict crosses.
            let delivery = done["structuredContent"]["delivery"].as_str();
            if let Some(d) = delivery.filter(|d| matches!(*d, "delivery_uncertain" | "delivered_unverified")) {
                reply["delivery"] = json!(d);
            }
            if reply.to_string().len() <= MAX_RESULT {
                return reply;
            }
            "That result is too large to send. Read a smaller part of the window.".to_owned()
        }
        Err(e) => format!("{e:#}"),
    };
    json!({"type":"nodeResult","server":server,"id":id,"turn":turn,"ok":false,"error":outcome})
}

async fn run(node: &Node, message: &Value) -> Result<Value> {
    let (server, turn) = (part(message, "server")?, part(message, "turn")?);
    ensure!(message["id"].is_string() || message["id"].is_u64(), "invalid id");
    let tool = message["tool"].as_str().context("missing tool")?;
    ensure!(agent_desktop::offered(tool), "unsupported computer action");
    let args = message.get("args").cloned().unwrap_or_else(|| json!({}));
    let timeout =
        message["timeoutMs"].as_u64().filter(|t| (1..=MAX_TIMEOUT_MS).contains(t)).context("invalid timeoutMs")?;
    let deadline = Instant::now() + Duration::from_millis(timeout);
    let holder = format!("node:{server}:{turn}");
    let _running = node.begin(&holder)?;
    let outcome = async {
        let _call = node.screen.take_node(&holder, DRIVER, agent_desktop::read_only(tool), |h| node.live(h))?;
        agent_desktop::step(&node.screen, &holder, tool, args, Some(deadline)).await
    }
    .await;
    match outcome {
        Ok(reply) => Ok(reply),
        Err(e) => {
            // The server hears of the user's Stop before the failed step that it ended.
            if node.screen.user_stopped(&holder) {
                node.stopped_by_user(&holder);
            }
            match node.stop_of(&holder) {
                Some(stop) => bail!("{}", stop.refusal()),
                None => Err(e),
            }
        }
    }
}

/// The server (or the app, its link lost) ended a turn: its step in flight stops now, its later ones are refused.
/// This is the turn's genuine end, so a user's Stop of it becomes a cancel that may be forgotten like any other.
fn cancel(node: &Node, message: &Value) {
    let (Ok(server), Ok(turn)) = (part(message, "server"), part(message, "turn")) else { return };
    let holder = format!("node:{server}:{turn}");
    {
        let mut turns = node.turns.locked();
        if let Some(t) = turns.get_mut(&holder) {
            t.stop = Some(Stop::Cancel);
            t.idle = true;
        } else if make_room(&mut turns) {
            turns.insert(holder.clone(), Turn::new(Some(Stop::Cancel)));
        }
    }
    // The screen remembers it too, even when this node couldn't.
    node.screen.stop(&holder, Stop::Cancel);
}

/// Reports readiness first and on every change. A new helper link voids the badge it showed.
async fn ready(node: &Node) {
    let mut sent = Value::Null;
    let mut generation = String::new();
    let mut tick = tokio::time::interval(READY_EVERY);
    loop {
        tick.tick().await;
        let state = readiness(&node.screen);
        if state["generation"] != generation.as_str() {
            generation = state["generation"].as_str().unwrap_or_default().to_owned();
            node.screen.control.locked().badge = None;
        }
        if state != sent {
            node.send(&state);
            sent = state;
        }
    }
}

fn readiness(screen: &Screen) -> Value {
    let link = screen.link.locked().as_ref().map(|l| l.id);
    let granted = {
        let status = screen.status.locked();
        status.capture && status.input
    };
    let reason = match (link, granted) {
        (None, _) => Some("The screen helper isn't running."),
        (Some(_), false) => Some("Allow Screen Recording and Accessibility for Nimbus."),
        (Some(_), true) => None,
    };
    let mut state = Map::new();
    state.insert("type".into(), "nodeReady".into());
    state.insert("ready".into(), reason.is_none().into());
    if let Some(reason) = reason {
        state.insert("reason".into(), reason.into());
    }
    state.insert("build".into(), build().into());
    state.insert("generation".into(), screen.generation(link.unwrap_or(0)).into());
    Value::Object(state)
}

/// This binary's SHA-256 (`service::capture_binary_identity`, taken before serving); empty if it was never
/// captured, which the desktop treats as not known yet and so doesn't subscribe.
fn build() -> String {
    service::binary_identity().map(|(_, hash)| hash.clone()).unwrap_or_default()
}

/// Gives this Mac back from turns without a step for [`BADGE_IDLE`], and forgets old turns (and their stops) unless
/// pinned: a user's Stop lasts until the turn's `nodeCancel`, however long that takes.
async fn sweep(node: &Node) {
    let mut tick = tokio::time::interval(SWEEP_EVERY);
    loop {
        tick.tick().await;
        let (idle, forgotten) = {
            let mut turns = node.turns.locked();
            let mut forgotten = Vec::new();
            turns.retain(|holder, t| {
                let keep = pinned(t) || t.last.elapsed() < FORGET;
                if !keep {
                    forgotten.push(holder.clone());
                }
                keep
            });
            let idle = turns
                .iter_mut()
                .filter(|(_, t)| t.stop.is_none() && !t.idle && t.running == 0 && t.last.elapsed() >= BADGE_IDLE)
                .map(|(holder, t)| {
                    t.idle = true;
                    holder.clone()
                })
                .collect::<Vec<_>>();
            (idle, forgotten)
        };
        for holder in forgotten {
            node.screen.forget_stop(&holder);
        }
        for holder in idle {
            node.screen.end_badge(&holder);
            node.screen.release(&holder);
        }
    }
}

#[cfg(test)]
mod tests;
