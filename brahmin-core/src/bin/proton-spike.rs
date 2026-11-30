use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    env,
    io::{self, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use proton_drive_rs::{Node, ProtonDrivePublicLinkClient};
use proton_sdk::config::ProtonClientConfiguration;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

const USAGE: &str = "Usage:
  proton-spike list
  proton-spike download <relative-path> <output> <expected-sha256>

Set BRAHMIN_SHARE_URL to the full Proton Drive folder link.
Set BRAHMIN_SHARE_PASSWORD only if the share has a separate custom password.";

enum Action<'a> {
    List,
    Download {
        remote: &'a str,
        output: &'a Path,
        expected: &'a str,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let action = match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [list] if list == "list" => Action::List,
        [download, remote, output, expected] if download == "download" => {
            ensure!(
                remote.split('/').all(valid_component),
                "give a slash-separated path relative to the shared folder"
            );
            ensure!(
                expected.len() == 64 && expected.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "expected SHA-256 must be 64 hexadecimal characters"
            );
            Action::Download {
                remote,
                output: Path::new(output),
                expected,
            }
        }
        _ => bail!("{USAGE}"),
    };

    let url = env::var("BRAHMIN_SHARE_URL").context("set BRAHMIN_SHARE_URL")?;
    let password = env::var("BRAHMIN_SHARE_PASSWORD").ok();
    let config = ProtonClientConfiguration::new(concat!(
        "external-drive-brahmin@",
        env!("CARGO_PKG_VERSION")
    ));
    let client = ProtonDrivePublicLinkClient::open(config, &url, password.as_deref())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "could not open the Proton Drive share; check the URL, password, and network"
            )
        })?;
    let root = client.get_root_node().await.context("reading share root")?;
    ensure!(root.is_folder(), "expected a shared folder");
    let nodes = client
        .enumerate_subtree(&root.uid)
        .await
        .context("listing the shared folder")?;

    // The SDK enumerates breadth first, so a parent path precedes its children.
    let mut folders = HashMap::from([(root.uid, String::new())]);
    let mut files = BTreeMap::new();
    for node in nodes {
        let Some(parent_path) = node.parent_uid.as_ref().and_then(|uid| folders.get(uid)) else {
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

    match action {
        Action::List => {
            for path in files.keys() {
                println!("{path:?}");
            }
        }
        Action::Download {
            remote,
            output,
            expected,
        } => {
            let node = files.get(remote).context("file not found in the share")?;
            download(&client, node, output, expected).await?;
        }
    }
    Ok(())
}

fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
}

async fn download(
    client: &ProtonDrivePublicLinkClient,
    node: &Node,
    output: &Path,
    expected: &str,
) -> Result<()> {
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(directory).context("opening temporary output")?;
    let mut writer = HashingWriter {
        inner: temporary.as_file_mut(),
        hash: Sha256::new(),
    };
    client
        .download_file_to(&node.uid, &mut writer)
        .await
        .context("streaming the shared file")?;
    writer.flush().context("flushing the download")?;
    let actual = hex::encode(writer.hash.finalize());
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "SHA-256 mismatch: expected {expected}, got {actual}"
    );
    temporary
        .persist_noclobber(output)
        .context("saving verified output")?;
    println!("{actual}  {}", output.display());
    Ok(())
}

struct HashingWriter<W> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hash.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_only_bytes_accepted_by_the_writer() {
        let mut buffer = [0; 3];
        let mut writer = HashingWriter {
            inner: &mut buffer[..],
            hash: Sha256::new(),
        };

        assert_eq!(writer.write(b"abcdef").unwrap(), 3);
        assert_eq!(writer.hash.finalize(), Sha256::digest(b"abc"));
        assert_eq!(&buffer, b"abc");
    }
}
