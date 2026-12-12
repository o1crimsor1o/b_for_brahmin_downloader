//! Viewer link and password handling.
//!
//! A Viewer link's `#` fragment is its decryption key, so the link is a secret. Pass every message
//! that could contain it through [`ShareAccess::redact`] before showing or logging it.

use std::env;

use anyhow::{Result, ensure};
use proton_drive_rs::parse_public_link_url;

/// Instruction appended to every missing or invalid link error.
pub const VIEWER_LINK_HELP: &str = "In Proton Drive, share the folder as Viewer and copy the full link, including everything after #.";

/// A Viewer link and its optional separate password.
///
/// `Debug` is not derived because both fields are secrets.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ShareAccess {
    /// Full Viewer link, including its `#` fragment.
    pub link: String,
    /// Separate share password, or empty when the link has none.
    pub password: String,
}

impl ShareAccess {
    /// Reads `BRAHMIN_SHARE_URL` and `BRAHMIN_SHARE_PASSWORD`. Unset variables become empty.
    pub fn from_env() -> Self {
        Self {
            link: env::var("BRAHMIN_SHARE_URL")
                .unwrap_or_default()
                .trim()
                .into(),
            password: env::var("BRAHMIN_SHARE_PASSWORD").unwrap_or_default(),
        }
    }

    /// Reads the environment, then falls back to the family's default catalog link so Settings
    /// opens prefilled.
    pub fn for_interactive_settings() -> Self {
        let mut access = Self::from_env();
        if access.link.is_empty() {
            // This link ships in every build, so anyone with the app or the source can read that
            // catalog.
            access.link = "https://drive.proton.me/urls/XXN36H14M8#nolEn1CTJmhN".into();
        }
        access
    }

    /// Checks that the link is a complete Proton Drive Viewer link. `location` tells the user where
    /// to fix it.
    ///
    /// # Errors
    ///
    /// Fails when the link is missing or malformed. The error never includes the link.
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

    /// Returns the separate password, or `None` when it is empty.
    pub fn password(&self) -> Option<String> {
        (!self.password.is_empty()).then(|| self.password.clone())
    }

    /// Hides the share's secrets in diagnostics: the full link, its token and fragment, and the separate password,
    /// including percent-encoded copies and partial copies of at least [`PARTIAL_SECRET`] characters. The path
    /// after `/urls/` of any Proton Drive link is hidden too.
    pub fn redact(&self, text: &str) -> String {
        let mut exact = vec![self.link.clone()];
        let mut partial = vec![self.password.clone()];
        if let Ok((token, fragment)) = parse_public_link_url(&self.link) {
            partial.extend([token, fragment]);
        }
        let encoded: Vec<String> = exact
            .iter()
            .chain(&partial)
            .flat_map(|secret| percent_encodings(secret))
            .collect();
        exact.extend(encoded);
        let text: Vec<char> = text.chars().collect();
        let mut hidden = vec![false; text.len()];
        for (secrets, shortest) in [(&exact, usize::MAX), (&partial, PARTIAL_SECRET)] {
            for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
                let secret: Vec<char> = secret.chars().collect();
                hide_matches(&text, &secret, shortest.min(secret.len()), &mut hidden);
            }
        }
        hide_share_paths(&text, &mut hidden);
        let mut out = String::with_capacity(text.len());
        for (index, ch) in text.iter().enumerate() {
            if !hidden[index] {
                out.push(*ch);
            } else if index == 0 || !hidden[index - 1] {
                out.push_str(REDACTED);
            }
        }
        out
    }
}

/// The shortest run copied from a token, fragment, or password that is still hidden. These are random, so a
/// run this long doesn't occur in other text by chance.
pub const PARTIAL_SECRET: usize = 8;
/// Text shown in place of each hidden run.
const REDACTED: &str = "[redacted]";

/// Marks every run of at least `shortest` characters that also occurs in `secret`.
fn hide_matches(text: &[char], secret: &[char], shortest: usize, hidden: &mut [bool]) {
    for start in 0..text.len() {
        let longest = (0..secret.len())
            .map(|from| {
                text[start..]
                    .iter()
                    .zip(&secret[from..])
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(0);
        if longest >= shortest {
            hidden[start..start + longest].fill(true);
        }
    }
}

/// Marks the path after `/urls/`, up to whitespace or a quote, in every Proton Drive link.
fn hide_share_paths(text: &[char], hidden: &mut [bool]) {
    // Matches both Proton Drive domains and links for shares other than the configured one.
    const MARKER: [char; 6] = ['/', 'u', 'r', 'l', 's', '/'];
    for start in 0..text.len().saturating_sub(MARKER.len()) {
        if text[start..start + MARKER.len()] == MARKER {
            let path = start + MARKER.len();
            let end = text[path..]
                .iter()
                .position(|ch| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')'))
                .map_or(text.len(), |offset| path + offset);
            hidden[path..end].fill(true);
        }
    }
}

/// The secret percent-encoded with upper- and lowercase hex, and form-encoded with `+` for spaces.
fn percent_encodings(secret: &str) -> Vec<String> {
    let encode = |upper: bool| {
        secret
            .bytes()
            .map(|byte| {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    char::from(byte).to_string()
                } else if upper {
                    format!("%{byte:02X}")
                } else {
                    format!("%{byte:02x}")
                }
            })
            .collect::<String>()
    };
    let upper = encode(true);
    let form = upper.replace("%20", "+");
    let mut forms = vec![upper, encode(false), form];
    forms.retain(|form| form != secret);
    forms.sort_unstable();
    forms.dedup();
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Link errors explain what to copy without repeating the secret, and full copies are redacted.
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

    /// Encoded, truncated, and unrelated share links are hidden, while ordinary links and short
    /// words are kept.
    #[test]
    fn hides_encoded_and_partial_copies_and_other_share_links() {
        let access = ShareAccess {
            link: "https://drive.proton.me/urls/AB12CD34EF#k3y/Fragment+Value=".into(),
            password: "pass word!".into(),
        };
        let cases = [
            ("token AB12CD34EF", "token [redacted]"),
            ("start AB12CD34 cut", "start [redacted] cut"),
            (
                "fragment k3y%2FFragment%2BValue%3D sent",
                "fragment [redacted] sent",
            ),
            ("lower k3y%2fFragment%2bValue%3d", "lower [redacted]"),
            ("tail Fragment+Va... end", "tail [redacted]... end"),
            (
                "pw pass+word%21 and pass%20word%21",
                "pw [redacted] and [redacted]",
            ),
            (
                "other https://drive.proton.me/urls/ZZZZ9999#abc failed",
                "other https://drive.proton.me/urls/[redacted] failed",
            ),
            (
                "Visit https://www.nexusmods.com/fallout76/mods/3615 now",
                "Visit https://www.nexusmods.com/fallout76/mods/3615 now",
            ),
            ("short pass is fine", "short pass is fine"),
        ];
        for (input, expected) in cases {
            assert_eq!(access.redact(input), expected, "{input}");
        }
    }
}
