//! The installation role (`device | server`), written only by the authorized installer to
//! `~/Library/Application Support/<userDataFolder>/device/role`. It is never inferred from the database, a name,
//! argv or a connection. Only a Mac without the device folder keeps a host it was explicitly given (see
//! [`require_host`]); a folder without its marker, and anything untrusted or unreadable, fails closed.
//! Nimbus Desktop's `environment.ts` reads the same file the same way.
use anyhow::{Context, Result, bail, ensure};
use std::fs::Metadata;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Device,
    Server,
}

/// The longest valid marker: a role word and one trailing newline (`device\n`).
const MAX_LEN: u64 = 7;

/// The marker of this user's installed app (not `CODYNC_HOME`: launchd's host and an isolated fixture both read the
/// real one, and Dev reads its own folder).
fn installed_marker() -> PathBuf {
    super::home()
        .join("Library/Application Support")
        .join(crate::environment::Environment::current().user_data_folder())
        .join("device/role")
}

/// What the installed app's marker says; `None` only when its device folder doesn't exist at all.
pub fn installed() -> Result<Option<Role>> {
    read(&installed_marker())
}

/// Whether this start may run the host and open agent state. A `server` marker may. Without a device folder, only a
/// host explicitly provisioned before markers existed may: an installed host service (the Mini), an isolated
/// `CODYNC_HOME` fixture or a development build. A `device` marker refuses, and so does a device folder without its
/// marker or with an untrusted or unreadable one, whatever service is installed.
pub fn require_host() -> Result<()> {
    match installed()? {
        Some(Role::Server) => Ok(()),
        Some(Role::Device) => bail!("This Mac is set up as a device: it runs no host."),
        None if provisioned() => Ok(()),
        None => bail!("This Mac isn't set up as a server: install Nimbus as a server first."),
    }
}

/// A host provisioned without a marker: its launchd service is installed, it runs from its own `CODYNC_HOME` (the
/// service's own is the default data folder), or this isn't a release build.
fn provisioned() -> bool {
    let current = crate::environment::Environment::current();
    let default_home = super::home().join(current.data_folder());
    current != crate::environment::Environment::Main
        || super::installed()
        || std::env::var_os("CODYNC_HOME").is_some_and(|home| Path::new(&home) != default_home)
}

/// `device-node` runs only from its isolated device folder, which Nimbus passes as `CODYNC_HOME` and whose `role`
/// says `device`.
pub fn require_device_home() -> Result<()> {
    let home = std::env::var_os("CODYNC_HOME").context("device-node needs its device folder")?;
    let home = PathBuf::from(home);
    ensure!(home.is_absolute(), "device-node needs an absolute device folder");
    match read(&home.join("role"))? {
        Some(Role::Device) => Ok(()),
        _ => bail!("This Mac isn't set up as a device."),
    }
}

/// Reads a marker; `None` only when its folder doesn't exist. The folder must be a real directory of this user, exactly
/// `0700`, and hold the marker: a regular file of this user, `0600` (or owner read-only `0400`), no symlink at either.
/// A folder without its marker and any error other than "no folder" fail closed. The file is opened only once trusted.
fn read(path: &Path) -> Result<Option<Role>> {
    let folder = path.parent().context("this Mac's role marker has no folder")?;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    let Some(dir) = lstat(folder)? else { return Ok(None) };
    ensure!(
        dir.file_type().is_dir() && dir.uid() == me && dir.mode() & 0o7777 == 0o700,
        "this Mac's role folder is not trusted"
    );
    let meta = lstat(path)?.context("This Mac's role isn't set up yet.")?;
    ensure!(trusted_marker(&meta, me), "this Mac's role marker is not trusted");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .context("can't read this Mac's role")?;
    let opened = file.metadata().context("can't read this Mac's role")?;
    ensure!(
        opened.dev() == meta.dev() && opened.ino() == meta.ino() && trusted_marker(&opened, me),
        "this Mac's role marker changed while it was read"
    );
    let mut bytes = Vec::new();
    file.take(MAX_LEN + 1).read_to_end(&mut bytes).context("can't read this Mac's role")?;
    parse(&bytes).map(Some)
}

/// `symlink_metadata`, with `None` only for a path that doesn't exist.
fn lstat(path: &Path) -> Result<Option<Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("can't read this Mac's role"),
    }
}

fn trusted_marker(meta: &Metadata, me: u32) -> bool {
    meta.file_type().is_file()
        && meta.uid() == me
        && matches!(meta.mode() & 0o7777, 0o600 | 0o400)
        && meta.len() <= MAX_LEN
}

/// Exactly `device` or `server`, with at most one trailing `\n`.
fn parse(bytes: &[u8]) -> Result<Role> {
    match bytes.strip_suffix(b"\n").unwrap_or(bytes) {
        b"device" => Ok(Role::Device),
        b"server" => Ok(Role::Server),
        _ => bail!("this Mac's role marker is invalid"),
    }
}

#[cfg(test)]
mod tests;
