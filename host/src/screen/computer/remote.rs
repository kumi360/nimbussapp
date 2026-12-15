//! A bot's `computer` call on another Mac enrolled with this server (`target`): checks, the user's consent and one
//! step through `remote::nodes`. Nothing runs here, and an explicit target never falls back to this computer.
//!
//! Order (NB-003 §F): the turn runs → no ceiling holds the bot → the Mac's session is the one this turn began on → a
//! decision of this turn on that session, or auto-approve in a turn the person typed → otherwise a card. A denial
//! stands for the rest of the turn. Everything is checked again after the card, before the step leaves.

use super::super::agent_desktop as mac;
use super::{bot_allowed, looks_only};
use crate::agent::bot::{Approval, Cmd};
use crate::chat::own_action::{APPROVAL_TIMEOUT, MAX_CARD_DETAIL};
use crate::hub::Hub;
use crate::hub::computer_turns::{Decision, TurnOrigin, TurnRef};
use crate::store::is_node_target;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::time::Instant;

pub(super) const LIST_COMPUTERS: &str = "list_computers";
const TARGET: &str = "target";

/// The `target` of a call, taken out of `args`: only a call without the key runs here. A present `target` must be a
/// well-formed computer id; `null`, an empty or malformed one is refused, never run here instead.
pub(super) fn take_target(args: &mut Value) -> Result<Option<String>> {
    let Some(target) = args.as_object_mut().and_then(|a| a.remove(TARGET)) else {
        return Ok(None);
    };
    match target {
        Value::String(id) if is_node_target(&id) => Ok(Some(id)),
        _ => bail!("`target` must be an id from list_computers; leave it out to use this computer. Nothing was run."),
    }
}

/// Adds the Mac tools' optional `target` and `list_computers` to this computer's `tools` (only those that look, for a
/// plan thread). Elsewhere than a Mac, a Mac tool named like a local one replaces it only while Macs are enrolled, and
/// then needs its `target`; an untargeted call still runs the local tool.
pub(super) fn merge_tools(hub: &Hub, tools: &mut Vec<Value>, looks: bool) {
    let enrolled = hub.nodes.list(hub).ok().and_then(|v| v.as_array().map(|a| !a.is_empty())).unwrap_or(false);
    for mut tool in mac::tools() {
        let Some(name) = tool["name"].as_str().map(str::to_owned) else {
            continue;
        };
        if looks && !mac::read_only(&name) {
            continue;
        }
        let local = tools.iter().position(|t| t["name"] == name.as_str());
        if cfg!(target_os = "macos") {
            // The same schemas here: each takes an optional `target`.
            if let Some(i) = local {
                add_target(&mut tools[i], false);
            }
            continue;
        }
        if !enrolled {
            continue;
        }
        add_target(&mut tool, true);
        match local {
            Some(i) => tools[i] = tool,
            None => tools.push(tool),
        }
    }
    tools.push(list_computers_tool());
}

/// Adds `target` to `tool`'s input schema, `required` when only another Mac runs it.
fn add_target(tool: &mut Value, required: bool) {
    let schema = &mut tool["inputSchema"];
    schema["properties"][TARGET] = json!({
        "type": "string",
        "description": "Run this on another Mac: its id from list_computers. Leave out to use this computer."
    });
    if required && let Some(list) = schema["required"].as_array_mut() {
        list.push(TARGET.into());
    }
}

fn list_computers_tool() -> Value {
    json!({
        "name": LIST_COMPUTERS,
        "description": "List the Macs enrolled with this server that you can operate: each one's `id` (pass it as \
            `target`), name, whether it is online and ready, and whether it approves your requests by itself. The \
            user approves the first step on a Mac in each request, unless they chose Always allow on it. A \
            windowless app: open its File > New from get_window_state's `surface: \"menubar\"`. After an uncertain \
            delivery, read the window again before acting.",
        "annotations": {"readOnlyHint": true},
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
    })
}

/// `list_computers`: the enrolled Macs, for a bot with computer use on.
pub(super) fn list_computers(hub: &Hub, bot: &str) -> Result<Value> {
    bot_allowed(hub, bot)?;
    let list = hub.nodes.list(hub)?;
    Ok(json!({"content": [{"type": "text", "text": list.to_string()}]}))
}

/// One enrolled Mac as `list_computers` shows it.
struct Mac {
    name: String,
    auto_approve: bool,
}

/// The enrolled Mac `target` (its id, never a name).
fn find(hub: &Hub, target: &str) -> Result<Mac> {
    let list = hub.nodes.list(hub)?;
    let mac = list.as_array().into_iter().flatten().find(|m| m["id"] == target);
    let mac = mac.ok_or_else(|| anyhow!("No enrolled Mac has the id `{target}`. Call list_computers for the ids."))?;
    Ok(Mac {
        name: mac["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(target).to_owned(),
        auto_approve: mac["autoApprove"] == true,
    })
}

/// Runs `name` for `bot` on the enrolled Mac `target`.
pub(super) async fn call(hub: &Arc<Hub>, bot: &str, name: &str, target: &str, args: Value) -> Result<Value> {
    if !mac::offered(name) {
        bail!("unknown computer tool `{name}` on another Mac");
    }
    if !mac::read_only(name) && looks_only(hub, bot) {
        bail!("A plan thread may only look at the computer: `{name}` would change something.");
    }
    if name == "open_app" {
        check_app(&args)?;
    }
    let turn = admitted(hub, bot)?;
    let mac = find(hub, target)?;
    let generation = hub.nodes.generation(target)?;
    if !hub.computer_turns.same_session(bot, &turn.key, target, &generation) {
        bail!(
            "{} reconnected or restarted during this request, so earlier steps there have an unknown outcome. Ask the \
             user to send the request again.",
            mac.name
        );
    }
    if hub.nodes.is_stopped(target, &turn.key) {
        bail!("The user stopped computer use on {} for this request. Nothing was sent.", mac.name);
    }
    // The enrollment an Always allow on the card is for: saved only once everything below holds, and only for it.
    let always = match hub.computer_turns.decision(bot, &turn.key, target) {
        Some(Decision::Denied) => {
            bail!("The user declined computer use on {} for this request. Nothing was sent.", mac.name)
        }
        Some(Decision::Allowed { generation: allowed }) if allowed == generation => None,
        _ if persons(hub, bot, &turn) && mac.auto_approve => None,
        _ => {
            let enrollment = hub.store.node_enrollment(target)?;
            let approval = ask(hub, bot, &turn, target, &mac.name, &generation, name, &args).await?;
            (approval == Approval::Always).then_some(enrollment)
        }
    };
    // A wait may have changed anything: the step leaves only if all still holds.
    still_running(hub, bot, &turn)?;
    if hub.nodes.is_stopped(target, &turn.key) {
        bail!("The user stopped computer use on {} for this request. Nothing was sent.", mac.name);
    }
    let still = match hub.computer_turns.decision(bot, &turn.key, target) {
        Some(Decision::Allowed { generation: allowed }) => allowed == generation,
        Some(Decision::Denied) => false,
        None => persons(hub, bot, &turn) && find(hub, target).is_ok_and(|m| m.auto_approve),
    };
    let changed =
        || anyhow!("{} changed while waiting for approval. Nothing was sent; read the window again.", mac.name);
    if !still || hub.nodes.generation(target)? != generation {
        return Err(changed());
    }
    // Always allow is kept only for an answer that sends this step, and only for the enrollment it was asked on.
    if let Some(enrollment) = always
        && !hub.store.keep_device_auto_approve(&enrollment)?
    {
        return Err(changed());
    }
    hub.nodes.step(target, &generation, &turn.key, name, args).await
}

/// `bot`'s running turn, when it may use a computer now: its switches are on and no ceiling holds it.
fn admitted(hub: &Hub, bot: &str) -> Result<TurnRef> {
    bot_allowed(hub, bot)?;
    let turn = hub
        .computer_turn(bot)
        .ok_or_else(|| anyhow!("Computer use on another Mac works only while this bot's turn runs."))?;
    if hub.ceilings.holds(bot) {
        bail!(
            "Computer use on another Mac isn't available in this turn: it works on text from a computer the user \
             trusts less. Tell the user what you would do instead."
        );
    }
    Ok(turn)
}

/// Whether Always allow may answer for the user in `turn`: the person typed it, and nothing else joined it since
/// (`ComputerTurns::join`), read now rather than when the call began.
fn persons(hub: &Hub, bot: &str, turn: &TurnRef) -> bool {
    turn.origin == TurnOrigin::Person && hub.computer_turns.origin(bot, &turn.key) == Some(TurnOrigin::Person)
}

/// After a wait: `turn` must still be `bot`'s running turn, not ended or stopped, with its switches on and no ceiling.
/// Never starts a turn of its own (unlike [`admitted`]), so an ended turn can't be replaced by a fresh one here.
fn still_running(hub: &Hub, bot: &str, turn: &TurnRef) -> Result<()> {
    if *turn.ended.borrow() || !hub.computer_turns.is_current(bot, &turn.key) {
        return Err(ended());
    }
    bot_allowed(hub, bot)?;
    if hub.ceilings.holds(bot) {
        bail!("Computer use on another Mac stopped being available in this turn. Nothing was sent.");
    }
    Ok(())
}

fn ended() -> anyhow::Error {
    anyhow!("The request ended before the step was sent. Nothing was sent.")
}

/// Only an installed app's name or bundle ID, by the same check the Mac runs (`agent_desktop::launchable`): no path,
/// URL, flag or argument, and nothing else rides along.
fn check_app(args: &Value) -> Result<()> {
    let plain = args["app"].as_str().is_some_and(mac::launchable) && args.as_object().is_some_and(|a| a.len() == 1);
    if !plain {
        bail!("open_app takes only an installed app's name or bundle ID.");
    }
    Ok(())
}

/// Asks the user on a card in `bot`'s chat whether `name` may run on `mac`, until the turn ends or the card times out:
/// the allowing answer, recorded for this turn. Saves nothing for the Mac; the caller keeps Always allow only once the
/// step is about to leave ([`call`]).
#[expect(clippy::too_many_arguments, reason = "one card's whole context")]
async fn ask(
    hub: &Hub,
    bot: &str,
    turn: &TurnRef,
    target: &str,
    mac: &str,
    generation: &str,
    name: &str,
    args: &Value,
) -> Result<Approval> {
    let bot_name = hub.store.bot(bot).ok().flatten().map_or_else(|| bot.to_owned(), |row| row.config.name);
    let title = format!("Use {mac}");
    let detail = clip(&format!("{bot_name} wants to run {name} on {mac}: {args}"));
    let (reply, answer) = oneshot::channel();
    hub.send_cmd(bot, Cmd::ApproveComputer { title, detail, mac: mac.to_owned(), reply })?;
    let mut ended_rx = turn.ended.clone();
    let answer = tokio::select! {
        answer = tokio::time::timeout_at(Instant::now() + APPROVAL_TIMEOUT, answer) => answer,
        _ = ended_rx.wait_for(|ended| *ended) => return Err(ended()),
    };
    let decided = |decision| hub.computer_turns.decide(bot, &turn.key, target, decision);
    let allowed = Decision::Allowed { generation: generation.to_owned() };
    match answer {
        Ok(Ok(approval @ (Approval::Once | Approval::Always))) => {
            // A late answer, for a turn that ended meanwhile.
            if !decided(allowed.clone()) {
                return Err(ended());
            }
            // What stands now: a denial on another card of this request wins, and this answer then allows nothing
            // and saves nothing for the Mac.
            match hub.computer_turns.decision(bot, &turn.key, target) {
                Some(Decision::Denied) => {
                    bail!("The user declined computer use on {mac} for this request. Nothing was sent.")
                }
                Some(standing) if standing == allowed => {}
                _ => bail!("{mac} changed while waiting for approval. Nothing was sent; read the window again."),
            }
            Ok(approval)
        }
        Ok(Ok(Approval::Deny)) => {
            decided(Decision::Denied);
            bail!("The user declined computer use on {mac}. Nothing was sent.")
        }
        Ok(Err(_)) => bail!("The approval card for {mac} closed unanswered. Nothing was sent."),
        Err(_) => bail!("The user didn't answer the approval card for {mac} in time. Nothing was sent."),
    }
}

/// `text` cut to what an approval card shows.
fn clip(text: &str) -> String {
    let mut out = String::new();
    let mut units = 0;
    for c in text.chars() {
        units += c.len_utf16();
        if units > MAX_CARD_DETAIL - 1 {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}
