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

#[derive(Debug)]
pub struct RemoteEntry {
    pub path: String,
    pub uid: String,
    pub plaintext_size: Option<u64>,
}

#[derive(Debug)]
pub struct SharedPathNotFound;

impl std::fmt::Display for SharedPathNotFound {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("file not found in the share")
    }
}

impl std::error::Error for SharedPathNotFound {}

#[derive(Clone, Copy, Debug)]
pub enum ConflictStrategy {
    Replace,
}

pub type RateLimiter<'a> = dyn FnMut(usize) -> io::Result<()> + 'a;

#[allow(async_fn_in_trait)]
pub trait ProtonBackend {
    fn list_shared_folder(&self, share_url: &str)
    -> impl Future<Output = Result<Vec<RemoteEntry>>>;

    /// The optional limiter is called with the chunk size before each write.
    fn download_file_stream(
        &self,
        share_url: &str,
        relative_path: &str,
        dest_writer: &mut dyn Write,
        rate_limiter: Option<&mut RateLimiter<'_>>,
    ) -> impl Future<Output = Result<()>>;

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

    async fn upload_file(
        &self,
        _local_path: &Path,
        _remote_path: &str,
        _conflict_strategy: ConflictStrategy,
    ) -> Result<()> {
        bail!("this backend does not support uploads")
    }

    async fn move_file(&self, _remote_src: &str, _remote_dst: &str) -> Result<()> {
        bail!("this backend does not support moving files")
    }
}

pub struct PublicLinkBackend {
    password: Option<String>,
    session: Option<OnceCell<(String, ProtonDrivePublicLinkClient, Node)>>,
}

impl PublicLinkBackend {
    pub fn new(password: Option<String>) -> Self {
        Self {
            password,
            session: None,
        }
    }

    pub fn with_session_reuse(mut self) -> Self {
        self.session = Some(OnceCell::new());
        self
    }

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

    async fn connect(&self, url: &str) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        let config = ProtonClientConfiguration::new(concat!(
            "external-drive-brahmin@",
            env!("CARGO_PKG_VERSION")
        ));
        let client = ProtonDrivePublicLinkClient::open(config, url, self.password.as_deref())
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "could not open the Proton Drive share; check the URL, password, and network"
                )
            })?;
        let root = client.get_root_node().await.context("reading share root")?;
        ensure!(root.is_folder(), "expected a shared folder");
        Ok((client, root))
    }

    pub async fn shared_folder_id(&self, url: &str) -> Result<String> {
        let (_, root) = self.open_folder(url).await?;
        Ok(root.uid.to_string())
    }

    pub async fn shared_file_id(&self, share_url: &str, relative_path: &str) -> Result<String> {
        let (_, node) = self.open_file(share_url, relative_path).await?;
        Ok(node.uid.to_string())
    }

    async fn open_file(
        &self,
        share_url: &str,
        relative_path: &str,
    ) -> Result<(ProtonDrivePublicLinkClient, Node)> {
        let (client, node) = self.open_path(share_url, relative_path).await?;
        ensure!(node.is_file(), "expected a file at {relative_path:?}");
        Ok((client, node))
    }

    pub async fn shared_directory_id(&self, share_url: &str, path: &str) -> Result<String> {
        let (_, node) = self.open_path(share_url, path).await?;
        ensure!(node.is_folder(), "expected a shared folder at {path:?}");
        Ok(node.uid.to_string())
    }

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

struct RateLimitedWriter<'a, 'b, 'c> {
    dest_writer: &'a mut dyn Write,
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

pub fn is_share_path(path: &str) -> bool {
    path.split('/').all(valid_component)
}

fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}
