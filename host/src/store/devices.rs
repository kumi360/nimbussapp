//! Authorized devices and their push and Live Activity tickets.

use super::{Store, logged, now_ms};
use crate::LockExt;
use crate::remote::crypto;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where an authorized device came from (wire values `local` / `account`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DeviceSource {
    /// Paired with the QR code shown on this computer.
    Local,
    /// Approved here for a signed-in account; kept alive by a lease the cloud renews.
    Account,
}

/// What a device may do (wire values `control` / `screen` / `node`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Control,
    Screen,
    /// An enrolled client Mac this server's bots may operate; it can do nothing else here.
    Node,
}

/// The ID a server shows for an enrolled computer: the existing install ID (`crypto::computer_id`,
/// `SHA-256(pub)[0..16]` base64url) of its device key, which is enrolled with this server only. Empty for a
/// key that isn't 32 bytes of base64url, which [`is_node_target`] never accepts.
pub fn node_target(key: &str) -> String {
    crypto::unb64_n::<32>(key).map_or_else(|_| String::new(), |k| crypto::computer_id(&k))
}

/// Whether `target` has the shape of a [`node_target`]: canonical base64url of exactly 16 bytes.
pub fn is_node_target(target: &str) -> bool {
    crypto::unb64_n::<16>(target).is_ok_and(|raw| crypto::b64(&raw) == target)
}

/// One enrollment of a computer (`Scope::Node`): its key and when that enrollment was made. A computer removed and
/// enrolled again is another enrollment, even with the same key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeEnrollment {
    key: String,
    created_at: i64,
}

/// How a device stands with accounts (columns `account`, `no_account`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceAccount {
    /// Paired before devices recorded their account (2.36.0): it stays when this computer joins its first account.
    Unrecorded,
    /// Paired signed out (docs/plans/optional-sign-in.md): it goes when this computer joins an account.
    SignedOut,
    /// Let in for this account (a Clerk user ID).
    Of(String),
}

/// One row of the authorized-device table (spec §4.3).
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub key: String,
    pub name: String,
    pub platform: String,
    pub source: DeviceSource,
    #[serde(skip)]
    pub grant_id: Option<String>,
    pub scopes: Vec<Scope>,
    pub lease_until: Option<i64>,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
    #[serde(skip)]
    pub account: DeviceAccount,
}

/// A push ticket with the device's push key (§6.7) and account context.
pub struct PushTicket {
    pub ticket: String,
    pub push_key: Option<String>,
    pub ctx: Option<String>,
}

const DEVICE_COLS: &str =
    "key, name, platform, source, grant_id, scopes, lease_until, created_at, last_seen_at, account, no_account";

/// A device with its push and Live Activity tickets; the number of device rows removed.
fn delete_device(tx: &rusqlite::Transaction, key: &str) -> rusqlite::Result<usize> {
    let n = tx.execute("DELETE FROM devices WHERE key = ?1", [key])?;
    tx.execute("DELETE FROM push_tickets WHERE device_key = ?1", [key])?;
    tx.execute("DELETE FROM activity_tickets WHERE device_key = ?1", [key])?;
    Ok(n)
}

fn row_device(r: &rusqlite::Row) -> rusqlite::Result<Device> {
    let source: String = r.get(3)?;
    let scopes: String = r.get(5)?;
    Ok(Device {
        key: r.get(0)?,
        name: r.get(1)?,
        platform: r.get(2)?,
        // Unknown values grant nothing: an unreadable source is an account device (leased),
        // unreadable scopes are none.
        source: serde_json::from_value(Value::String(source)).unwrap_or(DeviceSource::Account),
        grant_id: r.get(4)?,
        scopes: serde_json::from_str(&scopes).unwrap_or_default(),
        lease_until: r.get(6)?,
        created_at: r.get(7)?,
        last_seen_at: r.get(8)?,
        account: match (r.get(9)?, r.get(10)?) {
            (Some(account), _) => DeviceAccount::Of(account),
            (None, true) => DeviceAccount::SignedOut,
            (None, false) => DeviceAccount::Unrecorded,
        },
    })
}

impl Store {
    pub fn device(&self, key: &str) -> Option<Device> {
        let c = self.db.locked();
        let row = c.query_row(&format!("SELECT {DEVICE_COLS} FROM devices WHERE key = ?1"), [key], row_device);
        logged("device", row.optional()).flatten()
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let c = self.db.locked();
        let mut st = c.prepare(&format!("SELECT {DEVICE_COLS} FROM devices ORDER BY created_at"))?;
        Ok(st.query_map([], row_device)?.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds (or, for a key paired again, refreshes) an authorized device. A computer enrolled again in place
    /// (`Scope::Node` only) is another enrollment ([`NodeEnrollment`]): its `created_at` moves past the earlier one's
    /// even when both fall in the same millisecond, so nothing saved for the earlier enrollment applies to it. Every
    /// other device keeps the `created_at` it was first paired with.
    pub fn put_device(&self, d: &Device) -> Result<()> {
        let (account, no_account) = match &d.account {
            DeviceAccount::Unrecorded => (None, false),
            DeviceAccount::SignedOut => (None, true),
            DeviceAccount::Of(account) => (Some(account.as_str()), false),
        };
        let c = self.db.locked();
        c.execute(
            "INSERT INTO devices(key, name, platform, source, grant_id, scopes, lease_until, created_at, account, no_account)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(key) DO UPDATE SET name = ?2, platform = ?3, source = ?4, grant_id = ?5,
               scopes = ?6, lease_until = ?7, account = ?9, no_account = ?10, auto_approve = 0,
               created_at = CASE WHEN ?6 = ?11 THEN MAX(?8, created_at + 1) ELSE created_at END",
            params![
                d.key,
                d.name,
                d.platform,
                serde_json::to_value(d.source)?.as_str(),
                d.grant_id,
                serde_json::to_string(&d.scopes)?,
                d.lease_until,
                d.created_at,
                account,
                no_account,
                serde_json::to_string(&[Scope::Node])?
            ],
        )?;
        Ok(())
    }

    /// The enrolled computers (`Scope::Node` only), oldest first.
    pub fn node_devices(&self) -> Result<Vec<Device>> {
        Ok(self.devices()?.into_iter().filter(|d| d.scopes == [Scope::Node]).collect())
    }

    /// Whether the owner always allows computer use on this enrolled computer (by device key).
    pub fn device_auto_approve(&self, key: &str) -> bool {
        let c = self.db.locked();
        let row = c.query_row("SELECT auto_approve FROM devices WHERE key = ?1", [key], |r| r.get::<_, bool>(0));
        logged("device auto-approve", row.optional()).flatten().unwrap_or(false)
    }

    /// The enrollment of the computer shown as `target` ([`node_target`]), as it stands now.
    pub fn node_enrollment(&self, target: &str) -> Result<NodeEnrollment> {
        anyhow::ensure!(is_node_target(target), "That isn't a computer ID from list_computers.");
        self.node_devices()?
            .into_iter()
            .find(|d| node_target(&d.key) == target)
            .map(|d| NodeEnrollment { key: d.key, created_at: d.created_at })
            .ok_or_else(|| anyhow::anyhow!("That computer isn't enrolled with this server."))
    }

    /// Turns Always allow on or off for the enrolled computer shown as `target` ([`node_target`]), for the
    /// enrollment it has now only: an error, and nothing saved, when it was removed or enrolled again meanwhile.
    pub fn set_device_auto_approve(&self, target: &str, on: bool) -> Result<()> {
        let enrollment = self.node_enrollment(target)?;
        anyhow::ensure!(
            self.save_device_auto_approve(&enrollment, on)?,
            "That computer was removed or enrolled again just now. Check list_computers and try again."
        );
        Ok(())
    }

    /// Turns Always allow on for `enrollment` only while it is still that enrollment of a computer: false, and nothing
    /// saved, when the computer was removed since, or removed and enrolled again.
    pub fn keep_device_auto_approve(&self, enrollment: &NodeEnrollment) -> Result<bool> {
        self.save_device_auto_approve(enrollment, true)
    }

    /// Saves Always allow as `on` in one conditional update, only while the row is still `enrollment` of a computer
    /// (same key, same `created_at`, `Scope::Node` only); whether it was saved.
    fn save_device_auto_approve(&self, enrollment: &NodeEnrollment, on: bool) -> Result<bool> {
        let node = serde_json::to_string(&[Scope::Node])?;
        let saved = self.db.locked().execute(
            "UPDATE devices SET auto_approve = ?4 WHERE key = ?1 AND created_at = ?2 AND scopes = ?3",
            params![enrollment.key, enrollment.created_at, node, on],
        )?;
        Ok(saved == 1)
    }

    /// Removes a device with its push and Live Activity tickets; false when it wasn't there.
    pub fn remove_device(&self, key: &str) -> Result<bool> {
        let mut c = self.db.locked();
        let tx = c.transaction()?;
        let n = delete_device(&tx, key)?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// The computer changed the account it belongs to: every device let in for another account goes, with its
    /// tickets. `None`: it left its account, and all go. Devices paired before devices recorded their account
    /// stay only with `keep_unrecorded` (a computer joining its first account keeps the phones it had).
    /// Returns the removed keys.
    pub fn keep_devices_of(&self, account: Option<&str>, keep_unrecorded: bool) -> Result<Vec<String>> {
        self.remove_devices_where(
            "(account IS NULL AND NOT ?2) OR (account IS NOT NULL AND account IS NOT ?1)",
            params![account, keep_unrecorded],
        )
    }

    /// This computer joined an account: the phones that paired with no account go, with their tickets. Returns the
    /// removed keys.
    pub fn drop_no_account_devices(&self) -> Result<Vec<String>> {
        self.remove_devices_where("no_account", [])
    }

    /// Removes the devices matching `condition`, with their tickets, as one change. Returns the removed keys.
    fn remove_devices_where(&self, condition: &str, params: impl rusqlite::Params) -> Result<Vec<String>> {
        let mut c = self.db.locked();
        let tx = c.transaction()?;
        let gone: Vec<String> = {
            let mut st = tx.prepare(&format!("SELECT key FROM devices WHERE {condition}"))?;
            st.query_map(params, |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for key in &gone {
            delete_device(&tx, key)?;
        }
        tx.commit()?;
        Ok(gone)
    }

    /// A phone that paired with no account now brings this computer into `account`, so it stays when the computer joins.
    pub fn set_device_account(&self, key: &str, account: &str) -> Result<()> {
        self.db
            .locked()
            .execute("UPDATE devices SET account = ?2, no_account = 0 WHERE key = ?1", params![key, account])?;
        Ok(())
    }

    /// Extends an account device's lease (the cloud still lists its grant).
    pub fn set_lease(&self, key: &str, until: i64) -> Result<()> {
        let c = self.db.locked();
        c.execute("UPDATE devices SET lease_until = ?2 WHERE key = ?1", params![key, until])?;
        Ok(())
    }

    pub fn touch_device(&self, key: &str) -> Result<()> {
        let c = self.db.locked();
        c.execute("UPDATE devices SET last_seen_at = ?2 WHERE key = ?1", params![key, now_ms()])?;
        Ok(())
    }

    pub fn add_push_ticket(
        &self,
        ticket: &str,
        device_key: &str,
        push_key: Option<&str>,
        ctx: Option<&str>,
        name: &str,
    ) -> Result<()> {
        let mut c = self.db.locked();
        let tx = c.transaction()?;
        // Relay tickets use a random nonce; registering again must replace this device's old ticket.
        tx.execute("DELETE FROM push_tickets WHERE device_key = ?1", [device_key])?;
        tx.execute(
            "INSERT INTO push_tickets(ticket, device_key, push_key, ctx, name, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(ticket) DO UPDATE SET device_key = ?2, push_key = ?3, ctx = ?4, name = ?5",
            params![ticket, device_key, push_key, ctx, name, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Stops alerts to a device (its notification switch is off, or it signed out); Live Activity tickets stay.
    pub fn remove_push_tickets(&self, device_key: &str) -> Result<()> {
        let c = self.db.locked();
        c.execute("DELETE FROM push_tickets WHERE device_key = ?1", [device_key])?;
        Ok(())
    }

    /// As `remove_push_tickets`, for the tickets a device registered up to `until` (ms): a newer one came after it
    /// signed back in.
    pub fn remove_push_tickets_until(&self, device_key: &str, until: i64) -> Result<()> {
        let c = self.db.locked();
        c.execute("DELETE FROM push_tickets WHERE device_key = ?1 AND created_at <= ?2", params![device_key, until])?;
        Ok(())
    }

    pub fn remove_push_ticket(&self, ticket: &str) -> Result<()> {
        let c = self.db.locked();
        // If the newest ticket for an identity is dead or superseded, do not fall back
        // to its older rows on the next delivery. A concurrently replaced ticket is untouched.
        c.execute(
            "DELETE FROM push_tickets WHERE device_key = (SELECT device_key FROM push_tickets WHERE ticket = ?1)
             AND rowid <= (SELECT rowid FROM push_tickets WHERE ticket = ?1)",
            [ticket],
        )?;
        c.execute("DELETE FROM activity_tickets WHERE ticket = ?1", [ticket])?;
        Ok(())
    }

    pub fn push_tickets(&self) -> Vec<PushTicket> {
        let c = self.db.locked();
        let rows = c.prepare("SELECT ticket, push_key, ctx FROM push_tickets WHERE rowid IN (SELECT MAX(rowid) FROM push_tickets GROUP BY device_key) ORDER BY rowid").and_then(|mut st| {
            st.query_map([], |r| Ok(PushTicket { ticket: r.get(0)?, push_key: r.get(1)?, ctx: r.get(2)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()
        });
        logged("push tickets", rows).unwrap_or_default()
    }

    pub fn add_activity_ticket(&self, ticket: &str, bot_id: &str, device_key: &str) -> Result<()> {
        let mut c = self.db.locked();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM activity_tickets WHERE device_key = ?1 AND bot_id = ?2", params![device_key, bot_id])?;
        tx.execute(
            "INSERT INTO activity_tickets(ticket, bot_id, device_key, created_at) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(ticket) DO UPDATE SET bot_id = ?2, device_key = ?3",
            params![ticket, bot_id, device_key, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn activity_tickets(&self, bot_id: &str) -> Vec<String> {
        let c = self.db.locked();
        let rows = c
            .prepare("SELECT ticket FROM activity_tickets WHERE bot_id = ?1 AND rowid IN (SELECT MAX(rowid) FROM activity_tickets GROUP BY bot_id, device_key)")
            .and_then(|mut st| st.query_map([bot_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>());
        logged("activity tickets", rows).unwrap_or_default()
    }

    pub fn remove_activity_ticket(&self, bot_id: &str, device_key: &str) -> Result<()> {
        self.db.locked().execute(
            "DELETE FROM activity_tickets WHERE bot_id = ?1 AND device_key = ?2",
            params![bot_id, device_key],
        )?;
        Ok(())
    }

    /// Forgets a bot's Live Activity tickets (its activity ended); returns them.
    pub fn take_activity_tickets(&self, bot_id: &str) -> Vec<String> {
        let tickets = self.activity_tickets(bot_id);
        if let Err(error) = self.db.locked().execute("DELETE FROM activity_tickets WHERE bot_id = ?1", [bot_id]) {
            tracing::warn!(error = format!("{error:#}"), bot = bot_id, "couldn't forget Live Activity tickets");
        }
        tickets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_store;

    #[test]
    fn removing_a_device_drops_its_tickets() {
        let s = temp_store();
        let d = Device {
            key: "dk1".into(),
            name: "Phone".into(),
            platform: "ios".into(),
            source: DeviceSource::Local,
            grant_id: None,
            scopes: vec![Scope::Control, Scope::Screen],
            lease_until: None,
            created_at: 1,
            last_seen_at: None,
            account: DeviceAccount::Unrecorded,
        };
        s.put_device(&d).unwrap();
        s.put_device(&Device { key: "dk2".into(), ..d.clone() }).unwrap();
        s.add_push_ticket("t1", "dk1", Some("pk"), Some("local"), "Phone").unwrap();
        s.add_push_ticket("t2", "dk2", None, None, "Phone").unwrap();
        s.add_activity_ticket("a1", "b1", "dk1").unwrap();
        s.add_activity_ticket("a2", "b1", "dk2").unwrap();
        let got = s.device("dk1").unwrap();
        assert_eq!((got.source, got.scopes), (DeviceSource::Local, vec![Scope::Control, Scope::Screen]));

        assert!(s.remove_device("dk1").unwrap());
        assert!(!s.remove_device("dk1").unwrap());
        assert!(s.device("dk1").is_none());
        assert_eq!(s.push_tickets().iter().map(|t| t.ticket.as_str()).collect::<Vec<_>>(), ["t2"]);
        assert_eq!(s.activity_tickets("b1"), ["a2"]);
        assert_eq!(s.take_activity_tickets("b1"), ["a2"]);
        assert_eq!(s.activity_tickets("b1").len(), 0);
    }

    #[test]
    fn only_latest_ticket_is_used_before_an_existing_phone_reregisters() {
        let s = temp_store();
        s.db.locked().execute_batch(
            "INSERT INTO push_tickets(ticket, device_key, created_at) VALUES('old', 'phone', 1), ('new', 'phone', 2), ('other', 'phone2', 3);
             INSERT INTO activity_tickets(ticket, bot_id, device_key, created_at) VALUES('old-a', 'bot', 'phone', 1), ('new-a', 'bot', 'phone', 2);"
        ).unwrap();
        let tickets = s.push_tickets();
        assert_eq!(tickets.len(), 2);
        assert!(!tickets.iter().any(|ticket| ticket.ticket == "old"));
        assert_eq!(s.activity_tickets("bot"), ["new-a"]);
        s.remove_push_ticket("new").unwrap();
        assert_eq!(s.push_tickets().iter().map(|ticket| ticket.ticket.as_str()).collect::<Vec<_>>(), ["other"]);
    }

    #[test]
    fn ending_one_phone_activity_preserves_other_bots_and_phones() {
        let s = temp_store();
        s.add_activity_ticket("one", "bot", "phone").unwrap();
        s.add_activity_ticket("two", "bot", "other-phone").unwrap();
        s.add_activity_ticket("three", "other-bot", "phone").unwrap();
        s.remove_activity_ticket("bot", "phone").unwrap();
        assert_eq!(s.activity_tickets("bot"), ["two"]);
        assert_eq!(s.activity_tickets("other-bot"), ["three"]);
        s.remove_activity_ticket("bot", "phone").unwrap();
        assert_eq!(s.activity_tickets("bot"), ["two"]);
    }

    #[test]
    fn registration_replaces_old_keys_and_activity_tokens_for_one_device_only() {
        let s = temp_store();
        s.add_push_ticket("old", "phone", None, Some("local"), "Phone").unwrap();
        s.add_push_ticket("other", "other-phone", Some("other-key"), Some("local"), "Other").unwrap();
        s.add_push_ticket("new", "phone", Some("new-key"), Some("local"), "Phone").unwrap();
        let tickets = s.push_tickets();
        assert_eq!(tickets.len(), 2);
        assert!(!tickets.iter().any(|t| t.ticket == "old"));
        assert_eq!(tickets.iter().find(|t| t.ticket == "new").unwrap().push_key.as_deref(), Some("new-key"));
        s.add_activity_ticket("old-activity", "bot", "phone").unwrap();
        s.add_activity_ticket("new-activity", "bot", "phone").unwrap();
        s.add_activity_ticket("other-bot", "bot2", "phone").unwrap();
        assert_eq!(s.activity_tickets("bot"), ["new-activity"]);
        s.remove_push_ticket("new-activity").unwrap();
        assert_eq!(s.activity_tickets("bot").len(), 0);
        assert_eq!(s.activity_tickets("bot2"), ["other-bot"]);
    }

    // MARK: enrolled computers (NB-003)

    /// A well-formed device key that differs per `n`.
    fn mac_key(n: u8) -> String {
        crypto::b64(&[n; 32])
    }

    fn row(key: &str, name: &str, scopes: &[Scope]) -> Device {
        Device {
            key: key.to_owned(),
            name: name.to_owned(),
            platform: "macos".into(),
            source: DeviceSource::Local,
            grant_id: None,
            scopes: scopes.to_vec(),
            lease_until: None,
            created_at: 1,
            last_seen_at: None,
            account: DeviceAccount::SignedOut,
        }
    }

    #[test]
    fn only_devices_with_the_node_scope_alone_are_enrolled_computers() {
        let s = temp_store();
        s.put_device(&row(&mac_key(1), "Studio Mac", &[Scope::Node])).unwrap();
        s.put_device(&Device { created_at: 2, ..row(&mac_key(2), "Travel Mac", &[Scope::Node]) }).unwrap();
        s.put_device(&row("phone", "Phone", &[Scope::Control, Scope::Screen])).unwrap();
        s.put_device(&row(&mac_key(3), "Mixed", &[Scope::Node, Scope::Control])).unwrap();
        s.put_device(&row(&mac_key(4), "Nothing", &[])).unwrap();
        let nodes = s.node_devices().unwrap();
        let names: Vec<&str> = nodes.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Studio Mac", "Travel Mac"], "only the two, oldest first");
        assert_eq!(s.devices().unwrap().len(), 5);

        // The scope is stored and sent as `node`, and comes back as what it was.
        assert_eq!(serde_json::to_value(Scope::Node).unwrap(), "node");
        assert_eq!(serde_json::from_str::<Scope>("\"node\"").unwrap(), Scope::Node);
        let got = s.device(&mac_key(1)).unwrap();
        assert_eq!((got.scopes.as_slice(), &got.account), ([Scope::Node].as_slice(), &DeviceAccount::SignedOut));
        assert_eq!(serde_json::to_value(&got).unwrap()["scopes"], serde_json::json!(["node"]));
    }

    #[test]
    fn a_computers_id_is_the_install_id_of_its_key() {
        let (a, b) = (mac_key(1), mac_key(2));
        let id = node_target(&a);
        assert_eq!(id, crypto::computer_id(&[1; 32]));
        assert_eq!(id, node_target(&a), "the same key is the same computer");
        assert_ne!(id, node_target(&b));
        assert!(is_node_target(&id) && is_node_target(&node_target(&b)));

        // A key that isn't 32 bytes of base64url has no ID.
        let (longer, short, long) = (format!("{a}A"), crypto::b64(&[1; 31]), crypto::b64(&[1; 33]));
        for key in ["", "not-a-key", "dk1", &a[1..], longer.as_str(), short.as_str(), long.as_str()] {
            assert_eq!(node_target(key), "", "{key:?}");
        }
        // And nothing but 16 bytes of base64url, written the one canonical way, has the shape of an ID.
        let (longer, padded, loose) = (format!("{id}A"), format!("{id}=="), format!("{}B", &id[..id.len() - 1]));
        let not_ids = ["", "Studio Mac", a.as_str(), &id[1..], longer.as_str(), padded.as_str(), loose.as_str()];
        for target in not_ids {
            assert!(!is_node_target(target), "{target:?}");
        }
        assert!(!is_node_target(&"+".repeat(id.len())), "base64url only");
    }

    #[test]
    fn always_allow_is_off_until_set_for_one_computer_and_off_again_when_it_enrolls_again() {
        let s = temp_store();
        let (a, b) = (mac_key(1), mac_key(2));
        s.put_device(&row(&a, "Studio Mac", &[Scope::Node])).unwrap();
        s.put_device(&row(&b, "Travel Mac", &[Scope::Node])).unwrap();
        assert!(!s.device_auto_approve(&a) && !s.device_auto_approve(&b), "off by default");
        assert!(!s.device_auto_approve("nobody"));

        s.set_device_auto_approve(&node_target(&a), true).unwrap();
        assert!(s.device_auto_approve(&a));
        assert!(!s.device_auto_approve(&b), "one Mac's Always allow is not another's");
        s.set_device_auto_approve(&node_target(&a), true).unwrap();
        assert!(s.device_auto_approve(&a), "setting it twice leaves it on");
        s.set_device_auto_approve(&node_target(&b), true).unwrap();
        s.set_device_auto_approve(&node_target(&a), false).unwrap();
        assert!(!s.device_auto_approve(&a) && s.device_auto_approve(&b));

        // Enrolling the same key again asks the owner again, whatever else stays the same.
        s.put_device(&row(&b, "Travel Mac", &[Scope::Node])).unwrap();
        assert!(!s.device_auto_approve(&b), "enrolling again turns Always allow off");

        // Removing a Mac takes its Always allow with it, also for the same key enrolling later.
        s.set_device_auto_approve(&node_target(&b), true).unwrap();
        assert!(s.remove_device(&b).unwrap());
        assert!(!s.device_auto_approve(&b));
        assert!(s.set_device_auto_approve(&node_target(&b), true).is_err(), "a removed Mac has no setting");
        s.put_device(&row(&b, "Travel Mac", &[Scope::Node])).unwrap();
        assert!(!s.device_auto_approve(&b));
    }

    #[test]
    fn always_allow_is_only_for_an_enrolled_computer_named_by_its_id() {
        let s = temp_store();
        let (mac, phone, mixed) = (mac_key(1), mac_key(2), mac_key(3));
        s.put_device(&row(&mac, "Studio Mac", &[Scope::Node])).unwrap();
        s.put_device(&row(&phone, "Phone", &[Scope::Control, Scope::Screen])).unwrap();
        s.put_device(&row(&mixed, "Mixed", &[Scope::Node, Scope::Control])).unwrap();

        // Not an ID at all: the key, the name, nothing, a pattern.
        for target in [mac.as_str(), "Studio Mac", "", "*", "%"] {
            let why = s.set_device_auto_approve(target, true).unwrap_err().to_string();
            assert!(why.contains("computer ID"), "{target:?}: {why}");
        }
        // An ID, but of no enrolled computer: a stranger, a phone, a device that is more than a node.
        for target in [node_target(&mac_key(9)), node_target(&phone), node_target(&mixed)] {
            let why = s.set_device_auto_approve(&target, true).unwrap_err().to_string();
            assert!(why.contains("isn't enrolled"), "{target}: {why}");
        }
        for key in [&mac, &phone, &mixed] {
            assert!(!s.device_auto_approve(key), "none of those turned anything on");
        }
        // The enrollment a card is asked on is found the same way, so no card is ever asked for any of them.
        assert!(s.node_enrollment(&mac).unwrap_err().to_string().contains("computer ID"));
        assert!(s.node_enrollment(&node_target(&phone)).unwrap_err().to_string().contains("isn't enrolled"));
        assert!(s.node_enrollment(&node_target(&mixed)).unwrap_err().to_string().contains("isn't enrolled"));
    }

    #[test]
    fn an_always_allow_answer_is_kept_only_for_the_enrollment_it_was_asked_on() {
        let s = temp_store();
        let (a, b) = (mac_key(1), mac_key(2));
        s.put_device(&row(&a, "Studio Mac", &[Scope::Node])).unwrap();
        s.put_device(&row(&b, "Travel Mac", &[Scope::Node])).unwrap();
        let asked = s.node_enrollment(&node_target(&a)).unwrap();
        assert_eq!(asked, NodeEnrollment { key: a.clone(), created_at: 1 });
        assert!(s.keep_device_auto_approve(&asked).unwrap());
        assert!(s.device_auto_approve(&a) && !s.device_auto_approve(&b), "only the Mac it was asked on");
        assert!(s.keep_device_auto_approve(&asked).unwrap(), "keeping it twice leaves it on");

        // Removed since: there is nothing to keep it for.
        assert!(s.remove_device(&a).unwrap());
        assert!(!s.keep_device_auto_approve(&asked).unwrap());
        assert!(!s.device_auto_approve(&a));

        // Removed and enrolled again later with the same key: another enrollment, which nobody was asked about.
        s.put_device(&Device { created_at: 2, ..row(&a, "Studio Mac", &[Scope::Node]) }).unwrap();
        assert!(!s.keep_device_auto_approve(&asked).unwrap());
        assert!(!s.device_auto_approve(&a), "an answer to the old card turns nothing on");
        let again = s.node_enrollment(&node_target(&a)).unwrap();
        assert_ne!(again, asked);
        assert!(s.keep_device_auto_approve(&again).unwrap());
        assert!(s.device_auto_approve(&a) && !s.device_auto_approve(&b));
    }

    #[test]
    fn an_always_allow_answer_is_not_kept_for_a_device_that_is_no_longer_only_a_computer() {
        let s = temp_store();
        let a = mac_key(1);
        s.put_device(&row(&a, "Studio Mac", &[Scope::Node])).unwrap();
        let asked = s.node_enrollment(&node_target(&a)).unwrap();
        let more_or_less: [&[Scope]; 3] = [&[Scope::Node, Scope::Control], &[Scope::Control, Scope::Screen], &[]];
        for scopes in more_or_less {
            s.put_device(&row(&a, "Studio Mac", scopes)).unwrap();
            assert!(!s.keep_device_auto_approve(&asked).unwrap(), "{scopes:?}");
            assert!(!s.device_auto_approve(&a), "{scopes:?}");
        }
    }

    /// Enrolling again asks the owner again (plan NB-003: "Upsert resets `auto_approve`"), so an Always allow answered
    /// on a card from before it must not turn the setting back on. That holds too when the Mac enrolled again in
    /// place, without being removed first, which is what a second enrollment of an enrolled key does.
    #[test]
    fn an_always_allow_answer_from_before_a_mac_enrolled_again_in_place_is_not_kept() {
        let s = temp_store();
        let a = mac_key(1);
        s.put_device(&row(&a, "Studio Mac", &[Scope::Node])).unwrap();
        let asked = s.node_enrollment(&node_target(&a)).unwrap();
        s.set_device_auto_approve(&node_target(&a), true).unwrap();

        s.put_device(&Device { created_at: 2, ..row(&a, "Studio Mac", &[Scope::Node]) }).unwrap();
        assert!(!s.device_auto_approve(&a), "enrolling again turned Always allow off");
        assert!(!s.keep_device_auto_approve(&asked).unwrap(), "the card was for the earlier enrollment");
        assert!(!s.device_auto_approve(&a), "and its answer leaves Always allow off");
        assert_ne!(s.node_enrollment(&node_target(&a)).unwrap(), asked, "enrolling again is another enrollment");
    }
}
