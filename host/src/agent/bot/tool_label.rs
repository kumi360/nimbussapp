//! A tool call in words: which MCP server and tool an agent's title names, whichever way it wrote it, the sentence
//! the apps show for it (in English; the apps translate it through their `{token}` phrases) and the kind of symbol
//! they draw beside it. One label serves the working line, the steps, Full conversation, the approval card and the
//! push: docs/features/chat-messages.md, "Tool calls".

use codync_agent::mcp_names::Renamed;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// What a call's symbol stands for. Codync's own tools use the symbol of the app feature they act on; an outside
/// server's tool is `Mcp`, drawn as its service's logo when `site` is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolIcon {
    Task,
    Thread,
    Bot,
    Network,
    Memory,
    Routine,
    Workflow,
    Connector,
    Login,
    Extensions,
    Computer,
    Plan,
    Skill,
    Artifact,
    File,
    DevServer,
    Fallbacks,
    Decision,
    Question,
    Rename,
    React,
    Message,
    Mcp,
}

/// A call's label, written on its entry as `tool`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolLabel {
    /// The server as Codync names it (`chat`, not the `codync-chat` an agent may know it by), or the outside one's.
    pub server: String,
    pub name: String,
    pub title: String,
    pub icon: ToolIcon,
    /// An outside service's domain, for its logo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
}

/// Why a call is shown by its tool's own name rather than a sentence of Codync's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// One of Codync's servers, a tool with no sentence yet (a new tool, or one renamed).
    UnknownBuiltIn,
}

impl Fallback {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownBuiltIn => "unknown_builtin",
        }
    }
}

/// What a label needs from outside the call: a task's title, a bot's name, an installed connector.
pub trait Names {
    fn task_title(&self, task: &str) -> Option<String>;
    fn bot_name(&self, bot: &str) -> Option<String>;
    /// An installed connector the agent knows as `server`: its name and its service's domain.
    fn connector(&self, server: &str) -> Option<(String, Option<String>)>;
}

/// The server and tool a title names: `mcp__chat__add_task` (Claude, pi; `mcp__codync_chat__…` when renamed),
/// `chat-add_task: add_task` (a permission request from Claude's adapter), and with `dotted` (Codex, whose MCP calls
/// come with no kind) `chat.add_task`.
pub fn parse(title: &str, dotted: bool) -> Option<(&str, &str)> {
    let t = title.trim();
    if let Some(rest) = t.strip_prefix("mcp__") {
        return named(rest.split_once("__")?);
    }
    if let Some((head, tool)) = t.split_once(": ")
        && let Some(server) = head.strip_suffix(tool).and_then(|s| s.strip_suffix('-'))
    {
        return named((server, tool));
    }
    if dotted { named(t.split_once('.')?) } else { None }
}

fn named<'a>((server, tool): (&'a str, &'a str)) -> Option<(&'a str, &'a str)> {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (word(server) && word(tool)).then_some((server, tool))
}

/// Antigravity joins `<server>_<tool>` with a single underscore (prefixed with `Run mcp_` or `mcp_` on 1.5.21+);
/// match only Codync's built-in servers supplied to this session (or their renamed names) so normal `snake_case`
/// tools like `read_file` or `run_command` and unsupplied custom connectors like `computer` never match.
fn parse_builtin_underscored<'a>(
    title: &'a str,
    renamed: &Renamed,
    builtins: &BTreeSet<String>,
) -> Option<(&'a str, &'a str)> {
    let t = title.trim();
    let t = t.strip_prefix("Run mcp_").or_else(|| t.strip_prefix("mcp_")).unwrap_or(t);
    // Check renamed built-ins first so `codync_chat_add_task` doesn't split on the `codync` server.
    for (asked, known) in renamed {
        if !builtins.contains(asked) || server_icon(asked).is_none() {
            continue;
        }
        let underscored = known.replace('-', "_");
        for prefix in [known.as_str(), underscored.as_str()] {
            if let Some(rest) = t.strip_prefix(prefix).and_then(|s| s.strip_prefix('_')) {
                let server = &t[..prefix.len()];
                return named((server, rest));
            }
        }
    }
    let (server, tool) = t.split_once('_')?;
    if !renamed.contains_key(server) && builtins.contains(server) && server_icon(server).is_some() {
        return named((server, tool));
    }
    None
}

/// The server as Codync requested it, for one the agent knows by another name (`codync-chat`, `codync_chat`), and
/// whether it is one of Codync's: a server under a name Codync's was renamed away from is the user's own.
fn requested<'a>(server: &'a str, renamed: &'a Renamed) -> (&'a str, bool) {
    renamed
        .iter()
        .find(|(_, known)| server == known.as_str() || server == known.replace('-', "_"))
        .map_or((server, !renamed.contains_key(server)), |(asked, _)| (asked.as_str(), true))
}

/// How a backend titles an MCP call without `mcp__` or `server-tool: tool`: Codex uses `server.tool`
/// ([`Self::Dotted`]), Antigravity uses `server_tool` for Codync's built-ins ([`Self::Underscored`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bare {
    None,
    Dotted,
    Underscored,
}

/// The call's label, and why it fell back to the tool's own name when it did. `None` for a call that isn't an MCP
/// tool (a command, a file read), which keeps the agent's own title. `bare` enables backend-specific bare titles,
/// and `builtins` restricts Codync built-in labels to servers actually supplied to this session.
pub fn label(
    title: &str,
    bare: Bare,
    input: &Value,
    renamed: &Renamed,
    builtins: &BTreeSet<String>,
    names: &dyn Names,
) -> Option<(ToolLabel, Option<Fallback>)> {
    let (server, tool, underscored) = if let Some((server, tool)) = parse(title, bare == Bare::Dotted) {
        (server, tool, false)
    } else if bare == Bare::Underscored
        && let Some((server, tool)) = parse_builtin_underscored(title, renamed, builtins)
    {
        (server, tool, true)
    } else {
        return None;
    };
    let (server, ours) = requested(server, renamed);
    let ours = ours && builtins.contains(server);
    let made =
        |icon, title: String, site| ToolLabel { server: server.to_owned(), name: tool.to_owned(), title, icon, site };
    if ours && let Some((icon, title)) = built_in(server, tool, input, names) {
        return Some((made(icon, title, None), None));
    }
    // Single-underscore titles (`memory_foo`) are ambiguous with normal/external tools, so never guess an
    // unknown Codync built-in (which would also hide `memory_*` calls as bookkeeping).
    if underscored {
        return None;
    }
    if ours && let Some(icon) = server_icon(server) {
        return Some((made(icon, words(tool), None), Some(Fallback::UnknownBuiltIn)));
    }
    let (shown, site) = names.connector(server).unwrap_or_else(|| (brand(server), known_site(server)));
    Some((made(ToolIcon::Mcp, format!("{shown} · {}", words(tool)), site), None))
}

/// The symbol of each of Codync's servers.
fn server_icon(server: &str) -> Option<ToolIcon> {
    Some(match server {
        "chat" => ToolIcon::Message,
        "team" | "manage" => ToolIcon::Bot,
        "codync" => ToolIcon::Network,
        "memory" => ToolIcon::Memory,
        "routines" => ToolIcon::Routine,
        "workflows" => ToolIcon::Workflow,
        "connectors" => ToolIcon::Connector,
        "computer" => ToolIcon::Computer,
        "composio" => ToolIcon::Extensions,
        _ => return None,
    })
}

/// The sentence for one of Codync's own tools, with what its arguments say (a task's title, a bot's name).
fn built_in(server: &str, tool: &str, input: &Value, names: &dyn Names) -> Option<(ToolIcon, String)> {
    use ToolIcon as I;
    // Antigravity wraps MCP tool arguments under `input["arguments"]`; read top-level first and fall back there.
    let nested = input.get("arguments").filter(|v| v.is_object());
    let str_arg = |obj: &Value, key: &str| {
        obj.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let arg = |key: &str| str_arg(input, key).or_else(|| nested.and_then(|args| str_arg(args, key)));
    let with = |icon, plain: &str, template: &str, token: &str, value: Option<String>| {
        Some((icon, value.map_or_else(|| plain.to_owned(), |v| template.replace(token, &v))))
    };
    let task = |key: &str| arg(key).map(|id| names.task_title(&id).unwrap_or(id));
    let file = |key: &str| arg(key).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(&p).to_owned());
    match (server, tool) {
        ("chat", "add_task") => with(I::Task, "Add task", "Add task: {title}", "{title}", arg("title")),
        ("chat", "steer_task") => with(I::Task, "Steer task", "Steer task: {title}", "{title}", task("task")),
        ("chat", "recall_task") => with(I::Task, "Recall task", "Recall task: {title}", "{title}", task("task")),
        ("chat", "work_status") => Some((I::Task, "Check tasks".into())),
        ("chat", "tell_thread") => {
            with(I::Thread, "Message thread", "Message thread: {title}", "{title}", task("thread"))
        }
        ("chat", "answer_thread") => {
            with(I::Thread, "Answer thread", "Answer thread: {title}", "{title}", task("thread"))
        }
        ("chat", "ask_chat") => Some((I::Question, "Ask the main chat".into())),
        ("chat" | "team" | "codync", "message_bot") => Some(asking(server, arg("botId"), names)),
        ("chat", "request_decision") => Some((I::Decision, "Ask you to choose".into())),
        ("chat", "send_file") => with(I::File, "Send file", "Send file: {name}", "{name}", file("path")),
        ("chat", "publish_artifact") => {
            with(I::Artifact, "Publish page", "Publish page: {title}", "{title}", arg("title").or_else(|| file("path")))
        }
        ("chat", "list_artifacts") => Some((I::Artifact, "List pages".into())),
        ("chat", "start_dev_server") => {
            with(I::DevServer, "Start dev server", "Start dev server: {name}", "{name}", arg("name"))
        }
        ("chat", "list_dev_servers" | "stop_dev_server" | "dev_server_logs") => Some((I::DevServer, words(tool))),
        ("chat", "save_plan") => Some((I::Plan, "Save plan".into())),
        ("chat", "save_skill") => with(I::Skill, "Save skill", "Save skill: {name}", "{name}", arg("name")),
        ("chat" | "codync", "set_name") => with(I::Rename, "Rename", "Rename to {name}", "{name}", arg("name")),
        ("chat", "set_fallbacks") => Some((I::Fallbacks, "Set fallback agents".into())),
        ("chat", "react") => Some((I::React, "React".into())),
        ("chat", "send_message") => Some((I::Message, "Send message".into())),
        ("team" | "manage" | "codync", "list_bots" | "list_team") => Some((I::Bot, "List bots".into())),
        ("manage", "create_bot") => with(I::Bot, "Create bot", "Create bot: {name}", "{name}", arg("name")),
        ("manage", "update_bot") => {
            let bot = arg("botId").map(|id| names.bot_name(&id).unwrap_or(id));
            with(I::Bot, "Change a bot's setup", "Change {bot}'s setup", "{bot}", bot)
        }
        ("codync", "whoami") => Some((I::Network, "Who am I".into())),
        ("codync", "check_inbox") => Some((I::Network, "Check inbox".into())),
        ("codync", "read_replies") => Some((I::Network, "Read replies".into())),
        ("memory", "read_memory") => Some((I::Memory, "Read memory".into())),
        ("memory", "search_memory") => Some((I::Memory, "Search memory".into())),
        ("memory", "search_history") => Some((I::Memory, "Search history".into())),
        ("memory", "edit_memory") => Some((I::Memory, "Update memory".into())),
        ("routines", "list_routines") => Some((I::Routine, "List routines".into())),
        ("routines", "save_routine") => {
            with(I::Routine, "Schedule a routine", "Schedule: {name}", "{name}", arg("name"))
        }
        ("routines", "follow_up") => Some((I::Routine, "Follow up later".into())),
        ("routines", "cancel_follow_up") => Some((I::Routine, "Cancel follow-up".into())),
        ("routines", "save_progress") => Some((I::Routine, "Save progress".into())),
        ("routines", "read_progress") => Some((I::Routine, "Read progress".into())),
        ("workflows", "list_workflows") => Some((I::Workflow, "List workflows".into())),
        ("workflows", "read_workflow") => Some((I::Workflow, "Read workflow".into())),
        ("workflows", "save_workflow") => Some((I::Workflow, "Save workflow".into())),
        ("workflows", "run_workflow") => Some((I::Workflow, "Run workflow".into())),
        ("connectors", "search_connectors" | "list_connectors") => Some((I::Connector, "Find connectors".into())),
        ("connectors", "request_connection") => Some((I::Connector, "Ask you to connect a service".into())),
        ("connectors", "request_login") => {
            with(I::Login, "Ask you to sign in", "Ask you to sign in to {site}", "{site}", arg("site"))
        }
        ("connectors", "list_logins") => Some((I::Login, "List sign-ins".into())),
        ("connectors", "request_secret") => Some((I::Login, "Ask you for a key".into())),
        ("connectors", "request_app") => {
            with(I::Extensions, "Ask you to add an app", "Ask you to add {app}", "{app}", arg("toolkit"))
        }
        ("computer", "launch_app") => {
            with(I::Computer, "Open an app", "Open app: {name}", "{name}", arg("name").or_else(|| arg("bundle_id")))
        }
        ("computer", "list_apps" | "list_windows" | "get_window_state" | "get_desktop_state" | "zoom") => {
            Some((I::Computer, "Look at the screen".into()))
        }
        ("computer", "click" | "double_click" | "right_click") => Some((I::Computer, "Click".into())),
        ("computer", "type_text" | "set_value" | "type_login") => Some((I::Computer, "Type".into())),
        ("computer", "press_key" | "hotkey") => Some((I::Computer, "Press keys".into())),
        ("computer", "scroll") => Some((I::Computer, "Scroll".into())),
        ("computer", "drag") => Some((I::Computer, "Drag".into())),
        ("computer", "browser_navigate") => with(I::Computer, "Open a page", "Go to {url}", "{url}", arg("url")),
        ("composio", "execute") => arg("slug").map(|slug| (I::Extensions, composio_action(&slug))),
        ("composio", "search_tools" | "get_tool" | "list_apps") => Some((I::Extensions, "Find tools".into())),
        _ => None,
    }
}

/// `message_bot`: a bot on another computer (`name@computer`) through the network, one here by its name.
fn asking(server: &str, bot: Option<String>, names: &dyn Names) -> (ToolIcon, String) {
    let Some(bot) = bot else { return (ToolIcon::Bot, "Ask a bot for help".into()) };
    if let Some((name, computer)) = bot.split_once('@') {
        return (ToolIcon::Network, format!("Ask {name} on {computer} for help"));
    }
    let icon = if server == "codync" { ToolIcon::Network } else { ToolIcon::Bot };
    (icon, format!("Ask {} for help", names.bot_name(&bot).unwrap_or(bot)))
}

/// A Composio action's slug (`GMAIL_SEND_EMAIL`) as its app and what it does: "Gmail · Send email".
fn composio_action(slug: &str) -> String {
    let lower = slug.to_lowercase();
    let (app, action) = lower.split_once('_').unwrap_or((&lower, ""));
    if action.is_empty() { brand(app) } else { format!("{} · {}", brand(app), words(action)) }
}

/// A tool's name in words: `create_pull_request` → "Create pull request".
pub fn words(name: &str) -> String {
    let spaced = name.replace(['_', '-'], " ");
    let mut chars = spaced.trim().chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// An outside server's name as its service writes it.
fn brand(server: &str) -> String {
    let known = [
        ("github", "GitHub"),
        ("gitlab", "GitLab"),
        ("posthog", "PostHog"),
        ("openai", "OpenAI"),
        ("hubspot", "HubSpot"),
    ];
    known.iter().find(|(id, _)| *id == server).map_or_else(|| words(server), |(_, name)| (*name).to_owned())
}

/// The domain of a well-known service, for an outside server that isn't one of Codync's connectors (the agent's own config).
fn known_site(server: &str) -> Option<String> {
    let known = [
        ("github", "github.com"),
        ("gitlab", "gitlab.com"),
        ("notion", "notion.so"),
        ("linear", "linear.app"),
        ("posthog", "posthog.com"),
        ("figma", "figma.com"),
        ("playwright", "playwright.dev"),
        ("slack", "slack.com"),
        ("sentry", "sentry.io"),
        ("vercel", "vercel.com"),
        ("supabase", "supabase.com"),
        ("cloudflare", "cloudflare.com"),
        ("stripe", "stripe.com"),
        ("gmail", "gmail.com"),
    ];
    known.iter().find(|(id, _)| *id == server).map(|(_, site)| (*site).to_owned())
}

/// A connector's service domain: its registry name's owner (`com.notion/mcp` → notion.so's `notion.com`), else its
/// remote URL's host without an `mcp.` or `api.` in front.
pub fn connector_site(registry_name: Option<&str>, url: Option<&str>) -> Option<String> {
    if let Some(owner) = registry_name.and_then(|r| r.split('/').next()) {
        let labels: Vec<&str> = owner.split('.').filter(|l| !l.is_empty()).collect();
        if labels.len() >= 2 && !(labels[0] == "io" && labels[1] == "github") {
            return Some(format!("{}.{}", labels[1], labels[0]));
        }
    }
    let host = url?.split("://").nth(1)?.split(['/', ':', '?']).next()?;
    let host = host.strip_prefix("mcp.").or_else(|| host.strip_prefix("api.")).unwrap_or(host);
    host.contains('.').then(|| host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Known;
    impl Names for Known {
        fn task_title(&self, task: &str) -> Option<String> {
            (task == "i1").then(|| "Fix login".into())
        }
        fn bot_name(&self, bot: &str) -> Option<String> {
            (bot == "b2").then(|| "Scout".into())
        }
        fn connector(&self, server: &str) -> Option<(String, Option<String>)> {
            (server == "notion-x").then(|| ("Notion".into(), Some("notion.com".into())))
        }
    }

    fn all_builtins() -> BTreeSet<String> {
        crate::mcp::BUILTIN_SERVERS.into_iter().chain(["codync"]).map(str::to_owned).collect()
    }

    fn of(title: &str, input: &Value) -> (ToolLabel, Option<Fallback>) {
        label(title, Bare::Dotted, input, &Renamed::new(), &all_builtins(), &Known).expect("a label")
    }

    #[test]
    fn every_way_an_agent_names_a_tool() {
        assert_eq!(parse("mcp__chat__add_task", false), Some(("chat", "add_task")));
        assert_eq!(parse("mcp__codync_chat__add_task", false), Some(("codync_chat", "add_task")));
        assert_eq!(parse("chat-add_task: add_task", false), Some(("chat", "add_task")));
        assert_eq!(parse("chat.add_task", true), Some(("chat", "add_task")));
        assert_eq!(parse("chat.add_task", false), None, "a dotted title is a file unless the call has no kind");
        assert_eq!(parse("Read src/main.rs", true), None);
        assert_eq!(parse("ls -la", true), None);
    }

    #[test]
    fn a_renamed_server_reads_as_codyncs() {
        let renamed = Renamed::from([("chat".to_owned(), "codync-chat".to_owned())]);
        let builtins = all_builtins();
        for title in ["mcp__codync_chat__work_status", "codync-chat.work_status"] {
            let (l, _) = label(title, Bare::Dotted, &json!({}), &renamed, &builtins, &Known).expect("label");
            assert_eq!((l.server.as_str(), l.title.as_str()), ("chat", "Check tasks"), "{title}");
        }
    }

    #[test]
    fn the_users_own_server_under_a_name_codyncs_left_is_theirs() {
        let renamed = Renamed::from([("memory".to_owned(), "codync-memory".to_owned())]);
        let (l, why) =
            label("memory.read_memory", Bare::Dotted, &json!({}), &renamed, &all_builtins(), &Known).expect("label");
        assert_eq!((l.title.as_str(), l.icon, why), ("Memory · Read memory", ToolIcon::Mcp, None));
    }

    #[test]
    fn codyncs_tools_read_as_sentences_with_their_arguments() {
        assert_eq!(of("mcp__chat__add_task", &json!({"title": "Fix login"})).0.title, "Add task: Fix login");
        assert_eq!(of("mcp__chat__add_task", &json!({})).0.title, "Add task");
        assert_eq!(of("mcp__chat__tell_thread", &json!({"thread": "i1"})).0.title, "Message thread: Fix login");
        assert_eq!(of("mcp__chat__tell_thread", &json!({"thread": "i9"})).0.title, "Message thread: i9");
        let asked = of("mcp__team__message_bot", &json!({"botId": "b2"})).0;
        assert_eq!((asked.title.as_str(), asked.icon), ("Ask Scout for help", ToolIcon::Bot));
        let far = of("mcp__team__message_bot", &json!({"botId": "Scout@mini"})).0;
        assert_eq!((far.title.as_str(), far.icon), ("Ask Scout on mini for help", ToolIcon::Network));
        assert_eq!(of("mcp__workflows__run_workflow", &json!({})).0.icon, ToolIcon::Workflow);
        assert_eq!(
            of("mcp__chat__send_file", &json!({"path": "/tmp/out/report.pdf"})).0.title,
            "Send file: report.pdf"
        );
        assert_eq!(of("mcp__composio__execute", &json!({"slug": "GMAIL_SEND_EMAIL"})).0.title, "Gmail · Send email");
    }

    #[test]
    fn a_new_codync_tool_falls_back_to_its_name() {
        let (l, why) = of("mcp__routines__brand_new_tool", &json!({}));
        assert_eq!(
            (l.title.as_str(), l.icon, why),
            ("Brand new tool", ToolIcon::Routine, Some(Fallback::UnknownBuiltIn))
        );
    }

    #[test]
    fn outside_servers_read_as_service_and_tool() {
        let (l, why) = of("mcp__github__create_pull_request", &json!({}));
        assert_eq!(
            (l.title.as_str(), l.icon, l.site.as_deref(), why),
            ("GitHub · Create pull request", ToolIcon::Mcp, Some("github.com"), None)
        );
        let notion = of("mcp__notion-x__notion-create-pages", &json!({})).0;
        assert_eq!(
            (notion.title.as_str(), notion.site.as_deref()),
            ("Notion · Notion create pages", Some("notion.com"))
        );
        assert_eq!(of("mcp__weather__get_forecast", &json!({})).0.site, None);
    }

    #[test]
    fn plain_calls_keep_their_titles() {
        let builtins = all_builtins();
        for bare in [Bare::None, Bare::Underscored] {
            assert!(label("Read src/main.rs", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("Terminal", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("read_file", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("run_command", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("unknown_tool", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(
                label("github_create_pull_request", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none()
            );
            assert!(label("memory_unknown_tool", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("memory_tools.lookup", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("chat_unknown_tool", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
        }
        // Single-underscore titles only parse for Antigravity, never for other backends.
        for bare in [Bare::None, Bare::Dotted] {
            assert!(
                label("chat_add_task", bare, &json!({"title": "Fix"}), &Renamed::new(), &builtins, &Known).is_none()
            );
            assert!(label("chat_send_message", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("memory_edit_memory", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
            assert!(label("memory_unknown_tool", bare, &json!({}), &Renamed::new(), &builtins, &Known).is_none());
        }
    }

    #[test]
    fn antigravity_single_underscore_builtin_tools_read_as_codyncs() {
        let builtins = all_builtins();
        let (task, why) = label(
            "chat_add_task",
            Bare::Underscored,
            &json!({"title": "Fix login"}),
            &Renamed::new(),
            &builtins,
            &Known,
        )
        .expect("task");
        assert_eq!(
            (task.server.as_str(), task.name.as_str(), task.title.as_str(), task.icon, why),
            ("chat", "add_task", "Add task: Fix login", ToolIcon::Task, None)
        );
        // Antigravity wraps MCP args under `input["arguments"]`.
        let (wrapped, _) = label(
            "chat_add_task",
            Bare::Underscored,
            &json!({"arguments": {"title": "Research ACP", "brief": "Check flags"}}),
            &Renamed::new(),
            &builtins,
            &Known,
        )
        .expect("wrapped args task");
        assert_eq!(wrapped.title, "Add task: Research ACP");

        let (msg, _) = label("chat_send_message", Bare::Underscored, &json!({}), &Renamed::new(), &builtins, &Known)
            .expect("send_message");
        assert_eq!(
            (msg.server.as_str(), msg.name.as_str(), msg.title.as_str(), msg.icon),
            ("chat", "send_message", "Send message", ToolIcon::Message)
        );

        let (mem, _) = label("memory_edit_memory", Bare::Underscored, &json!({}), &Renamed::new(), &builtins, &Known)
            .expect("edit_memory");
        assert_eq!(
            (mem.server.as_str(), mem.name.as_str(), mem.title.as_str(), mem.icon),
            ("memory", "edit_memory", "Update memory", ToolIcon::Memory)
        );

        let renamed = Renamed::from([("chat".to_owned(), "codync-chat".to_owned())]);
        let (renamed_task, why) = label(
            "codync_chat_add_task",
            Bare::Underscored,
            &json!({"arguments": {"title": "Ship fix"}}),
            &renamed,
            &builtins,
            &Known,
        )
        .expect("renamed built-in");
        assert_eq!(
            (renamed_task.server.as_str(), renamed_task.name.as_str(), renamed_task.title.as_str(), why),
            ("chat", "add_task", "Add task: Ship fix", None)
        );

        let renamed_mem = Renamed::from([("memory".to_owned(), "codync-memory".to_owned())]);
        assert!(
            label("memory_edit_memory", Bare::Underscored, &json!({}), &renamed_mem, &builtins, &Known).is_none(),
            "a server name Codync renamed away from isn't matched as Codync's underscored built-in"
        );
        let (renamed_edit, why) =
            label("codync_memory_edit_memory", Bare::Underscored, &json!({}), &renamed_mem, &builtins, &Known)
                .expect("renamed memory built-in");
        assert_eq!((renamed_edit.server.as_str(), renamed_edit.title.as_str(), why), ("memory", "Update memory", None));

        // Live Antigravity 1.5.21 prefixes MCP tool titles with `Run mcp_` (or `mcp_`).
        for title in ["Run mcp_chat_add_task", "mcp_chat_add_task"] {
            for input in [json!({"title": "Count two apples"}), json!({"arguments": {"title": "Count two apples"}})] {
                let (task, why) =
                    label(title, Bare::Underscored, &input, &Renamed::new(), &builtins, &Known).expect(title);
                assert_eq!(
                    (task.server.as_str(), task.name.as_str(), task.title.as_str(), task.icon, why),
                    ("chat", "add_task", "Add task: Count two apples", ToolIcon::Task, None),
                    "{title} with {input}"
                );
            }
            assert!(
                label(
                    title,
                    Bare::Underscored,
                    &json!({"title": "Count two apples"}),
                    &Renamed::new(),
                    &BTreeSet::new(),
                    &Known
                )
                .is_none(),
                "{title} stays None when chat is not supplied"
            );
            for bare in [Bare::None, Bare::Dotted] {
                assert!(
                    label(title, bare, &json!({"title": "Count two apples"}), &Renamed::new(), &builtins, &Known)
                        .is_none(),
                    "{title} ignored for non-Antigravity {bare:?}"
                );
            }
        }
        let (run_send, _) =
            label("Run mcp_chat_send_message", Bare::Underscored, &json!({}), &Renamed::new(), &builtins, &Known)
                .expect("Run mcp_chat_send_message");
        assert_eq!(
            (run_send.server.as_str(), run_send.name.as_str(), run_send.title.as_str(), run_send.icon),
            ("chat", "send_message", "Send message", ToolIcon::Message)
        );
        let (run_renamed, why) = label(
            "Run mcp_codync_chat_add_task",
            Bare::Underscored,
            &json!({"title": "Count two apples"}),
            &renamed,
            &builtins,
            &Known,
        )
        .expect("Run mcp_codync_chat_add_task");
        assert_eq!(
            (run_renamed.server.as_str(), run_renamed.name.as_str(), run_renamed.title.as_str(), why),
            ("chat", "add_task", "Add task: Count two apples", None)
        );
        // Unknown tool or bare `Run ` without `mcp_` must never match.
        assert!(
            label("Run mcp_memory_unknown_tool", Bare::Underscored, &json!({}), &Renamed::new(), &builtins, &Known)
                .is_none()
        );
        assert!(
            label(
                "Run chat_add_task",
                Bare::Underscored,
                &json!({"title": "Count two apples"}),
                &Renamed::new(),
                &builtins,
                &Known,
            )
            .is_none(),
            "bare `Run ` without `mcp_` must not match"
        );
        let chat_only = BTreeSet::from(["chat".to_owned()]);
        assert!(
            label("Run mcp_computer_list_apps", Bare::Underscored, &json!({}), &Renamed::new(), &chat_only, &Known)
                .is_none(),
            "unsupplied computer stays None even with Run mcp_ prefix"
        );
    }

    #[test]
    fn unsupplied_builtin_name_stays_external_not_codync_builtin() {
        // Session supplied only `chat` (neither `computer` nor `memory`): a custom connector named `computer`
        // must never be mislabeled as Codync's "Look at the screen".
        let chat_only = BTreeSet::from(["chat".to_owned()]);
        assert!(
            label("computer_list_apps", Bare::Underscored, &json!({}), &Renamed::new(), &chat_only, &Known).is_none(),
            "Antigravity underscored call for unsupplied computer keeps raw title"
        );
        for (title, bare) in [("mcp__computer__list_apps", Bare::None), ("computer.list_apps", Bare::Dotted)] {
            let (l, why) = label(title, bare, &json!({}), &Renamed::new(), &chat_only, &Known).expect("external label");
            assert_eq!(
                (l.server.as_str(), l.title.as_str(), l.icon, why),
                ("computer", "Computer · List apps", ToolIcon::Mcp, None),
                "{title} stays an external connector when computer isn't supplied"
            );
        }
        // Even if `avoid_clashes` renamed a user's `computer` connector, it is still not Codync's built-in.
        let renamed_computer = Renamed::from([("computer".to_owned(), "codync-computer".to_owned())]);
        assert!(
            label("codync_computer_list_apps", Bare::Underscored, &json!({}), &renamed_computer, &chat_only, &Known)
                .is_none()
        );
        let (ext, why) =
            label("mcp__codync_computer__list_apps", Bare::None, &json!({}), &renamed_computer, &chat_only, &Known)
                .expect("external renamed label");
        assert_eq!((ext.title.as_str(), ext.icon, why), ("Computer · List apps", ToolIcon::Mcp, None));

        // Once the session actually supplies `computer`, all three formats render as Codync's built-in.
        let with_computer = BTreeSet::from(["chat".to_owned(), "computer".to_owned()]);
        for (title, bare) in [
            ("computer_list_apps", Bare::Underscored),
            ("mcp__computer__list_apps", Bare::None),
            ("computer.list_apps", Bare::Dotted),
        ] {
            let (l, why) =
                label(title, bare, &json!({}), &Renamed::new(), &with_computer, &Known).expect("built-in label");
            assert_eq!(
                (l.server.as_str(), l.title.as_str(), l.icon, why),
                ("computer", "Look at the screen", ToolIcon::Computer, None),
                "{title} reads as Codync computer when supplied"
            );
        }
    }

    #[test]
    fn a_connectors_site() {
        assert_eq!(connector_site(Some("com.notion/mcp"), None).as_deref(), Some("notion.com"));
        assert_eq!(
            connector_site(Some("io.github.someone/x"), Some("https://mcp.linear.app/sse")).as_deref(),
            Some("linear.app")
        );
        assert_eq!(connector_site(None, Some("http://localhost:3000/mcp")), None);
    }
}
