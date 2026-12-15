//! NB-003: the `computer` tools' `target` (another Mac enrolled with this server), `list_computers`, what a plan
//! thread may do there, and which app names `open_app` may send.
//!
//! Proof level: unit tests on a hub of this process with no enrolled Mac, no helper and no agent. They show what is
//! refused before anything is sent, and that a targeted call never runs on this computer. Consent, transport and the
//! step on a real Mac are other testers' and the release path's proof.
use super::*;
use crate::hub::computer_turns::TurnOrigin;

/// A well-formed computer id (16 zero bytes) that no Mac is enrolled under.
const NOBODY: &str = "AAAAAAAAAAAAAAAAAAAAAA";
const BAD_TARGET: &str =
    "`target` must be an id from list_computers; leave it out to use this computer. Nothing was run.";
const NO_TURN: &str = "Computer use on another Mac works only while this bot's turn runs.";
const NOT_ENROLLED: &str = "No enrolled Mac has the id `AAAAAAAAAAAAAAAAAAAAAA`. Call list_computers for the ids.";
const PLAN_ONLY_LOOKS: &str = "A plan thread may only look at the computer";
const APP_NAME_ONLY: &str = "open_app takes only an installed app's name or bundle ID.";
const OFF: &str = "Computer use is turned off for this bot.";
const LOOKS: [&str; 3] = ["list_apps", "list_windows", "get_window_state"];
const CHANGES: [&str; 3] = ["click", "set_value", "open_app"];

/// A hub with bot `mika`, its computer switch as `computer`, a plan thread when `plan`; its folder to remove.
fn hub_with_mika(computer: bool, plan: bool) -> (Arc<Hub>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("nimbus-computer-target-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
    let identity = crate::remote::identity::Identity::load_or_create(&dir).unwrap();
    let hub = Hub::new(store, "computer-target-test".into(), identity, "t".into(), 0);
    let mika: crate::store::BotConfig = serde_json::from_value(json!({
        "id": "mika", "name": "Mika", "backend": "claude", "cwd": "/tmp", "computer": computer, "plan": plan
    }))
    .unwrap();
    hub.store.save_bot(&mika).unwrap();
    (hub, dir)
}

/// Arguments the Mac tool `name` takes, sent to `target`.
fn targeted(name: &str, target: &str) -> Value {
    let mut args = match name {
        "list_apps" => json!({}),
        "list_windows" | "open_app" => json!({"app": "TextEdit"}),
        "get_window_state" => json!({"app": "TextEdit", "window_id": "w-1"}),
        "click" => json!({"app": "TextEdit", "window_id": "w-1", "ref_id": "@s1:e1"}),
        "set_value" => json!({"app": "TextEdit", "window_id": "w-1", "ref_id": "@s1:e1", "value": "x"}),
        other => panic!("no arguments for `{other}`"),
    };
    args["target"] = target.into();
    args
}

async fn refused(hub: &Arc<Hub>, name: &str, args: Value) -> String {
    let shown = args.to_string();
    match computer(hub, "mika", name, args).await {
        Ok(result) => panic!("`{name}` {shown} ran: {result}"),
        Err(error) => error.to_string(),
    }
}

fn names(tools: &Value) -> Vec<&str> {
    tools["tools"].as_array().expect("a tool list").iter().filter_map(|tool| tool["name"].as_str()).collect()
}

fn tool<'a>(tools: &'a Value, name: &str) -> &'a Value {
    tools["tools"].as_array().expect("a tool list").iter().find(|tool| tool["name"] == name).expect(name)
}

#[test]
fn a_call_without_a_target_is_for_this_computer_and_a_target_is_taken_out_of_its_arguments() {
    assert!(crate::store::is_node_target(NOBODY), "the fixture id must be well formed");
    let mut args = json!({"app": "TextEdit"});
    assert_eq!(remote::take_target(&mut args).unwrap(), None);
    assert_eq!(args, json!({"app": "TextEdit"}));
    for mut odd in [json!(null), json!("TextEdit"), json!([]), json!({})] {
        assert_eq!(remote::take_target(&mut odd).unwrap(), None);
    }
    let mut args = json!({"app": "TextEdit", "target": NOBODY});
    assert_eq!(remote::take_target(&mut args).unwrap().as_deref(), Some(NOBODY));
    assert_eq!(args, json!({"app": "TextEdit"}), "the Mac's own tool never sees `target`");
}

#[test]
fn a_target_that_is_not_a_computer_id_is_refused_and_never_means_this_computer() {
    let padded = format!("{NOBODY}==");
    let longer = format!("{NOBODY}A");
    let spaced = format!(" {NOBODY}");
    let bad = [
        json!(null),
        json!(""),
        json!(" "),
        json!("this"),
        json!("local"),
        json!("host.local"),
        json!("Studio Mac"),
        json!("*"),
        json!(&NOBODY[..21]),
        json!("AAAAAAAAAAAAAAAAAAAAAB"),
        json!("AAAAAAAAAAAAAAAAAAAA/+"),
        json!(padded),
        json!(longer),
        json!(spaced),
        json!(7),
        json!(true),
        json!([NOBODY]),
        json!({"id": NOBODY}),
    ];
    for target in bad {
        let mut args = json!({"app": "TextEdit", "target": target});
        let error = remote::take_target(&mut args).expect_err("refused").to_string();
        assert_eq!(error, BAD_TARGET, "{target}");
    }
}

#[tokio::test]
async fn a_bad_target_refuses_every_tool_before_anything_runs_anywhere() {
    let (hub, dir) = hub_with_mika(true, false);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    for name in LOOKS.into_iter().chain(CHANGES).chain(["type_login", "drag"]) {
        for target in [json!(null), json!(""), json!("this"), json!("Studio Mac"), json!(1)] {
            let error = refused(&hub, name, json!({"app": "TextEdit", "target": target})).await;
            assert_eq!(error, BAD_TARGET, "{name} {target}");
        }
    }
    assert!(hub.screen.state()["agentBot"].is_null(), "nothing took this computer");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_targeted_call_never_runs_on_this_computer() {
    let (hub, dir) = hub_with_mika(true, false);
    // Outside a turn of the bot's own, nothing goes to another Mac.
    for name in LOOKS.into_iter().chain(CHANGES) {
        assert_eq!(refused(&hub, name, targeted(name, NOBODY)).await, NO_TURN, "{name}");
    }
    // In its turn, an id no Mac is enrolled under is refused by that id, not run here instead.
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    for name in LOOKS.into_iter().chain(CHANGES) {
        assert_eq!(refused(&hub, name, targeted(name, NOBODY)).await, NOT_ENROLLED, "{name}");
    }
    // Its turn ended or was stopped: as outside a turn.
    hub.end_turn("mika");
    for name in LOOKS.into_iter().chain(CHANGES) {
        assert_eq!(refused(&hub, name, targeted(name, NOBODY)).await, NO_TURN, "{name}");
    }
    assert!(hub.screen.state()["agentBot"].is_null(), "nothing took this computer");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn only_the_mac_tools_go_to_another_mac() {
    let (hub, dir) = hub_with_mika(true, false);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    for name in ["type_login", "drag", "type_text", "press_key", "scroll", "screenshot", "computer", ""] {
        let error = refused(&hub, name, json!({"target": NOBODY})).await;
        assert_eq!(error, format!("unknown computer tool `{name}` on another Mac"));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_plan_thread_only_looks_at_another_mac() {
    let (hub, dir) = hub_with_mika(true, true);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    for name in CHANGES {
        let error = refused(&hub, name, targeted(name, NOBODY)).await;
        assert!(error.starts_with(PLAN_ONLY_LOOKS) && error.contains(name), "{name}: {error}");
    }
    // What only looks passes that check: it is refused for the Mac, not for the plan.
    for name in LOOKS {
        assert_eq!(refused(&hub, name, targeted(name, NOBODY)).await, NOT_ENROLLED, "{name}");
    }
    let listed = computer(&hub, "mika", remote::LIST_COMPUTERS, json!({})).await.expect("a plan thread may list");
    assert!(listed.get("isError").is_none());

    let tools = computer_tools(&hub, "mika").await;
    let offered = names(&tools);
    assert!(offered.iter().all(|name| read_only(name)), "{offered:?}");
    assert!(CHANGES.iter().all(|name| !offered.contains(name)), "{offered:?}");
    assert_eq!(offered.iter().filter(|name| **name == remote::LIST_COMPUTERS).count(), 1, "{offered:?}");
    #[cfg(target_os = "macos")]
    assert_eq!(offered, ["list_apps", "list_windows", "get_window_state", "list_computers"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn list_computers_looks_only_and_lists_the_enrolled_macs_as_json() {
    let (hub, dir) = hub_with_mika(true, false);
    assert!(read_only(remote::LIST_COMPUTERS));
    // No turn, no target, no arguments needed.
    let listed = computer(&hub, "mika", remote::LIST_COMPUTERS, json!({})).await.unwrap();
    assert!(listed.get("isError").is_none());
    assert_eq!(listed["content"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed["content"][0]["type"], "text");
    let text = listed["content"][0]["text"].as_str().expect("text");
    assert_eq!(serde_json::from_str::<Value>(text).expect("a JSON list"), json!([]), "no Mac is enrolled here");
    assert!(hub.screen.state()["agentBot"].is_null(), "listing takes no computer");

    let tools = computer_tools(&hub, "mika").await;
    let list = tool(&tools, remote::LIST_COMPUTERS);
    assert_eq!(list["annotations"]["readOnlyHint"], true);
    assert_eq!(list["inputSchema"], json!({"type": "object", "properties": {}, "additionalProperties": false}));
    assert_eq!(names(&tools).last().copied(), Some(remote::LIST_COMPUTERS));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_bot_without_computer_use_reaches_no_mac_and_sees_no_list() {
    let (hub, dir) = hub_with_mika(false, false);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    assert_eq!(refused(&hub, remote::LIST_COMPUTERS, json!({})).await, OFF);
    for name in LOOKS.into_iter().chain(CHANGES) {
        assert_eq!(refused(&hub, name, targeted(name, NOBODY)).await, OFF, "{name}");
    }
    // A bot this server doesn't know.
    let error = computer(&hub, "ghost", remote::LIST_COMPUTERS, json!({})).await.expect_err("refused").to_string();
    assert_eq!(error, "unknown bot");
    let error = computer(&hub, "ghost", "list_apps", targeted("list_apps", NOBODY)).await.expect_err("refused");
    assert_eq!(error.to_string(), "unknown bot");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn open_app_on_another_mac_takes_no_path_url_flag_or_argument() {
    let (hub, dir) = hub_with_mika(true, false);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    let apps = [
        json!("/Applications/TextEdit.app"),
        json!("/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"),
        json!("~/Applications/TextEdit.app"),
        json!("../TextEdit"),
        json!("Applications/TextEdit"),
        json!("C:\\TextEdit"),
        json!("file:///Applications/TextEdit.app"),
        json!("https://example.com"),
        json!("x-apple.systempreferences:com.apple.preference.security"),
        json!("mailto:someone"),
        json!("-a"),
        json!("-n"),
        json!("--args"),
        json!("--new"),
        json!(" -a TextEdit"),
        json!("TextEdit\n--args"),
        json!("TextEdit\u{0}"),
        json!(""),
        json!("   "),
        json!("a".repeat(256)),
        json!(7),
        json!(null),
        json!(true),
        json!(["TextEdit"]),
        json!({"name": "TextEdit"}),
    ];
    for app in apps {
        let error = refused(&hub, "open_app", json!({"app": app, "target": NOBODY})).await;
        assert_eq!(error, APP_NAME_ONLY, "{app}");
    }
    // Nothing rides along with the name.
    let extras = [
        ("args", json!(["--new"])),
        ("arguments", json!("-n")),
        ("url", json!("https://example.com")),
        ("path", json!("/Applications/TextEdit.app")),
        ("file", json!("notes.txt")),
        ("new_instance", json!(true)),
        ("background", json!(true)),
        ("env", json!({"X": "1"})),
        ("window_id", json!("w-1")),
        ("surface", json!("menubar")),
    ];
    for (key, value) in extras {
        let mut args = targeted("open_app", NOBODY);
        args[key] = value;
        assert_eq!(refused(&hub, "open_app", args).await, APP_NAME_ONLY, "`{key}`");
    }
    assert_eq!(refused(&hub, "open_app", json!({"target": NOBODY})).await, APP_NAME_ONLY, "no app at all");
    // A name or a bundle ID passes this check: what refuses it here is only that no such Mac is enrolled.
    for app in ["TextEdit", "Final Cut Pro", "com.apple.TextEdit", "Xcode-beta", "1Password 7"] {
        let error = refused(&hub, "open_app", json!({"app": app, "target": NOBODY})).await;
        assert_eq!(error, NOT_ENROLLED, "{app}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding F1, held as a gate: a name that carries flag-shaped words after a space is not "only an installed app's
/// name". The server refuses these before anything is sent, by the same check the Mac runs
/// (`agent_desktop::launchable`): see `open_app_names_that_only_look_plain_are_refused` there.
#[tokio::test]
async fn open_app_on_another_mac_takes_no_name_with_flags_inside_it() {
    let (hub, dir) = hub_with_mika(true, false);
    hub.begin_computer_turn("mika", TurnOrigin::Person);
    let mut passed = Vec::new();
    for app in ["TextEdit --args -x", "TextEdit -n", "TextEdit -W", "Calculator --new", "Safari --args https"] {
        if refused(&hub, "open_app", json!({"app": app, "target": NOBODY})).await != APP_NAME_ONLY {
            passed.push(app);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(passed.is_empty(), "passed on to the Mac as app names: {passed:?}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn on_a_mac_every_tool_takes_an_optional_target_and_saved_logins_are_not_offered() {
    let (hub, dir) = hub_with_mika(true, false);
    let tools = computer_tools(&hub, "mika").await;
    let expected =
        ["list_apps", "list_windows", "get_window_state", "click", "set_value", "open_app", "list_computers"];
    let mut offered = names(&tools);
    offered.sort_unstable();
    let mut sorted = expected;
    sorted.sort_unstable();
    assert_eq!(offered, sorted);
    for name in LOOKS.into_iter().chain(CHANGES) {
        let schema = &tool(&tools, name)["inputSchema"];
        assert_eq!(schema["properties"]["target"]["type"], "string", "{name}");
        let required = schema["required"].as_array().cloned().unwrap_or_default();
        assert!(!required.contains(&json!("target")), "{name}: `target` is left out to use this computer");
        assert_eq!(tool(&tools, name)["annotations"]["readOnlyHint"], LOOKS.contains(&name), "{name}");
    }
    assert!(tool(&tools, remote::LIST_COMPUTERS)["inputSchema"]["properties"].get("target").is_none());
    for name in LOOKS {
        assert!(read_only(name), "{name}");
    }
    for name in CHANGES.into_iter().chain([TYPE_LOGIN]) {
        assert!(!read_only(name), "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn on_a_mac_a_denied_call_takes_no_computer() {
    // Saved logins are refused on a Mac whatever the bot may do, and never reach the lock or the helper.
    let (hub, dir) = hub_with_mika(true, false);
    let error = refused(&hub, TYPE_LOGIN, json!({"login": "example", "field": "password"})).await;
    assert_eq!(error, "Saved login entry requires a verified secure field and is unavailable on macOS.");
    for name in ["drag", "type_text", "press_key", "screenshot", ""] {
        let error = refused(&hub, name, json!({})).await;
        assert_eq!(error, format!("unknown computer tool `{name}`"));
    }
    assert!(hub.screen.state()["agentBot"].is_null());
    std::fs::remove_dir_all(&dir).unwrap();

    // Computer use off for the bot: an untargeted call is refused before it takes this computer.
    let (hub, dir) = hub_with_mika(false, false);
    for name in LOOKS.into_iter().chain(CHANGES) {
        let mut args = targeted(name, NOBODY);
        args.as_object_mut().expect("an object").remove("target");
        assert_eq!(refused(&hub, name, args).await, OFF, "{name}");
    }
    assert!(hub.screen.state()["agentBot"].is_null());
    std::fs::remove_dir_all(&dir).unwrap();
}
