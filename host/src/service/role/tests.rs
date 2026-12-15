//! The installation role marker (Hard Rule #1: a Mac decides `device` or `server` before it opens agent state): what
//! `read` trusts and what `parse` accepts.
//!
//! Proof level: unit tests on marker files in a temporary folder of this user. Not shown here: a marker or folder owned
//! by another user (needs root), a marker swapped between the two looks at it, and `installed`, `require_host` and
//! `require_device_home`, which read this user's real folders and the process environment: the release path's proof.
use super::*;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};

const INVALID: &str = "this Mac's role marker is invalid";
const MARKER_UNTRUSTED: &str = "this Mac's role marker is not trusted";
const FOLDER_UNTRUSTED: &str = "this Mac's role folder is not trusted";
const NOT_SET_UP: &str = "This Mac's role isn't set up yet.";

/// A temporary home whose `device/role` is the marker; removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("nimbus-role-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    /// With its device folder (`0700`) and a marker holding `contents` (`0600`): what the installer writes.
    fn with(contents: &[u8]) -> Self {
        let home = Self::new();
        fs::create_dir(home.folder()).unwrap();
        chmod(&home.folder(), 0o700);
        fs::write(home.marker(), contents).unwrap();
        chmod(&home.marker(), 0o600);
        home
    }

    fn folder(&self) -> PathBuf {
        self.0.join("device")
    }

    fn marker(&self) -> PathBuf {
        self.folder().join("role")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // A folder a test left unreadable is opened again so it can be removed; a leftover is only a temporary file.
        if fs::symlink_metadata(self.folder()).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::set_permissions(self.folder(), fs::Permissions::from_mode(0o700));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn refusal(path: &Path) -> String {
    match read(path) {
        Ok(role) => panic!("{} was read as {role:?}", path.display()),
        Err(error) => format!("{error:#}"),
    }
}

fn shown(contents: &[u8]) -> String {
    format!("{:?}", String::from_utf8_lossy(contents))
}

#[test]
fn a_mac_without_a_device_folder_has_no_role_and_nothing_else_reads_as_none() {
    let home = Home::new();
    assert_eq!(read(&home.marker()).unwrap(), None, "no device folder at all");
    // The folder without its marker fails closed: it is never "no role".
    fs::create_dir(home.folder()).unwrap();
    chmod(&home.folder(), 0o700);
    assert_eq!(refusal(&home.marker()), NOT_SET_UP);
    // A file where the folder should be.
    let odd = Home::new();
    fs::write(odd.folder(), b"device\n").unwrap();
    chmod(&odd.folder(), 0o600);
    assert_eq!(refusal(&odd.marker()), FOLDER_UNTRUSTED);
    assert_eq!(refusal(Path::new("/")), "this Mac's role marker has no folder");
}

#[test]
fn a_marker_says_device_or_server_with_at_most_one_newline() {
    let said: [(&[u8], Role); 4] = [
        (b"device\n", Role::Device),
        (b"server\n", Role::Server),
        (b"device", Role::Device),
        (b"server", Role::Server),
    ];
    for (contents, role) in said {
        let home = Home::with(contents);
        assert_eq!(read(&home.marker()).unwrap(), Some(role), "{}", shown(contents));
        // Owner read-only is as good.
        chmod(&home.marker(), 0o400);
        assert_eq!(read(&home.marker()).unwrap(), Some(role), "{} read-only", shown(contents));
        assert_eq!(parse(contents).unwrap(), role);
    }
}

#[test]
fn anything_but_the_two_role_words_is_invalid() {
    // Each fits the longest valid marker, so only what it says refuses it.
    let invalid: &[&[u8]] = &[
        b"",
        b"\n",
        b"\n\n",
        b" device",
        b"device ",
        b"device\t",
        b"device\r",
        b"device\0",
        b"\ndevice",
        b"Device\n",
        b"DEVICE\n",
        b"Server\n",
        b"SERVER",
        b"devic",
        b"devices",
        b"servers",
        b"serve\n",
        b"node\n",
        b"client\n",
        b"host\n",
        b"both\n",
        b"mini\n",
        b"true\n",
        b"1\n",
        b"\"device",
        b"\xff\xfe",
        b"d\0vice\n",
    ];
    for contents in invalid {
        assert!(contents.len() <= 7, "{}", shown(contents));
        let home = Home::with(contents);
        assert_eq!(refusal(&home.marker()), INVALID, "{}", shown(contents));
        assert_eq!(parse(contents).expect_err("invalid").to_string(), INVALID, "{}", shown(contents));
    }
    // What `parse` alone would meet, were a longer marker ever read.
    let longer: &[&[u8]] =
        &[b"device\n\n", b"server\n\n", b"device\r\n", b"device\nserver", b"device\nserver\n", b"server device\n"];
    for contents in longer {
        assert_eq!(parse(contents).expect_err("invalid").to_string(), INVALID, "{}", shown(contents));
    }
}

#[test]
fn a_marker_longer_than_a_role_word_and_its_newline_is_never_opened() {
    let big = vec![b'a'; 4096];
    let long: &[&[u8]] =
        &[b"device\n\n", b"server\n\n", b"device\r\n", b"device\nserver\n", b"devices\n", big.as_slice()];
    for contents in long {
        let home = Home::with(contents);
        assert_eq!(refusal(&home.marker()), MARKER_UNTRUSTED, "{}", shown(&contents[..contents.len().min(16)]));
    }
}

#[test]
fn a_marker_anyone_else_could_read_or_write_is_not_trusted() {
    let home = Home::with(b"device\n");
    let modes = [
        0o644, 0o640, 0o604, 0o660, 0o606, 0o666, 0o620, 0o602, 0o610, 0o601, 0o700, 0o500, 0o200, 0o100, 0o000, 0o777,
    ];
    for mode in modes {
        chmod(&home.marker(), mode);
        assert_eq!(refusal(&home.marker()), MARKER_UNTRUSTED, "{mode:o}");
    }
    for mode in [0o600, 0o400] {
        chmod(&home.marker(), mode);
        assert_eq!(read(&home.marker()).unwrap(), Some(Role::Device), "{mode:o}");
    }
}

#[test]
fn a_device_folder_that_is_not_exactly_this_users_own_is_not_trusted() {
    let home = Home::with(b"server\n");
    for mode in [0o755, 0o750, 0o705, 0o770, 0o707, 0o777, 0o711, 0o710, 0o701, 0o500, 0o300, 0o600, 0o000] {
        chmod(&home.folder(), mode);
        assert_eq!(refusal(&home.marker()), FOLDER_UNTRUSTED, "{mode:o}");
    }
    chmod(&home.folder(), 0o700);
    assert_eq!(read(&home.marker()).unwrap(), Some(Role::Server));
}

#[test]
fn a_symlink_is_never_the_marker_nor_its_folder() {
    let real = Home::with(b"server\n");
    assert_eq!(read(&real.marker()).unwrap(), Some(Role::Server), "what the links point at is a valid marker");

    // The marker is a link to a valid marker.
    let linked = Home::new();
    fs::create_dir(linked.folder()).unwrap();
    chmod(&linked.folder(), 0o700);
    symlink(real.marker(), linked.marker()).unwrap();
    assert_eq!(refusal(&linked.marker()), MARKER_UNTRUSTED);
    // A link to nothing.
    fs::remove_file(linked.marker()).unwrap();
    symlink(linked.folder().join("missing"), linked.marker()).unwrap();
    assert_eq!(refusal(&linked.marker()), MARKER_UNTRUSTED);

    // The folder is a link to a valid folder.
    let moved = Home::new();
    symlink(real.folder(), moved.folder()).unwrap();
    assert_eq!(refusal(&moved.marker()), FOLDER_UNTRUSTED);
    // A folder link to nothing is still a folder that fails closed, never "no folder".
    let dangling = Home::new();
    symlink(dangling.0.join("missing"), dangling.folder()).unwrap();
    assert_eq!(refusal(&dangling.marker()), FOLDER_UNTRUSTED);
}

#[test]
fn only_a_regular_file_is_a_marker() {
    // A directory, with the marker's own mode.
    let home = Home::new();
    fs::create_dir(home.folder()).unwrap();
    chmod(&home.folder(), 0o700);
    fs::create_dir(home.marker()).unwrap();
    chmod(&home.marker(), 0o600);
    assert_eq!(refusal(&home.marker()), MARKER_UNTRUSTED);
    chmod(&home.marker(), 0o700);

    // A pipe: refused by what it is, so reading the role never waits on a writer.
    let piped = Home::new();
    fs::create_dir(piped.folder()).unwrap();
    chmod(&piped.folder(), 0o700);
    let path = std::ffi::CString::new(piped.marker().as_os_str().as_bytes()).unwrap();
    // SAFETY: `path` is a NUL-terminated string that lives throughout the call.
    let made = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    assert_eq!(made, 0, "mkfifo: {}", std::io::Error::last_os_error());
    chmod(&piped.marker(), 0o600);
    assert_eq!(refusal(&piped.marker()), MARKER_UNTRUSTED);
}
