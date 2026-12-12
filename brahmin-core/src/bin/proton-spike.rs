//! A command-line probe for Proton Drive Viewer links.
//!
//! It lists a share or downloads one file and checks its SHA-256, without signing in. Use it to
//! confirm what the public sees after a publish. `docs/qa.md` describes the checks.

use std::{env, io::Write, path::Path};

use anyhow::{Context, Result, bail, ensure};
use brahmin_core::{
    backend::{ProtonBackend, PublicLinkBackend, is_share_path},
    integrity::{HashingWriter, is_sha256},
    share_settings::ShareAccess,
};
use tempfile::NamedTempFile;

/// Help text, also shown for invalid arguments.
const USAGE: &str = "Usage:
  proton-spike --version
  proton-spike list
  proton-spike download <relative-path> <output> <expected-sha256>

Set BRAHMIN_SHARE_URL to the full Proton Drive folder link.
Set BRAHMIN_SHARE_PASSWORD only if the share has a separate custom password.";

/// A parsed command.
enum Action<'a> {
    /// Print every path in the share.
    List,
    /// Save one file after verifying it.
    Download {
        /// Path in the share.
        remote: &'a str,
        /// Local file to create.
        output: &'a Path,
        /// Expected SHA-256 in hexadecimal.
        expected: &'a str,
    },
}

/// Runs the probe and redacts any error before it is printed.
///
/// # Errors
///
/// Returns the redacted error from [`run`].
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    run().await.map_err(|error| {
        anyhow::anyhow!("{}", ShareAccess::from_env().redact(&format!("{error:#}")))
    })
}

/// Parses the arguments and runs the command.
///
/// # Errors
///
/// Fails on invalid arguments, a missing `BRAHMIN_SHARE_URL`, or any error from the operation.
async fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let action = match args.as_slice() {
        [version] if version == "--version" || version == "-V" => {
            println!("proton-spike {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        [help] if help == "--help" || help == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [list] if list == "list" => Action::List,
        [download, remote, output, expected] if download == "download" => {
            ensure!(
                is_share_path(remote),
                "give a slash-separated path relative to the shared folder"
            );
            ensure!(
                is_sha256(expected),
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
    let backend = PublicLinkBackend::new(password);

    match action {
        Action::List => {
            for entry in backend.list_shared_folder(&url).await? {
                println!("{:?}", entry.path);
            }
        }
        Action::Download {
            remote,
            output,
            expected,
        } => {
            download(&backend, &url, remote, output, expected).await?;
        }
    }
    Ok(())
}

/// Downloads a file beside `output` and renames it into place once its hash matches.
///
/// # Errors
///
/// Fails when the transfer fails, the hash differs, or `output` already exists.
async fn download(
    backend: &impl ProtonBackend,
    share_url: &str,
    remote: &str,
    output: &Path,
    expected: &str,
) -> Result<()> {
    let directory = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(directory).context("opening temporary output")?;
    let mut writer = HashingWriter::new(temporary.as_file_mut());
    backend
        .download_file_stream(share_url, remote, &mut writer, None)
        .await?;
    writer.flush().context("flushing the download")?;
    let actual = writer.finish();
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
