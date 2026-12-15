//! Build identity. Development and production must never own the same service or data.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Main,
    Dev,
}

impl Environment {
    pub const fn current() -> Self {
        match option_env!("CODYNC_ENV") {
            Some(value) => match value.as_bytes() {
                b"main" => Self::Main,
                _ => Self::Dev,
            },
            None => Self::Dev,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Dev => "dev",
        }
    }

    pub const fn port(self) -> u16 {
        match self {
            Self::Main => 19422,
            Self::Dev => 19423,
        }
    }

    pub const fn data_folder(self) -> &'static str {
        match self {
            Self::Main => ".nimbus-host",
            Self::Dev => ".nimbus-host-dev",
        }
    }

    /// Nimbus Desktop's `userData` folder name under `~/Library/Application Support`, which holds `device/role`.
    #[cfg(any(target_os = "macos", test))]
    pub const fn user_data_folder(self) -> &'static str {
        match self {
            Self::Main => "Nimbus Desktop",
            Self::Dev => "Nimbus Desktop Dev",
        }
    }

    #[cfg(any(unix, test))]
    pub const fn service_label(self) -> &'static str {
        match self {
            Self::Main => "app.nimbus.mac.host",
            Self::Dev => "app.nimbus.mac.dev.host",
        }
    }

    #[cfg(any(unix, test))]
    pub const fn update_label(self) -> &'static str {
        match self {
            Self::Main => "app.nimbus.mac.update",
            Self::Dev => "app.nimbus.mac.dev.update",
        }
    }

    #[cfg(any(unix, test))]
    pub const fn systemd_unit(self) -> &'static str {
        match self {
            Self::Main => "nimbus-host.service",
            Self::Dev => "nimbus-dev-host.service",
        }
    }

    #[cfg(any(windows, test))]
    pub const fn windows_value(self) -> &'static str {
        match self {
            Self::Main => "NimbusHost",
            Self::Dev => "NimbusDevHost",
        }
    }

    #[cfg(any(windows, test))]
    pub const fn supervisor(self) -> &'static str {
        match self {
            Self::Main => "codync-hostw.exe",
            Self::Dev => "codync-dev-hostw.exe",
        }
    }

    pub const fn cloud_url(self) -> &'static str {
        match self {
            Self::Main | Self::Dev => "",
        }
    }

    /// The public half of the cloud's device certificate key (b64url Ed25519), `DEVICE_CERT_KEY` in `cloud/`.
    #[cfg(not(test))]
    pub const fn device_cert_key(self) -> &'static str {
        match self {
            Self::Main => "jhV6Zn1dssGFaqaQKAKtthx_YGia3RZfF7nQ9iRGif4",
            Self::Dev => "9ppxYC4IiF7d4FEKIxFr0AdUoI0IDOP5y6cZa-OC2YQ",
        }
    }

    pub const fn url_scheme(self) -> &'static str {
        match self {
            Self::Main => "nimbus",
            Self::Dev => "nimbus-dev",
        }
    }

    pub fn require_release_updates(self) -> anyhow::Result<()> {
        let _ = self;
        anyhow::bail!("Self-updates are disabled in Nimbus")
    }
}

#[cfg(test)]
mod tests {
    use super::Environment::{Dev, Main};

    #[test]
    fn development_cannot_replace_production_resources() {
        assert_eq!(Main.port(), 19422);
        assert_eq!(Main.data_folder(), ".nimbus-host");
        assert_eq!(Main.service_label(), "app.nimbus.mac.host");
        assert_eq!(Main.update_label(), "app.nimbus.mac.update");
        assert_eq!(Main.systemd_unit(), "nimbus-host.service");
        assert_eq!(Main.windows_value(), "NimbusHost");
        assert_eq!(Main.supervisor(), "codync-hostw.exe");
        assert_eq!(Main.url_scheme(), "nimbus");
        assert_eq!(Main.cloud_url(), "");
        assert_eq!(Dev.cloud_url(), "");
        assert_ne!(Main.port(), Dev.port());
        for (main, dev) in [
            (Main.data_folder(), Dev.data_folder()),
            (Main.service_label(), Dev.service_label()),
            (Main.update_label(), Dev.update_label()),
            (Main.systemd_unit(), Dev.systemd_unit()),
            (Main.windows_value(), Dev.windows_value()),
            (Main.supervisor(), Dev.supervisor()),
            (Main.url_scheme(), Dev.url_scheme()),
        ] {
            assert_ne!(main, dev);
        }
        assert!(Dev.require_release_updates().is_err());
        assert!(Main.require_release_updates().is_err());
    }
}
