use std::env;

use anyhow::{Result, ensure};
use proton_drive_rs::parse_public_link_url;

pub const VIEWER_LINK_HELP: &str = "In Proton Drive, share the folder as Viewer and copy the full link, including everything after #.";

#[derive(Clone, Default, PartialEq, Eq)]
pub struct ShareAccess {
    pub link: String,
    pub password: String,
}

impl ShareAccess {
    pub fn from_env() -> Self {
        Self {
            link: env::var("BRAHMIN_SHARE_URL")
                .unwrap_or_default()
                .trim()
                .into(),
            password: env::var("BRAHMIN_SHARE_PASSWORD").unwrap_or_default(),
        }
    }

    pub fn validate(&self, location: &str) -> Result<()> {
        ensure!(
            !self.link.is_empty(),
            "Viewer link is missing. {location} {VIEWER_LINK_HELP}"
        );
        ensure!(
            (self.link.starts_with("https://drive.proton.me/urls/")
                || self.link.starts_with("https://drive.protonmail.com/urls/"))
                && !self.link.chars().any(char::is_whitespace)
                && parse_public_link_url(&self.link).is_ok(),
            "Invalid Proton Drive Viewer link. {location} {VIEWER_LINK_HELP}"
        );
        Ok(())
    }

    pub fn password(&self) -> Option<String> {
        (!self.password.is_empty()).then(|| self.password.clone())
    }

    /// Remove the full link, URL token and fragment, and separate password from diagnostics.
    pub fn redact(&self, text: &str) -> String {
        let mut secrets = vec![self.link.as_str(), self.password.as_str()];
        let parts = parse_public_link_url(&self.link).ok();
        if let Some((token, fragment)) = &parts {
            secrets.extend([token.as_str(), fragment.as_str()]);
        }
        secrets.sort_unstable_by_key(|secret| std::cmp::Reverse(secret.len()));
        let mut text = text.to_owned();
        for secret in secrets.into_iter().filter(|secret| !secret.is_empty()) {
            text = text.replace(secret, "[redacted]");
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guides_users_to_the_full_viewer_link_without_echoing_secrets() {
        let mut access = ShareAccess {
            link: "https://drive.proton.me/urls/TOKEN".into(),
            password: "private-password".into(),
        };
        let error = access.validate("Open Settings.").unwrap_err().to_string();
        assert!(error.contains("including everything after #"));
        assert!(!error.contains("TOKEN"));
        access.link.push_str("#fragment");
        assert!(access.validate("Open Settings.").is_ok());
        let message = format!("{} TOKEN fragment private-password", access.link);
        assert_eq!(
            access.redact(&message),
            "[redacted] [redacted] [redacted] [redacted]"
        );
    }
}
