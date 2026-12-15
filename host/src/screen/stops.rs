//! Stops before a turn ends (macOS): the user's Stop on the badge (`computerStopped {holder, reason: "user"}`), or a
//! cancel of the turn by whoever runs it (a server's `nodeCancel`). A stopped holder takes the computer and reaches the
//! helper no more until its turn ends. A badge that stopped showing (`reason: "hidden"`) only fails the step it
//! interrupted: the next one plays the warning again.

use super::Screen;
use super::helper::Unresponsive;
use crate::LockExt;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::broadcast;

/// How many stopped holders are remembered. Only a cancel not of the computer's current holder is ever forgotten: a
/// user's Stop lasts until its turn ends (`forget_stop`, `end_turn`) or a cancel ends it.
const REMEMBERED: usize = 64;
/// The longest holder accepted from the helper.
const MAX_HOLDER: usize = 300;

/// Why a holder stopped before its turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The user pressed Stop on the badge: the turn uses this Mac no more.
    User,
    /// Whoever runs the turn ended or cancelled it.
    Cancel,
}

impl Stop {
    /// What a step of a stopped holder is told.
    pub(super) fn refusal(self) -> &'static str {
        match self {
            Self::User => "The user stopped computer use on this Mac.",
            Self::Cancel => "This turn was stopped.",
        }
    }
}

/// The stopped holders (`Control::stops`), and who hears the user's.
pub(super) struct Stops {
    /// Oldest first.
    held: VecDeque<(String, Stop)>,
    /// A user's Stop came with [`REMEMBERED`] stops none of which could be forgotten: every holder is refused from
    /// then on, rather than one the user stopped let back in.
    saturated: bool,
    /// The holder of every user's Stop, as it happens (`DeviceNode`).
    users: broadcast::Sender<String>,
}

impl Default for Stops {
    fn default() -> Self {
        Self { held: VecDeque::new(), saturated: false, users: broadcast::channel(REMEMBERED).0 }
    }
}

impl Stops {
    pub(super) fn of(&self, holder: &str) -> Option<Stop> {
        let own = self.held.iter().find(|(h, _)| h == holder).map(|(_, stop)| *stop);
        own.or(self.saturated.then_some(Stop::User))
    }

    /// Remembers `holder`'s stop; true when it is its first. A cancel ends the turn a user's Stop held, so that stop
    /// becomes a cancel. Past [`REMEMBERED`], the oldest cancel other than `current`'s (the computer's holder) is
    /// forgotten; with none, a cancel isn't remembered and a user's Stop saturates.
    fn add(&mut self, holder: &str, stop: Stop, current: Option<&str>) -> bool {
        if let Some((_, had)) = self.held.iter_mut().find(|(h, _)| h == holder) {
            if stop == Stop::Cancel {
                *had = Stop::Cancel;
            }
            return false;
        }
        if self.held.len() >= REMEMBERED {
            let oldest = self.held.iter().position(|(h, s)| *s == Stop::Cancel && Some(h.as_str()) != current);
            match (oldest, stop) {
                (Some(at), _) => {
                    self.held.remove(at);
                }
                (None, Stop::User) => {
                    tracing::warn!("too many computer stops to remember: every holder is refused from now on");
                    self.saturated = true;
                    return true;
                }
                (None, Stop::Cancel) => return false,
            }
        }
        self.held.push_back((holder.to_owned(), stop));
        true
    }

    pub(super) fn remove(&mut self, holder: &str) -> Option<Stop> {
        let at = self.held.iter().position(|(h, _)| h == holder)?;
        self.held.remove(at).map(|(_, stop)| stop)
    }
}

impl Screen {
    /// Why `holder` stopped, if it did.
    pub(super) fn stop_of(&self, holder: &str) -> Option<Stop> {
        self.control.locked().stops.of(holder)
    }

    /// Whether the user stopped `holder` itself (not a refusal of every holder once saturated).
    pub(super) fn user_stopped(&self, holder: &str) -> bool {
        self.control.locked().stops.held.iter().any(|(h, stop)| h == holder && *stop == Stop::User)
    }

    /// Hears the holder of every user's Stop from now on.
    pub(super) fn user_stops(&self) -> broadcast::Receiver<String> {
        self.control.locked().stops.users.subscribe()
    }

    /// Every remembered holder the user stopped: what a listener that fell behind looks at again.
    pub(super) fn stopped_by_user(&self) -> Vec<String> {
        let c = self.control.locked();
        c.stops.held.iter().filter(|(_, stop)| *stop == Stop::User).map(|(h, _)| h.clone()).collect()
    }

    /// The helper stopped a holder on this Mac (`computerStopped`): it already ended that holder's badge and driver.
    pub(super) fn computer_stopped(self: &Arc<Self>, params: &Value) {
        let Some(holder) = params["holder"].as_str().filter(|h| !h.is_empty() && h.len() <= MAX_HOLDER) else {
            tracing::debug!("computer stop without a holder from the screen helper");
            return;
        };
        match params["reason"].as_str() {
            Some("user") => {
                if self.stop(holder, Stop::User) {
                    // Nobody listening (no device node) is fine: the stop is remembered either way.
                    let _ = self.control.locked().stops.users.send(holder.to_owned());
                }
            }
            Some("hidden") => self.forget_badge(holder),
            reason => tracing::debug!(reason = ?reason, "unknown computer stop from the screen helper"),
        }
    }

    /// Stops `holder` for the rest of its turn: its badge and refs go, a `Cancel` also stops what the helper runs for
    /// it, and the computer is given back once its running calls end. True when it wasn't stopped before.
    pub(super) fn stop(self: &Arc<Self>, holder: &str, stop: Stop) -> bool {
        let first = {
            let mut c = self.control.locked();
            let current = c.agent.as_ref().map(|h| h.session().to_owned());
            c.stops.add(holder, stop, current.as_deref())
        };
        self.refs.locked().end(holder);
        self.forget_badge(holder);
        if stop == Stop::Cancel {
            self.halt(holder, false);
        }
        self.release(holder);
        first
    }

    /// Forgets `holder`'s stop: its turn is over, so nothing of it can come again.
    pub(super) fn forget_stop(&self, holder: &str) -> Option<Stop> {
        self.control.locked().stops.remove(holder)
    }

    /// The badge `holder` had is gone: its next step shows it again, with the warning.
    fn forget_badge(&self, holder: &str) {
        let mut c = self.control.locked();
        if c.badge.as_ref().is_some_and(|(h, _)| h == holder) {
            c.badge = None;
        }
    }

    /// Tells the helper to stop `holder` now (`deviceEnd`: its driver's process group is killed, its badge hidden);
    /// `forget` also drops the helper's own record of the user's Stop. A helper that doesn't confirm within 3 s is cut
    /// off, which stops everything it runs.
    pub(super) fn halt(self: &Arc<Self>, holder: &str, forget: bool) {
        let Some(link) = self.link.locked().clone() else { return };
        let reply = match link.send_request("deviceEnd", &json!({"holder": holder, "forget": forget})) {
            Ok(reply) => reply,
            Err(error) => {
                tracing::debug!(error = format!("{error:#}"), "couldn't stop the computer action");
                return;
            }
        };
        let screen = self.clone();
        tokio::spawn(async move {
            if let Err(error) = link.confirm_stop(reply).await {
                if error.is::<Unresponsive>() {
                    screen.cut_link(link.id);
                }
                tracing::warn!(error = format!("{error:#}"), "the screen helper didn't confirm a computer stop");
            }
        });
    }

    /// [`Screen::halt`], waiting for the helper's answer: what a node exiting does last.
    pub(super) async fn halt_now(&self, holder: &str) {
        let Some(link) = self.link.locked().clone() else { return };
        let stopped = match link.send_request("deviceEnd", &json!({"holder": holder, "forget": false})) {
            Ok(reply) => link.confirm_stop(reply).await,
            Err(error) => Err(error),
        };
        if let Err(error) = stopped {
            if error.is::<Unresponsive>() {
                self.cut_link(link.id);
            }
            tracing::warn!(error = format!("{error:#}"), "the screen helper didn't confirm a computer stop");
        }
    }
}
