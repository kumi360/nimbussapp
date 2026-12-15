//! Check the kernel's connected identity before replacing a live screen link: only the bundled
//! `nimbus-screen` helper, signed by Nimbus's team with its capture identifier, may attach.
use anyhow::{Result, ensure};
use core_foundation::{base::TCFType, data::CFData};
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement};
use std::os::fd::AsRawFd;

pub(super) fn verify(socket: &tokio::net::UnixStream) -> Result<()> {
    let label = crate::environment::Environment::current().service_label().trim_end_matches(".host");
    verify_signed(socket, &format!("{label}.capture"))
}

/// The Nimbus app itself (`app.nimbus.mac`, Nimbus's team): the desktop origin of the person's own chat sends.
pub(crate) fn verify_app(socket: &tokio::net::UnixStream) -> Result<()> {
    verify_signed(socket, crate::environment::Environment::current().service_label().trim_end_matches(".host"))
}

/// The kernel's audit token of the connected peer, never its pid (which may be reused), checked against Nimbus's
/// team and `identifier`.
fn verify_signed(socket: &tokio::net::UnixStream, identifier: &str) -> Result<()> {
    let mut token = [0_u8; 32];
    let mut len: libc::socklen_t = 32;
    // SAFETY: the socket lives throughout the call and len is the token buffer's capacity.
    let rc = unsafe {
        libc::getsockopt(socket.as_raw_fd(), 0, libc::LOCAL_PEERTOKEN, token.as_mut_ptr().cast(), &raw mut len)
    };
    ensure!(rc == 0 && len == 32, "missing peer audit token");
    let mut attributes = GuestAttributes::new();
    let data = CFData::from_buffer(&token);
    attributes.set_audit_token(data.as_concrete_TypeRef());
    let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)?;
    let requirement: SecRequirement = format!(
        r#"anchor apple generic and certificate leaf[subject.OU] = "J4BRDG56S5" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and identifier "{identifier}""#
    )
    .parse()?;
    code.check_validity(Flags::NONE, &requirement)?;
    Ok(())
}

/// `device-node` serves only the signed Nimbus app that spawned it (its pipe is the only way in): an unsigned or
/// foreign parent makes it exit.
pub(super) fn verify_parent() -> Result<()> {
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    ensure!(parent > 1, "device-node has no parent app");
    let mut attributes = GuestAttributes::new();
    attributes.set_pid(parent);
    let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)?;
    let app = crate::environment::Environment::current().service_label().trim_end_matches(".host");
    let requirement: SecRequirement = format!(
        r#"anchor apple generic and certificate leaf[subject.OU] = "J4BRDG56S5" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and identifier "{app}""#
    )
    .parse()?;
    code.check_validity(Flags::NONE, &requirement)?;
    // The parent may have exited and its pid been reused between the two reads.
    // SAFETY: getppid has no preconditions.
    ensure!(unsafe { libc::getppid() } == parent, "device-node's parent app exited");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn unrelated_same_user_cannot_replace_screen() {
        let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
        assert!(super::verify(&peer).is_err());
    }

    // Added for NB-003 (unit proof: the peer and the parent are this test run's own processes, which Nimbus's team
    // never signed; a signed Nimbus app or helper being accepted is the release path's proof).

    /// The desktop origin of the person's own sends: a peer that isn't the signed Nimbus app is refused.
    #[tokio::test]
    async fn unrelated_same_user_is_not_the_nimbus_app() {
        let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
        assert!(super::verify_app(&peer).is_err());
    }

    /// The two refusals above are about the peer's signature. Were the kernel to give no audit token for a socket
    /// pair, they would refuse before any signature was looked at and prove nothing about it.
    #[tokio::test]
    async fn an_unrelated_peer_is_refused_for_its_signature_not_for_a_missing_token() {
        let (peer, _other) = tokio::net::UnixStream::pair().unwrap();
        for refused in [super::verify(&peer), super::verify_app(&peer)] {
            let error = format!("{:#}", refused.expect_err("refused"));
            assert!(!error.contains("missing peer audit token"), "{error}");
        }
    }

    /// `device-node` under anything but the signed Nimbus app (here: the test runner) exits.
    #[test]
    fn a_parent_that_is_not_the_nimbus_app_is_refused() {
        assert!(super::verify_parent().is_err());
    }
}
