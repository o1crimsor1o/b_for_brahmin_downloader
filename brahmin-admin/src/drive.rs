//! Authenticated Proton Drive access through the official `proton-drive` CLI.
//!
//! [`CliBackend`] writes by running the CLI, which must be on `PATH` and signed in. Reads go
//! through the public Viewer link, so every verification sees what a downloader would see.
//!
//! Remote names can be renamed or swapped between a check and a write. Folders are therefore
//! addressed by the node ID that was checked, which the CLI accepts as the last path component.
//! Such a path is called pinned here.

use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    process::Stdio,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::backend::{
    ConflictStrategy, ProtonBackend, PublicLinkBackend, RateLimiter, RemoteEntry, RemoteNode,
};
use serde::Deserialize;
use tokio::process::Command;

/// Waits before checking again for a Viewer link that was just created.
const LINK_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

/// The parts of the CLI's JSON node description that are used here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveNode {
    /// Node ID in `<volume>~<link>` form.
    uid: String,
    /// `file` or `folder`.
    #[serde(rename = "type")]
    kind: String,
    /// Decrypted name.
    name: NodeName,
    /// The signed-in account's role on this node.
    direct_role: String,
    /// Whether the node is shared in any way.
    is_shared: bool,
    /// Whether the node has a public link. Missing when the CLI does not report it.
    is_shared_by_url: Option<bool>,
}

/// A node name, which the CLI may fail to decrypt.
#[derive(Deserialize)]
struct NodeName {
    /// Whether decryption succeeded.
    ok: bool,
    /// The name, when it is readable.
    value: Option<String>,
}

impl DriveNode {
    /// Checks that the account owns the node and nobody else has access. `path` is for the error.
    ///
    /// # Errors
    ///
    /// Fails when the node is shared, not owned, or its sharing state is unknown.
    fn ensure_owned_private(&self, path: &str) -> Result<()> {
        ensure!(
            self.direct_role == "admin" && !self.is_shared && self.is_shared_by_url == Some(false),
            "Proton Drive reports shared access or insufficient ownership for {path:?}"
        );
        Ok(())
    }
}

/// Replaces a path's last component with its node ID.
///
/// # Errors
///
/// Fails when the ID is malformed or the path has no parent.
fn pinned_path(path: &str, uid: &str) -> Result<String> {
    ensure!(
        !uid.is_empty()
            && uid.contains('~')
            && uid
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_~=".contains(&byte)),
        "invalid node ID from Proton Drive"
    );
    let (parent, _) = path
        .rsplit_once('/')
        .context("expected a Proton Drive path")?;
    Ok(format!("{parent}/{uid}"))
}

/// Returns the node ID of the folder called `name`, or `None` when nothing has that name.
///
/// # Errors
///
/// Fails when names differ only by letter case, or the name belongs to a file.
fn find_folder(children: &[DriveNode], name: &str) -> Result<Option<String>> {
    let mut matching = children.iter().filter(|child| {
        child.name.ok
            && child
                .name
                .value
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
    });
    let Some(child) = matching.next() else {
        return Ok(None);
    };
    ensure!(
        matching.next().is_none() && child.name.value.as_deref() == Some(name),
        "ambiguous public folder {name:?}"
    );
    ensure!(
        child.kind == "folder",
        "public path component {name:?} is not a folder"
    );
    Ok(Some(child.uid.clone()))
}

/// Writes through the CLI and reads through the Viewer link.
///
/// Call [`Self::verify_publish_destination`] before uploading to the public share. It pins the
/// folder, and every later upload must then stay inside it.
pub struct CliBackend {
    /// Reader for the Viewer link.
    public: PublicLinkBackend,
    /// Pinned path of the verified share. `None` until it is verified, and for private uploads.
    publication: Option<String>,
    /// Viewer link and node ID of the pack payload folder, once looked up.
    payload_directory_id: tokio::sync::OnceCell<(String, String)>,
    /// Pinned paths of share folders already resolved, keyed by their readable path.
    publish_directories: Mutex<BTreeMap<String, String>>,
    /// Contents of share folders already listed, keyed by pinned path. `mods` holds a folder for
    /// every published file, so listing it again for each upload would dominate a large publish.
    folder_children: Mutex<BTreeMap<String, Vec<DriveNode>>>,
}

impl CliBackend {
    /// Creates a backend. `password` is the separate share password, when the link has one.
    pub fn new(password: Option<String>) -> Self {
        Self {
            public: PublicLinkBackend::new(password).with_session_reuse(),
            payload_directory_id: tokio::sync::OnceCell::new(),
            publication: None,
            publish_directories: Mutex::new(BTreeMap::new()),
            folder_children: Mutex::new(BTreeMap::new()),
        }
    }

    /// Downloads a private file into a local folder under its own name.
    ///
    /// # Errors
    ///
    /// Fails when the CLI cannot download it.
    pub async fn download_private_file(remote_path: &str, directory: &Path) -> Result<()> {
        Self::filesystem("download", &[remote_path.as_ref(), directory.as_os_str()]).await?;
        Ok(())
    }

    /// Checks that an authenticated folder and a Viewer link are the same folder, then limits
    /// uploads to it. Returns the pinned path.
    ///
    /// # Errors
    ///
    /// Fails when the folder has no public link, the link cannot be opened, or they are different
    /// folders.
    pub async fn verify_publish_destination(
        &mut self,
        path: &str,
        share_url: &str,
    ) -> Result<String> {
        let node = Self::shared_folder_info(path).await?;
        let public_id = self.public.shared_folder_id(share_url).await?;
        ensure!(
            node.uid == public_id,
            "the authenticated folder and Viewer link point to different folders"
        );
        let verified = pinned_path(path, &node.uid)?;
        self.publication = Some(verified.clone());
        self.payload_directory_id.take();
        self.publish_directories
            .get_mut()
            .map_err(|_| anyhow::anyhow!("publisher directory cache is unavailable"))?
            .clear();
        self.folder_children
            .get_mut()
            .map_err(|_| anyhow::anyhow!("publisher directory cache is unavailable"))?
            .clear();
        Ok(verified)
    }

    /// Checks that the CLI can be started.
    ///
    /// # Errors
    ///
    /// Fails when `proton-drive` is not on `PATH` or exits with an error.
    #[cfg(feature = "gui")]
    pub async fn check_cli() -> Result<()> {
        let status = Self::command()
            .arg("--help")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .context("Launch proton-drive from PATH")?;
        ensure!(status.success(), "proton-drive --help exited with {status}");
        Ok(())
    }

    /// Checks that the CLI is signed in.
    ///
    /// # Errors
    ///
    /// Fails when the account's files cannot be listed.
    #[cfg(feature = "gui")]
    pub async fn check_account() -> Result<()> {
        Self::filesystem("list", &["/my-files".as_ref()]).await?;
        Ok(())
    }

    /// Moves each `(path, uid)` to Trash after checking that both the Viewer
    /// link and the authenticated folder still resolve it to that node.
    ///
    /// Files before a failure stay in Trash.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be verified, a file changed since it was listed, or the CLI
    /// cannot move it.
    pub async fn trash_public_files(
        &mut self,
        root: &str,
        link: &str,
        files: &[(&str, &str)],
    ) -> Result<()> {
        let root = self.verify_publish_destination(root, link).await?;
        for &(path, uid) in files {
            ensure!(
                self.public.shared_file_id(link, path).await? == uid,
                "The remote file {path:?} changed. Refresh the inventory before trying again."
            );
            let path = format!("{root}/{path}");
            let node = Self::node_info(&path).await?;
            ensure!(
                node.kind == "file" && node.uid == uid,
                "The authenticated file does not match the selected public file."
            );
            let pinned = pinned_path(&path, uid)?;
            Self::filesystem("trash", &[pinned.as_ref()]).await?;
        }
        Ok(())
    }

    /// Lists the names of the files in a private folder. Unreadable names are left out.
    ///
    /// # Errors
    ///
    /// Fails when the folder cannot be listed.
    pub async fn list_private_files(path: &str) -> Result<Vec<String>> {
        let items: Vec<DriveNode> =
            serde_json::from_value(Self::filesystem("list", &[path.as_ref()]).await?)
                .context("reading private folder entries")?;
        Ok(items
            .into_iter()
            .filter(|item| item.kind == "file" && item.name.ok)
            .filter_map(|item| item.name.value)
            .collect())
    }

    /// Locks the cache of folder contents.
    ///
    /// # Errors
    ///
    /// Fails when another thread panicked while holding it.
    fn children(&self) -> Result<MutexGuard<'_, BTreeMap<String, Vec<DriveNode>>>> {
        self.folder_children
            .lock()
            .map_err(|_| anyhow::anyhow!("publisher directory cache is unavailable"))
    }

    /// Returns the pinned path of an upload folder inside the verified share, creating missing
    /// folders.
    ///
    /// Paths are returned as given when no share has been verified, which is the case for private
    /// uploads.
    ///
    /// # Errors
    ///
    /// Fails when the path is outside the share or unsafe, a name starts with `-` and could be read
    /// as a CLI option, a folder name is ambiguous, or the CLI fails.
    async fn destination_for_upload(&self, path: &str) -> Result<String> {
        let Some(root) = &self.publication else {
            return Ok(path.to_owned());
        };
        if path == root {
            return Ok(path.to_owned());
        }
        let relative = path
            .strip_prefix(root)
            .and_then(|suffix| suffix.strip_prefix('/'))
            .context("upload destination is outside the verified share")?;
        ensure!(
            brahmin_core::manifest::is_relative_path(relative),
            "invalid upload destination"
        );
        ensure!(
            !relative
                .split('/')
                .any(|component| component.starts_with('-')),
            "public folder names cannot start with '-': {relative:?}"
        );
        let mut named = root.clone();
        let mut pinned = root.clone();
        for component in relative.split('/') {
            named.push('/');
            named.push_str(component);
            let cached = self
                .publish_directories
                .lock()
                .map_err(|_| anyhow::anyhow!("publisher directory cache is unavailable"))?
                .get(&named)
                .cloned();
            if let Some(cached) = cached {
                pinned = cached;
                continue;
            }
            if !self.children()?.contains_key(&pinned) {
                let listed =
                    serde_json::from_value(Self::filesystem("list", &[pinned.as_ref()]).await?)
                        .context("reading public Drive folder entries")?;
                self.children()?.insert(pinned.clone(), listed);
            }
            let existing = self
                .children()?
                .get(&pinned)
                .map(|children| find_folder(children, component))
                .transpose()?
                .flatten();
            pinned = if let Some(uid) = existing {
                pinned_path(&format!("{pinned}/{component}"), &uid)?
            } else {
                Self::filesystem("create-folder", &[pinned.as_ref(), component.as_ref()])
                    .await
                    .with_context(|| format!("creating public folder {component:?}"))?;
                let created = Self::node_info(&format!("{pinned}/{component}")).await?;
                ensure!(
                    created.kind == "folder",
                    "public path component {component:?} is not a folder"
                );
                let path = pinned_path(&format!("{pinned}/{component}"), &created.uid)?;
                let mut folders = self.children()?;
                folders.entry(pinned).or_default().push(created);
                // A folder made just now is empty, so it never needs listing.
                folders.insert(path.clone(), Vec::new());
                path
            };
            self.publish_directories
                .lock()
                .map_err(|_| anyhow::anyhow!("publisher directory cache is unavailable"))?
                .insert(named.clone(), pinned.clone());
        }
        Ok(pinned)
    }

    /// Checks that a private file can be written without anyone else having access. Returns the
    /// pinned folder path.
    ///
    /// # Errors
    ///
    /// Fails when a folder on the path or an existing file of that name is shared, the name is
    /// ambiguous, or a name cannot be read.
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

    /// Reads the publish folder's metadata. A link created moments ago can take a few seconds to show on the
    /// folder, so a folder without one is checked again before giving up.
    ///
    /// # Errors
    ///
    /// Fails when the path is not a folder or still has no public link after the retries.
    async fn shared_folder_info(path: &str) -> Result<DriveNode> {
        for delay in LINK_RETRY_DELAYS {
            let node = Self::node_info(path).await?;
            ensure!(
                node.kind == "folder",
                "authenticated publish destination must be a folder with a public link"
            );
            if node.is_shared_by_url == Some(true) {
                return Ok(node);
            }
            tokio::time::sleep(delay).await;
        }
        let node = Self::node_info(path).await?;
        ensure!(
            node.kind == "folder" && node.is_shared_by_url == Some(true),
            "authenticated publish destination must be a folder with a public link. If you created the link just now, wait a minute and try again"
        );
        Ok(node)
    }

    /// Reads a node's metadata.
    ///
    /// # Errors
    ///
    /// Fails when the CLI cannot find or describe it.
    async fn node_info(path: &str) -> Result<DriveNode> {
        serde_json::from_value(Self::filesystem("info", &[path.as_ref()]).await?)
            .context("reading Proton Drive node metadata")
    }

    /// Uploads a file into the verified share and returns its node IDs.
    ///
    /// # Errors
    ///
    /// Fails when the destination is outside the share, the upload fails, or the uploaded file
    /// cannot be found.
    pub async fn upload_public_file(&self, local: &Path, directory: &str) -> Result<RemoteNode> {
        ensure!(
            self.publication.is_some(),
            "verify the share before uploading"
        );
        let directory = self.destination_for_upload(directory).await?;
        Self::upload_to_directory(local, &directory).await?;
        let name = local
            .file_name()
            .and_then(|name| name.to_str())
            .context("invalid upload name")?;
        let node = Self::node_info(&format!("{directory}/{name}")).await?;
        ensure!(
            node.kind == "file" && node.name.ok && node.name.value.as_deref() == Some(name),
            "the uploaded file did not resolve to the expected name"
        );
        let (_, parent_uid) = directory
            .rsplit_once('/')
            .context("expected a pinned upload folder")?;
        Ok(RemoteNode {
            uid: node.uid,
            parent_uid: parent_uid.to_owned(),
        })
    }

    /// Uploads a file into a remote folder under its local name, replacing a file of that name.
    ///
    /// # Errors
    ///
    /// Fails when the source is not a regular file or the CLI fails.
    async fn upload_to_directory(local_path: &Path, remote_path: &str) -> Result<()> {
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

    /// Prepares a CLI process that is killed if its future is dropped.
    fn command() -> Command {
        let mut command = Command::new("proton-drive");
        command
            // The CLI has no use for the share's secrets, so keep them out of its environment.
            .env_remove("BRAHMIN_SHARE_URL")
            .env_remove("BRAHMIN_SHARE_PASSWORD")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }

    /// Runs `proton-drive filesystem <command> --json` and returns its output.
    ///
    /// # Errors
    ///
    /// Fails when the CLI cannot start, exits with an error, prints invalid JSON, or reports
    /// `"success": false`.
    async fn filesystem(command: &str, args: &[&std::ffi::OsStr]) -> Result<serde_json::Value> {
        let output = Self::command()
            .args(["filesystem", command])
            .args(args)
            .arg("--json")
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

    async fn download_pack_payload(
        &self,
        share_url: &str,
        relative_path: &str,
        uid: &str,
        writer: &mut dyn Write,
    ) -> Result<()> {
        let (directory, name) = relative_path
            .rsplit_once('/')
            .context("invalid payload path")?;
        ensure!(directory == "pack/payloads", "invalid payload directory");
        let (url, parent_uid) = self
            .payload_directory_id
            .get_or_try_init(|| async {
                let uid = self
                    .public
                    .shared_directory_id(share_url, directory)
                    .await?;
                Ok::<_, anyhow::Error>((share_url.to_owned(), uid))
            })
            .await?;
        ensure!(
            url == share_url,
            "the payload directory belongs to a different share"
        );
        self.public
            .download_file_by_id(share_url, uid, parent_uid, name, writer)
            .await
    }

    async fn download_node(
        &self,
        share_url: &str,
        relative_path: &str,
        node: &RemoteNode,
        writer: &mut dyn Write,
    ) -> Result<()> {
        let name = relative_path.rsplit('/').next().unwrap_or(relative_path);
        self.public
            .download_file_by_id(share_url, &node.uid, &node.parent_uid, name, writer)
            .await
    }

    async fn upload_file_node(
        &self,
        local_path: &Path,
        remote_path: &str,
        conflict_strategy: ConflictStrategy,
    ) -> Result<Option<RemoteNode>> {
        let ConflictStrategy::Replace = conflict_strategy;
        self.upload_public_file(local_path, remote_path)
            .await
            .map(Some)
    }

    async fn upload_file(
        &self,
        local_path: &Path,
        remote_path: &str,
        conflict_strategy: ConflictStrategy,
    ) -> Result<()> {
        let ConflictStrategy::Replace = conflict_strategy;
        let remote_path = self.destination_for_upload(remote_path).await?;
        Self::upload_to_directory(local_path, &remote_path).await
    }

    async fn move_file(&self, remote_src: &str, remote_dst: &str) -> Result<()> {
        Self::filesystem("move", &[remote_src.as_ref(), remote_dst.as_ref()]).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder name that the CLI could parse as an option is refused before anything runs.
    #[tokio::test]
    async fn rejects_folder_names_that_look_like_cli_options() {
        let mut backend = CliBackend::new(None);
        backend.publication = Some("/my-files/Public".to_owned());
        let error = backend
            .destination_for_upload("/my-files/Public/mods/--help")
            .await
            .expect_err("a leading dash must be rejected before running the CLI");
        assert!(error.to_string().contains("cannot start with '-'"));
    }

    /// A folder is reused only when its exact name is unique, and a file is never used as one.
    #[test]
    fn finds_only_unambiguous_folders() -> Result<()> {
        let node = |name: &str, kind: &str| DriveNode {
            uid: format!("volume~{name}"),
            kind: kind.into(),
            name: NodeName {
                ok: true,
                value: Some(name.into()),
            },
            direct_role: "admin".into(),
            is_shared: false,
            is_shared_by_url: None,
        };
        let children = [node("mods", "folder"), node("notes", "file")];
        assert_eq!(
            find_folder(&children, "mods")?.as_deref(),
            Some("volume~mods")
        );
        assert_eq!(find_folder(&children, "apps")?, None);
        assert!(find_folder(&children, "Mods").is_err());
        assert!(find_folder(&children, "notes").is_err());
        Ok(())
    }
}
