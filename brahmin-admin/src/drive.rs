use std::{io::Write, path::Path, process::Stdio};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::backend::{
    ConflictStrategy, ProtonBackend, PublicLinkBackend, RateLimiter, RemoteEntry,
};
use tokio::process::Command;

pub struct CliBackend {
    public: PublicLinkBackend,
}

impl CliBackend {
    pub fn new(password: Option<String>) -> Self {
        Self {
            public: PublicLinkBackend::new(password),
        }
    }

    pub async fn download_private_file(remote_path: &str, directory: &Path) -> Result<()> {
        Self::filesystem("download", &[remote_path.as_ref(), directory.as_os_str()]).await
    }

    async fn filesystem(command: &str, args: &[&std::ffi::OsStr]) -> Result<()> {
        let output = Command::new("proton-drive")
            .args(["filesystem", command])
            .args(args)
            .arg("--json")
            .stdin(Stdio::null())
            .output()
            .await
            .context("running proton-drive")?;
        ensure!(
            output.status.success(),
            "proton-drive filesystem {command} failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let response: serde_json::Value =
            serde_json::from_slice(&output.stdout).context("reading Proton Drive CLI JSON")?;
        if response.get("success").and_then(serde_json::Value::as_bool) == Some(false) {
            bail!("proton-drive filesystem {command} reported failure: {response}");
        }
        Ok(())
    }
}

impl ProtonBackend for CliBackend {
    async fn list_shared_folder(&self, share_url: &str) -> Result<Vec<RemoteEntry>> {
        self.public.list_shared_folder(share_url).await
    }

    async fn download_file_stream(
        &self,
        share_url: &str,
        relative_path: &str,
        dest_writer: &mut dyn Write,
        rate_limiter: Option<&mut RateLimiter<'_>>,
    ) -> Result<()> {
        self.public
            .download_file_stream(share_url, relative_path, dest_writer, rate_limiter)
            .await
    }

    async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        conflict_strategy: ConflictStrategy,
    ) -> Result<()> {
        let ConflictStrategy::Replace = conflict_strategy;
        let local_path = std::path::absolute(local_path).context("resolving upload source")?;
        ensure!(local_path.is_file(), "upload source must be a regular file");
        Self::filesystem(
            "upload",
            &[
                local_path.as_os_str(),
                remote_path.as_ref(),
                "--folder-conflict-strategy".as_ref(),
                "merge".as_ref(),
                "--file-conflict-strategy".as_ref(),
                "replace".as_ref(),
            ],
        )
        .await
    }

    async fn move_file(&self, remote_src: &str, remote_dst: &str) -> Result<()> {
        Self::filesystem("move", &[remote_src.as_ref(), remote_dst.as_ref()]).await
    }
}
