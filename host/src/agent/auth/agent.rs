//! Starting an agent for a check, and letting it sign itself in.

use super::{check, launch_env, probe_dir};
use crate::keeper::client::Grants;
use crate::store::Store;
use anyhow::{Context, Result, anyhow, bail};
use codync_agent::acp::{self, Acp, Incoming};
use codync_agent::backends;
use codync_agent::registry::{Candidate, Cmd};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// An agent past `initialize`.
pub(crate) struct Started {
    pub(crate) acp: Arc<Acp>,
    /// Must stay open: the reader stops when nobody listens, and the agent then never answers.
    pub(crate) inbox: mpsc::UnboundedReceiver<Incoming>,
    /// Its answer to `initialize`.
    pub(crate) init: Value,
    pub(crate) cmd: Cmd,
}

/// Starts `backend` and completes `initialize`, trying each way to launch it.
pub(super) async fn start(store: &Store, backend: &str) -> Result<Started> {
    start_with(store, backend, None, &[]).await
}

/// [`start`] on `login_profile` (none: the computer's own login), with `extra` added to the agent's environment.
pub(crate) async fn start_with(
    store: &Store,
    backend: &str,
    login_profile: Option<&str>,
    extra: &[(&str, &str)],
) -> Result<Started> {
    let candidates = auth_candidates(backend, backends::launch_candidates(backend)?);
    let (mut env, grants) = launch_env(store, backend, login_profile)?;
    env.extend(extra.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())));
    start_candidates(backend, candidates, env, grants).await
}

/// Candidates for sign-in, model discovery, and usage probes.
///
/// Non-Antigravity harnesses keep only the installed CLI when there is one (e.g. OpenCode 1.x must not fall back to
/// the registry 2.x build against the user's database without `bot::launch`'s isolated DB path). Antigravity retains
/// its registry fallback so an older/broken local `agy` falls back cleanly to `antigravity-acp`, while a working
/// local `agy` finishes on iteration 0 without resolving the registry build.
fn auth_candidates(backend: &str, mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    if backends::agent_id(backend) != "antigravity" && matches!(candidates.first(), Some(Candidate::Ready(_))) {
        candidates.truncate(1);
    }
    candidates
}

async fn start_candidates(
    backend: &str,
    candidates: Vec<Candidate>,
    env: Vec<(String, String)>,
    mut grants: Grants,
) -> Result<Started> {
    let dir = probe_dir();
    tokio::fs::create_dir_all(&dir).await?;
    let mut last = None;
    let count = candidates.len();
    for (i, candidate) in candidates.into_iter().enumerate() {
        // A first `npx` run downloads the package: give the last candidate time.
        let budget = Duration::from_secs(if i + 1 < count { 20 } else { 180 });
        let cmd = match candidate.resolve(|_| {}).await {
            Ok(cmd) => cmd,
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        let turn = acp::first_session::turn(backend).await;
        let (acp, mut rx) = match Acp::spawn(&backends::acp_command(backend, &cmd, &env), &dir.to_string_lossy(), &env)
        {
            Ok(v) => v,
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        acp.until_session(turn);
        let init = acp.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                    // Ask for terminal sign-in methods (spec field and the older `_meta` flag),
                    // and for plain models with options, as bot sessions do (`bot::start_agent`).
                    "auth": {"terminal": true},
                    "_meta": {"terminal-auth": true, "parameterizedModelPicker": true},
                },
                "clientInfo": {"name": "codync", "title": "Codync", "version": env!("CARGO_PKG_VERSION")},
            }),
        );
        match tokio::time::timeout(budget, init).await {
            Ok(Ok(init)) => {
                std::mem::take(&mut grants).held_by(&acp);
                return Ok(Started { acp, inbox: rx, init, cmd });
            }
            Ok(Err(e)) => last = Some(backends::explain_exit(backend, e, &mut rx).await),
            Err(_) => last = Some(anyhow!("the agent didn't start within {}s", budget.as_secs())),
        }
        acp.kill().await;
    }
    Err(last.unwrap_or_else(|| anyhow!("couldn't start the agent")))
}

/// Lets the agent sign itself in (it usually opens a browser on this computer).
pub async fn authenticate(store: &Store, backend: &str, method: &str) -> Result<Value> {
    // A saved session makes WorkBuddy log out first, and that logout cancels the login.
    if backend == "workbuddy" {
        tokio::task::spawn_blocking(|| backends::move_saved_session_aside("workbuddy"))
            .await
            .context("couldn't prepare WorkBuddy sign-in")?;
    }
    let Started { acp, inbox, .. } = start(store, backend).await?;
    finish_sign_in(acp, inbox, method).await?;
    // The browser flow finished. Ask the account again; a prompt refusal no longer overrides it.
    // Completing `authenticate` is not itself proof: WorkBuddy still answers the next prompt
    // with "Authentication required" when the account isn't usable.
    backends::clear_prompt_refused(backend);
    check(store, backend).await
}

/// Signs account login profile `id` in the way its agent does itself: the first sign-in it offers that it runs on its
/// own (a browser on this computer). The caller checks what came of it.
pub(crate) async fn authenticate_account(store: &Store, backend: &str, id: &str) -> Result<()> {
    let Started { acp, inbox, init, cmd } = start_with(store, backend, Some(id), &[]).await?;
    let own = |m: &super::Method| matches!(m.kind, super::MethodKind::Agent);
    let Some(method) = acp::auth::methods(backend, &init, &cmd.program).into_iter().find(own) else {
        acp.kill().await;
        bail!("the agent offers no sign-in of its own");
    };
    finish_sign_in(acp, inbox, &method.id).await
}

/// Waits for the agent to finish sign-in `method`, then stops it.
async fn finish_sign_in(acp: Arc<Acp>, mut inbox: mpsc::UnboundedReceiver<Incoming>, method: &str) -> Result<()> {
    let res = tokio::time::timeout(Duration::from_mins(10), sign_in(&acp, &mut inbox, method)).await;
    acp.kill().await;
    match res {
        Ok(r) => r.map(drop).context("signing in"),
        Err(_) => bail!("Sign-in didn't finish within 10 minutes."),
    }
}

/// The agent's answer to `authenticate`. A headless CLI that only posts its sign-in page (`WorkBuddy`'s) gets it
/// opened here, once; what it asks of us meanwhile is refused.
async fn sign_in(acp: &Acp, inbox: &mut mpsc::UnboundedReceiver<Incoming>, method: &str) -> Result<Value> {
    let request = acp.request("authenticate", json!({"methodId": method}));
    tokio::pin!(request);
    let mut opened = false;
    loop {
        tokio::select! {
            result = &mut request => return result,
            incoming = inbox.recv() => match incoming {
                Some(Incoming::Request(request)) => {
                    request.refuse(acp::METHOD_NOT_FOUND, "not supported during sign-in").await?;
                }
                Some(Incoming::Closed { .. }) | None => bail!("the agent closed during sign-in"),
                Some(notification) => {
                    if !opened && let Some(url) = acp::codebuddy::sign_in_url(&notification) {
                        opened = true;
                        if !crate::service::open(OsStr::new(&url)) {
                            tracing::warn!("couldn't open the sign-in page");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("codync-auth-agent-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn auth_candidates_retains_fallback_only_for_antigravity() {
        let pair = || {
            vec![
                Candidate::Ready(Cmd { program: "'/usr/local/bin/cli'".into(), args: "acp".into() }),
                Candidate::Build(json!({"id": "registry-build"})),
            ]
        };
        assert_eq!(auth_candidates("antigravity", pair()).len(), 2, "antigravity retains registry fallback");
        assert_eq!(auth_candidates("antigravity-acp", pair()).len(), 2, "antigravity alias retains registry fallback");
        assert_eq!(
            auth_candidates("opencode", pair()).len(),
            1,
            "opencode keeps only its installed CLI so 1.x never falls back to registry 2.x"
        );
        assert_eq!(auth_candidates("cursor", pair()).len(), 1, "other harnesses keep only the installed CLI");
        let build_only = vec![Candidate::Build(json!({"id": "opencode"}))];
        assert_eq!(auth_candidates("opencode", build_only).len(), 1, "registry-only backends stay runnable");
    }

    #[tokio::test]
    async fn start_candidates_retains_and_uses_fallback_only_when_first_fails() {
        let dir = TempDir::new();
        let failing_path = dir.0.join("fail.py");
        std::fs::write(&failing_path, "import sys\nsys.stderr.write('unknown command: acp\\n')\nsys.exit(1)\n")
            .expect("write failing fixture");
        let ok_path = dir.0.join("ok.py");
        std::fs::write(
            &ok_path,
            concat!(
                "import json, sys\n",
                "for line in sys.stdin:\n",
                "    msg = json.loads(line)\n",
                "    if msg.get('method') == 'initialize':\n",
                "        resp = {'jsonrpc': '2.0', 'id': msg['id'], 'result': {'protocolVersion': 1, 'agentInfo': {'name': 'fallback-acp'}}}\n",
                "        print(json.dumps(resp), flush=True)\n",
            ),
        )
        .expect("write responder fixture");
        let cmd_for = |path: &PathBuf| Cmd { program: codync_agent::shell::python(path), args: String::new() };
        let unresolvable_registry = || {
            Candidate::Build(json!({
                "id": "antigravity-acp",
                "name": "Antigravity",
                "distribution": {},
            }))
        };

        // First candidate fails to initialize -> falls back to the second candidate and succeeds.
        let expected_program = cmd_for(&ok_path).program;
        let started = start_candidates(
            "antigravity",
            vec![Candidate::Ready(cmd_for(&failing_path)), Candidate::Ready(cmd_for(&ok_path))],
            vec![],
            Grants::default(),
        )
        .await
        .expect("fallback candidate succeeds");
        assert_eq!(started.init["agentInfo"]["name"], "fallback-acp");
        assert_eq!(started.cmd.program, expected_program);
        started.acp.kill().await;

        // First candidate succeeds -> registry fallback is never resolved.
        let started = start_candidates(
            "antigravity",
            vec![Candidate::Ready(cmd_for(&ok_path)), unresolvable_registry()],
            vec![],
            Grants::default(),
        )
        .await
        .expect("working local candidate skips registry build");
        assert_eq!(started.init["agentInfo"]["name"], "fallback-acp");
        started.acp.kill().await;

        // First candidate fails -> registry fallback IS attempted instead of being truncated away.
        let err = start_candidates(
            "antigravity",
            vec![Candidate::Ready(cmd_for(&failing_path)), unresolvable_registry()],
            vec![],
            Grants::default(),
        )
        .await
        .err()
        .expect("empty registry distribution fails when reached");
        assert!(
            !err.to_string().contains("unknown command: acp"),
            "error should come from the registry fallback candidate, not the first candidate: {err:#}"
        );
    }
}
