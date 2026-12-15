//! The person's own chat sends from the Nimbus app on this computer. A bearer token proves only "this user", which
//! the CLI, scripts and every agent this host runs share; the kernel's audit token on `desktop.sock` proves the
//! peer is the signed Nimbus app (`mac_peer::verify_app`). Only `send`, `respondPermission` and
//! `setDeviceAutoApprove` are taken here, and only a call made inside `serve` is the person's own on a
//! `Caller::Local` (`bots::typed_by_person`, `remote`): nothing in a request says so.

tokio::task_local! {
    /// Set only around a call read from a verified Nimbus app peer.
    static SIGNED_DESKTOP: ();
}

/// Whether the running call came over `desktop.sock` from the signed Nimbus app.
pub(super) fn signed_desktop() -> bool {
    SIGNED_DESKTOP.try_with(|()| ()).is_ok()
}

#[cfg(target_os = "macos")]
pub use listener::serve;

#[cfg(target_os = "macos")]
mod listener {
    use super::SIGNED_DESKTOP;
    use crate::api::devices::Caller;
    use crate::hub::Hub;
    use anyhow::{Result, bail, ensure};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};

    /// The person's own acts, and nothing else: a chat `send`, an answer on a computer card
    /// (`bots::check_computer_grant`) and turning a Mac's Always allow on (`remote`).
    const SIGNED_METHODS: [&str; 3] = ["send", "respondPermission", "setDeviceAutoApprove"];

    /// One `send` body (attachments travel as upload ids, not bytes).
    const MAX_REQUEST: u64 = 1 << 20;
    const READ_TIMEOUT: Duration = Duration::from_secs(10);

    /// Accepts the Nimbus app on `<data dir>/desktop.sock` (0600); any other peer is dropped unread.
    pub async fn serve(hub: Arc<Hub>) {
        let path = crate::service::data_dir().join("desktop.sock");
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), path = %path.display(), "can't listen for the Nimbus app");
                return;
            }
        };
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
                tracing::error!(error = format!("{error:#}"), "couldn't restrict the Nimbus app socket");
                return;
            }
        }
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    if let Err(error) = crate::screen::mac_peer::verify_app(&stream) {
                        tracing::warn!(error = format!("{error:#}"), "rejected Nimbus app peer");
                        continue;
                    }
                    let hub = hub.clone();
                    tokio::spawn(async move {
                        if let Err(error) = answer(&hub, stream).await {
                            tracing::warn!(error = format!("{error:#}"), "Nimbus app send failed");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(error = format!("{error:#}"), "Nimbus app accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// One line `{"method": "send", "body": {…}}` in; one line `{"ok": true, "value"}` or
    /// `{"ok": false, "error": {"status", "message"}}` out, as `host:call` answers the renderer.
    async fn answer(hub: &Arc<Hub>, stream: UnixStream) -> Result<()> {
        let (read, mut write) = stream.into_split();
        let mut line = String::new();
        let mut reader = BufReader::new(read.take(MAX_REQUEST));
        tokio::time::timeout(READ_TIMEOUT, reader.read_line(&mut line)).await??;
        ensure!(line.ends_with('\n'), "incomplete Nimbus app request");
        let mut request: serde_json::Map<String, Value> = serde_json::from_str(&line)?;
        let method =
            request.get("method").and_then(Value::as_str).and_then(|m| SIGNED_METHODS.iter().find(|s| **s == m));
        let Some(method) = method else { bail!("the Nimbus app socket takes only {SIGNED_METHODS:?}") };
        let body = request.remove("body").unwrap_or_default();
        let reply = match SIGNED_DESKTOP.scope((), crate::api::dispatch(hub, &Caller::Local, method, body)).await {
            Ok(value) => json!({"ok": true, "value": value}),
            Err(error) => {
                let (status, message) = crate::api::error_status(&error);
                json!({"ok": false, "error": {"status": status.as_u16(), "message": message}})
            }
        };
        let mut out = serde_json::to_vec(&reply)?;
        out.push(b'\n');
        write.write_all(&out).await?;
        write.shutdown().await?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "desktop_origin_tests.rs"]
mod tests;
