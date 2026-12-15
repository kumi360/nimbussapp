//! Phones and accounts: push/activity registration, pairing, devices, cloud access and claims.

use super::devices::{Caller, NodeOffer};
use super::str_arg;
use crate::LockExt;
use crate::hub::{BotStatus, Hub};
use crate::remote::cloud::TokenChange;
use crate::remote::crypto;
use crate::store::{DeviceSource, Scope, node_target};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::ops::ControlFlow;
use std::sync::Arc;

pub(super) async fn call(hub: &Arc<Hub>, caller: &Caller, method: &str, b: Value) -> Result<ControlFlow<Value, Value>> {
    Ok(ControlFlow::Break(match method {
        "registerDevice" => {
            let ticket = str_arg(&b, "ticket")?;
            if let Some(relay) = b["relay"].as_str().filter(|r| r.starts_with("https://")) {
                hub.store.kv_set("relay_url", relay.trim_end_matches('/'))?;
            }
            let push_key = b["pushKey"].as_str();
            if let Some(k) = push_key {
                crypto::check_kem_public(&crypto::unb64(k)?).context("`pushKey` must be an X-Wing key")?;
            }
            let name = b["name"].as_str().unwrap_or("iPhone");
            hub.store.add_push_ticket(ticket, caller.device_key(), push_key, b["ctx"].as_str(), name)?;
            json!({})
        }
        "unregisterDevice" => {
            hub.store.remove_push_tickets(caller.device_key())?;
            json!({})
        }
        "registerActivity" => {
            let bot_id = str_arg(&b, "botId")?;
            let row = hub.store.bot(bot_id)?.filter(|row| !row.deleted).ok_or_else(|| anyhow!("unknown bot"))?;
            hub.store.add_activity_ticket(str_arg(&b, "ticket")?, bot_id, caller.device_key())?;
            // Registration can finish after the task does. Send the current state immediately: the chat's, with
            // its work in the background.
            let state =
                if row.config.is_group() { hub.group_runtime(&row.config) } else { hub.outside_runtime(&row.config) };
            // A send is acknowledged before its actor necessarily starts. An unanswered user
            // message must not end the activity as "done" during that window.
            let pending = state.status == BotStatus::Idle
                && hub.store.last_message(bot_id).is_some_and(|message| message.author.is_none());
            if !pending {
                crate::remote::push::live_activity_update(
                    hub,
                    bot_id,
                    &crate::hub::Runtime {
                        status: state.status,
                        started_at: state.started_at,
                        ..crate::hub::Runtime::default()
                    },
                );
            }
            json!({})
        }
        "unregisterActivity" => {
            hub.store.remove_activity_ticket(str_arg(&b, "botId")?, caller.device_key())?;
            json!({})
        }
        "pairing" => pairing(hub, b["shortCode"] == true).await?,
        "devices" => {
            let connected = hub.connected.locked().clone();
            let devices: Vec<Value> = hub
                .store
                .devices()?
                .into_iter()
                .map(|d| {
                    let mut v = serde_json::to_value(&d).expect("Device is plain data and always serializes");
                    v["connected"] = connected.contains_key(&d.key).into();
                    if d.scopes == [Scope::Node] {
                        v["target"] = node_target(&d.key).into();
                        v["autoApprove"] = hub.store.device_auto_approve(&d.key).into();
                    }
                    v
                })
                .collect();
            json!({"devices": devices})
        }
        "revokeDevice" => revoke(hub, str_arg(&b, "key")?)?,
        // The owner's desktop app, over its pinned SSH connection, offering this server to one of its Macs.
        "deviceOffer" => device_offer(hub, &b).await?,
        "setDeviceAutoApprove" => {
            let on = b["on"].as_bool().ok_or_else(|| anyhow!("`on` is required"))?;
            // Turning Always allow on is the person's own act in the signed Nimbus app here (`desktop_origin`); a
            // bearer token (the CLI, scripts, agents, a remote SSH management connection) may only turn it off.
            if on && !(matches!(caller, Caller::Local) && super::desktop_origin::signed_desktop()) {
                bail!(
                    "Only the Nimbus app on this computer can turn on Always allow for a Mac: choose Always allow on \
                     its card in the Nimbus chat here. Nothing changed."
                );
            }
            hub.store.set_device_auto_approve(str_arg(&b, "id")?, on)?;
            json!({})
        }
        // A device leaving on its own (deleting the account, starting over): the same as revoking it at the computer.
        "forgetDevice" => revoke(hub, caller.device_key())?,
        "accessRequests" => json!({"requests": hub.cloud.requests_json()}),
        "pairingRequests" => json!({"requests": hub.pairing_requests.json()}),
        // `codync-host pair` waits until its code is used.
        "pairingCodeOpen" => json!({"open": hub.pairing.locked().valid(str_arg(&b, "code")?)}),
        "decidePairing" => {
            let approve = b["approve"].as_bool().ok_or_else(|| anyhow!("`approve` is required"))?;
            crate::remote::pairing_requests::decide(hub, str_arg(&b, "requestId")?, approve, b["join"].as_bool())?;
            json!({})
        }
        "decideAccessRequest" => {
            let approve = b["approve"].as_bool().ok_or_else(|| anyhow!("`approve` is required"))?;
            let id = str_arg(&b, "requestId")?;
            crate::remote::cloud::decide(hub, id, approve, crate::remote::cloud::Approval::Code).await?;
            json!({})
        }
        "unclaim" => {
            crate::remote::cloud::unclaim(hub).await?;
            json!({})
        }
        "cloudStatus" => serde_json::to_value(hub.cloud.status())?,
        "setCloud" => {
            let enabled = b["enabled"].as_bool().ok_or_else(|| anyhow!("`enabled` is required"))?;
            serde_json::to_value(crate::remote::cloud::set_cloud(hub, enabled)?)?
        }
        "setCloudUrl" => {
            let url = match &b["url"] {
                Value::Null => None,
                Value::String(url) => Some(url.as_str()),
                _ => bail!("`url` must be a string"),
            };
            let token = TokenChange::from_json(b.get("token"))?;
            serde_json::to_value(crate::remote::cloud::set_cloud_url(hub, url, token)?)?
        }
        "setApproval" => {
            let approval = serde_json::from_value(b["approval"].clone()).context("`approval` is code or auto")?;
            serde_json::to_value(crate::remote::cloud::set_approval(hub, approval)?)?
        }
        "setAssistants" => {
            let on = b["enabled"].as_bool().ok_or_else(|| anyhow!("`enabled` is required"))?;
            serde_json::to_value(crate::chat::team::assistant::set_enabled(hub, on)?)?
        }
        // An account name, not access: any paired device may rename or forget one (as a computer's name).
        "renameAssistant" => {
            crate::remote::assistants::rename(hub, str_arg(&b, "clientId")?, str_arg(&b, "name")?).await?
        }
        "forgetAssistant" => crate::remote::assistants::forget(hub, str_arg(&b, "clientId")?).await?,
        "claimSign" => {
            let (claim_id, nonce, user_id) = (str_arg(&b, "claimId")?, str_arg(&b, "nonce")?, str_arg(&b, "userId")?);
            crate::remote::owner::sign_claim(hub, claim_id, nonce, user_id).await?
        }
        // The phones the desktop app's Add to account would remove, for its warning.
        "joinWouldRemove" => {
            json!({"names": crate::remote::owner::removed_by_joining(hub, str_arg(&b, "userId")?, "")})
        }
        // A paired phone bringing this computer into its account (hello's `canJoinAccount`).
        "joinAccount" => {
            let (claim_id, nonce) = (str_arg(&b, "claimId")?, str_arg(&b, "nonce")?);
            crate::remote::owner::join_from_phone(hub, caller.device_key(), &b["certificate"], claim_id, nonce).await?
        }
        _ => return Ok(ControlFlow::Continue(b)),
    }))
}

/// Removes a device, and its cloud grant when it was approved through the account.
fn revoke(hub: &Arc<Hub>, key: &str) -> Result<Value> {
    let device = hub.store.device(key).ok_or_else(|| anyhow!("unknown device"))?;
    hub.revoke_device(key)?;
    if let Some(grant) = device.grant_id.filter(|_| device.source == DeviceSource::Account) {
        tokio::spawn(crate::remote::cloud::revoke_grant(hub.clone(), grant));
    }
    Ok(json!({}))
}

/// What a client Mac needs to enroll with this server: its pinned identity, the addresses to dial and, unless the
/// Mac's key is already enrolled, a one-time code bound to that key. Only a server in no account enrolls Macs.
async fn device_offer(hub: &Arc<Hub>, b: &Value) -> Result<Value> {
    let computer_id = hub.identity.computer_id();
    if str_arg(b, "computerId")? != computer_id {
        bail!("This is a different server than the one this Mac pinned. Check the SSH profile.");
    }
    let key = str_arg(b, "deviceKey")?;
    let raw = crypto::unb64_n::<32>(key).map_err(|_| anyhow!("`deviceKey` must be a 32-byte key"))?;
    if crypto::b64(&raw) != key {
        bail!("`deviceKey` must be a 32-byte key");
    }
    let name = str_arg(b, "name")?.trim();
    if name.is_empty() || name.chars().count() > 100 {
        bail!("`name` must be 1 to 100 characters");
    }
    if crate::remote::owner::owner(&hub.store).is_some() {
        bail!("This server is in an account, so it can't enroll computers.");
    }
    let port = hub.port;
    // Shells out to `tailscale`: keep it off the async workers.
    let urls: Vec<String> = tokio::task::spawn_blocking(move || crate::service::addresses(port))
        .await?
        .into_iter()
        .filter(|url| !url.contains("://127.") && !url.contains("://localhost") && !url.contains("://[::1]"))
        .collect();
    let mut offer = json!({
        "computerId": computer_id,
        "protocol": crate::remote::nodes::PROTOCOL,
        "signKey": hub.identity.sign_pub_b64(),
        "name": crate::remote::managed::computer_name(&hub.store),
        "urls": urls,
    });
    if hub.store.device(key).is_some_and(|d| d.scopes == [Scope::Node]) {
        offer["enrolled"] = true.into();
        return Ok(offer);
    }
    let offered = NodeOffer { key: key.to_owned(), name: name.to_owned() };
    let issued = hub.pairing.locked().issue_node(offered);
    hub.auth_changed();
    offer["code"] = issued.code.into();
    offer["expiresAt"] = issued.expires_at.into();
    Ok(offer)
}

/// A new one-time pairing code and the QR that carries it (§4.1).
async fn pairing(hub: &Arc<Hub>, short_code: bool) -> Result<Value> {
    let port = hub.port;
    // Shells out to `tailscale`: keep it off the async workers.
    let urls = tokio::task::spawn_blocking(move || crate::service::addresses(port)).await?;
    let cloud = crate::remote::cloud::url(&hub.store);
    if urls.is_empty() && cloud.is_none() {
        bail!("No network address a phone could reach, and the Codync cloud is off.");
    }
    let issued = hub.pairing.locked().issue();
    hub.auth_changed();
    // A computer in no account connects to the relay for as long as this code lives.
    hub.cloud.relay_wake.notify_one();
    let url = crate::service::pairing_url(&crate::service::PairingQr {
        name: &crate::remote::managed::computer_name(&hub.store),
        computer_id: &hub.identity.computer_id(),
        sign_key: &hub.identity.sign_pub_b64(),
        code: &issued.code,
        urls: &urls,
        cloud: cloud.as_deref(),
    });
    // Asked for (`codync-host pair`): a code to type instead of scanning, when the Codync cloud can hold the link.
    let short_code = if short_code {
        crate::remote::short_code::register(hub, &url, issued.expires_at)
            .await
            .inspect_err(|e| tracing::info!(error = format!("{e:#}"), "no short pairing code"))
            .ok()
    } else {
        None
    };
    Ok(json!({"pairingUrl": url, "urls": urls, "expiresAt": issued.expires_at, "shortCode": short_code}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::identity::Identity;
    use crate::store::{Device, DeviceAccount, Scope, Store};

    #[tokio::test]
    async fn a_device_forgets_only_itself() {
        let dir = std::env::temp_dir().join(format!("codync-forget-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("t.db")).unwrap();
        let hub = Hub::new(store, "test".into(), Identity::load_or_create(&dir).unwrap(), "token".into(), 0);
        let phone = Device {
            key: "me".into(),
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
        hub.store.put_device(&phone).unwrap();
        hub.store.put_device(&Device { key: "other".into(), ..phone.clone() }).unwrap();
        hub.store.add_push_ticket("t1", "me", None, None, "Phone").unwrap();
        let me = Caller::Device { key: "me".into(), scopes: phone.scopes.clone() };

        assert!(call(&hub, &me, "forgetDevice", json!({"key": "other"})).await.unwrap().is_break());
        assert!(hub.store.device("me").is_none());
        assert!(hub.store.device("other").is_some(), "only the caller's own device goes");
        assert!(hub.store.push_tickets().is_empty());
        assert!(call(&hub, &me, "forgetDevice", json!({})).await.is_err(), "already gone");
        let _ = std::fs::remove_dir_all(dir);
    }
}
