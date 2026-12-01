use std::{io::Write, path::Path, process::Stdio};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::backend::{
    ConflictStrategy, ProtonBackend, PublicLinkBackend, RateLimiter, RemoteEntry,
};
use serde::Deserialize;
use tokio::process::Command;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveNode {
    uid: String,
    #[serde(rename = "type")]
    kind: String,
    name: NodeName,
    direct_role: String,
    is_shared: bool,
    is_shared_by_url: Option<bool>,
}

#[derive(Deserialize)]
struct NodeName {
    ok: bool,
    value: Option<String>,
}

impl DriveNode {
    fn ensure_owned_private(&self, path: &str) -> Result<()> {
        ensure!(
            self.direct_role == "admin" && !self.is_shared && self.is_shared_by_url == Some(false),
            "Proton Drive reports shared access or insufficient ownership for {path:?}"
        );
        Ok(())
    }
}

fn pinned_path(path: &str, uid: &str) -> Result<String> {
    ensure!(
        !uid.is_empty()
            && uid.contains('~')
            && uid
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_~=".contains(&byte)),
        "invalid folder ID from Proton Drive"
    );
    let (parent, _) = path
        .rsplit_once('/')
        .context("expected a Proton Drive folder path")?;
    Ok(format!("{parent}/{uid}"))
}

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
        Self::filesystem("download", &[remote_path.as_ref(), directory.as_os_str()]).await?;
        Ok(())
    }

    pub async fn verify_publish_destination(&self, path: &str, share_url: &str) -> Result<String> {
        let node = Self::node_info(path).await?;
        ensure!(
            node.kind == "folder" && node.is_shared_by_url == Some(true),
            "authenticated publish destination must be a folder with a public link"
        );
        let public_id = self.public.shared_folder_id(share_url).await?;
        ensure!(
            node.uid == public_id,
            "the authenticated folder and Viewer link point to different folders"
        );
        pinned_path(path, &node.uid)
    }

    pub async fn verify_private_backup_directory(path: &str, filename: &str) -> Result<String> {
        let subpath = path
            .strip_prefix("/my-files/")
            .context("private backups require a folder under /my-files")?;
        // /my-files itself is the account's implicit owner share. Inspect each actual
        // folder below it to catch access inherited from a shared ancestor.
        let mut pinned = "/my-files".to_owned();
        for component in subpath.split('/') {
            let candidate = format!("{pinned}/{component}");
            let node = Self::node_info(&candidate)
                .await
                .context("checking private backup folder ancestry")?;
            ensure!(
                node.kind == "folder",
                "backup path component must be a folder"
            );
            node.ensure_owned_private(path)?;
            pinned = pinned_path(&candidate, &node.uid)?;
        }

        let items: Vec<DriveNode> =
            serde_json::from_value(Self::filesystem("list", &[pinned.as_ref()]).await?)
                .context("reading private backup folder entries")?;
        let mut found = false;
        for item in items {
            let name = item
                .name
                .value
                .as_deref()
                .filter(|_| item.name.ok)
                .context("cannot verify the backup destination against an unreadable node name")?;
            if name.eq_ignore_ascii_case(filename) {
                ensure!(
                    !found && name == filename && item.kind == "file",
                    "ambiguous catalog backup filename"
                );
                item.ensure_owned_private(path)?;
                found = true;
            }
        }
        Ok(pinned)
    }

    async fn node_info(path: &str) -> Result<DriveNode> {
        serde_json::from_value(Self::filesystem("info", &[path.as_ref()]).await?)
            .context("reading Proton Drive node metadata")
    }

    async fn filesystem(command: &str, args: &[&std::ffi::OsStr]) -> Result<serde_json::Value> {
        let output = Command::new("proton-drive")
            .args(["filesystem", command])
            .args(args)
            .arg("--json")
            .env_remove("BRAHMIN_SHARE_URL")
            .env_remove("BRAHMIN_SHARE_PASSWORD")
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
        Ok(response)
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
        .await?;
        Ok(())
    }

    async fn move_file(&self, remote_src: &str, remote_dst: &str) -> Result<()> {
        Self::filesystem("move", &[remote_src.as_ref(), remote_dst.as_ref()]).await?;
        Ok(())
    }
}
