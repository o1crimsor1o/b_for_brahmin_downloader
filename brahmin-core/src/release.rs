//! Signed promotion records for the curated pack.
//!
//! The share holds one small signed file, [`CURRENT_RELEASE_PATH`], that names the live pack
//! manifest by path and hash. Replacing it is the last step of a publish, so players see either the
//! old pack or the complete new one.
//!
//! The installer embeds the public key. Publication numbers only increase, which stops an old
//! signed record from being replayed. A deliberate rollback republishes an older pack under a new
//! number.

use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{integrity::is_sha256, manifest::is_relative_path};

/// Path of the signed record in the share.
pub const CURRENT_RELEASE_PATH: &str = "pack/current.json";

/// Everything an installer needs to find and trust one pack.
///
/// `Debug` is not derived because the Viewer link is a secret.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackConnection {
    /// Permanent pack ID.
    pub pack_id: String,
    /// Ed25519 public key in hexadecimal.
    pub public_key: String,
    /// Full Viewer link, including its `#` fragment.
    pub viewer_link: String,
}

impl PackConnection {
    /// Checks that the connection can be used.
    ///
    /// # Errors
    ///
    /// Fails when the pack ID is empty, the public key is malformed, or the Viewer link is
    /// incomplete.
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.pack_id.trim().is_empty(), "missing pack ID");
        let mut bytes = [0; 32];
        hex::decode_to_slice(&self.public_key, &mut bytes)
            .context("invalid public key encoding")?;
        VerifyingKey::from_bytes(&bytes).context("invalid public key")?;
        self.access()
            .validate("Use the Viewer link for the published pack.")
    }

    /// Returns the link for opening and redacting. Packs never use a separate share password.
    pub fn access(&self) -> crate::share_settings::ShareAccess {
        crate::share_settings::ShareAccess {
            link: self.viewer_link.clone(),
            password: String::new(),
        }
    }
}

/// Prefix that stops a signature made for another purpose or format version from verifying here.
const SIGNATURE_DOMAIN: &[u8] = b"brahmin-pack/current-release/v1\0";

/// Which release of a pack is live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentRelease {
    /// Permanent pack ID.
    pub pack_id: String,
    /// Publication number, starting at 1. Each promotion uses a higher one.
    pub publication: u64,
    /// What players get.
    pub state: ReleaseState,
}

/// Whether a pack can be downloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReleaseState {
    /// A release is live.
    Available {
        /// Version label shown to players.
        version: String,
        /// Path of the pack manifest in the share.
        manifest_path: String,
        /// SHA-256 of the manifest bytes.
        manifest_sha256: String,
        /// Oldest installer version that can install it.
        minimum_installer_version: String,
    },
    /// The pack is retired. Existing installs keep working.
    Unavailable,
}

/// A [`CurrentRelease`] with its Ed25519 signature, as stored in the share.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRelease {
    /// Exact JSON bytes, carried as a string so verification needs no canonicalizer.
    payload: String,
    /// Signature in hexadecimal.
    signature: String,
}

impl SignedRelease {
    /// Returns the hexadecimal public key for a private signing seed.
    pub fn public_key_for_seed(seed: &[u8; 32]) -> String {
        hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
    }

    /// Signs a record with a private seed.
    ///
    /// # Errors
    ///
    /// Fails when the record is invalid.
    pub fn sign_with_seed(release: &CurrentRelease, seed: &[u8; 32]) -> Result<Self> {
        Self::sign(release, &SigningKey::from_bytes(seed))
    }

    /// Signs a record.
    ///
    /// # Errors
    ///
    /// Fails when the record is invalid.
    pub fn sign(release: &CurrentRelease, key: &SigningKey) -> Result<Self> {
        release.validate()?;
        let payload = serde_json::to_string(release)?;
        let signature = hex::encode(key.sign(&signature_message(&payload)).to_bytes());
        Ok(Self { payload, signature })
    }

    /// Verifies the record with a hexadecimal public key.
    ///
    /// # Errors
    ///
    /// Fails when the key is malformed, and for the same reasons as [`Self::verify`].
    pub fn verify_with_hex_key(
        &self,
        public_key: &str,
        expected_pack: &str,
        previous: Option<&CurrentRelease>,
    ) -> Result<CurrentRelease> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(public_key, &mut bytes).context("invalid public key encoding")?;
        let key = VerifyingKey::from_bytes(&bytes).context("invalid public key")?;
        self.verify(&key, expected_pack, previous)
    }

    /// Checks the signature and returns the record.
    ///
    /// Pass the last verified record as `previous` to reject replays. The same record is accepted
    /// again. A rollback uses a higher publication number with an older pack version.
    ///
    /// # Errors
    ///
    /// Fails when the signature or record is invalid, the record is for another pack, or it is not
    /// newer than `previous`.
    pub fn verify(
        &self,
        key: &VerifyingKey,
        expected_pack: &str,
        previous: Option<&CurrentRelease>,
    ) -> Result<CurrentRelease> {
        let mut signature = [0; 64];
        hex::decode_to_slice(&self.signature, &mut signature)
            .context("invalid release signature encoding")?;
        key.verify_strict(
            &signature_message(&self.payload),
            &Signature::from_bytes(&signature),
        )
        .context("invalid release signature")?;
        let release: CurrentRelease = serde_json::from_str(&self.payload)?;
        release.validate()?;
        ensure!(
            release.pack_id == expected_pack,
            "release is for a different pack"
        );
        if let Some(previous) = previous {
            ensure!(
                release.publication > previous.publication || release == *previous,
                "release record is stale or conflicts with the previously verified record"
            );
        }
        Ok(release)
    }
}

impl CurrentRelease {
    /// Checks the record's fields.
    ///
    /// # Errors
    ///
    /// Fails when the pack ID is empty, the publication number is zero, or an available release has
    /// an empty version, an unsafe manifest path, or a malformed hash.
    fn validate(&self) -> Result<()> {
        ensure!(!self.pack_id.trim().is_empty(), "missing pack ID");
        ensure!(self.publication > 0, "invalid publication number");
        if let ReleaseState::Available {
            version,
            manifest_path,
            manifest_sha256,
            minimum_installer_version,
        } = &self.state
        {
            ensure!(!version.trim().is_empty(), "missing pack version");
            ensure!(
                !minimum_installer_version.trim().is_empty(),
                "missing minimum installer version"
            );
            ensure!(is_relative_path(manifest_path), "invalid manifest path");
            ensure!(is_sha256(manifest_sha256), "invalid manifest hash");
        }
        Ok(())
    }
}

/// Returns the bytes that are signed for a payload.
fn signature_message(payload: &str) -> Vec<u8> {
    [SIGNATURE_DOMAIN, payload.as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edited payloads, older publications, and a reused number with different content are refused.
    #[test]
    fn rejects_tampering_stale_records_and_reused_publication_numbers() -> Result<()> {
        let key = SigningKey::from_bytes(&[1; 32]);
        let release = CurrentRelease {
            pack_id: "pack".into(),
            publication: 2,
            state: ReleaseState::Unavailable,
        };
        let mut signed = SignedRelease::sign(&release, &key)?;
        assert_eq!(
            signed.verify(&key.verifying_key(), "pack", Some(&release))?,
            release
        );
        signed.payload.push(' ');
        assert!(signed.verify(&key.verifying_key(), "pack", None).is_err());

        let mut other = release.clone();
        other.state = ReleaseState::Available {
            version: "1".into(),
            manifest_path: "releases/1.json".into(),
            manifest_sha256: "a".repeat(64),
            minimum_installer_version: "0.23.0".into(),
        };
        for publication in [1, 2] {
            other.publication = publication;
            assert!(
                SignedRelease::sign(&other, &key)?
                    .verify(&key.verifying_key(), "pack", Some(&release))
                    .is_err()
            );
        }
        other.publication = 3;
        assert_eq!(
            SignedRelease::sign(&other, &key)?.verify(
                &key.verifying_key(),
                "pack",
                Some(&release)
            )?,
            other
        );
        Ok(())
    }
}
