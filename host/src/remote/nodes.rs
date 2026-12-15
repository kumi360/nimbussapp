//! Enrolled client Macs this server's bots operate. Each one holds one `nodeComputer`
//! subscription over its encrypted `/channel`; a step goes down that subscription as
//! `{type:"step"}` and comes back as a `nodeResult` request on the same channel.
//!
//! Nothing here is ever replayed: a step whose answer can't arrive (disconnect, restart,
//! a newer subscription, a stop, the turn ending, a timeout) settles as "outcome unknown".

use crate::LockExt;
use crate::api::devices;
use crate::hub::Hub;
use crate::remote::crypto;
use crate::store::node_target;
use anyhow::{Result, anyhow, bail};
use futures::Stream;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// The wire protocol a `nodeComputer` subscription must speak. 2: `connected` names the link's `stepSession`, the
/// nonce every step id on that link ends with.
pub const PROTOCOL: u64 = 2;
/// Budget for one step on the Mac.
const STEP_BUDGET: Duration = Duration::from_secs(10);
/// `open_app` waits for an app to launch.
const OPEN_APP_BUDGET: Duration = Duration::from_secs(12);
/// A holder's first step, or one after an idle pause, also shows the Mac's in-use badge.
const FIRST_STEP_EXTRA: Duration = Duration::from_millis(2100);
/// How much longer the server waits than the Mac's own budget.
const MARGIN: Duration = Duration::from_secs(3);
/// A holder keeps the Mac this long after its last step.
const HOLD: Duration = Duration::from_secs(30);
/// The largest step result the server accepts.
const MAX_RESULT: usize = 4 << 20;
/// Live `(turn, Mac)` pairs the server tracks. A step that would add one past this is refused before it is sent;
/// none is ever dropped to make room, since a dropped pair loses its turn's cancel and Stop.
const MAX_TOUCHED: usize = 512;
/// Stops are only kept for tracked pairs, so this many always fit: a legitimate Stop is never refused for room.
const MAX_STOPPED: usize = MAX_TOUCHED;
const MAX_ENDED: usize = 512;
/// The longest `nodeReady.generation` the server keeps; a longer one is refused, never cut (a cut one could hide a
/// restart).
const MAX_GENERATION: usize = 256;

static LINKS: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub struct Nodes {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The live subscription per enrolled device key; a newer one replaces it.
    links: HashMap<String, Link>,
    /// Steps sent and not yet answered, by step id.
    pending: HashMap<String, Pending>,
    /// Who holds each Mac (device key).
    slots: HashMap<String, Slot>,
    /// `(turn, key)` the user stopped on that Mac: no more steps for that turn there. Kept until the turn ends; never
    /// evicted to make room.
    stopped: VecDeque<(String, String)>,
    /// `(turn, key)` pairs a turn sent steps to, so its end can cancel them. Only `end_turn` removes one; at
    /// `MAX_TOUCHED` a new pair is refused instead.
    touched: VecDeque<(String, String)>,
    /// Turns that ended or were stopped, newest last: a step a call of theirs still sends is refused under the same
    /// lock that sends steps, so none leaves after its turn's end.
    ended: VecDeque<String>,
}

struct Link {
    id: u64,
    /// The `/channel` the subscription runs on: results must come back on it.
    channel: u64,
    target: String,
    name: String,
    hub: Weak<Hub>,
    events: mpsc::UnboundedSender<Value>,
    ready: bool,
    reason: Option<String>,
    build: String,
    /// The Mac's own helper generation (`nodeReady.generation`).
    node_generation: String,
    /// Bumped whenever the Mac restarts or becomes ready again.
    epoch: u64,
    /// Steps this subscription sent: each step id leads with the next one (`<n>.<session>`), so the Mac runs an id at
    /// most once by refusing any `n` not above the last it ran on this socket.
    steps: u64,
    /// This subscription's fresh random step nonce, sent once in `connected` as `stepSession` and ending every step id
    /// on it: the Mac pins it, so no step of an earlier link (or an earlier server run) passes as one of this link's.
    session: String,
}

impl Link {
    fn generation(&self) -> String {
        format!("{}.{}", self.id, self.epoch)
    }

    fn enrolled(&self, key: &str) -> bool {
        self.hub.upgrade().is_some_and(|hub| devices::is_node(&hub, key))
    }
}

struct Pending {
    key: String,
    turn: String,
    link: u64,
    name: String,
    answer: oneshot::Sender<Value>,
}

struct Slot {
    turn: String,
    busy: bool,
    last: Instant,
    /// When the latest step left; about when the Mac's badge timer restarted.
    sent: Instant,
}

/// An MCP error envelope.
fn failure(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": true})
}

fn disconnected(name: &str) -> String {
    format!("Disconnected from {name}; the outcome is unknown. Re-read the window before acting.")
}

fn restarted(name: &str) -> String {
    format!("{name} restarted computer use; the outcome is unknown. Re-read the window before acting.")
}

fn stopped(name: &str) -> String {
    format!("The user stopped computer use on {name}.")
}

impl Inner {
    /// Settles every pending step `pick` selects with `text`.
    fn settle(&mut self, pick: impl Fn(&Pending) -> bool, text: impl Fn(&str) -> String) {
        let ids: Vec<String> = self.pending.iter().filter(|&(_, p)| pick(p)).map(|(id, _)| id.clone()).collect();
        for id in ids {
            if let Some(p) = self.pending.remove(&id) {
                let _ = p.answer.send(failure(&text(&p.name)));
            }
        }
    }

    fn link_for(&self, target: &str) -> Option<(&String, &Link)> {
        self.links.iter().find(|(_, l)| !l.target.is_empty() && l.target == target)
    }
}

/// Ends a `nodeComputer` subscription's link when its stream is dropped.
struct Unlink {
    hub: Arc<Hub>,
    key: String,
    link: u64,
}

impl Drop for Unlink {
    fn drop(&mut self) {
        self.hub.nodes.unlink(&self.key, self.link);
    }
}

impl Nodes {
    /// The enrolled computers bots may target, as `list_computers` shows them.
    pub(crate) fn list(&self, hub: &Hub) -> Result<Value> {
        let enrolled: Vec<_> = hub
            .store
            .node_devices()?
            .into_iter()
            .filter(|d| devices::authorize(hub, &d.key).is_ok())
            .map(|d| {
                let auto = hub.store.device_auto_approve(&d.key);
                (d, auto)
            })
            .collect();
        let s = self.inner.locked();
        let list = enrolled
            .into_iter()
            .map(|(d, auto_approve)| {
                let link = s.links.get(&d.key);
                json!({
                    "id": node_target(&d.key),
                    "name": d.name,
                    "online": link.is_some(),
                    "ready": link.is_some_and(|l| l.ready),
                    "build": link.map(|l| l.build.clone()),
                    "autoApprove": auto_approve,
                })
            })
            .collect();
        Ok(Value::Array(list))
    }

    /// The opaque session generation of `target` while it is online, enrolled and ready.
    pub(crate) fn generation(&self, target: &str) -> Result<String> {
        let s = self.inner.locked();
        let (key, link) =
            s.link_for(target).ok_or_else(|| anyhow!("That Mac isn't connected to this server right now."))?;
        if !link.enrolled(key) {
            bail!("{} is no longer enrolled with this server.", link.name);
        }
        if !link.ready {
            let why = link.reason.as_deref().unwrap_or("it isn't ready");
            bail!("{} can't be used right now: {why}.", link.name);
        }
        Ok(link.generation())
    }

    /// Whether the user stopped `turn` on `target` (`nodeStopped`): nothing more goes there for that turn.
    pub(crate) fn is_stopped(&self, target: &str, turn: &str) -> bool {
        let s = self.inner.locked();
        s.link_for(target).is_some_and(|(key, _)| s.stopped.iter().any(|(t, k)| t == turn && k == key))
    }

    /// A turn ended: its Macs get `nodeCancel`, its unanswered steps settle, its holds go and no later step of it
    /// leaves.
    pub(crate) fn end_turn(&self, turn: &str) {
        let mut s = self.inner.locked();
        if !s.ended.iter().any(|t| t == turn) {
            if s.ended.len() >= MAX_ENDED {
                s.ended.pop_front();
            }
            s.ended.push_back(turn.to_owned());
        }
        let keys: Vec<String> = s.touched.iter().filter(|(t, _)| t == turn).map(|(_, k)| k.clone()).collect();
        s.touched.retain(|(t, _)| t != turn);
        s.stopped.retain(|(t, _)| t != turn);
        for key in &keys {
            if let Some(link) = s.links.get(key) {
                let _ = link.events.send(json!({"type": "nodeCancel", "turn": turn}));
            }
        }
        s.settle(
            |p| p.turn == turn,
            |name| format!("The request ended before {name} answered; the outcome is unknown."),
        );
        s.slots.retain(|_, slot| slot.turn != turn);
    }

    /// Runs one step of `turn` on `target`, in the session `generation`. Refusals (nothing was
    /// sent) are errors; anything after sending comes back as an MCP envelope.
    pub(crate) async fn step(
        &self,
        target: &str,
        generation: &str,
        turn: &str,
        tool: &str,
        args: Value,
    ) -> Result<Value> {
        let (answer, budget, step_id, key, name) = {
            let mut s = self.inner.locked();
            let (key, link) =
                s.link_for(target).ok_or_else(|| anyhow!("That Mac isn't connected to this server right now."))?;
            let (key, name, link_id) = (key.clone(), link.name.clone(), link.id);
            if !link.enrolled(&key) {
                bail!("{name} is no longer enrolled with this server. Nothing was sent.");
            }
            if !link.ready || link.generation() != generation {
                bail!(
                    "{name} reconnected or restarted, so its earlier state is gone. Nothing was sent; read the window again."
                );
            }
            if s.stopped.iter().any(|(t, k)| t == turn && *k == key) {
                bail!("{}", stopped(&name));
            }
            if s.ended.iter().any(|t| t == turn) {
                bail!("The request ended before the step was sent. Nothing was sent to {name}.");
            }
            let first = match s.slots.get(&key) {
                Some(slot) if slot.turn == turn && slot.busy => {
                    bail!("A step is already running on {name}. Wait for its result.")
                }
                Some(slot) if slot.turn != turn && (slot.busy || slot.last.elapsed() < HOLD) => {
                    bail!(
                        "{name} is in use by another request right now. Nothing was sent; try again when it finishes."
                    )
                }
                // After a pause the badge may have hidden and replays its warning; `MARGIN` absorbs transit jitter.
                Some(slot) => slot.turn != turn || slot.sent.elapsed() + MARGIN >= HOLD,
                None => true,
            };
            let enroll = !s.touched.iter().any(|(t, k)| t == turn && *k == key);
            if enroll && s.touched.len() >= MAX_TOUCHED {
                tracing::warn!(device = key.as_str(), "too many running computer-use requests to track");
                bail!(
                    "This server is tracking too many running requests that use computers. Nothing was sent to {name}; try again when some finish."
                );
            }
            let mut budget = if tool == "open_app" { OPEN_APP_BUDGET } else { STEP_BUDGET };
            if first {
                budget += FIRST_STEP_EXTRA;
            }
            let Some(link) = s.links.get_mut(&key) else { bail!("{}", disconnected(&name)) };
            link.steps = link.steps.saturating_add(1);
            let id = format!("{}.{}", link.steps, link.session);
            let event = json!({
                "type": "step",
                "id": id,
                "turn": turn,
                "tool": tool,
                "args": args,
                "timeoutMs": u64::try_from(budget.as_millis()).unwrap_or(u64::MAX),
            });
            if link.events.send(event).is_err() {
                bail!("{}", disconnected(&name));
            }
            let (tx, rx) = oneshot::channel();
            s.pending.insert(
                id.clone(),
                Pending { key: key.clone(), turn: turn.to_owned(), link: link_id, name: name.clone(), answer: tx },
            );
            let now = Instant::now();
            s.slots.insert(key.clone(), Slot { turn: turn.to_owned(), busy: true, last: now, sent: now });
            if enroll {
                s.touched.push_back((turn.to_owned(), key.clone()));
            }
            (rx, budget, id, key, name)
        };
        let outcome = tokio::time::timeout(budget + MARGIN, answer).await;
        let mut s = self.inner.locked();
        s.pending.remove(&step_id);
        if let Some(slot) = s.slots.get_mut(&key).filter(|slot| slot.turn == turn) {
            slot.busy = false;
            slot.last = Instant::now();
        }
        Ok(match outcome {
            Ok(Ok(envelope)) => envelope,
            Ok(Err(_)) => failure(&disconnected(&name)),
            Err(_) => failure(&format!(
                "{name} didn't answer in time; the outcome is unknown. Re-read the window before acting."
            )),
        })
    }

    /// Opens the link for an enrolled Mac's `nodeComputer` subscription on channel `channel`,
    /// replacing any older one (its unanswered steps settle as unknown). The stream starts
    /// with `connected` and ends when a newer subscription replaces it.
    pub(crate) fn link(
        &self,
        hub: &Arc<Hub>,
        key: &str,
        channel: u64,
        build: &str,
    ) -> impl Stream<Item = Value> + Send + 'static {
        let (events, rx) = mpsc::unbounded_channel();
        let id = LINKS.fetch_add(1, Ordering::Relaxed);
        let name =
            hub.store.device(key).map(|d| d.name).filter(|n| !n.is_empty()).unwrap_or_else(|| "the Mac".to_owned());
        let session = crypto::b64(&crypto::random::<12>());
        let _ = events.send(json!({
            "type": "connected",
            "server": hub.identity.computer_id(),
            "protocol": PROTOCOL,
            "build": server_build(),
            "stepSession": session,
        }));
        {
            let mut s = self.inner.locked();
            if let Some(old) = s.links.remove(key) {
                s.settle(|p| p.link == old.id, disconnected);
            }
            s.slots.remove(key);
            s.links.insert(
                key.to_owned(),
                Link {
                    id,
                    channel,
                    target: node_target(key),
                    name,
                    hub: Arc::downgrade(hub),
                    events,
                    ready: false,
                    reason: Some("it is still starting".to_owned()),
                    build: build.to_owned(),
                    node_generation: String::new(),
                    epoch: 0,
                    steps: 0,
                    session,
                },
            );
        }
        tracing::info!(device = key, link = id, "enrolled Mac connected for computer use");
        let guard = Unlink { hub: hub.clone(), key: key.to_owned(), link: id };
        futures::stream::unfold((rx, guard), |(mut rx, guard)| async move {
            let ev = rx.recv().await?;
            Some((ev, (rx, guard)))
        })
    }

    /// The subscription `link` of `key` ended: its unanswered steps settle as unknown.
    fn unlink(&self, key: &str, link: u64) {
        let mut s = self.inner.locked();
        if s.links.get(key).is_none_or(|l| l.id != link) {
            return;
        }
        s.links.remove(key);
        s.settle(|p| p.link == link, disconnected);
        s.slots.remove(key);
        tracing::info!(device = key, link, "enrolled Mac disconnected from computer use");
    }

    /// A `nodeReady`, `nodeStopped` or `nodeResult` from the enrolled Mac `key` on channel `channel`.
    pub(crate) fn reply(&self, key: &str, channel: u64, method: &str, b: &Value) -> Result<Value> {
        let mut s = self.inner.locked();
        match method {
            "nodeReady" => {
                let link = s.links.get_mut(key).filter(|l| l.channel == channel).ok_or_else(stale)?;
                let generation = b["generation"].as_str().unwrap_or_default();
                if generation.len() > MAX_GENERATION {
                    bail!("nodeReady.generation is longer than {MAX_GENERATION} bytes");
                }
                let generation = generation.to_owned();
                let ready = b["ready"] == true;
                let restarted_now = generation != link.node_generation || (ready && !link.ready);
                link.ready = ready;
                link.reason = b["reason"].as_str().map(|r| r.chars().take(300).collect());
                link.build = b["build"].as_str().unwrap_or_default().chars().take(100).collect();
                if restarted_now {
                    link.node_generation = generation;
                    link.epoch += 1;
                    let id = link.id;
                    s.settle(|p| p.link == id, restarted);
                    s.slots.remove(key);
                }
            }
            "nodeStopped" => {
                // Only the Mac's current subscription, still enrolled, reports a stop; a queued one comes first on
                // the new channel after a reconnect.
                let link = s.links.get(key).filter(|l| l.channel == channel).ok_or_else(stale)?;
                if !link.enrolled(key) {
                    return Err(stale());
                }
                if b["reason"] != "user" {
                    bail!("nodeStopped only reports the user's Stop");
                }
                let turn =
                    b["turn"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| anyhow!("nodeStopped needs a turn"))?;
                s.settle(|p| p.key == key && p.turn == turn, stopped);
                if s.slots.get(key).is_some_and(|slot| slot.turn == turn) {
                    s.slots.remove(key);
                }
                // A turn that never sent this Mac a step, or already ended (`end_turn` dropped it), has nothing to stop.
                let touched = s.touched.iter().any(|(t, k)| t == turn && k == key);
                if touched && !s.stopped.iter().any(|(t, k)| t == turn && k == key) {
                    // Every stop here is of a tracked live pair (`end_turn` drops both), and `step` admits no more
                    // pairs than `MAX_STOPPED`, so a legitimate Stop always fits and none is forgotten to make room.
                    debug_assert!(s.stopped.len() < MAX_STOPPED, "stopped pairs outgrew the tracked ones");
                    s.stopped.push_back((turn.to_owned(), key.to_owned()));
                }
            }
            "nodeResult" => {
                let id = b["id"].as_str().unwrap_or_default();
                let link = s.links.get(key).filter(|l| l.channel == channel).map(|l| l.id).ok_or_else(stale)?;
                let ours =
                    s.pending.get(id).is_some_and(|p| p.key == key && p.link == link && b["turn"] == p.turn.as_str());
                if !ours {
                    return Err(stale());
                }
                let Some(p) = s.pending.remove(id) else { return Err(stale()) };
                let _ = p.answer.send(envelope(&p.name, b));
            }
            _ => bail!("unknown node reply"),
        }
        Ok(json!({}))
    }
}

/// This server's running binary: the SHA-256 `service::capture_binary_identity` took before it served
/// (`null` only if it was never captured).
fn server_build() -> Option<&'static str> {
    crate::service::binary_identity().map(|(_, hash)| hash.as_str())
}

fn stale() -> anyhow::Error {
    anyhow!(crate::remote::cloud::Conflict("That computer-use session is no longer current."))
}

/// The MCP envelope a `nodeResult` becomes.
fn envelope(name: &str, b: &Value) -> Value {
    if b["ok"] == true {
        let mut content = b.get("content").filter(|c| c.is_array()).cloned().unwrap_or_else(|| json!([]));
        if !serde_json::to_vec(&content).is_ok_and(|bytes| bytes.len() <= MAX_RESULT) {
            return failure(&format!(
                "{name} answered with more than 4 MiB, so the result was dropped. The step ran; re-read the window before acting."
            ));
        }
        // Only the two verdicts meaning "may or may not have taken effect" are kept (Wire `nodeResult.delivery?`).
        let vetted = b["delivery"].as_str().filter(|d| matches!(*d, "delivery_uncertain" | "delivered_unverified"));
        let Some(delivery) = vetted else { return json!({"content": content}) };
        let warning = json!({"type":"text","text":format!(
            "Delivery: {delivery}. It may or may not have taken effect. Do not repeat it. Read the window again to check."
        )});
        if let Some(blocks) = content.as_array_mut().filter(|blocks| !blocks.contains(&warning)) {
            blocks.insert(0, warning);
        }
        return json!({"content": content, "structuredContent": {"delivery": delivery}});
    }
    let error = &b["error"];
    let mut text = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .map_or_else(|| format!("The step failed on {name}."), str::to_owned);
    if let Some(delivery) = error["disposition"]["delivery"].as_str() {
        text = format!("{text} (delivery: {delivery})");
    }
    let text: String = text.chars().take(4000).collect();
    failure(&text)
}

#[cfg(test)]
mod tests;
