//! Who is calling and what they may do (spec §4.1, §4.3, §6.6): the caller kinds,
//! per-method permissions, the device authorization check and QR pairing codes.
//! The authorized-device table itself lives in `store`.

use crate::hub::Hub;
use crate::remote::crypto;
use crate::store::{Device, DeviceSource, Scope, now_ms};
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub enum Caller {
    /// This computer's own apps and helpers: loopback + the bearer token.
    Local,
    /// An authorized device over an E2E channel.
    Device { key: String, scopes: Vec<Scope> },
    /// A channel opened to redeem a pairing code; may only call `pair`.
    Pairing { key: String },
}

impl Caller {
    /// The key push and Live Activity tickets are bound to.
    pub fn device_key(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Device { key, .. } | Self::Pairing { key } => key,
        }
    }
}

/// Methods only this computer may call.
const LOCAL_ONLY: &[&str] = &[
    "hostUpdateStatus",
    "checkHostUpdate",
    "setHostAutomaticUpdates",
    "setScreenEnabled",
    "requestScreenPermission",
    // Analytics is the computer owner's choice; phones decide only for themselves.
    "setAnalytics",
    "track",
    "reportError",
    // Voice keys, and the server a key is sent to, are entered on the computer itself; phones only use them.
    "setVoiceKey",
    "setVoiceServer",
    // Deletes every saved credential: the computer's owner does it on the computer.
    "resetCredentials",
    // An export file is a path on this computer.
    "previewImport",
    "importBots",
    "exportBots",
    "pairing",
    // Enrolling a Mac as a computer this server's bots may operate: asked over the owner's pinned SSH connection.
    "deviceOffer",
    "setDeviceAutoApprove",
    "computerCall",
    "computerTools",
    "chatCall",
    "teamCall",
    "agentCall",
    "networkHook",
    "manageCall",
    "memoryCall",
    "routineCall",
    "workflowCall",
    // A project MCP server Codync runs for a bot (`codync-host mcp project`) telling it didn't start.
    "projectMcpFailed",
    "composioCall",
    "connectorTarget",
    "connectorRuntime",
    // `codync-host mcp local` telling it couldn't start a connector.
    "connectorFailed",
    "connectorCall",
    // It can point a connector that holds credentials at any program; no app edits connectors yet.
    "updateConnector",
    "claimSign",
    "unclaim",
    "devices",
    "revokeDevice",
    "accessRequests",
    "decideAccessRequest",
    // Letting a phone in that brings this computer into its account is decided at the computer.
    "pairingRequests",
    "decidePairing",
    "pairingCodeOpen",
    // Names the other phones of this computer, which a phone has no business reading.
    "joinWouldRemove",
    "cloudStatus",
    "setCloud",
    "setCloudUrl",
    "setApproval",
    // Letting the cloud assistant in is decided at the computer, never through the cloud.
    "setAssistants",
    // So is letting an outside app drive this computer's work over MCP, and how far: phones may only list the apps and
    // take one's access away (`mcpClients`, `mcpClientRevoke`).
    "mcpClientCreate",
    "mcpClientUpdate",
    // Who is in the user's network of computers is decided at a computer.
    "networkStatus",
    "networkCreate",
    "networkJoin",
    "networkLeave",
    "networkInvite",
    "networkInviteCloud",
    "networkPeers",
    "networkRemove",
    "networkPromote",
    "networkRecover",
    // Who may write to this computer's bots is decided at the computer, like who is in: phones see the access rules
    // read-only, and change only a bot's own Reachable by cloud assistants row (`updateBot`).
    "setNetworkRules",
    "setAccessRules",
];
/// Replies only an enrolled computer sends, on its own `nodeComputer` subscription's channel.
pub const NODE_REPLIES: &[&str] = &["nodeResult", "nodeStopped", "nodeReady"];
/// Everything an enrolled computer may call: its replies, and leaving.
const NODE: &[&str] = &["nodeResult", "nodeStopped", "nodeReady", "forgetDevice"];
const SCREEN: &[&str] =
    &["screenPrepare", "screenOffer", "screenClose", "screenTakeover", "screenCandidate", "screenCandidates"];

/// A method the caller isn't allowed to call (403).
#[derive(Debug)]
pub struct Forbidden;

impl std::fmt::Display for Forbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This can only be done at the computer itself.")
    }
}

impl std::error::Error for Forbidden {}

pub fn permit(caller: &Caller, method: &str) -> Result<(), Forbidden> {
    let ok = match caller {
        Caller::Local => method != "pair" && !NODE_REPLIES.contains(&method),
        Caller::Pairing { .. } => false,
        Caller::Device { scopes, .. } if scopes.contains(&Scope::Node) => NODE.contains(&method),
        Caller::Device { scopes, .. } => {
            let needs = if SCREEN.contains(&method) { Scope::Screen } else { Scope::Control };
            !LOCAL_ONLY.contains(&method)
                && !NODE_REPLIES.contains(&method)
                && method != "pair"
                && scopes.contains(&needs)
        }
    };
    if ok { Ok(()) } else { Err(Forbidden) }
}

/// Which channel subscriptions a caller may open: `nodeComputer` for an enrolled computer only, everything else
/// (`events`, `term`, `screenCandidates`) never for one.
pub fn permit_sub(caller: &Caller, kind: &str) -> Result<(), Forbidden> {
    let ok = match caller {
        Caller::Device { scopes, .. } if scopes.contains(&Scope::Node) => kind == "nodeComputer",
        Caller::Device { scopes, .. } => match kind {
            "events" | "term" => scopes.contains(&Scope::Control),
            "screenCandidates" => scopes.contains(&Scope::Screen),
            _ => false,
        },
        Caller::Local | Caller::Pairing { .. } => false,
    };
    if ok { Ok(()) } else { Err(Forbidden) }
}

/// Whether `key` is an enrolled computer that may take steps right now.
pub fn is_node(hub: &Hub, key: &str) -> bool {
    authorize(hub, key).is_ok_and(|d| d.scopes == [Scope::Node])
}

/// Why a channel refuses a device (`reject.code`).
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RejectCode {
    Unauthorized,
    Revoked,
    LeaseExpired,
    BadSignature,
    UnsupportedVersion,
    PairingClosed,
    RateLimited,
}

impl RejectCode {
    /// The WebSocket close code sent after the `reject`.
    pub fn close_code(self) -> u16 {
        match self {
            Self::Revoked => 4003,
            Self::RateLimited => 4008,
            Self::UnsupportedVersion => 4400,
            Self::PairingClosed => 4410,
            Self::Unauthorized | Self::LeaseExpired | Self::BadSignature => 4001,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Unauthorized => "This device isn't allowed on this computer. Pair it again.",
            Self::Revoked => "This device's access was removed on the computer.",
            Self::LeaseExpired => "The computer can't confirm this device's access right now. Try again shortly.",
            Self::BadSignature => "The device's signature didn't check out.",
            Self::UnsupportedVersion => "Update Codync to connect to this computer.",
            Self::PairingClosed => "Pairing isn't open. Show a new code on the computer.",
            Self::RateLimited => "Too many pairing attempts. Wait a minute and try again.",
        }
    }
}

/// Whether `key` may use a channel right now (§4.3): a local device always, an account
/// device only while its lease runs and the cloud state was applied on this connection.
pub fn authorize(hub: &Hub, key: &str) -> Result<Device, RejectCode> {
    let d = hub.store.device(key).ok_or(RejectCode::Unauthorized)?;
    if d.source == DeviceSource::Account
        && (!hub.cloud_synced.load(Ordering::Acquire) || d.lease_until.is_none_or(|t| t <= now_ms()))
    {
        return Err(RejectCode::LeaseExpired);
    }
    Ok(d)
}

/// Whether `key` may still view this computer's screen: `local` always, a device while
/// it is authorized and holds the screen scope.
pub fn may_view_screen(hub: &Hub, key: &str) -> bool {
    key == "local" || authorize(hub, key).is_ok_and(|device| device.scopes.contains(&Scope::Screen))
}

// MARK: pairing codes

const CODE_TTL_MS: i64 = 10 * 60 * 1000;
/// An enrollment code (`deviceOffer`) lives five minutes.
const NODE_CODE_TTL_MS: i64 = 5 * 60 * 1000;
const MAX_CODES: usize = 5;
const PER_SOURCE_PER_MINUTE: usize = 3;
const TOTAL_PER_MINUTE: usize = 10;

struct PairingCode {
    code: [u8; 16],
    expires_at: i64,
    /// Set for an enrollment code: only this device key may use it, and it lets in a computer, never a phone.
    node: Option<NodeOffer>,
}

/// Who an enrollment code was offered to, over the owner's pinned SSH connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeOffer {
    pub key: String,
    pub name: String,
}

/// One-time QR codes (memory only) and the attempt limits that guard them.
#[derive(Default)]
pub struct Pairing {
    codes: Vec<PairingCode>,
    attempts: Vec<(String, Instant)>,
}

/// A code just issued, for the QR.
pub struct Issued {
    pub code: String,
    pub expires_at: i64,
}

impl Pairing {
    fn prune(&mut self, now: i64) {
        self.codes.retain(|c| c.expires_at > now);
    }

    /// A new code; the oldest is dropped beyond five.
    pub fn issue(&mut self) -> Issued {
        let now = now_ms();
        self.prune(now);
        if self.codes.len() >= MAX_CODES {
            self.codes.remove(0);
        }
        let code = crypto::random::<16>();
        let expires_at = now + CODE_TTL_MS;
        self.codes.push(PairingCode { code, expires_at, node: None });
        Issued { code: crypto::b64(&code), expires_at }
    }

    /// A new enrollment code bound to `offer.key`; an older unused one for the same key goes.
    pub fn issue_node(&mut self, offer: NodeOffer) -> Issued {
        let now = now_ms();
        self.prune(now);
        self.codes.retain(|c| c.node.as_ref().is_none_or(|n| n.key != offer.key));
        if self.codes.len() >= MAX_CODES {
            self.codes.remove(0);
        }
        let code = crypto::random::<16>();
        let expires_at = now + NODE_CODE_TTL_MS;
        self.codes.push(PairingCode { code, expires_at, node: Some(offer) });
        Issued { code: crypto::b64(&code), expires_at }
    }

    /// Whether `code` is a live enrollment code (for any key), without using it up.
    pub fn is_node_code(&mut self, code: &str) -> bool {
        self.find(code).is_some_and(|i| self.codes[i].node.is_some())
    }

    /// Uses up the enrollment code `code` if it is live and was offered to `key`: who it was offered to.
    pub fn redeem_node(&mut self, code: &str, key: &str) -> Option<NodeOffer> {
        let i = self.find(code)?;
        let bound = self.codes[i].node.as_ref().is_some_and(|n| crypto::ct_eq(n.key.as_bytes(), key.as_bytes()));
        if !bound {
            return None;
        }
        self.codes.remove(i).node
    }

    /// The live codes as ACL offers: `(offerId, expiresAt)`.
    pub fn offers(&mut self) -> Vec<(String, i64)> {
        self.prune(now_ms());
        self.codes.iter().map(|c| (crypto::offer_id(&c.code), c.expires_at)).collect()
    }

    /// Whether any code is still unused and unexpired.
    pub fn open(&mut self) -> bool {
        self.prune(now_ms());
        !self.codes.is_empty()
    }

    /// Counts a `pair` attempt from `source` (peer IP or relay link); false when over the limit.
    pub fn attempt(&mut self, source: &str) -> bool {
        let now = Instant::now();
        self.attempts.retain(|(_, t)| now.duration_since(*t) < Duration::from_mins(1));
        let from_source = self.attempts.iter().filter(|(s, _)| s == source).count();
        if from_source >= PER_SOURCE_PER_MINUTE || self.attempts.len() >= TOTAL_PER_MINUTE {
            return false;
        }
        self.attempts.push((source.to_owned(), now));
        true
    }

    /// Whether `code` is a live phone pairing code, without using it up (enrollment codes never are).
    pub fn valid(&mut self, code: &str) -> bool {
        self.find(code).is_some_and(|i| self.codes[i].node.is_none())
    }

    /// Uses up the phone pairing code `code` if it is valid.
    pub fn redeem(&mut self, code: &str) -> bool {
        match self.find(code) {
            Some(i) if self.codes[i].node.is_none() => {
                self.codes.remove(i);
                true
            }
            _ => false,
        }
    }

    /// Where `code` is among the live codes (constant-time over every one).
    fn find(&mut self, code: &str) -> Option<usize> {
        self.prune(now_ms());
        let given = crypto::unb64_n::<16>(code).ok()?;
        let mut found = None;
        for (i, c) in self.codes.iter().enumerate() {
            if crypto::ct_eq(&c.code, &given) {
                found = Some(i);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_permissions_follow_the_caller() {
        let both = Caller::Device { key: "k".into(), scopes: vec![Scope::Control, Scope::Screen] };
        let control = Caller::Device { key: "k".into(), scopes: vec![Scope::Control] };
        for m in LOCAL_ONLY {
            assert!(permit(&Caller::Local, m).is_ok());
            assert!(permit(&both, m).is_err(), "{m} is loopback only");
        }
        assert!(permit(&both, "send").is_ok());
        assert!(permit(&control, "joinWouldRemove").is_err(), "a phone doesn't learn the other phones' names");
        assert!(permit(&control, "joinAccount").is_ok(), "a paired phone can ask to add the computer");
        assert!(permit(&both, "networkView").is_ok(), "phones read the network");
        // An outside app's MCP access is given and widened at the computer; a phone lists the apps and revokes one.
        for m in ["mcpClientCreate", "mcpClientUpdate", "setAccessRules", "agentCall"] {
            assert!(permit(&control, m).is_err(), "{m} is decided at the computer");
        }
        assert!(permit(&control, "mcpClients").is_ok() && permit(&control, "mcpClientRevoke").is_ok());
        assert!(permit(&both, "screenOffer").is_ok());
        assert!(permit(&both, "screenPrepare").is_ok());
        assert!(permit(&control, "screenPrepare").is_err());
        assert!(permit(&control, "screenCandidate").is_err());
        assert!(permit(&control, "screenCandidates").is_err());
        assert!(permit(&both, "screenCandidate").is_ok());
        assert!(permit(&both, "screenCandidates").is_ok());
        assert!(permit(&control, "screenOffer").is_err(), "screen needs the screen scope");
        assert!(permit(&control, "screenStatus").is_ok(), "status is control");
        assert!(permit(&control, "installHostUpdate").is_ok(), "a phone can update a computer that's behind");
        assert!(permit(&Caller::Device { key: "k".into(), scopes: vec![] }, "hello").is_err());
        assert!(permit(&both, "pair").is_err(), "pair only on a pairing channel");
        assert!(permit(&Caller::Pairing { key: "k".into() }, "hello").is_err());
        assert_eq!(both.device_key(), "k");
        assert_eq!(Caller::Local.device_key(), "local");
    }

    #[test]
    fn codes_are_single_use_and_capped() {
        let mut p = Pairing::default();
        assert!(!p.open());
        let first = p.issue();
        assert!(p.open());
        let offer = crypto::offer_id(&crypto::unb64_n(&first.code).unwrap());
        assert_eq!(p.offers(), [(offer, first.expires_at)]);
        assert!(!p.redeem("CAgICAgICAgICAgICAgICA"));
        assert!(p.valid(&first.code) && p.valid(&first.code), "checking doesn't use it up");
        assert!(!p.valid("CAgICAgICAgICAgICAgICA"));
        assert!(p.redeem(&first.code));
        assert!(!p.redeem(&first.code), "single use");
        assert!(!p.open());

        let codes: Vec<Issued> = (0..6).map(|_| p.issue()).collect();
        assert!(!p.redeem(&codes[0].code), "the oldest of six is dropped");
        assert!(p.redeem(&codes[5].code));

        p.codes[0].expires_at = now_ms() - 1;
        assert!(!p.redeem(&codes[1].code), "expired");
    }

    #[test]
    fn attempts_are_limited_per_source_and_in_total() {
        let mut p = Pairing::default();
        assert!((0..3).all(|_| p.attempt("1.2.3.4")));
        assert!(!p.attempt("1.2.3.4"));
        assert!((0..7).all(|i| p.attempt(&format!("link{i}"))));
        assert!(!p.attempt("fresh"), "ten per minute across the host");
    }

    // MARK: enrolled computers (NB-003)

    fn device(scopes: &[Scope]) -> Caller {
        Caller::Device { key: "k".into(), scopes: scopes.to_vec() }
    }

    fn offer_to(key: &str) -> NodeOffer {
        NodeOffer { key: key.to_owned(), name: "Studio Mac".into() }
    }

    #[test]
    fn an_enrolled_computer_may_only_answer_and_leave() {
        let node = device(&[Scope::Node]);
        for m in NODE_REPLIES.iter().chain(&["forgetDevice"]) {
            assert!(permit(&node, m).is_ok(), "{m} is what an enrolled computer is for");
        }
        // Everything a phone, a screen viewer or this computer itself may do is closed to it.
        let others = [
            "hello",
            "send",
            "bots",
            "sessions",
            "updateBot",
            "joinAccount",
            "networkView",
            "mcpClients",
            "mcpClientRevoke",
            "installHostUpdate",
            "screenStatus",
            "pair",
            "nodeComputer",
            "nodeCancel",
            "step",
            "NodeResult",
            "noderesult",
            "nodeResult ",
            "",
        ];
        for m in LOCAL_ONLY.iter().chain(SCREEN).chain(&others) {
            assert!(permit(&node, m).is_err(), "{m:?} is not for an enrolled computer");
        }
        // Holding other scopes as well opens nothing more: a key that is a node is only ever a node.
        for scopes in [vec![Scope::Node, Scope::Control], vec![Scope::Control, Scope::Screen, Scope::Node]] {
            let mixed = device(&scopes);
            for m in ["send", "hello", "screenOffer", "screenStatus", "devices", "deviceOffer", "pair"] {
                assert!(permit(&mixed, m).is_err(), "{m} with {scopes:?}");
            }
        }
    }

    #[test]
    fn only_an_enrolled_computer_may_send_its_replies() {
        let callers = [
            ("this computer", Caller::Local),
            ("a pairing channel", Caller::Pairing { key: "k".into() }),
            ("a phone", device(&[Scope::Control, Scope::Screen])),
            ("a control-only phone", device(&[Scope::Control])),
            ("a screen-only viewer", device(&[Scope::Screen])),
            ("a device with no scope", device(&[])),
        ];
        for (who, caller) in &callers {
            for m in NODE_REPLIES {
                assert!(permit(caller, m).is_err(), "{who} can't send {m}");
            }
        }
        // Enrolling a Mac, its Always allow and the steps themselves are asked at the server: never by a phone,
        // never by a Mac.
        for m in ["deviceOffer", "setDeviceAutoApprove", "computerCall", "computerTools"] {
            assert!(permit(&Caller::Local, m).is_ok(), "{m} is asked at the server");
            for (who, caller) in &callers[1..] {
                assert!(permit(caller, m).is_err(), "{who} can't call {m}");
            }
            assert!(permit(&device(&[Scope::Node]), m).is_err(), "an enrolled computer can't call {m}");
        }
        assert!(permit(&device(&[Scope::Control]), "forgetDevice").is_ok(), "a phone still forgets itself");
    }

    #[test]
    fn only_an_enrolled_computer_subscribes_as_one_and_to_nothing_else() {
        let node = device(&[Scope::Node]);
        assert!(permit_sub(&node, "nodeComputer").is_ok());
        for kind in ["events", "term", "screenCandidates", "nodecomputer", "nodeComputer ", "node", ""] {
            assert!(permit_sub(&node, kind).is_err(), "{kind:?} is not for an enrolled computer");
        }
        let mixed = device(&[Scope::Node, Scope::Control, Scope::Screen]);
        for kind in ["events", "term", "screenCandidates"] {
            assert!(permit_sub(&mixed, kind).is_err(), "{kind}: a key that is a node is only ever a node");
        }

        let phone = device(&[Scope::Control, Scope::Screen]);
        for kind in ["events", "term", "screenCandidates"] {
            assert!(permit_sub(&phone, kind).is_ok(), "a phone still opens {kind}");
        }
        assert!(permit_sub(&device(&[Scope::Control]), "screenCandidates").is_err(), "screen needs the screen scope");
        assert!(permit_sub(&device(&[Scope::Screen]), "events").is_err(), "events need the control scope");
        assert!(permit_sub(&device(&[Scope::Screen]), "term").is_err(), "a terminal needs the control scope");

        let pairing = Caller::Pairing { key: "k".into() };
        let others = [phone, device(&[Scope::Control]), device(&[Scope::Screen]), device(&[]), Caller::Local, pairing];
        for caller in &others {
            assert!(permit_sub(caller, "nodeComputer").is_err(), "only an enrolled computer links as one");
            assert!(permit_sub(caller, "made-up").is_err());
        }
    }

    #[test]
    fn an_enrollment_code_is_for_one_key_once_and_never_a_phone_code() {
        let mut p = Pairing::default();
        let before = now_ms();
        let issued = p.issue_node(offer_to("mac-key"));
        let lives = issued.expires_at - before;
        assert!((300_000..=301_000).contains(&lives), "an enrollment code lives five minutes, not {lives} ms");
        assert!(p.is_node_code(&issued.code) && p.is_node_code(&issued.code), "checking doesn't use it up");

        // It is not a phone's code...
        assert!(!p.valid(&issued.code));
        assert!(!p.redeem(&issued.code));
        // ...and not for another key, however close.
        for key in ["phone-key", "mac-key ", "mac-ke", "Mac-key", ""] {
            assert_eq!(p.redeem_node(&issued.code, key), None, "{key:?} was not offered this code");
        }
        assert_eq!(p.redeem_node("CAgICAgICAgICAgICAgICA", "mac-key"), None);
        assert_eq!(p.redeem_node("not a code", "mac-key"), None);
        assert!(p.is_node_code(&issued.code), "none of those tries used it up");

        assert_eq!(p.redeem_node(&issued.code, "mac-key"), Some(offer_to("mac-key")));
        assert_eq!(p.redeem_node(&issued.code, "mac-key"), None, "single use");
        assert!(!p.is_node_code(&issued.code));
        assert!(!p.open());
    }

    #[test]
    fn a_phone_code_enrolls_no_computer() {
        let mut p = Pairing::default();
        let phone = p.issue();
        assert!(!p.is_node_code(&phone.code));
        assert_eq!(p.redeem_node(&phone.code, "mac-key"), None);
        assert!(p.valid(&phone.code), "the try doesn't use the phone's code up");
        assert!(p.redeem(&phone.code));
    }

    #[test]
    fn a_new_enrollment_code_replaces_only_the_same_keys_older_one() {
        let mut p = Pairing::default();
        let phone = p.issue();
        let old = p.issue_node(offer_to("mac-a"));
        let other = p.issue_node(offer_to("mac-b"));
        let new = p.issue_node(NodeOffer { key: "mac-a".into(), name: "Renamed Mac".into() });
        assert_ne!(old.code, new.code);
        assert_eq!(p.redeem_node(&old.code, "mac-a"), None, "the older code for that key is gone");
        assert!(p.valid(&phone.code), "the phone's code is untouched");
        assert_eq!(p.redeem_node(&new.code, "mac-b"), None, "each code stays bound to its own key");
        assert_eq!(p.redeem_node(&other.code, "mac-a"), None);
        assert_eq!(p.redeem_node(&other.code, "mac-b"), Some(offer_to("mac-b")));
        assert_eq!(p.redeem_node(&new.code, "mac-a").map(|offer| offer.name), Some("Renamed Mac".to_owned()));
        assert!(p.redeem(&phone.code));
    }

    #[test]
    fn an_expired_enrollment_code_is_refused() {
        let mut p = Pairing::default();
        let issued = p.issue_node(offer_to("mac-key"));
        p.codes[0].expires_at = now_ms() - 1;
        assert!(!p.is_node_code(&issued.code));
        assert_eq!(p.redeem_node(&issued.code, "mac-key"), None, "expired");
        assert!(!p.open());
    }
}
