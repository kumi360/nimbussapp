//! The Mac subset of the computer server. No caller-supplied commands, flags, files or session IDs.
#[cfg(target_os = "macos")]
use super::{Screen, helper::Unresponsive, lock::BADGE_IDLE, refs::Menu, stops::Stop};
#[cfg(target_os = "macos")]
use crate::LockExt;
// Elsewhere only the schemas and checks for a targeted Mac (`computer::remote`) are used.
#[cfg(any(target_os = "macos", test))]
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
#[cfg(target_os = "macos")]
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

/// Each tool: its name, description, required and optional string arguments.
const TOOLS: &[(&str, &str, &[&str], &[&str])] = &[
    ("list_apps", "List running applications.", &[], &[]),
    ("list_windows", "List windows of an app and their window IDs.", &["app"], &[]),
    (
        "get_window_state",
        "Read the accessibility tree of one window (window_id), or with surface \"menubar\" only the app's File > New \
         and Quit items. Use its qualified ref_id for actions. An app without windows: read its menubar and click \
         File > New. After an uncertain delivery, read again before anything else.",
        &["app"],
        &["window_id", "surface"],
    ),
    (
        "click",
        "Press a control by accessibility reference once. Verify the intended result in a fresh window state. \
         set_value may not mark a document edited; clicking a control does. In a save sheet, collapse the \
         disclosure before Save and pick folders by their rows, never by typing paths.",
        &["ref_id"],
        &[],
    ),
    ("set_value", "Set a writable accessibility value directly. Never enter credentials.", &["ref_id", "value"], &[]),
    (
        "open_app",
        "Open an installed app by its name or bundle ID in the background, without bringing it to the front.",
        &["app"],
        &[],
    ),
];

/// Words no menubar reply may carry: the system menu and anything like it is dropped before the projection.
#[cfg(target_os = "macos")]
const SYSTEM_MENU: &[&str] = &[
    "Apple",
    "About This Mac",
    "Sleep",
    "Restart",
    "Shut Down",
    "Lock Screen",
    "Log Out",
    "Force Quit",
    "_aboutThisMacRequested",
];

#[cfg(any(target_os = "macos", test))]
const FAILED: &str = "Computer action failed. Inspect the window before taking another action.";

pub(super) fn offered(name: &str) -> bool {
    TOOLS.iter().any(|t| t.0 == name)
}

pub(super) fn read_only(name: &str) -> bool {
    matches!(name, "list_apps" | "list_windows" | "get_window_state")
}

pub(super) fn tools() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|(name, description, required, optional)| {
            let properties = required
                .iter()
                .chain(optional.iter())
                .map(|key| {
                    let schema = if *key == "surface" {
                        json!({"type":"string","enum":["menubar"]})
                    } else {
                        json!({"type":"string"})
                    };
                    ((*key).to_owned(), schema)
                })
                .collect::<serde_json::Map<_, _>>();
            json!({"name":name,"description":description,"annotations":{"readOnlyHint":read_only(name)},
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
        })
        .collect()
}

/// One app's plain name or bundle ID, never a path, URL, flag or argument: no word of it starts with `-`, nothing
/// leads or trails with a space or dot, and no `.app` bundle file name. The one check for this Mac and for a call sent
/// to another Mac (`computer::remote`); the helper then requires the app to be installed.
pub(super) fn launchable(app: &str) -> bool {
    (1..=128).contains(&app.len())
        && app.chars().all(|c| c.is_alphanumeric() || " .-_&'+()".contains(c))
        && !app.starts_with(['.', ' '])
        && !app.ends_with(['.', ' '])
        && !app.split(' ').any(|word| word.starts_with('-'))
        && !app.contains("..")
        && !app.to_ascii_lowercase().ends_with(".app")
}

/// A ref a snapshot emitted: `@s<snapshot>:e<element>`.
#[cfg(any(target_os = "macos", test))]
fn qualified(ref_id: &str) -> bool {
    ref_id.starts_with("@s") && ref_id.contains(":e") && !ref_id.contains(char::is_whitespace)
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn request(bot: &str, name: &str, mut args: Value) -> Result<Value> {
    let (_, _, required, optional) = TOOLS.iter().find(|t| t.0 == name).context("unsupported computer action")?;
    let given = args.as_object().context("invalid computer arguments")?;
    ensure!(
        given.keys().all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str())),
        "invalid computer arguments"
    );
    ensure!(required.iter().all(|k| given.contains_key(*k)), "missing computer argument");
    for (key, value) in given {
        let value = value.as_str().context("invalid computer argument")?;
        ensure!(value.len() <= 4096 && !value.contains('\0'), "invalid computer argument");
        if key != "value" {
            ensure!(!value.trim().is_empty() && !value.trim_start().starts_with('-'), "invalid computer target");
        }
        match key.as_str() {
            "ref_id" => ensure!(qualified(value), "use a qualified snapshot ref_id"),
            "surface" => ensure!(value == "menubar", "the only surface is \"menubar\""),
            "app" if name == "open_app" => ensure!(launchable(value), "Give an installed app's name or bundle ID."),
            _ => {}
        }
    }
    let tool = match name {
        "get_window_state" => {
            ensure!(
                given.contains_key("window_id") != given.contains_key("surface"),
                "Give either window_id or surface \"menubar\"."
            );
            args["max_depth"] = 30.into();
            args["compact"] = true.into();
            "snapshot"
        }
        "open_app" => "launch",
        other => other,
    };
    Ok(json!({"bot":bot,"name":format!("desktop_{tool}"),"arguments":args}))
}

/// The driver's delivery verdict for an action, on success or failure.
#[cfg(any(target_os = "macos", test))]
fn delivery(reply: &Value) -> Option<String> {
    let envelope = &reply["structuredContent"];
    [&envelope["error"]["disposition"]["delivery"], &envelope["data"]["disposition"]["delivery"]]
        .into_iter()
        .find_map(|d| d.as_str().map(str::to_owned))
}

#[cfg(any(target_os = "macos", test))]
fn result(name: &str, mut reply: Value) -> Result<Value> {
    ensure!(reply["content"].is_array(), "missing computer response");
    let ok = reply["isError"] == false && reply["structuredContent"]["ok"] == true;
    if !matches!(name, "click" | "set_value") {
        ensure!(ok, FAILED);
        return Ok(json!({"content": reply["content"].take()}));
    }
    match delivery(&reply).as_deref() {
        Some("delivered_verified") if ok => Ok(json!({"content": reply["content"].take()})),
        Some(d @ ("delivery_uncertain" | "delivered_unverified")) => Ok(json!({
            "content": [{"type":"text","text":format!(
                "Delivery: {d}. It may or may not have taken effect. Do not repeat it. Read the window again to check."
            )}],
            "structuredContent": {"delivery": d},
        })),
        _ => bail!(FAILED),
    }
}

#[cfg(target_os = "macos")]
const STEP: Duration = Duration::from_secs(10);
/// Launching waits for the app to start.
#[cfg(target_os = "macos")]
const OPEN: Duration = Duration::from_secs(12);
/// The longest the helper's driver accepts.
#[cfg(target_os = "macos")]
const CAP: Duration = Duration::from_secs(15);
/// The most refs one window read registers (the rest fail closed) and the most nodes it walks.
#[cfg(target_os = "macos")]
const MAX_REFS: usize = 5_000;
#[cfg(target_os = "macos")]
const MAX_NODES: usize = 50_000;

/// One computer action by the session holding the computer lock, on this Mac's own bots' clock.
#[cfg(target_os = "macos")]
pub(super) async fn call(screen: &Screen, bot: &str, name: &str, args: Value) -> Result<Value> {
    step(screen, bot, name, args, None).await
}

/// One computer action by the current lock holder: its refs must come from its latest reads, its badge shows
/// first, and a server's step (`deadline`) gets only the time it has left.
#[cfg(target_os = "macos")]
pub(super) async fn step(
    screen: &Screen,
    bot: &str,
    name: &str,
    args: Value,
    deadline: Option<Instant>,
) -> Result<Value> {
    let mut params = request(bot, name, args)?;
    let arguments = &params["arguments"];
    let menubar = name == "get_window_state" && arguments["surface"] == "menubar";
    let app = arguments["app"].as_str().unwrap_or_default();
    let surface = if menubar {
        format!("menubar:{app}")
    } else {
        format!("window:{app}:{}", arguments["window_id"].as_str().unwrap_or_default())
    };
    let link = screen.link()?;
    let generation = screen.generation(link.id);
    let (holder, label) = {
        let c = screen.control.locked();
        let h = c.agent.as_ref().context("Nobody holds this computer for that action.")?;
        (h.session().to_owned(), h.name().to_owned())
    };
    if let Some(stop) = screen.stop_of(&holder) {
        bail!("{}", stop.refusal());
    }
    if let Some(ref_id) = params["arguments"]["ref_id"].as_str().map(str::to_owned) {
        let (menu, driver) = {
            let refs = screen.refs.locked();
            (refs.check(&holder, &generation, &ref_id)?, refs.driver().context(FAILED)?.to_owned())
        };
        // Only the driver session whose read emitted the ref: the helper refuses it in any other.
        params["driver"] = driver.into();
        if let Some(menu) = menu {
            ensure!(name == "click", "Menu items can only be clicked.");
            params["menu"] = match menu {
                Menu::New => json!({"kind":"new"}),
                Menu::Quit { app, pid } => json!({"kind":"quit","app":app,"pid":pid}),
            };
        }
    }
    show_badge(screen, &link, &holder, &label).await?;
    params["holder"] = holder.clone().into();
    let budget = if name == "open_app" { OPEN } else { STEP };
    let timeout = match deadline {
        Some(deadline) => deadline
            .checked_duration_since(Instant::now())
            .filter(|left| left.as_millis() > 0)
            .context("Computer action expired.")?
            .min(CAP),
        None => budget,
    };
    // A duration, not a timestamp: the helper starts its deadline on its own clock.
    params["timeoutMs"] = u64::try_from(timeout.as_millis()).unwrap_or(15_000).into();
    let reply = {
        let c = screen.control.locked();
        // Stopped or ended while its badge came up: nothing of it reaches the helper (its badge goes below).
        let ended = c.stops.of(&holder).map(Stop::refusal).or_else(|| {
            c.agent
                .as_ref()
                .is_some_and(|h| h.session() == holder && h.released())
                .then_some("This turn gave the computer back before its action ran. Try again.")
        });
        if let Some(why) = ended {
            drop(c);
            screen.end_badge(&holder);
            bail!("{why}");
        }
        ensure!(read_only(name) || c.user.is_none(), "The user took over the screen.");
        ensure!(c.agent.as_ref().is_some_and(|h| h.session() == holder), "Another session took this computer.");
        link.send_request("computer", &params)?
    };
    let mut reply = match link.answer("computer", reply).await {
        Ok(reply) => reply,
        Err(e) => {
            // The helper refused or lost it (the user's Stop, a hidden badge): the next step asks for the badge again.
            {
                let mut c = screen.control.locked();
                if c.badge.as_ref().is_some_and(|(h, _)| *h == holder) {
                    c.badge = None;
                }
            }
            if e.is::<Unresponsive>() {
                screen.cut_link(link.id);
            }
            // The user's Stop arrives before the reply to the action it interrupted: say so, not how it broke off.
            if let Some(stop) = screen.stop_of(&holder) {
                bail!("{}", stop.refusal());
            }
            return Err(e);
        }
    };
    let frontmost = reply.as_object_mut().and_then(|r| r.remove("nimbusFrontmost"));
    let driver = reply.as_object_mut().and_then(|r| r.remove("nimbusDriver"));
    let mut out = if name == "get_window_state" {
        // A read without its driver session registers nothing: its refs could reach another session.
        let driver = driver.as_ref().and_then(Value::as_str).filter(|d| !d.is_empty()).context(FAILED)?;
        let (out, refs) = if menubar {
            project_menubar(&reply)?
        } else {
            let refs = window_refs(&reply["structuredContent"]["data"]["tree"]);
            (result(name, reply)?, refs)
        };
        screen.refs.locked().remember(&holder, &generation, driver, surface, refs);
        out
    } else {
        result(name, reply)?
    };
    {
        let mut c = screen.control.locked();
        if let Some((shown, at)) = c.badge.as_mut()
            && *shown == holder
        {
            *at = Instant::now();
        }
    }
    if let (Some(f), Some(content)) = (frontmost, out["content"].as_array_mut()) {
        let side = |key: &str| f[key].as_str().unwrap_or("none").to_owned();
        content.push(json!({"type":"text","text":format!(
            "Frontmost app before: {}; after: {}.", side("before"), side("after")
        )}));
    }
    Ok(out)
}

/// Shows `holder`'s badge unless it already shows and was used within [`BADGE_IDLE`]; the helper plays the warning
/// first and refuses `computer` without it.
#[cfg(target_os = "macos")]
async fn show_badge(screen: &Screen, link: &super::helper::Link, holder: &str, name: &str) -> Result<()> {
    let shown = screen.control.locked().badge.as_ref().is_some_and(|(h, at)| h == holder && at.elapsed() < BADGE_IDLE);
    if !shown {
        let begun = match link.send_request("deviceBegin", &json!({"holder":holder,"name":name})) {
            Ok(reply) => link.answer("deviceBegin", reply).await,
            Err(e) => Err(e),
        };
        if let Err(e) = begun {
            let mut c = screen.control.locked();
            if c.badge.as_ref().is_some_and(|(h, _)| h == holder) {
                c.badge = None;
            }
            return Err(e.context("Couldn't show that a bot is using this Mac."));
        }
    }
    screen.control.locked().badge = Some((holder.to_owned(), Instant::now()));
    Ok(())
}

/// Every qualified ref a window read emitted, never a menubar's (only its projection may press menus).
#[cfg(target_os = "macos")]
fn window_refs(tree: &Value) -> HashMap<String, Option<Menu>> {
    let mut refs = HashMap::new();
    let mut stack = vec![tree];
    let mut walked = 0;
    while let Some(node) = stack.pop() {
        walked += 1;
        if walked > MAX_NODES || refs.len() >= MAX_REFS {
            break;
        }
        if matches!(node["role"].as_str(), Some("menubar" | "menu bar")) {
            continue;
        }
        if let Some(ref_id) = node["ref_id"].as_str().filter(|r| qualified(r)) {
            refs.insert(ref_id.to_owned(), None);
        }
        if let Some(children) = node["children"].as_array() {
            stack.extend(children);
        }
    }
    refs
}

/// A menu item the projection may offer: enabled, pressable, a leaf, exactly `name`, with a qualified ref.
#[cfg(target_os = "macos")]
fn pressable(item: &Value, name: &str) -> Option<String> {
    let leaf = item.get("children").is_none_or(|c| c.as_array().is_some_and(Vec::is_empty));
    let enabled = !item["states"].as_array().is_some_and(|s| s.iter().any(|v| v == "disabled"));
    let clicks = item["available_actions"].as_array().is_some_and(|a| a.iter().any(|v| v == "Click"));
    if !(item["role"] == "menuitem" && item["name"] == name && leaf && enabled && clicks) {
        return None;
    }
    item["ref_id"].as_str().filter(|r| qualified(r)).map(str::to_owned)
}

/// The single direct item `name` in the single menu of menubar item `top`.
#[cfg(target_os = "macos")]
fn only_item(top: &Value, name: &str) -> Option<String> {
    let [menu] = top["children"].as_array()?.as_slice() else { return None };
    if menu["role"] != "menu" {
        return None;
    }
    let found = menu["children"].as_array()?.iter().filter(|c| c["name"] == name).collect::<Vec<_>>();
    let [item] = found.as_slice() else { return None };
    pressable(item, name)
}

/// The menubar read as only File > New and the app menu's Quit <App>, by exact direct path. The Apple menu and
/// everything else never reach the model. Quit only when the helper bound the read to one running process
/// (`nimbusTarget.pid`): it may then press it in that process alone.
#[cfg(target_os = "macos")]
fn project_menubar(reply: &Value) -> Result<(Value, HashMap<String, Option<Menu>>)> {
    ensure!(reply["isError"] == false && reply["structuredContent"]["ok"] == true, FAILED);
    let top = reply["structuredContent"]["data"]["tree"]["children"].as_array().context(FAILED)?;
    let mut items = vec![];
    let mut refs = HashMap::new();
    let menus = top.iter().skip(1).filter(|t| t["role"] == "menuitem");
    let target = reply["nimbusTarget"]["pid"].as_u64().and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0);
    if let Some(pid) = target
        && let Some(app) = top.get(1).filter(|t| t["role"] == "menuitem")
        && let Some(title) = app["name"].as_str()
        && !title.is_empty()
        && !SYSTEM_MENU.iter().any(|word| title.contains(word))
    {
        let quit = format!("Quit {title}");
        if let Some(ref_id) = only_item(app, &quit) {
            items.push(json!({"menu":title,"name":quit,"ref_id":ref_id}));
            refs.insert(ref_id, Some(Menu::Quit { app: title.to_owned(), pid }));
        }
    }
    let files = menus.filter(|t| t["name"] == "File").collect::<Vec<_>>();
    if let [file] = files.as_slice()
        && let Some(ref_id) = only_item(file, "New")
    {
        items.push(json!({"menu":"File","name":"New","ref_id":ref_id}));
        refs.insert(ref_id, Some(Menu::New));
    }
    let data = json!({"command":"snapshot","ok":true,"data":{"surface":"menubar","items":items}});
    Ok((json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data}), refs))
}

#[cfg(test)]
mod tests;
