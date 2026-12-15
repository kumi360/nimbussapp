//! Each bot's running turn as computer use on other Macs sees it: who started it ([`TurnOrigin`]) and what the user
//! decided in it per Mac. Kept in memory only: a host restart ends every turn, and a resumed turn starts fresh.

use super::Hub;
use crate::LockExt;
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::watch;

/// Who started a turn. Only a message the person typed in the bot's own chat (`author: person`, stamped by the chat's
/// send RPC) is `Person`: voice relays, MCP apps, decision answers, routines, rooms, bots, host and resumed turns are
/// `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnOrigin {
    Person,
    Other,
}

/// What the user decided for one Mac in a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Allowed on the Mac's session `generation` only.
    Allowed { generation: String },
    /// Declined: nothing goes to that Mac for the rest of the turn.
    Denied,
}

/// One bot's running turn.
struct Turn {
    /// Opaque, unique per turn: what steps and cancels name on the wire.
    key: String,
    origin: TurnOrigin,
    /// The Mac's session generation when the turn first used it: another one means the Mac reconnected or restarted.
    seen: HashMap<String, String>,
    decisions: HashMap<String, Decision>,
    /// Flips to true when the turn ends: a call waiting on its card gives up.
    ended: watch::Sender<bool>,
}

impl Turn {
    fn new(origin: TurnOrigin) -> Self {
        Self {
            key: uuid::Uuid::new_v4().to_string(),
            origin,
            seen: HashMap::new(),
            decisions: HashMap::new(),
            ended: watch::Sender::new(false),
        }
    }
}

/// A turn as a computer call sees it.
pub(crate) struct TurnRef {
    pub key: String,
    pub origin: TurnOrigin,
    /// Resolves when the turn ends.
    pub ended: watch::Receiver<bool>,
}

/// Every bot's running turn (`Hub::computer_turns`).
#[derive(Default)]
pub(crate) struct ComputerTurns(Mutex<HashMap<String, Turn>>);

impl ComputerTurns {
    /// `bot`'s new turn, started by `origin`; it replaces (and ends) any before it. The key of the one it replaced.
    pub(crate) fn begin(&self, bot: &str, origin: TurnOrigin) -> Option<String> {
        let old = self.0.locked().insert(bot.to_owned(), Turn::new(origin));
        old.map(|old| {
            old.ended.send_replace(true);
            old.key
        })
    }

    /// Input from `origin` joined `bot`'s running turn (a steered message, an answer to the agent's question). Anything
    /// but the person's own typing makes the turn `Other` for good and takes back what it was allowed on every Mac: a
    /// grant given for earlier words never carries over to new ones. Denials stay.
    pub(crate) fn join(&self, bot: &str, origin: TurnOrigin) {
        if origin == TurnOrigin::Person {
            return;
        }
        if let Some(turn) = self.0.locked().get_mut(bot) {
            turn.origin = TurnOrigin::Other;
            turn.decisions.retain(|_, decision| *decision == Decision::Denied);
        }
    }

    /// Who `bot`'s turn `key` counts as started by now: `Other` once anything else joined it; `None` when `key` isn't
    /// the running turn.
    pub(crate) fn origin(&self, bot: &str, key: &str) -> Option<TurnOrigin> {
        self.0.locked().get(bot).filter(|t| t.key == key).map(|t| t.origin)
    }

    /// Ends `bot`'s turn: every decision in it goes, and calls waiting on its cards give up. Its key, if one ran.
    pub(crate) fn end(&self, bot: &str) -> Option<String> {
        let turn = self.0.locked().remove(bot)?;
        turn.ended.send_replace(true);
        Some(turn.key)
    }

    /// `bot`'s running turn, if any.
    pub(crate) fn current(&self, bot: &str) -> Option<TurnRef> {
        self.0.locked().get(bot).map(|t| TurnRef { key: t.key.clone(), origin: t.origin, ended: t.ended.subscribe() })
    }

    /// Whether `key` is still `bot`'s running turn.
    pub(crate) fn is_current(&self, bot: &str, key: &str) -> bool {
        self.0.locked().get(bot).is_some_and(|t| t.key == key)
    }

    /// Notes `generation` as `target`'s session in `bot`'s turn `key`: false when the turn already used another one
    /// there (the Mac reconnected or restarted since) or `key` isn't the running turn. A changed session voids the
    /// turn on that Mac for good.
    pub(crate) fn same_session(&self, bot: &str, key: &str, target: &str, generation: &str) -> bool {
        let mut turns = self.0.locked();
        let Some(turn) = turns.get_mut(bot).filter(|t| t.key == key) else { return false };
        let seen = turn.seen.entry(target.to_owned()).or_insert_with(|| generation.to_owned());
        seen == generation
    }

    /// What the user decided for `target` in `bot`'s turn `key`.
    pub(crate) fn decision(&self, bot: &str, key: &str, target: &str) -> Option<Decision> {
        self.0.locked().get(bot).filter(|t| t.key == key).and_then(|t| t.decisions.get(target).cloned())
    }

    /// Records `decision` for `target` in `bot`'s turn `key`, unless that turn ended meanwhile (a late answer is
    /// dropped). Whether it was recorded.
    pub(crate) fn decide(&self, bot: &str, key: &str, target: &str, decision: Decision) -> bool {
        let mut turns = self.0.locked();
        let Some(turn) = turns.get_mut(bot).filter(|t| t.key == key) else { return false };
        // A denial stands for the turn: a later Allow on another card doesn't lift it.
        if turn.decisions.get(target) != Some(&Decision::Denied) {
            turn.decisions.insert(target.to_owned(), decision);
        }
        true
    }
}

impl Hub {
    /// `bot`'s running turn for computer use: only one its actor began (`begin_computer_turn`) and that hasn't ended
    /// or been stopped. Nothing else counts as a turn, however the bot shows: a stopped turn whose agent still winds
    /// down, a background task's or an adopted one has none, and none is made up for it.
    pub(crate) fn computer_turn(&self, bot: &str) -> Option<TurnRef> {
        self.computer_turns.current(bot)
    }

    /// `bot`'s turn begins, started by `origin`: a turn it replaces ends on every Mac it touched.
    pub(crate) fn begin_computer_turn(&self, bot: &str, origin: TurnOrigin) {
        if let Some(old) = self.computer_turns.begin(bot, origin) {
            self.nodes.end_turn(&old);
        }
    }

    /// `bot`'s turn is over for computer use (it ended, or the user stopped it while its agent winds down): its
    /// decisions go, its waiting cards give up, and its Macs cancel its steps and refuse any it sends later.
    pub(crate) fn end_computer_turn(&self, bot: &str) {
        if let Some(turn) = self.computer_turns.end(bot) {
            self.nodes.end_turn(&turn);
        }
    }
}

#[cfg(test)]
#[path = "computer_turns_tests.rs"]
mod tests;
