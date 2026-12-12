//! Proton Drive access behind one trait.
//!
//! [`ProtonBackend`] is the only way either app reads or writes Proton Drive, so the transport can
//! be replaced without touching the workflows. [`PublicLinkBackend`] serves anonymous reads through
//! a Viewer link. The publisher's `drive::CliBackend` adds authenticated writes.
//!
//! Requests identify themselves as `external-drive-brahmin@<version>`. Proton's API rejects clients
//! without the `external-drive-` prefix.

use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    future::Future,
    io::{self, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use proton_drive_rs::{Node, NodeKind, ProtonDrivePublicLinkClient};
use proton_sdk::{config::ProtonClientConfiguration, ids::NodeUid};
use tokio::sync::OnceCell;

/// A file found in a shared folder.
#[derive(Debug)]
pub struct RemoteEntry {
    /// Slash-separated path relative to the shared folder.
    pub path: String,
    /// Proton node ID in `<volume>~<link>` form.
    pub uid: String,
    /// Node ID of the folder that holds the file.
    pub parent_uid: String,
    /// Decrypted size the uploader claimed, when present. It is not verified.
    pub plaintext_size: Option<u64>,
}

/// Node IDs that open a file without looking up its path.
#[derive(Clone, Debug)]
pub struct RemoteNode {
    /// Node ID of the file.
    pub uid: String,
    /// Node ID of the folder that holds it.
    pub parent_uid: String,
}

/// A path that does not exist in the share.
///
/// This is a distinct type so callers can tell a missing file from a failed request by downcasting.
#[derive(Debug)]
pub struct SharedPathNotFound;

impl std::fmt::Display for SharedPathNotFound {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("file not found in the share")
    }
}

impl std::error::Error for SharedPathNotFound {}

/// What an upload does when the destination file exists.
#[derive(Clone, Copy, Debug)]
pub enum ConflictStrategy {
    /// Moves the existing file to Trash and uploads the new one.
    Replace,
}

/// A hook called with the size of each chunk before it is written.
///
/// It may block to limit the transfer rate, or return an error to stop the transfer.
pub type RateLimiter<'a> = dyn FnMut(usize) -> io::Result<()> + 'a;

/// Proton Drive operations used by the apps.
///
/// `share_url` is always the full Viewer link, including its `#` fragment. Paths are
/// slash-separated and relative to the shared folder unless stated otherwise.
// Callers await these futures on the thread that made them, so no Send bound is needed.
#[allow(async_fn_in_trait)]
pub trait ProtonBackend {
    /// Lists every file below the shared folder.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be opened or listed, or holds two files with the same path.
    fn list_shared_folder(&self, share_url: &str)
    -> impl Future<Output = Result<Vec<RemoteEntry>>>;

    /// Decrypts a shared file into `dest_writer`.
    ///
    /// The bytes are not verified here, so hash them before use. The optional limiter is called
    /// with the chunk size before each write.
    ///
    /// # Errors
    ///
    /// Fails when the path is missing, the transfer fails, or the writer or limiter returns an
    /// error.
    fn download_file_stream(
        &self,
        share_url: &str,
        relative_path: &str,
        dest_writer: &mut dyn Write,
        rate_limiter: Option<&mut RateLimiter<'_>>,
    ) -> impl Future<Output = Result<()>>;

    /// Decrypts a pack payload whose node ID is already known from a listing.
    ///
    /// The default ignores the ID and looks the file up by path. Backends that can open a node
    /// directly should override it, because each path lookup lists every parent folder.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::download_file_stream`].
    async fn download_pack_payload(
        &self,
        share_url: &str,
        relative_path: &str,
        _uid: &str,
        writer: &mut dyn Write,
    ) -> Result<()> {
        self.download_file_stream(share_url, relative_path, writer, None)
            .await
    }

    /// Decrypts a file whose node IDs are known from a listing or an upload.
    ///
    /// The default ignores the IDs and looks the file up by path. Backends that can open a node
    /// directly should override it, because each path lookup lists every parent folder.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::download_file_stream`].
    async fn download_node(
        &self,
        share_url: &str,
        relative_path: &str,
        _node: &RemoteNode,
        writer: &mut dyn Write,
    ) -> Result<()> {
        self.download_file_stream(share_url, relative_path, writer, None)
            .await
    }

    /// Like [`Self::upload_file`], and returns the uploaded file's node IDs for
    /// [`Self::download_node`]. The default returns `None`.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::upload_file`].
    async fn upload_file_node(
        &self,
        local_path: &Path,
        remote_path: &str,
        conflict_strategy: ConflictStrategy,
    ) -> Result<Option<RemoteNode>> {
        self.upload_file(local_path, remote_path, conflict_strategy)
            .await?;
        Ok(None)
    }

    /// Uploads a local file to an authenticated remote path.
    ///
    /// # Errors
    ///
    /// Fails when the backend is read-only, which is the default, or the upload fails.
    async fn upload_file(
        &self,
        _local_path: &Path,
        _remote_path: &str,
        _conflict_strategy: ConflictStrategy,
    ) -> Result<()> {
        bail!("this backend does not support uploads")
    }

    /// Moves a file between authenticated remote paths.
    ///
    /// # Errors
    ///
    /// Fails when the backend is read-only, which is the default, or the move fails.
    async fn move_file(&self, _remote_src: &str, _remote_dst: &str) -> Result<()> {
        bail!("this backend does not support moving files")
    }
}

/// Anonymous, read-only access through a Viewer link.
pub struct PublicLinkBackend {
    /// Separate share password, when the link has one.
    password: Option<String>,
    /// Cached session with the link it was opened for, when reuse is enabled.
    session: Option<OnceCell<(String, ProtonDrivePublicLinkClient, Node)>>,
}

impl PublicLinkBackend {
    /// Creates a backend that opens a new session for each operation.
    pub fn new(password: Option<String>) -> Self {
        Self {
            password,
            session: None,
        }
    }

    /// Keeps the first opened session for later calls with the same link.
    ///
    /// A reused session can return a stale root, so use this for one batch of work rather than a
    /// long-lived client.
    pub fn with_session_reuse(mut self) -> Self {
        self.session = Some(OnceCell::new());
        self
    }

    /// Opens the share, or returns the cached session when it matches `url`.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be opened.
    async fn open_folder(&self, url: &str) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        if let Some(session) = &self.session {
            let (cached_url, client, root) = session
                .get_or_try_init(|| async {
                    let (client, root) = self.connect(url).await?;
                    Ok::<_, anyhow::Error>((url.to_owned(), client, root))
                })
                .await?;
            if cached_url == url {
                return Ok((client.clone(), root.clone()));
            }
        }
        self.connect(url).await
    }

    /// Starts a new anonymous session and reads the share's root folder.
    ///
    /// # Errors
    ///
    /// Fails when the link, password, or network is unusable, or the link shares a single file.
    async fn connect(&self, url: &str) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        let config = ProtonClientConfiguration::new(concat!(
            "external-drive-brahmin@",
            env!("CARGO_PKG_VERSION")
        ));
        let client = ProtonDrivePublicLinkClient::open(config, url, self.password.as_deref())
            .await
            // The SDK error can contain the link, so it is replaced rather than wrapped.
            .map_err(|_| {
                anyhow::anyhow!(
                    "could not open the Proton Drive share; check the URL, password, and network"
                )
            })?;
        let root = client.get_root_node().await.context("reading share root")?;
        ensure!(root.is_folder(), "expected a shared folder");
        Ok((client, root))
    }

    /// Returns the node ID of the shared folder.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be opened.
    pub async fn shared_folder_id(&self, url: &str) -> Result<String> {
        let (_, root) = self.open_folder(url).await?;
        Ok(root.uid.to_string())
    }

    /// Returns the node ID of a shared file.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be opened or the path is not one existing file.
    pub async fn shared_file_id(&self, share_url: &str, relative_path: &str) -> Result<String> {
        let (_, node) = self.open_file(share_url, relative_path).await?;
        Ok(node.uid.to_string())
    }

    /// Finds a file by path.
    ///
    /// # Errors
    ///
    /// Fails when the path is missing, ambiguous, or a folder.
    async fn open_file(
        &self,
        share_url: &str,
        relative_path: &str,
    ) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        let (client, node) = self.open_path(share_url, relative_path).await?;
        ensure!(node.is_file(), "expected a file at {relative_path:?}");
        Ok((client, node))
    }

    /// Returns the node ID of a folder inside the share.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be opened or the path is not one existing folder.
    pub async fn shared_directory_id(&self, share_url: &str, path: &str) -> Result<String> {
        let (_, node) = self.open_path(share_url, path).await?;
        ensure!(node.is_folder(), "expected a shared folder at {path:?}");
        Ok(node.uid.to_string())
    }

    /// Decrypts a file by node ID after checking it is still the expected file.
    ///
    /// `parent_uid` and `name` describe where the file was listed. Checking them stops a moved or
    /// renamed node from standing in for the expected path.
    ///
    /// # Errors
    ///
    /// Fails when the ID is malformed, the node moved, was renamed or trashed, or the transfer
    /// fails.
    pub async fn download_file_by_id(
        &self,
        share_url: &str,
        uid: &str,
        parent_uid: &str,
        name: &str,
        mut writer: &mut dyn Write,
    ) -> Result<()> {
        let (client, _) = self.open_folder(share_url).await?;
        let (volume, link) = uid.split_once('~').context("invalid Proton file ID")?;
        ensure!(
            !volume.is_empty() && !link.is_empty() && !link.contains('~'),
            "invalid Proton file ID"
        );
        let uid = NodeUid::new(volume.into(), link.into());
        let node = client
            .get_node(&uid)
            .await?
            .context("file not found in the share")?;
        ensure!(
            node.uid == uid
                && node.is_file()
                && !node.trashed
                && node.name == name
                && node
                    .parent_uid
                    .as_ref()
                    .is_some_and(|parent| parent.to_string() == parent_uid),
            "Proton file ID no longer matches the expected shared path"
        );
        client
            .download_file_to(&uid, &mut writer)
            .await
            .context("streaming the shared file")
    }

    /// Walks from the shared folder to a path, listing one folder per component.
    ///
    /// # Errors
    ///
    /// Fails with [`SharedPathNotFound`] for a missing path. Also fails for an invalid or ambiguous
    /// path, or when a listing fails.
    async fn open_path(
        &self,
        share_url: &str,
        relative_path: &str,
    ) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        ensure!(is_share_path(relative_path), "invalid relative share path");
        let (client, mut node) = self.open_folder(share_url).await?;
        for component in relative_path.split('/') {
            ensure!(
                node.is_folder(),
                "a parent of the requested file is not a folder"
            );
            let children = client
                .enumerate_folder_children_node_uids(&node.uid)
                .await
                .context("listing the requested file's parent")?;
            let nodes = client
                .enumerate_nodes(&children)
                .await
                .context("reading details for the requested file's parent")?;
            let mut matches = nodes
                .into_iter()
                .filter(|child| !child.trashed && child.name == component);
            node = matches.next().ok_or(SharedPathNotFound)?;
            ensure!(
                matches.next().is_none(),
                "ambiguous share path {relative_path:?}"
            );
        }
        Ok((client, node))
    }

    /// Lists every file in the share by path. Skips trashed nodes and names that are unsafe as a
    /// path component.
    ///
    /// # Errors
    ///
    /// Fails when the share cannot be listed or two files have the same path.
    async fn list_files(&self, url: &str) -> Result<BTreeMap<String, Node>> {
        let (client, root) = self.open_folder(url).await?;
        let nodes = client
            .enumerate_subtree(&root.uid)
            .await
            .context("listing the shared folder")?;

        // The SDK enumerates breadth first, so a parent path precedes its children.
        let mut folders = HashMap::from([(root.uid, String::new())]);
        let mut files = BTreeMap::new();
        for node in nodes {
            let Some(parent_path) = node.parent_uid.as_ref().and_then(|uid| folders.get(uid))
            else {
                continue;
            };
            if node.trashed || !valid_component(&node.name) {
                continue;
            }
            let path = if parent_path.is_empty() {
                node.name.clone()
            } else {
                format!("{parent_path}/{}", node.name)
            };
            if node.is_folder() {
                folders.insert(node.uid, path);
            } else if node.is_file() {
                match files.entry(path) {
                    Entry::Vacant(entry) => {
                        entry.insert(node);
                    }
                    Entry::Occupied(entry) => bail!("ambiguous remote file path {:?}", entry.key()),
                }
            }
        }

        Ok(files)
    }
}

impl ProtonBackend for PublicLinkBackend {
    async fn list_shared_folder(&self, share_url: &str) -> Result<Vec<RemoteEntry>> {
        let files = self.list_files(share_url).await?;
        Ok(files
            .into_iter()
            .map(|(path, node)| RemoteEntry {
                path,
                uid: node.uid.to_string(),
                parent_uid: node
                    .parent_uid
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                plaintext_size: match node.kind {
                    NodeKind::File { claimed_size, .. } => {
                        claimed_size.and_then(|size| u64::try_from(size).ok())
                    }
                    NodeKind::Folder => None,
                },
            })
            .collect())
    }

    async fn download_file_stream(
        &self,
        share_url: &str,
        relative_path: &str,
        dest_writer: &mut dyn Write,
        rate_limiter: Option<&mut RateLimiter<'_>>,
    ) -> Result<()> {
        let (client, node) = self.open_file(share_url, relative_path).await?;
        let mut writer = RateLimitedWriter {
            dest_writer,
            rate_limiter,
        };
        client
            .download_file_to(&node.uid, &mut writer)
            .await
            .context("streaming the shared file")
    }
}

/// Calls the rate limiter before each write to the destination.
struct RateLimitedWriter<'a, 'b, 'c> {
    /// Where the bytes go.
    dest_writer: &'a mut dyn Write,
    /// Limiter to call, if any.
    rate_limiter: Option<&'b mut RateLimiter<'c>>,
}

impl Write for RateLimitedWriter<'_, '_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(limiter) = &mut self.rate_limiter {
            limiter(bytes.len())?;
        }
        self.dest_writer.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.dest_writer.flush()
    }
}

/// Returns whether a path is a safe relative path inside a share.
///
/// This follows Proton's naming rules. Local install paths need the stricter
/// [`crate::manifest::is_relative_path`].
pub fn is_share_path(path: &str) -> bool {
    path.split('/').all(valid_component)
}

/// Returns whether a name is a single safe path component.
fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}
