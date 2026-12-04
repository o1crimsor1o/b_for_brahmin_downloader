//! Signed promotion records for the curated pack.

use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{integrity::is_sha256, manifest::is_relative_path};

pub const CURRENT_RELEASE_PATH: &str = "pack/current.json";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackConnection {
    pub pack_id: String,
    pub public_key: String,
    pub viewer_link: String,
}

impl PackConnection {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.pack_id.trim().is_empty(), "missing pack ID");
        let mut bytes = [0; 32];
        hex::decode_to_slice(&self.public_key, &mut bytes)
            .context("invalid public key encoding")?;
        VerifyingKey::from_bytes(&bytes).context("invalid public key")?;
        self.access()
            .validate("Use the Viewer link for the published pack.")
    }

    pub fn access(&self) -> crate::share_settings::ShareAccess {
        crate::share_settings::ShareAccess {
            link: self.viewer_link.clone(),
            password: String::new(),
        }
    }
}

const SIGNATURE_DOMAIN: &[u8] = b"brahmin-pack/current-release/v1\0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentRelease {
    pub pack_id: String,
    pub publication: u64,
    pub state: ReleaseState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReleaseState {
    Available {
        version: String,
        manifest_path: String,
        manifest_sha256: String,
        minimum_installer_version: String,
    },
    Unavailable,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRelease {
    /// Exact JSON bytes, carried as a string so verification needs no canonicalizer.
    payload: String,
    signature: String,
}

impl SignedRelease {
    pub fn public_key_for_seed(seed: &[u8; 32]) -> String {
        hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
    }

    pub fn sign_with_seed(release: &CurrentRelease, seed: &[u8; 32]) -> Result<Self> {
        Self::sign(release, &SigningKey::from_bytes(seed))
    }

    pub fn sign(release: &CurrentRelease, key: &SigningKey) -> Result<Self> {
        release.validate()?;
        let payload = serde_json::to_string(release)?;
        let signature = hex::encode(key.sign(&signature_message(&payload)).to_bytes());
        Ok(Self { payload, signature })
    }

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

    /// A rollback uses a higher publication number with an older pack version.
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

fn signature_message(payload: &str) -> Vec<u8> {
    [SIGNATURE_DOMAIN, payload.as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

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
