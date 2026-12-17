//! The Mac driver subset: the NB-002 cases it came with, and NB-003 pass/fail #21 and #24 to #27.
//!
//! Proof levels, none of which is the release path:
//! - unit: `request`, `result`, `tools`, `project_menubar` and `window_refs` on values shaped like the driver's.
//! - fake helper (`mac::step_*`): `step` against an in-process helper link that answers from the same values. No
//!   helper process, no agent-desktop, no Accessibility: what the helper itself refuses is proven elsewhere.
//!
//! The fake speaks the helper's side of the contract as `screen/mod.rs` states it: every `computer` answer carries
//! `nimbusDriver`, a menubar read carries `nimbusTarget {pid}` only when bound to one running process, and a ref
//! action whose `driver` is not the serving session is refused. That the Swift helper binds the right process and
//! refuses the right session is its own proof, not this file's.
//!
//! Two payloads come from the tester's probes of agent-desktop 1.3.1 / schema 2.6:
//! - `click_070`: `070-desktop_click.json`'s `result`, byte for byte.
//! - `menubar_031`: `031-desktop_snapshot.json`'s `result` with its real envelope, top-level menus, refs and native
//!   ids. Trimmed: most of Recent Items, Services, Open Recent and the Edit to Help menus (one stand-in item each);
//!   the account name in "Log Out …" is replaced by `tester`.
use super::*;

/// NB-003 #24: none of these reaches the model, in `structuredContent` or in `content[0].text`.
#[cfg(target_os = "macos")]
const FORBIDDEN: &[&str] = &[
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

/// What else only the raw menubar carries.
#[cfg(target_os = "macos")]
const LEAKS: &[&str] = &["_NS:", "native_id", "Requested", "Recent Items", "System Settings", "Keep Windows", "Open"];

const FAILED_TEXT: &str = "Computer action failed. Inspect the window before taking another action.";

/// The snapshot id of probe 031.
#[cfg(target_os = "macos")]
const SNAP: &str = "s1zqvtjk9yzbsv";

#[cfg(target_os = "macos")]
fn r(snap: &str, element: u32) -> String {
    format!("@{snap}:e{element}")
}

#[cfg(target_os = "macos")]
fn native(value: &str) -> Value {
    json!({"kind":"ax_identifier","value":value})
}

/// An enabled leaf menu item as the probe shows one.
#[cfg(target_os = "macos")]
fn item(snap: &str, name: &str, element: u32, id: &str) -> Value {
    json!({
        "available_actions":["Click"],"name":name,"native_id":native(id),"ref_id":r(snap, element),"role":"menuitem"
    })
}

#[cfg(target_os = "macos")]
fn disabled(mut item: Value) -> Value {
    item["states"] = json!(["disabled"]);
    item
}

/// A separator: a nameless disabled item, in app menus with a native id.
#[cfg(target_os = "macos")]
fn separator(snap: &str, element: u32, id: Option<&str>) -> Value {
    let mut line = disabled(json!({"available_actions":["Click"],"ref_id":r(snap, element),"role":"menuitem"}));
    if let Some(id) = id {
        line["native_id"] = native(id);
    }
    line
}

/// A menubar title, or an item with a submenu: a `menuitem` whose only child is the `menu` of the same name.
#[cfg(target_os = "macos")]
fn menu(snap: &str, name: &str, element: u32, ids: (Option<&str>, Option<&str>), items: Vec<Value>) -> Value {
    let mut inner = json!({"children":Value::Array(items),"name":name,"role":"menu"});
    let mut title = json!({"available_actions":["Click"],"name":name,"ref_id":r(snap, element),"role":"menuitem"});
    if let Some(id) = ids.0 {
        title["native_id"] = native(id);
    }
    if let Some(id) = ids.1 {
        inner["native_id"] = native(id);
    }
    title["children"] = json!([inner]);
    title
}

/// A driver snapshot answer in its real envelope: `content[0].text` is `structuredContent` as text.
#[cfg(target_os = "macos")]
fn snapshot_reply(snap: &str, ref_count: u32, tree: Value) -> Value {
    let mut structured = json!({
        "command":"snapshot",
        "data":{"app":"TextEdit","complete":true,"ref_count":ref_count,"snapshot_id":snap},
        "ok":true,
        "version":"2.6"
    });
    // After `snapshot_id`, where the driver has it.
    structured["data"]["tree"] = tree;
    json!({
        "_meta":{"io.modelcontextprotocol/serverInfo":{"name":"agent-desktop","version":"1.3.1"}},
        "content":[{"text":structured.to_string(),"type":"text"}],
        "isError":false,
        "resultType":"complete",
        "structuredContent":structured
    })
}

#[cfg(target_os = "macos")]
fn apple_menu(s: &str) -> Value {
    let recent = menu(
        s,
        "Recent Items",
        8,
        (Some("_recentsRequested:"), None),
        vec![
            disabled(json!({"available_actions":["Click"],"name":"Applications","ref_id":r(s, 9),"role":"menuitem"})),
            item(s, "Calculator", 10, "_recentItemRequested:"),
            item(s, "TextEdit", 28, "_recentItemRequested:"),
            item(s, "Clear Menu", 55, "_clearRecentItemsRequested:"),
        ],
    );
    menu(
        s,
        "Apple",
        1,
        (None, None),
        vec![
            item(s, "About This Mac", 2, "_aboutThisMacRequested:"),
            item(s, "System Information", 3, "_systemInformationRequested:"),
            separator(s, 4, None),
            item(s, "System Settings\u{2026}, 2 updates", 5, "_systemSettingsRequested:"),
            item(s, "App Store\u{2026}, 5 updates", 6, "_appStoreRequested:"),
            separator(s, 7, None),
            recent,
            separator(s, 56, None),
            item(s, "Force Quit\u{2026}", 57, "_forceQuitPanelRequested:"),
            item(s, "Force Quit TextEdit", 58, "_forceQuitRequested:"),
            separator(s, 59, None),
            item(s, "Sleep", 60, "_sleepRequested:"),
            item(s, "Restart\u{2026}", 61, "_restartRequested:"),
            item(s, "Restart", 62, "_restartNowRequested:"),
            item(s, "Shut Down\u{2026}", 63, "_shutDownRequested:"),
            item(s, "Shut Down", 64, "_shutDownNowRequested:"),
            separator(s, 65, None),
            item(s, "Lock Screen", 66, "_lockScreenRequested:"),
            item(s, "Log Out tester\u{2026}", 67, "_logOutRequested:"),
            item(s, "Log Out tester", 68, "_logOutNowRequested:"),
            separator(s, 69, None),
        ],
    )
}

#[cfg(target_os = "macos")]
fn app_menu(s: &str) -> Value {
    let services = menu(
        s,
        "Services",
        75,
        (Some("_NS:849"), Some("_NS:853")),
        vec![item(s, "Services Settings\u{2026}", 84, "_configureServicesMenu:")],
    );
    menu(
        s,
        "TextEdit",
        70,
        (Some("_NS:839"), Some("_NS:843")),
        vec![
            item(s, "About TextEdit", 71, "_NS:212"),
            separator(s, 72, Some("_NS:847")),
            item(s, "Settings\u{2026}", 73, "_NS:509"),
            separator(s, 74, Some("_NS:848")),
            services,
            separator(s, 85, Some("_NS:858")),
            item(s, "Hide TextEdit", 86, "_NS:516"),
            item(s, "Hide Others", 87, "_NS:530"),
            disabled(item(s, "Show All", 88, "_NS:536")),
            separator(s, 89, Some("_NS:859")),
            item(s, "Quit TextEdit", 90, "_NS:523"),
            item(s, "Quit and Keep Windows", 91, "NSAlternateQuitMenuItem"),
        ],
    )
}

#[cfg(target_os = "macos")]
fn file_menu(s: &str) -> Value {
    let open_recent = menu(s, "Open Recent", 95, (Some("_NS:869"), Some("_NS:873")), vec![separator(s, 96, None)]);
    menu(
        s,
        "File",
        92,
        (Some("_NS:861"), Some("_NS:865")),
        vec![
            item(s, "New", 93, "_NS:345"),
            item(s, "Open\u{2026}", 94, "_NS:332"),
            open_recent,
            separator(s, 116, None),
            disabled(item(s, "Print\u{2026}", 117, "_NS:417")),
        ],
    )
}

/// The menubar of an app with no window open, as probe 031 read it (see the module note for what is trimmed).
#[cfg(target_os = "macos")]
fn menubar_031(s: &str) -> Value {
    let rest = [
        ("Edit", 118, "_NS:887", "_NS:890"),
        ("Format", 192, "_NS:946", "_NS:950"),
        ("View", 266, "_NS:979", "_NS:983"),
        ("Window", 274, "_NS:989", "_NS:993"),
        ("Help", 312, "_NS:999", "_NS:1003"),
    ];
    let mut titles = vec![apple_menu(s), app_menu(s), file_menu(s)];
    for (name, element, title, inner) in rest {
        titles.push(menu(s, name, element, (Some(title), Some(inner)), vec![separator(s, element + 1, None)]));
    }
    snapshot_reply(s, 313, json!({"children":titles,"native_id":native("_NS:834"),"role":"menu"}))
}

/// Probe 070's `result`: an `AXOpen` press whose effect the driver could not verify. `isError` is true and `ok` false,
/// yet the click may have happened.
fn click_070() -> Value {
    serde_json::from_str(
        r#"{"_meta": {"io.modelcontextprotocol/serverInfo": {"name": "agent-desktop", "version": "1.3.1"}}, "content": [{"text": "{\"command\":\"click\",\"error\":{\"code\":\"ACTION_FAILED\",\"details\":{\"ax_error\":-25205,\"operation\":\"AXOpen\"},\"disposition\":{\"delivery\":\"delivery_uncertain\",\"retry\":\"unsafe\"},\"message\":\"AXOpen did not establish a verifiable effect; mutation outcome is uncertain\",\"suggestion\":\"Inspect the target state with a fresh snapshot before deciding whether to retry.\"},\"ok\":false,\"version\":\"2.6\"}", "type": "text"}], "isError": true, "resultType": "complete", "structuredContent": {"command": "click", "error": {"code": "ACTION_FAILED", "details": {"ax_error": -25205, "operation": "AXOpen"}, "disposition": {"delivery": "delivery_uncertain", "retry": "unsafe"}, "message": "AXOpen did not establish a verifiable effect; mutation outcome is uncertain", "suggestion": "Inspect the target state with a fresh snapshot before deciding whether to retry."}, "ok": false, "version": "2.6"}}"#,
    )
    .expect("probe 070 is valid JSON")
}

/// An action answer that failed with `delivery` as its verdict (any JSON value).
fn failed_action(delivery: &Value) -> Value {
    json!({
        "content":[{"type":"text","text":"failed"}],
        "isError":true,
        "structuredContent":{
            "command":"click",
            "ok":false,
            "error":{"code":"ACTION_FAILED","disposition":{"delivery":delivery,"retry":"safe"},"message":"failed"}
        }
    })
}

/// Asserts `out` is the non-error answer for an action whose delivery is `delivery`: it names the verdict, tells
/// the model not to repeat the action and to read again.
fn assert_unsure(out: &Value, delivery: &str) {
    assert_ne!(out["isError"], true, "{out}");
    assert_eq!(out["structuredContent"]["delivery"], delivery, "{out}");
    let text = out["content"][0]["text"].as_str().expect("text");
    assert!(text.contains(delivery), "{text}");
    assert!(text.contains("Do not repeat"), "{text}");
    assert!(text.to_lowercase().contains("read"), "{text}");
}

// Inherited from NB-002, unchanged.
#[test]
fn only_semantic_actions_with_fixed_arguments() {
    for name in ["mouse_click", "press", "launch", "batch", "type_login", "focus", "clipboard_set"] {
        assert!(!offered(name));
        assert!(request("a", name, json!({})).is_err());
    }
    for args in [json!({"ref_id":"--headed"}), json!({"ref_id":"@s1:e2","headed":true}), json!({"x":2,"y":4})] {
        assert!(request("a", "click", args).is_err());
    }
    let req = request("a", "get_window_state", json!({"app":"Nimbus","window_id":"w-12"})).unwrap();
    assert_eq!(req["name"], "desktop_snapshot");
    assert_eq!(req["bot"], "a");
    assert!(!read_only("click") && !read_only("set_value"));
}

// Inherited from NB-002. Changed: the exact tool list gains `open_app` (NB-003 Decided 21: the five NB-002 tools plus
// `open_app`; `list_computers` belongs to `computer/remote.rs`). The read-only three are unchanged.
#[test]
fn schemas_bind_the_read_only_policy_to_the_exact_supported_commands() {
    let mut names = vec![];
    for tool in tools() {
        let name = tool["name"].as_str().unwrap().to_owned();
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only(&name));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        names.push(name);
    }
    assert_eq!(names, ["list_apps", "list_windows", "get_window_state", "click", "set_value", "open_app"]);
    assert_eq!(
        names.into_iter().filter(|name| read_only(name)).collect::<Vec<_>>(),
        ["list_apps", "list_windows", "get_window_state"]
    );
    for target in ["e1", "--headed", "  --focus", "@s1:e2 --focus", "@s1:e2\0"] {
        assert!(request("a", "set_value", json!({"ref_id":target,"value":"hello"})).is_err());
    }
    let params = request("a", "set_value", json!({"ref_id":"@s1:e2","value":""})).unwrap();
    assert_eq!(params["arguments"], json!({"ref_id":"@s1:e2","value":""}));
    assert!(request("a", "list_windows", json!({"app":"Nimbus","session":"b"})).is_err());
    assert!(request("a", "list_windows", json!({"app":"a".repeat(4097)})).is_err());
}

// Inherited from NB-002. Changed: an unverified press used to be an error whose text said "Do not repeat". NB-003
// Decided 25 and pass/fail #27 make an uncertain or unverified delivery a non-error result that carries `delivery`,
// because an error told the model nothing had happened. What the case guards is kept: the press alone proves
// nothing, the model is told not to repeat it, and a press without any verdict is still an error.
#[test]
fn ax_press_alone_never_proves_navigation() {
    let mut reply = json!({"isError":false,"content":[],"structuredContent":{"ok":true,"data":{"disposition":{"delivery":"delivered_unverified","retry":"unsafe"}}}});
    for name in ["click", "set_value"] {
        let out = result(name, reply.clone()).unwrap();
        assert_unsure(&out, "delivered_unverified");
    }
    assert!(result("get_window_state", reply.clone()).is_ok());
    assert!(result("click", json!({"content":[],"isError":false,"structuredContent":{"ok":true}})).is_err());
    reply["structuredContent"]["data"]["disposition"]["delivery"] = "delivered_verified".into();
    let out = result("click", reply).unwrap();
    assert!(out["structuredContent"]["delivery"].is_null(), "a verified press is plain: {out}");
}

#[test]
fn the_probes_uncertain_click_is_a_result_that_says_so_not_an_error() {
    let probe = click_070();
    assert_eq!(probe["isError"], true, "the probe's shape: the driver calls it an error");
    assert_eq!(probe["structuredContent"]["ok"], false);
    for name in ["click", "set_value"] {
        let out = result(name, probe.clone()).unwrap_or_else(|e| panic!("{name} must not fail: {e:#}"));
        assert_unsure(&out, "delivery_uncertain");
        assert_eq!(out["structuredContent"], json!({"delivery":"delivery_uncertain"}));
    }
}

#[test]
fn an_action_that_was_not_delivered_denied_or_timed_out_stays_an_error() {
    let verdicts = [
        json!("not_delivered"),
        json!("undelivered"),
        json!("denied"),
        json!("timeout"),
        json!("timed_out"),
        json!("refused"),
        json!("delivered"),
        json!(""),
        json!("DELIVERY_UNCERTAIN"),
        json!("delivery_uncertain "),
        json!("delivered_unverified,delivered_verified"),
        json!(null),
        json!(1),
        json!(true),
        json!(["delivery_uncertain"]),
        json!({"delivery":"delivery_uncertain"}),
    ];
    for name in ["click", "set_value"] {
        for verdict in &verdicts {
            let error = result(name, failed_action(verdict)).expect_err("an error").to_string();
            assert_eq!(error, FAILED_TEXT, "{name} {verdict}");
        }
        // No verdict at all: a permission refusal, a timeout, a missing element.
        for code in ["PERM_DENIED", "TIMEOUT", "ELEMENT_NOT_FOUND", "STALE_REF", "ACTION_FAILED"] {
            let reply = json!({
                "content":[{"type":"text","text":code}],
                "isError":true,
                "structuredContent":{"command":name,"ok":false,"error":{"code":code,"message":code}}
            });
            assert_eq!(result(name, reply).expect_err("an error").to_string(), FAILED_TEXT, "{name} {code}");
        }
        // A failure that claims it was verified is still a failure.
        let mut reply = failed_action(&json!("delivered_verified"));
        assert_eq!(result(name, reply.clone()).expect_err("an error").to_string(), FAILED_TEXT);
        reply["isError"] = false.into();
        assert!(result(name, reply.clone()).is_err(), "ok is still false");
        reply["isError"] = true.into();
        reply["structuredContent"]["ok"] = true.into();
        assert!(result(name, reply).is_err(), "isError is still true");
        // The failure's own verdict wins over one left in `data`.
        let mut reply = failed_action(&json!("not_delivered"));
        reply["structuredContent"]["data"] = json!({"disposition":{"delivery":"delivered_unverified"}});
        assert!(result(name, reply).is_err());
        // No content: nothing to answer with.
        assert!(result(name, json!({"isError":false,"structuredContent":{"ok":true}})).is_err());
    }
}

#[test]
fn a_read_is_never_softened_by_a_delivery_verdict() {
    for name in ["list_apps", "list_windows", "get_window_state", "open_app"] {
        assert_eq!(result(name, click_070()).expect_err("an error").to_string(), FAILED_TEXT, "{name}");
        let error = result(name, failed_action(&json!("delivered_unverified"))).expect_err("an error");
        assert_eq!(error.to_string(), FAILED_TEXT, "{name}");
    }
}

#[test]
fn open_app_takes_an_installed_apps_name_or_bundle_id() {
    assert!(offered("open_app") && !read_only("open_app"));
    let names =
        ["TextEdit", "Calculator", "com.apple.TextEdit", "com.apple.calculator", "Visual Studio Code", "Xcode-beta"];
    for app in names {
        let req = request("mika", "open_app", json!({"app":app})).unwrap_or_else(|e| panic!("{app}: {e:#}"));
        assert_eq!(req["name"], "desktop_launch", "{app}");
        assert_eq!(req["bot"], "mika");
        assert_eq!(req["arguments"]["app"], app);
    }
    let tool = tools().into_iter().find(|t| t["name"] == "open_app").expect("offered");
    assert_eq!(tool["inputSchema"]["required"], json!(["app"]));
    assert_eq!(tool["inputSchema"]["properties"], json!({"app":{"type":"string"}}));
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert_eq!(tool["annotations"]["readOnlyHint"], false);
}

#[test]
fn open_app_never_takes_a_path_a_url_a_flag_or_an_argument() {
    let long = "a".repeat(129);
    let refused = [
        // Paths and bundle file names.
        "/Applications/TextEdit.app",
        "/System/Applications/Calculator.app/Contents/MacOS/Calculator",
        "/bin/sh",
        "~/Applications/Evil.app",
        "~",
        "../Evil",
        "..",
        ".",
        "./TextEdit",
        ".hidden",
        "Applications/TextEdit",
        "Utilities\\Terminal",
        "TextEdit.app",
        "TEXTEDIT.APP",
        "a..b",
        // URLs and schemes.
        "https://example.com",
        "file:///Applications/TextEdit.app",
        "x-apple.systempreferences:com.apple.preference.security",
        "mailto:someone",
        "textedit:",
        "%2Fbin%2Fsh",
        // Flags.
        "-a",
        "--args",
        "-n TextEdit",
        " --background",
        "\t-n",
        "-",
        // Anything a shell or an argument list would split.
        "TextEdit\n--args",
        "TextEdit\0",
        "TextEdit\t-n",
        "TextEdit;rm",
        "TextEdit|cat",
        "$(open)",
        "`open`",
        "a=b",
        "TextEdit\"",
        "*",
        "a,b",
        "<x>",
        // Nothing, or too much.
        "",
        "   ",
        " TextEdit",
        long.as_str(),
    ];
    for app in refused {
        assert!(request("mika", "open_app", json!({"app":app})).is_err(), "{app:?} must be refused");
    }
    for app in [json!(["TextEdit"]), json!(7), json!(null), json!(true), json!({"name":"TextEdit"})] {
        assert!(request("mika", "open_app", json!({"app":app})).is_err(), "{app} must be refused");
    }
    assert!(request("mika", "open_app", json!({})).is_err());
    assert!(request("mika", "open_app", json!("TextEdit")).is_err());
    assert!(request("mika", "open_app", json!(["TextEdit"])).is_err());
    let extras = [
        ("args", json!(["--new"])),
        ("args", json!("--new")),
        ("arguments", json!("--new")),
        ("argv", json!("x")),
        ("flags", json!("-n")),
        ("url", json!("https://example.com")),
        ("path", json!("/Applications/TextEdit.app")),
        ("file", json!("/etc/hosts")),
        ("env", json!("A=B")),
        ("background", json!("false")),
        ("new_instance", json!("true")),
        ("bundle_id", json!("com.apple.TextEdit")),
        ("window_id", json!("w-1")),
        ("surface", json!("menubar")),
        ("ref_id", json!("@s1:e1")),
        ("value", json!("x")),
        ("target", json!("mac-1")),
    ];
    for (key, value) in extras {
        let mut args = json!({"app":"TextEdit"});
        args[key] = value;
        assert!(request("mika", "open_app", args).is_err(), "`{key}` must be refused");
    }
}

/// A name is one app's name. Nothing in it reads as a flag, and trailing space never hides a bundle file name.
#[test]
fn open_app_names_that_only_look_plain_are_refused() {
    let disguised = [
        "TextEdit --args -x",
        "TextEdit -n",
        "TextEdit -W",
        "Calculator --new",
        "Safari --args https",
        "TextEdit.app ",
        "TextEdit.APP  ",
    ];
    let accepted: Vec<&str> =
        disguised.into_iter().filter(|app| request("mika", "open_app", json!({"app":app})).is_ok()).collect();
    assert!(accepted.is_empty(), "accepted as app names: {accepted:?}");
}

#[test]
fn get_window_state_reads_one_window_or_only_the_menubar_surface() {
    let req = request("mika", "get_window_state", json!({"app":"TextEdit","surface":"menubar"})).unwrap();
    assert_eq!(req["name"], "desktop_snapshot");
    assert_eq!(req["arguments"]["app"], "TextEdit");
    assert_eq!(req["arguments"]["surface"], "menubar");
    assert!(req["arguments"].get("window_id").is_none());
    let req = request("mika", "get_window_state", json!({"app":"TextEdit","window_id":"w-1"})).unwrap();
    assert!(req["arguments"].get("surface").is_none());
    // Exactly one of the two.
    assert!(request("mika", "get_window_state", json!({"app":"TextEdit"})).is_err());
    let both = json!({"app":"TextEdit","window_id":"w-1","surface":"menubar"});
    assert!(request("mika", "get_window_state", both).is_err());
    for surface in ["window", "dock", "desktop", "menu", "Menubar", "MENUBAR", "menubar ", " menubar", "apple", "*", ""]
    {
        let args = json!({"app":"TextEdit","surface":surface});
        assert!(request("mika", "get_window_state", args).is_err(), "{surface:?} must be refused");
    }
    for surface in [json!(true), json!(["menubar"]), json!(null), json!({"menubar":true})] {
        let args = json!({"app":"TextEdit","surface":surface});
        assert!(request("mika", "get_window_state", args).is_err(), "{surface} must be refused");
    }
    // No other tool has a surface.
    assert!(request("mika", "click", json!({"ref_id":"@s1:e1","surface":"menubar"})).is_err());
    assert!(request("mika", "set_value", json!({"ref_id":"@s1:e1","value":"x","surface":"menubar"})).is_err());
    assert!(request("mika", "list_windows", json!({"app":"TextEdit","surface":"menubar"})).is_err());
    assert!(request("mika", "list_apps", json!({"surface":"menubar"})).is_err());
    let tool = tools().into_iter().find(|t| t["name"] == "get_window_state").expect("offered");
    assert_eq!(tool["inputSchema"]["properties"]["surface"], json!({"type":"string","enum":["menubar"]}));
    assert_eq!(tool["inputSchema"]["required"], json!(["app"]));
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
}

#[cfg(target_os = "macos")]
mod mac {
    use super::super::*;
    use super::{FORBIDDEN, LEAKS, SNAP, click_070, item, menu, menubar_031, r, snapshot_reply};
    use crate::LockExt;
    use crate::screen::helper::Link;
    use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::sync::{broadcast, mpsc};

    const REFUSED: &str = "That ref_id isn't from your latest read of the window. Re-read the window first.";
    const HOLDER: &str = "node:server-1:turn-1";
    /// The one running process the helper bound a menubar read to (`nimbusTarget.pid`).
    const PID: i32 = 4242;
    /// The helper's refusal of a ref sent for a driver session other than the one serving it.
    const RESTARTED: &str = "That ref_id is from before the computer driver restarted. Re-read the window first.";

    /// `reply` as the helper passes a menubar read on once it bound it to the one running process `pid`.
    fn bound(mut reply: Value, pid: i32) -> Value {
        reply["nimbusTarget"] = json!({"pid":pid});
        reply
    }

    /// Probe 031's menubar as the helper passes it on, bound to the one running `TextEdit`.
    fn read_031(snap: &str) -> Value {
        bound(menubar_031(snap), PID)
    }

    /// What a Quit `TextEdit` ref presses when its read was bound to process `pid`.
    fn quits(pid: i32) -> Menu {
        Menu::Quit { app: "TextEdit".into(), pid }
    }

    /// Asserts nothing of the raw menubar is in `out`.
    fn assert_clean(out: &Value) {
        let text = out["content"][0]["text"].as_str().expect("content[0].text");
        let (structured, whole) = (out["structuredContent"].to_string(), out.to_string());
        for word in FORBIDDEN.iter().chain(LEAKS) {
            assert!(!text.contains(word), "content[0].text carries {word:?}: {text}");
            assert!(!structured.contains(word), "structuredContent carries {word:?}: {structured}");
            assert!(!whole.contains(word), "the answer carries {word:?}: {whole}");
        }
    }

    /// The projection's items as `(menu, name, ref_id)`, sorted.
    fn items(out: &Value) -> Vec<(String, String, String)> {
        let text = out["content"][0]["text"].as_str().expect("content[0].text");
        let told: Value = serde_json::from_str(text).expect("content[0].text is the projection as JSON");
        assert_eq!(told, out["structuredContent"], "both forms say the same");
        assert_eq!(out["structuredContent"]["data"]["surface"], "menubar");
        let list = out["structuredContent"]["data"]["items"].as_array().expect("items");
        assert!(list.len() <= 2, "at most File > New and Quit: {list:?}");
        let mut found = vec![];
        for entry in list {
            let fields = entry.as_object().expect("an item");
            let mut keys: Vec<&str> = fields.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["menu", "name", "ref_id"], "nothing else of the raw item");
            let field = |key: &str| entry[key].as_str().expect("text").to_owned();
            found.push((field("menu"), field("name"), field("ref_id")));
        }
        found.sort();
        found
    }

    /// Projects `reply`, which must not fail, and returns its item names with what its refs press.
    fn projected(reply: &Value) -> (Vec<String>, HashMap<String, Option<Menu>>) {
        let (out, refs) = project_menubar(reply).expect("a readable menubar projects");
        assert_clean(&out);
        let found = items(&out);
        assert_eq!(refs.len(), found.len(), "one ref per item and no other");
        for (_, _, ref_id) in &found {
            assert!(refs.get(ref_id).is_some_and(Option::is_some), "{ref_id} is a menu ref");
        }
        (found.into_iter().map(|(_, name, _)| name).collect(), refs)
    }

    fn titles(reply: &mut Value) -> &mut Vec<Value> {
        reply["structuredContent"]["data"]["tree"]["children"].as_array_mut().expect("menubar titles")
    }

    /// The menubar title `name`.
    fn title<'a>(reply: &'a mut Value, name: &str) -> &'a mut Value {
        titles(reply).iter_mut().find(|t| t["name"] == name).unwrap_or_else(|| panic!("no menu {name}"))
    }

    /// The direct items of menu `name`.
    fn entries<'a>(reply: &'a mut Value, name: &str) -> &'a mut Vec<Value> {
        title(reply, name)["children"][0]["children"].as_array_mut().expect("menu items")
    }

    /// The direct item `name` of menu `of`.
    fn entry<'a>(reply: &'a mut Value, of: &str, name: &str) -> &'a mut Value {
        entries(reply, of).iter_mut().find(|i| i["name"] == name).unwrap_or_else(|| panic!("no {of} > {name}"))
    }

    /// NB-003 #24, unit proof on probe 031's shape.
    #[test]
    fn the_probes_menubar_projects_to_file_new_and_quit_only() {
        let reply = read_031(SNAP);
        let raw = reply.to_string();
        for word in FORBIDDEN {
            assert!(raw.contains(word), "the fixture is the raw menubar: it carries {word:?}");
        }
        let (out, refs) = project_menubar(&reply).expect("the probe's menubar projects");
        assert_clean(&out);
        let quit = ("TextEdit".to_owned(), "Quit TextEdit".to_owned(), r(SNAP, 90));
        let new = ("File".to_owned(), "New".to_owned(), r(SNAP, 93));
        assert_eq!(items(&out), [new, quit]);
        let expected = HashMap::from([(r(SNAP, 90), Some(quits(PID))), (r(SNAP, 93), Some(Menu::New))]);
        assert_eq!(refs, expected, "only those two refs may be pressed, Quit in the bound process alone");
        // Neither the driver's envelope nor its error flag is passed on.
        let mut keys: Vec<&str> = out.as_object().expect("an answer").keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["content", "structuredContent"]);
        assert_eq!(out["content"].as_array().map(Vec::len), Some(1));
        // The Apple menu (e1 to e69), Recent Items' own "TextEdit" (e28), Force Quit TextEdit (e58), Quit and Keep
        // Windows (e91) and Open… (e94) are no refs at all.
        for element in (1..=69).chain([91, 92, 94, 95, 117, 118]) {
            assert!(!refs.contains_key(&r(SNAP, element)), "e{element} must not be registered");
        }
    }

    #[test]
    fn a_menubar_without_those_items_projects_to_an_empty_list() {
        let empty = |reply: &Value| {
            let (names, refs) = projected(reply);
            assert!(names.is_empty() && refs.is_empty(), "{names:?}");
        };
        let mut reply = read_031(SNAP);
        entries(&mut reply, "File").retain(|i| i["name"] != "New");
        entries(&mut reply, "TextEdit").retain(|i| i["name"] != "Quit TextEdit");
        empty(&reply);
        // Only the system menu, or nothing at all.
        let mut reply = read_031(SNAP);
        titles(&mut reply).truncate(1);
        empty(&reply);
        titles(&mut reply).clear();
        empty(&reply);
    }

    /// Quit needs the helper's word that the read came from one running process: without a positive
    /// `nimbusTarget.pid` it is neither offered nor a ref, while File > New stays.
    #[test]
    fn a_menubar_read_bound_to_no_running_process_offers_no_quit() {
        let only_new = HashMap::from([(r(SNAP, 93), Some(Menu::New))]);
        // The driver's own reply: the helper bound it to nothing.
        let (names, refs) = projected(&menubar_031(SNAP));
        assert_eq!(names, ["New"], "no nimbusTarget");
        assert_eq!(refs, only_new, "no nimbusTarget");
        let unbound = [
            json!(null),
            json!({}),
            json!({"pid":0}),
            json!({"pid":-1}),
            json!({"pid":"4242"}),
            json!({"pid":4242.5}),
            json!({"pid":2_147_483_648_u64}),
            json!(4242),
        ];
        for target in unbound {
            let mut reply = menubar_031(SNAP);
            reply["nimbusTarget"] = target.clone();
            let (names, refs) = projected(&reply);
            assert_eq!(names, ["New"], "nimbusTarget {target}");
            assert_eq!(refs, only_new, "nimbusTarget {target}");
        }
        // Only the helper's own key binds: nothing the driver's envelope says of a process does.
        let mut reply = menubar_031(SNAP);
        reply["structuredContent"]["nimbusTarget"] = json!({"pid":PID});
        reply["structuredContent"]["data"]["nimbusTarget"] = json!({"pid":PID});
        reply["structuredContent"]["data"]["pid"] = PID.into();
        assert_eq!(projected(&reply).1, only_new, "a pid inside the driver's envelope");
        // Bound, Quit presses in exactly the process the helper named.
        for pid in [PID, i32::MAX] {
            let (names, refs) = projected(&bound(menubar_031(SNAP), pid));
            assert_eq!(names, ["New", "Quit TextEdit"], "pid {pid}");
            assert_eq!(refs[&r(SNAP, 90)], Some(quits(pid)));
        }
    }

    #[test]
    fn a_new_item_that_is_not_plainly_pressable_is_left_out() {
        type Change = fn(&mut Value);
        let changes: [(&str, Change); 16] = [
            ("disabled", |new| new["states"] = json!(["disabled"])),
            ("disabled among other states", |new| new["states"] = json!(["focused", "disabled"])),
            ("opens a submenu", |new| {
                let inner = item(SNAP, "New", 500, "_NS:1");
                new["children"] = json!([{"children":[inner],"name":"New","role":"menu"}]);
            }),
            ("no actions", |new| new["available_actions"] = json!([])),
            ("actions missing", |new| drop(new.as_object_mut().and_then(|o| o.remove("available_actions")))),
            ("another action", |new| new["available_actions"] = json!(["ShowMenu"])),
            ("a menu", |new| new["role"] = "menu".into()),
            ("a button", |new| new["role"] = "button".into()),
            ("no role", |new| drop(new.as_object_mut().and_then(|o| o.remove("role")))),
            ("an unqualified ref", |new| new["ref_id"] = "e93".into()),
            ("a ref with a space", |new| new["ref_id"] = "@s1zqvtjk9yzbsv :e93".into()),
            ("a numeric ref", |new| new["ref_id"] = 93.into()),
            ("no ref", |new| drop(new.as_object_mut().and_then(|o| o.remove("ref_id")))),
            ("New…", |new| new["name"] = "New\u{2026}".into()),
            ("New Window", |new| new["name"] = "New Window".into()),
            ("new", |new| new["name"] = "new".into()),
        ];
        for (what, change) in changes {
            let mut reply = read_031(SNAP);
            change(entry(&mut reply, "File", "New"));
            let (names, _) = projected(&reply);
            assert_eq!(names, ["Quit TextEdit"], "File > New that is {what}");
        }
    }

    #[test]
    fn a_quit_item_that_is_not_plainly_the_apps_own_is_left_out() {
        type Change = fn(&mut Value);
        let changes: [(&str, Change); 9] = [
            ("disabled", |quit| quit["states"] = json!(["disabled"])),
            ("a submenu", |quit| {
                let inner = item(SNAP, "Quit TextEdit", 500, "_NS:1");
                quit["children"] = json!([{"children":[inner],"name":"Quit TextEdit","role":"menu"}]);
            }),
            ("without an action", |quit| quit["available_actions"] = json!([])),
            ("an unqualified ref", |quit| quit["ref_id"] = "e90".into()),
            ("Quit TextEdit…", |quit| quit["name"] = "Quit TextEdit\u{2026}".into()),
            ("another app's", |quit| quit["name"] = "Quit Finder".into()),
            ("only Quit", |quit| quit["name"] = "Quit".into()),
            ("Force Quit", |quit| quit["name"] = "Force Quit TextEdit".into()),
            ("the alternate", |quit| quit["name"] = "Quit and Keep Windows".into()),
        ];
        for (what, change) in changes {
            let mut reply = read_031(SNAP);
            change(entry(&mut reply, "TextEdit", "Quit TextEdit"));
            let (out, refs) = project_menubar(&reply).expect("projects");
            assert_eq!(items(&out), [("File".to_owned(), "New".to_owned(), r(SNAP, 93))], "Quit that is {what}");
            assert_eq!(refs, HashMap::from([(r(SNAP, 93), Some(Menu::New))]));
        }
    }

    #[test]
    fn an_ambiguous_or_misplaced_menu_fails_closed() {
        let only_quit = |reply: &Value, what: &str| assert_eq!(projected(reply).0, ["Quit TextEdit"], "{what}");
        let only_new = |reply: &Value, what: &str| assert_eq!(projected(reply).0, ["New"], "{what}");

        let mut reply = read_031(SNAP);
        entries(&mut reply, "File").push(item(SNAP, "New", 501, "_NS:2"));
        only_quit(&reply, "two New items");

        let mut reply = read_031(SNAP);
        let second = menu(SNAP, "File", 502, (None, None), vec![item(SNAP, "New", 503, "_NS:3")]);
        titles(&mut reply).push(second);
        only_quit(&reply, "two File menus");

        let mut reply = read_031(SNAP);
        let extra = json!({"children":[item(SNAP, "New", 504, "_NS:4")],"name":"File","role":"menu"});
        title(&mut reply, "File")["children"].as_array_mut().expect("its menu").push(extra);
        only_quit(&reply, "a File title with two menus");

        let mut reply = read_031(SNAP);
        title(&mut reply, "File")["children"][0]["role"] = "group".into();
        only_quit(&reply, "a File title whose child is no menu");

        let mut reply = read_031(SNAP);
        title(&mut reply, "File").as_object_mut().expect("a title").remove("children");
        only_quit(&reply, "a File title without a menu");

        let mut reply = read_031(SNAP);
        title(&mut reply, "File")["role"] = "menu".into();
        only_quit(&reply, "a File title that is no menu item");

        // New only deeper than File's own items: no direct path.
        let mut reply = read_031(SNAP);
        entries(&mut reply, "File").retain(|i| i["name"] != "New");
        let nested = item(SNAP, "New", 505, "_NS:5");
        entry(&mut reply, "File", "Open Recent")["children"][0]["children"].as_array_mut().expect("items").push(nested);
        only_quit(&reply, "New inside a submenu");

        // The first menu is the system's whatever it is called: a File menu there is never read.
        let mut reply = read_031(SNAP);
        let file = titles(&mut reply).remove(2);
        titles(&mut reply)[0] = file;
        only_quit(&reply, "File in the system menu's place");

        // Quit is the app menu's own direct item, never one found elsewhere.
        let mut reply = read_031(SNAP);
        entries(&mut reply, "TextEdit").retain(|i| i["name"] != "Quit TextEdit");
        entries(&mut reply, "Apple").push(item(SNAP, "Quit TextEdit", 506, "_NS:6"));
        entries(&mut reply, "File").push(item(SNAP, "Quit TextEdit", 507, "_NS:7"));
        entries(&mut reply, "Edit").push(item(SNAP, "Quit TextEdit", 508, "_NS:8"));
        only_new(&reply, "Quit outside the app menu");

        let mut reply = read_031(SNAP);
        entries(&mut reply, "TextEdit").push(item(SNAP, "Quit TextEdit", 509, "_NS:9"));
        only_new(&reply, "two Quit items");

        let mut reply = read_031(SNAP);
        entries(&mut reply, "TextEdit").retain(|i| i["name"] != "Quit TextEdit");
        let nested = item(SNAP, "Quit TextEdit", 510, "_NS:10");
        entry(&mut reply, "TextEdit", "Services")["children"][0]["children"]
            .as_array_mut()
            .expect("items")
            .push(nested);
        only_new(&reply, "Quit inside a submenu");

        let mut reply = read_031(SNAP);
        title(&mut reply, "TextEdit")["role"] = "menu".into();
        only_new(&reply, "an app title that is no menu item");

        let mut reply = read_031(SNAP);
        title(&mut reply, "TextEdit")["name"] = "".into();
        only_new(&reply, "an app menu without a name");

        let mut reply = read_031(SNAP);
        title(&mut reply, "TextEdit").as_object_mut().expect("a title").remove("name");
        only_new(&reply, "an app menu whose name is missing");
    }

    #[test]
    fn an_app_menu_named_like_the_system_menu_offers_no_quit() {
        for name in ["Apple", "Sleep Timer", "Restart Helper", "Shut Down", "Lock Screen", "Log Out", "Force Quit"] {
            let mut reply = read_031(SNAP);
            let quit = format!("Quit {name}");
            entry(&mut reply, "TextEdit", "Quit TextEdit")["name"] = quit.into();
            title(&mut reply, "TextEdit")["children"][0]["name"] = name.into();
            title(&mut reply, "TextEdit")["name"] = name.into();
            let (names, _) = projected(&reply);
            assert_eq!(names, ["New"], "an app menu called {name}");
        }
        // A second system menu where the app's should be.
        let mut reply = read_031(SNAP);
        let apple = titles(&mut reply)[0].clone();
        titles(&mut reply)[1] = apple;
        assert_eq!(projected(&reply).0, ["New"]);
    }

    #[test]
    fn a_failed_or_shapeless_menubar_read_is_an_error() {
        type Change = fn(&mut Value);
        let changes: [(&str, Change); 8] = [
            ("isError", |reply| reply["isError"] = true.into()),
            ("isError missing", |reply| drop(reply.as_object_mut().and_then(|o| o.remove("isError")))),
            ("not ok", |reply| reply["structuredContent"]["ok"] = false.into()),
            ("ok as text", |reply| reply["structuredContent"]["ok"] = "true".into()),
            ("no structured content", |reply| drop(reply.as_object_mut().and_then(|o| o.remove("structuredContent")))),
            ("no tree", |reply| reply["structuredContent"]["data"] = json!({"app":"TextEdit"})),
            ("titles as an object", |reply| reply["structuredContent"]["data"]["tree"]["children"] = json!({})),
            ("titles as text", |reply| reply["structuredContent"]["data"]["tree"]["children"] = "Apple".into()),
        ];
        for (what, change) in changes {
            let mut reply = read_031(SNAP);
            change(&mut reply);
            let error = project_menubar(&reply).expect_err(what).to_string();
            assert_eq!(error, super::FAILED_TEXT, "{what}");
            for word in FORBIDDEN {
                assert!(!error.contains(word), "{what}: the error carries {word:?}");
            }
        }
    }

    #[test]
    fn a_window_read_registers_its_refs_but_never_a_menubars() {
        let s = "s5";
        let system = menu(s, "Apple", 5, (None, None), vec![item(s, "Shut Down", 6, "_shutDownNowRequested:")]);
        let tree = json!({"role":"window","name":"Untitled","ref_id":r(s, 1),"children":[
            {"role":"button","name":"OK","ref_id":r(s, 2),"available_actions":["Click"]},
            {"role":"textfield","ref_id":"e3"},
            {"role":"textfield","ref_id":3},
            {"role":"menubar","ref_id":r(s, 4),"children":[system.clone()]},
            {"role":"menu bar","children":[system]},
            {"role":"group","children":[{"role":"button","ref_id":r(s, 8)}]},
        ]});
        let refs = window_refs(&tree);
        let expected = HashMap::from([(r(s, 1), None), (r(s, 2), None), (r(s, 8), None)]);
        assert_eq!(refs, expected, "a window's refs never press a menu, and a menubar inside it is skipped");
        assert!(window_refs(&json!(null)).is_empty());
        assert!(window_refs(&json!({"ref_id":"e1"})).is_empty());
    }

    // ---- `step` against a fake helper link -------------------------------------------------------------------

    /// What the fake helper says of itself, as the Swift helper does.
    #[derive(Clone)]
    struct Says {
        /// How many snapshots it answered.
        reads: Arc<AtomicU32>,
        /// The driver session serving it: `nimbusDriver` on every `computer` answer (null: left out).
        driver: Arc<Mutex<Value>>,
        /// What a menubar read is bound to: `nimbusTarget` (null: left out, it bound no process).
        target: Arc<Mutex<Value>>,
    }

    impl Says {
        /// A helper on link `id`: its own driver session, and `TextEdit` running once as [`PID`].
        fn new(id: u64) -> Self {
            Self {
                reads: Arc::default(),
                driver: Arc::new(Mutex::new(driver(id).into())),
                target: Arc::new(Mutex::new(json!({"pid":PID}))),
            }
        }
    }

    /// The driver session the fake helper on link `id` starts with.
    fn driver(id: u64) -> String {
        format!("driver-{id}")
    }

    /// What the fake helper was sent, and what it says of itself.
    struct Fake {
        log: Arc<Mutex<Vec<Value>>>,
        says: Says,
    }

    impl Fake {
        /// The driver restarted: `session` serves from now on (null: an answer without `nimbusDriver`).
        fn restart_driver(&self, session: Value) {
            *self.says.driver.locked() = session;
        }

        /// What the next menubar reads are bound to (null: no process).
        fn bind(&self, target: Value) {
            *self.says.target.locked() = target;
        }

        fn count(&self, method: &str) -> usize {
            self.log.locked().iter().filter(|m| m["method"] == method).count()
        }

        /// The `computer` requests for driver command `desktop_<tool>`: their params.
        fn computer(&self, tool: &str) -> Vec<Value> {
            let name = format!("desktop_{tool}");
            let sent = |m: &&Value| m["method"] == "computer" && m["params"]["name"] == name.as_str();
            self.log.locked().iter().filter(sent).map(|m| m["params"].clone()).collect()
        }

        fn presses(&self) -> usize {
            self.computer("click").len() + self.computer("set_value").len()
        }
    }

    /// The snapshot id of the fake helper's `n`th read; the first is probe 031's.
    fn snap(n: u32) -> String {
        format!("s{n}zqvtjk9yzbsv")
    }

    fn window_reply(snap: &str) -> Value {
        let tree = json!({"role":"window","name":"Untitled","ref_id":r(snap, 1),"children":[
            {"role":"textarea","ref_id":r(snap, 2),"available_actions":["SetValue"]},
            {"role":"button","name":"OK","ref_id":r(snap, 3),"available_actions":["Click"]},
        ]});
        snapshot_reply(snap, 3, tree)
    }

    fn screen() -> Screen {
        let (events, _) = broadcast::channel(8);
        Screen::new(Some(true), events)
    }

    /// Connects a fake helper as link `id`, answering each request with `answer`.
    fn connect_with(
        screen: &Screen,
        id: u64,
        says: Says,
        answer: impl Fn(&Value) -> Result<Value, String> + Send + 'static,
    ) -> Fake {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let link = Arc::new(Link { id, tx, pending: Mutex::default(), next_id: AtomicI64::new(1) });
        *screen.link.locked() = Some(link.clone());
        let log = Arc::new(Mutex::new(vec![]));
        let seen = log.clone();
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                let message: Value = serde_json::from_str(&line).expect("a JSON line");
                seen.locked().push(message.clone());
                let Some(request) = message["id"].as_i64() else { continue };
                let waiting = link.pending.locked().remove(&request);
                if let Some(waiting) = waiting {
                    let _ = waiting.send(answer(&message));
                }
            }
        });
        Fake { log, says }
    }

    /// The fake helper's usual answers: the badge shows, a read is probe 031's menubar or a small window with a
    /// new snapshot id each time, a press is probe 070's uncertain click. As the helper does, it names its driver
    /// session on every `computer` answer, binds a menubar read to its target, and refuses a ref action sent for
    /// any driver session but the one serving it.
    fn usual(says: Says) -> impl Fn(&Value) -> Result<Value, String> + Send + 'static {
        move |message| {
            let params = &message["params"];
            let serving = says.driver.locked().clone();
            let served = |mut reply: Value, frontmost: Option<&str>| {
                if let Some(after) = frontmost {
                    reply["nimbusFrontmost"] = json!({"before":"Finder","after":after});
                }
                if !serving.is_null() {
                    reply["nimbusDriver"] = serving.clone();
                }
                Ok(reply)
            };
            let name = params["name"].as_str();
            let pinned = params.get("driver").is_some() || matches!(name, Some("desktop_click" | "desktop_set_value"));
            if message["method"] == "computer" && pinned && (params["driver"] != serving || !serving.is_string()) {
                return Err(RESTARTED.to_owned());
            }
            match (message["method"].as_str(), name) {
                (Some("deviceBegin" | "deviceEnd" | "cancelComputer"), _) => Ok(json!({})),
                (Some("computer"), Some("desktop_snapshot")) => {
                    let snap = snap(says.reads.fetch_add(1, Ordering::SeqCst) + 1);
                    if params["arguments"]["surface"] != "menubar" {
                        return served(window_reply(&snap), Some("Finder"));
                    }
                    let mut reply = menubar_031(&snap);
                    let target = says.target.locked().clone();
                    if !target.is_null() {
                        reply["nimbusTarget"] = target;
                    }
                    served(reply, Some("Finder"))
                }
                (Some("computer"), Some("desktop_click" | "desktop_set_value")) => {
                    served(click_070(), Some("TextEdit"))
                }
                (Some("computer"), Some("desktop_launch")) => served(
                    json!({
                        "content":[{"type":"text","text":"{\"command\":\"launch\",\"ok\":true}"}],
                        "isError":false,
                        "structuredContent":{"command":"launch","ok":true}
                    }),
                    None,
                ),
                other => Err(format!("the fake helper has no answer for {other:?}")),
            }
        }
    }

    fn connect(screen: &Screen, id: u64) -> Fake {
        let says = Says::new(id);
        connect_with(screen, id, says.clone(), usual(says))
    }

    async fn read_menubar(screen: &Screen, holder: &str) -> Value {
        let args = json!({"app":"TextEdit","surface":"menubar"});
        step(screen, holder, "get_window_state", args, None).await.expect("the menubar reads")
    }

    async fn read_window(screen: &Screen, holder: &str, window: &str) -> Value {
        let args = json!({"app":"TextEdit","window_id":window});
        step(screen, holder, "get_window_state", args, None).await.expect("the window reads")
    }

    /// One press of `ref_id` by `tool`.
    async fn press(screen: &Screen, holder: &str, tool: &str, ref_id: &str) -> Result<Value> {
        let args = if tool == "set_value" { json!({"ref_id":ref_id,"value":"x"}) } else { json!({"ref_id":ref_id}) };
        step(screen, holder, tool, args, None).await
    }

    async fn assert_refused(screen: &Screen, holder: &str, ref_id: &str) {
        for tool in ["click", "set_value"] {
            let error = press(screen, holder, tool, ref_id).await.expect_err("refused").to_string();
            assert_eq!(error, REFUSED, "{tool} {ref_id}");
        }
    }

    /// NB-003 #24 through `step`: ten menubar reads, none of which carries anything but the projection.
    #[tokio::test]
    async fn step_gives_the_model_only_the_menubar_projection_also_after_ten_reads() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", true, |_| true).unwrap();
        for read in 1..=10 {
            let out = read_menubar(&screen, HOLDER).await;
            assert_clean(&out);
            let snap = snap(read);
            let quit = ("TextEdit".to_owned(), "Quit TextEdit".to_owned(), r(&snap, 90));
            let new = ("File".to_owned(), "New".to_owned(), r(&snap, 93));
            assert_eq!(items(&out), [new, quit], "read {read}");
            // What the helper says for the host alone stays with the host.
            for key in ["nimbusFrontmost", "nimbusDriver", "nimbusTarget"] {
                assert!(out.get(key).is_none(), "read {read} passes {key} on");
            }
        }
        let sent = fake.computer("snapshot");
        assert_eq!(sent.len(), 10);
        assert_eq!(sent[0]["arguments"]["app"], "TextEdit");
        assert_eq!(sent[0]["arguments"]["surface"], "menubar");
        assert_eq!(sent[0]["holder"], HOLDER);
        assert_eq!(fake.count("deviceBegin"), 1, "one badge for the ten reads");
        assert_eq!(fake.log.locked()[0]["method"], "deviceBegin", "the badge shows before the first read");
        assert_eq!(fake.log.locked()[0]["params"]["holder"], HOLDER);
    }

    /// NB-003 #25 through `step`: what the projection did not emit is refused for both tools before anything is sent.
    #[tokio::test]
    async fn step_refuses_guessed_and_forbidden_refs_for_click_and_set_value_before_the_helper_hears_of_them() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        // Before any read, a ref can only be a guess.
        assert_refused(&screen, HOLDER, &r(SNAP, 93)).await;
        assert!(fake.log.locked().is_empty(), "a refused press shows no badge and sends nothing");
        read_menubar(&screen, HOLDER).await;
        // The Apple menu's title and items, Recent Items' "TextEdit", Quit and Keep Windows, Open…, other titles.
        let forbidden =
            [1, 2, 3, 5, 6, 8, 10, 28, 55, 57, 58, 60, 61, 62, 63, 64, 66, 67, 68, 70, 91, 92, 94, 95, 117, 118];
        for element in forbidden {
            assert_refused(&screen, HOLDER, &r(SNAP, element)).await;
        }
        for guessed in [r(SNAP, 9999), r("sdeadbeef", 90), format!("{}0", r(SNAP, 93)), r(&snap(2), 93)] {
            assert_refused(&screen, HOLDER, &guessed).await;
        }
        // An unqualified ref never gets as far as the ref check.
        for tool in ["click", "set_value"] {
            assert!(press(&screen, HOLDER, tool, "e93").await.is_err());
            assert!(press(&screen, HOLDER, tool, "e2").await.is_err());
        }
        assert_eq!(fake.presses(), 0, "nothing refused reached the helper");
        assert_eq!(fake.count("computer"), 1, "only the read did");
    }

    /// NB-003 #26 and #27 through `step`: only `click` presses the two items, the helper is told which, and probe
    /// 070's uncertain answer comes back as a result.
    #[tokio::test]
    async fn step_presses_only_file_new_and_quit_by_click_and_reports_an_uncertain_delivery_as_a_result() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        read_menubar(&screen, HOLDER).await;
        for element in [90, 93] {
            let error = press(&screen, HOLDER, "set_value", &r(SNAP, element)).await.expect_err("refused").to_string();
            assert_eq!(error, "Menu items can only be clicked.");
        }
        assert_eq!(fake.presses(), 0);

        let out = press(&screen, HOLDER, "click", &r(SNAP, 93)).await.expect("an uncertain click is no error");
        super::assert_unsure(&out, "delivery_uncertain");
        let told = out["content"].as_array().expect("content").last().expect("text")["text"].as_str().expect("text");
        assert!(told.contains("Frontmost") && told.contains("Finder") && told.contains("TextEdit"), "{told}");
        assert!(out.get("nimbusFrontmost").is_none());
        press(&screen, HOLDER, "click", &r(SNAP, 90)).await.expect("an uncertain click is no error");

        let sent = fake.computer("click");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["menu"], json!({"kind":"new"}));
        assert_eq!(sent[0]["arguments"], json!({"ref_id":r(SNAP, 93)}));
        assert_eq!(sent[0]["holder"], HOLDER);
        assert_eq!(sent[0]["timeoutMs"], 10_000);
        // Quit names the one process its read was bound to: the helper presses it there or nowhere.
        assert_eq!(sent[1]["menu"], json!({"kind":"quit","app":"TextEdit","pid":PID}));
        assert_eq!(sent[1]["arguments"], json!({"ref_id":r(SNAP, 90)}));
        // Each press is addressed to the driver session whose read emitted its ref.
        assert_eq!(sent[0]["driver"], driver(1));
        assert_eq!(sent[1]["driver"], driver(1));
        assert!(fake.computer("snapshot")[0].get("driver").is_none(), "a read is bound to no earlier session");

        // A window's ref is pressed by either tool and names no menu.
        read_window(&screen, HOLDER, "w-1").await;
        let window = snap(2);
        press(&screen, HOLDER, "click", &r(&window, 3)).await.expect("sent");
        let out = press(&screen, HOLDER, "set_value", &r(&window, 2)).await.expect("sent");
        super::assert_unsure(&out, "delivery_uncertain");
        assert!(fake.computer("click")[2].get("menu").is_none());
        assert_eq!(fake.computer("click")[2]["driver"], driver(1));
        let typed = fake.computer("set_value");
        assert_eq!(typed.len(), 1);
        assert!(typed[0].get("menu").is_none());
        assert_eq!(typed[0]["driver"], driver(1));
        assert_eq!(typed[0]["arguments"], json!({"ref_id":r(&window, 2),"value":"x"}));
    }

    /// Missing target is safe, through `step`: a menubar read the helper bound to no running process offers no Quit,
    /// and its Quit item's ref presses nothing by either tool. File > New still does.
    #[tokio::test]
    async fn step_offers_and_presses_no_quit_for_a_menubar_bound_to_no_running_process() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        let new = |read: u32| ("File".to_owned(), "New".to_owned(), r(&snap(read), 93));
        for (read, target) in [(1, json!(null)), (2, json!({"pid":0})), (3, json!({"pid":-1}))] {
            fake.bind(target.clone());
            let out = read_menubar(&screen, HOLDER).await;
            assert_clean(&out);
            assert_eq!(items(&out), [new(read)], "nimbusTarget {target}");
            assert_refused(&screen, HOLDER, &r(&snap(read), 90)).await;
        }
        assert_eq!(fake.presses(), 0, "no Quit reached the helper");
        // A Quit read while the app ran is gone with the next read that finds no such process.
        fake.bind(json!({"pid":PID}));
        read_menubar(&screen, HOLDER).await;
        fake.bind(json!(null));
        read_menubar(&screen, HOLDER).await;
        assert_refused(&screen, HOLDER, &r(&snap(4), 90)).await;
        assert_refused(&screen, HOLDER, &r(&snap(5), 90)).await;
        assert_eq!(fake.presses(), 0);
        press(&screen, HOLDER, "click", &r(&snap(5), 93)).await.expect("File > New needs no bound process");
        let sent = fake.computer("click");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["menu"], json!({"kind":"new"}));
        // Bound to another process (the app was relaunched): Quit names that one, never the earlier pid.
        fake.bind(json!({"pid":PID + 1}));
        read_menubar(&screen, HOLDER).await;
        press(&screen, HOLDER, "click", &r(&snap(6), 90)).await.expect("sent");
        assert_eq!(fake.computer("click")[1]["menu"], json!({"kind":"quit","app":"TextEdit","pid":PID + 1}));
    }

    /// The driver restarted under the same holder and helper link. Fake-helper proof of the host's half: a stale ref
    /// is sent only for the session that read it (which the helper refuses), the first read the new session serves
    /// voids every earlier ref before the helper hears of it, and what the menubar projection never emitted stays
    /// refused in the new session too.
    #[tokio::test]
    async fn step_blocks_stale_and_forbidden_menu_refs_after_the_driver_restarted() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        read_menubar(&screen, HOLDER).await;
        read_window(&screen, HOLDER, "w-1").await;
        let stale = [("click", r(&snap(1), 90)), ("click", r(&snap(1), 93)), ("set_value", r(&snap(2), 2))];

        // Restarted, nothing read since: the host still names the old session, so the helper refuses each press.
        fake.restart_driver("driver-restarted".into());
        for (tool, ref_id) in &stale {
            let error = press(&screen, HOLDER, tool, ref_id).await.expect_err("refused").to_string();
            assert_eq!(error, RESTARTED, "{tool} {ref_id}");
        }
        let sent = [fake.computer("click"), fake.computer("set_value")].concat();
        assert_eq!(sent.len(), 3);
        for stale_press in &sent {
            assert_eq!(stale_press["driver"], driver(1), "a stale ref is never addressed to the restarted session");
        }

        // A read the helper can't name a driver session for registers nothing and tells the model nothing of it.
        for unnamed in [json!(null), json!(""), json!(7)] {
            fake.restart_driver(unnamed.clone());
            let args = json!({"app":"TextEdit","surface":"menubar"});
            let error = step(&screen, HOLDER, "get_window_state", args, None).await.expect_err("no session");
            assert_eq!(error.to_string(), super::FAILED_TEXT, "nimbusDriver {unnamed}");
        }
        fake.restart_driver("driver-restarted".into());
        for read in 3..=5 {
            assert_refused(&screen, HOLDER, &r(&snap(read), 93)).await;
            assert_refused(&screen, HOLDER, &r(&snap(read), 90)).await;
        }

        // One window read in the restarted session voids the menubar's and the other window's refs at the host.
        read_window(&screen, HOLDER, "w-2").await;
        for (_, ref_id) in &stale {
            assert_refused(&screen, HOLDER, ref_id).await;
        }
        assert_eq!(fake.presses(), 3, "nothing stale reached the helper after that read");

        // The menubar read again: only its own two items press, addressed to the restarted session, and Quit names
        // the process that read was bound to.
        fake.bind(json!({"pid":PID + 1}));
        let out = read_menubar(&screen, HOLDER).await;
        assert_clean(&out);
        let fresh = snap(7);
        let quit = ("TextEdit".to_owned(), "Quit TextEdit".to_owned(), r(&fresh, 90));
        assert_eq!(items(&out), [("File".to_owned(), "New".to_owned(), r(&fresh, 93)), quit]);
        for element in [1, 2, 57, 58, 60, 64, 68, 91, 94] {
            assert_refused(&screen, HOLDER, &r(&fresh, element)).await;
        }
        for (_, ref_id) in &stale {
            assert_refused(&screen, HOLDER, ref_id).await;
        }
        assert_eq!(fake.presses(), 3);
        press(&screen, HOLDER, "click", &r(&fresh, 90)).await.expect("the restarted session's own read");
        press(&screen, HOLDER, "click", &r(&snap(6), 3)).await.expect("its window read stays usable");
        let sent = fake.computer("click");
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[2]["driver"], "driver-restarted");
        assert_eq!(sent[2]["menu"], json!({"kind":"quit","app":"TextEdit","pid":PID + 1}));
        assert_eq!(sent[3]["driver"], "driver-restarted");
        assert!(sent[3].get("menu").is_none());
    }

    /// NB-003 #25 through `step`: refs of older reads and of forgotten surfaces.
    #[tokio::test]
    async fn step_refuses_refs_of_earlier_reads_and_of_forgotten_surfaces() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        for _ in 1..=10 {
            read_menubar(&screen, HOLDER).await;
        }
        for older in 1..=9 {
            assert_refused(&screen, HOLDER, &r(&snap(older), 93)).await;
            assert_refused(&screen, HOLDER, &r(&snap(older), 90)).await;
        }
        assert_eq!(fake.presses(), 0);
        press(&screen, HOLDER, "click", &r(&snap(10), 93)).await.expect("the latest read's ref is pressed");
        assert_eq!(fake.computer("click").len(), 1);

        // Reads 11 to 27 are seventeen windows: with the menubar that is eighteen surfaces, two past the sixteen
        // kept, so the menubar (read 10) and the first window (read 11) are forgotten.
        for window in 1..=17 {
            read_window(&screen, HOLDER, &format!("w-{window}")).await;
        }
        assert_refused(&screen, HOLDER, &r(&snap(10), 93)).await;
        assert_refused(&screen, HOLDER, &r(&snap(11), 3)).await;
        press(&screen, HOLDER, "click", &r(&snap(12), 3)).await.expect("the oldest surface still kept");
        press(&screen, HOLDER, "click", &r(&snap(27), 3)).await.expect("the newest");
        assert_eq!(fake.computer("click").len(), 3);
        // A window read again: its earlier refs go.
        read_window(&screen, HOLDER, "w-17").await;
        assert_refused(&screen, HOLDER, &r(&snap(27), 3)).await;
        press(&screen, HOLDER, "click", &r(&snap(28), 3)).await.expect("the window's latest read");
    }

    /// NB-003 #25 through `step`: the next holder gets nothing of what the one before it read.
    #[tokio::test]
    async fn step_refuses_another_holders_refs() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let other = "node:server-1:turn-2";
        let call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        read_menubar(&screen, HOLDER).await;
        read_window(&screen, HOLDER, "w-1").await;
        drop(call);
        screen.release(HOLDER);
        let _call = screen.take_node(other, "Nimbus", false, |_| true).unwrap();
        for ref_id in [r(&snap(1), 93), r(&snap(1), 90), r(&snap(2), 3)] {
            assert_refused(&screen, other, &ref_id).await;
        }
        // Whatever name the caller gives, the refs are those of the session that holds the lock.
        assert_refused(&screen, HOLDER, &r(&snap(1), 93)).await;
        assert_eq!(fake.presses(), 0);
        read_menubar(&screen, other).await;
        press(&screen, other, "click", &r(&snap(3), 93)).await.expect("its own read's ref");
        assert_eq!(fake.computer("click")[0]["holder"], other);
    }

    /// NB-003 #25 through `step`: a helper that reconnected, or a host that restarted, has no refs.
    #[tokio::test]
    async fn step_refuses_refs_read_before_the_helper_reconnected_or_the_host_restarted() {
        let screen = screen();
        let before = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        read_menubar(&screen, HOLDER).await;
        read_window(&screen, HOLDER, "w-1").await;
        let after = connect(&screen, 2);
        after.says.reads.store(100, Ordering::SeqCst);
        for ref_id in [r(&snap(1), 93), r(&snap(1), 90), r(&snap(2), 3)] {
            assert_refused(&screen, HOLDER, &ref_id).await;
        }
        assert!(after.log.locked().is_empty(), "the new helper heard nothing of them");
        assert_eq!(before.presses(), 0);
        read_menubar(&screen, HOLDER).await;
        assert_refused(&screen, HOLDER, &r(&snap(1), 93)).await;
        assert_refused(&screen, HOLDER, &r(&snap(2), 3)).await;
        press(&screen, HOLDER, "click", &r(&snap(101), 93)).await.expect("read on the new link");
        assert_eq!(after.computer("click").len(), 1);

        // Each link and each start of the host is its own generation.
        assert_ne!(screen.generation(1), screen.generation(2));
        let restarted = self::screen();
        assert_ne!(screen.generation(1), restarted.generation(1));
        let fresh = connect(&restarted, 1);
        let _held = restarted.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        assert_refused(&restarted, HOLDER, &r(&snap(101), 93)).await;
        assert!(fresh.log.locked().is_empty());
    }

    #[tokio::test]
    async fn step_stops_presses_while_the_user_has_the_screen_but_still_reads() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        read_menubar(&screen, HOLDER).await;
        read_window(&screen, HOLDER, "w-1").await;
        screen.takeover("phone", true);
        for (tool, ref_id) in [("click", r(&snap(1), 93)), ("click", r(&snap(2), 3)), ("set_value", r(&snap(2), 2))] {
            let error = press(&screen, HOLDER, tool, &ref_id).await.expect_err("refused").to_string();
            assert_eq!(error, "The user took over the screen.", "{tool} {ref_id}");
        }
        let error = step(&screen, HOLDER, "open_app", json!({"app":"TextEdit"}), None).await.expect_err("refused");
        assert_eq!(error.to_string(), "The user took over the screen.");
        assert_eq!(fake.presses() + fake.computer("launch").len(), 0);
        assert_clean(&read_menubar(&screen, HOLDER).await);
        screen.takeover("phone", false);
        press(&screen, HOLDER, "click", &r(&snap(3), 93)).await.expect("handed back");
        assert_eq!(fake.computer("click").len(), 1);
    }

    /// NB-003 #21 through `step`: one badge per holder, shown again only after thirty seconds without a step.
    #[tokio::test]
    async fn step_shows_the_badge_once_and_again_only_after_thirty_idle_seconds() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", true, |_| true).unwrap();
        let idle = |seconds: u64| {
            screen.control.locked().badge.as_mut().expect("a badge shows").1 -= Duration::from_secs(seconds);
        };
        read_menubar(&screen, HOLDER).await;
        read_menubar(&screen, HOLDER).await;
        assert_eq!(fake.count("deviceBegin"), 1);
        idle(16);
        read_menubar(&screen, HOLDER).await;
        assert_eq!(fake.count("deviceBegin"), 1, "a 16 s gap keeps the badge");
        idle(30);
        read_menubar(&screen, HOLDER).await;
        assert_eq!(fake.count("deviceBegin"), 2, "30 s without a step: the badge is asked for again");
        let begun = fake.log.locked().iter().find(|m| m["method"] == "deviceBegin").cloned().expect("sent");
        assert_eq!(begun["params"], json!({"holder":HOLDER,"name":"Nimbus"}));
        assert_eq!(BADGE_IDLE, Duration::from_secs(30));
    }

    #[tokio::test]
    async fn step_sends_nothing_without_the_badge_or_without_a_holder() {
        let screen = screen();
        let says = Says::new(1);
        let usual = usual(says.clone());
        let fake = connect_with(&screen, 1, says, move |message| match message["method"].as_str() {
            Some("deviceBegin") => Err("The badge can't show.".to_owned()),
            _ => usual(message),
        });
        // Nobody holds the computer.
        let args = json!({"app":"TextEdit","surface":"menubar"});
        let error = step(&screen, HOLDER, "get_window_state", args.clone(), None).await.expect_err("refused");
        assert_eq!(error.to_string(), "Nobody holds this computer for that action.");
        assert!(fake.log.locked().is_empty());
        // The helper can't show the badge.
        let _call = screen.take_node(HOLDER, "Nimbus", true, |_| true).unwrap();
        let error = step(&screen, HOLDER, "get_window_state", args, None).await.expect_err("refused");
        assert!(format!("{error:#}").contains("Couldn't show that a bot is using this Mac."), "{error:#}");
        assert_eq!(fake.count("computer"), 0, "no step without its badge");
        assert!(screen.control.locked().badge.is_none());
    }

    #[tokio::test]
    async fn step_opens_only_a_named_app() {
        let screen = screen();
        let fake = connect(&screen, 1);
        let _call = screen.take_node(HOLDER, "Nimbus", false, |_| true).unwrap();
        let refused = [
            json!({"app":"/Applications/TextEdit.app"}),
            json!({"app":"TextEdit.app"}),
            json!({"app":"file:///Applications/TextEdit.app"}),
            json!({"app":"https://example.com"}),
            json!({"app":"--args"}),
            json!({"app":"TextEdit","args":"--new"}),
            json!({"app":"TextEdit","url":"https://example.com"}),
            json!({"app":["TextEdit"]}),
            json!({}),
        ];
        for args in refused {
            let sent = args.to_string();
            assert!(step(&screen, HOLDER, "open_app", args, None).await.is_err(), "{sent} must be refused");
        }
        assert!(fake.log.locked().is_empty(), "a refused launch shows no badge and sends nothing");
        step(&screen, HOLDER, "open_app", json!({"app":"TextEdit"}), None).await.expect("opens");
        let sent = fake.computer("launch");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["arguments"], json!({"app":"TextEdit"}));
        assert_eq!(sent[0]["holder"], HOLDER);
        assert_eq!(sent[0]["timeoutMs"], 12_000);
        assert!(sent[0].get("menu").is_none());
    }
}
