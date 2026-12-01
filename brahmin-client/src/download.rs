use std::{
    fs::{self, Metadata, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::{
    backend::ProtonBackend,
    integrity::HashingWriter,
    manifest::{MANIFEST_FILENAME, Manifest, Mod, UpdatePolicy, validate_destinations},
};
use tempfile::NamedTempFile;

const MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const DISK_RESERVE: u64 = 512 * 1024 * 1024;

pub async fn load_manifest(backend: &impl ProtonBackend, link: &str) -> Result<Manifest> {
    let mut bytes = Vec::new();
    let mut writer = LimitedWriter::new(&mut bytes, MANIFEST_BYTES);
    backend
        .download_file_stream(link, MANIFEST_FILENAME, &mut writer, None)
        .await
        .context("downloading the public mod catalog")?;
    let manifest: Manifest =
        serde_json::from_slice(&bytes).context("parsing the public mod catalog")?;
    manifest.validate()?;
    Ok(manifest)
}

#[derive(Default)]
pub struct InstallResult {
    pub installed: usize,
    pub preserved: usize,
}

pub async fn install(
    backend: &impl ProtonBackend,
    link: &str,
    entry: &Mod,
    root: &Path,
) -> Result<InstallResult> {
    validate_destinations(
        entry
            .files
            .iter()
            .map(|file| (entry.id.as_str(), file.filename.as_str())),
    )?;
    let root = root.canonicalize().context("opening the mods directory")?;
    ensure!(
        root.is_dir(),
        "mods directory must be an existing directory"
    );
    let staging = root.join(".staging");
    ensure_directory(&staging, true)?;
    let lock_path = staging.join("client.lock");
    existing_regular_file(&lock_path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .context("opening the mods directory lock")?;
    lock.try_lock()
        .context("another downloader is using this mods directory")?;

    let mut result = InstallResult::default();
    let mut bytes = 0_u64;
    let mut pending = Vec::new();
    for file in &entry.files {
        let path = destination(&root, &file.filename, false)?;
        if existing_regular_file(&path)? && file.update_policy == UpdatePolicy::InstallIfMissing {
            result.preserved += 1;
            continue;
        }
        bytes = bytes
            .checked_add(file.size_bytes)
            .context("bundle size overflow")?;
        pending.push(file);
    }

    if pending.is_empty() {
        return Ok(result);
    }
    let needed = bytes
        .checked_add(DISK_RESERVE)
        .context("disk space requirement overflow")?;
    let available = fs2::available_space(&staging).context("checking available disk space")?;
    ensure!(
        available >= needed,
        "bundle requires {needed} bytes of free space; {available} bytes are available"
    );

    let batch = tempfile::Builder::new()
        .prefix("bundle-")
        .tempdir_in(&staging)
        .context("creating the bundle staging directory")?;
    let mut verified = Vec::new();
    for file in pending {
        let mut staged = NamedTempFile::new_in(batch.path()).context("creating a staged file")?;
        let mut hash = HashingWriter::new(staged.as_file_mut());
        let mut writer = LimitedWriter::new(&mut hash, file.size_bytes);
        backend
            .download_file_stream(link, &file.path, &mut writer, None)
            .await
            .with_context(|| format!("downloading {:?}", file.filename))?;
        writer.flush()?;
        ensure!(
            writer.remaining == 0,
            "incorrect size for {:?}",
            file.filename
        );
        ensure!(
            hash.finish().eq_ignore_ascii_case(&file.sha256),
            "SHA-256 mismatch for {:?}",
            file.filename
        );
        staged
            .as_file()
            .sync_all()
            .with_context(|| format!("syncing {:?}", file.filename))?;
        verified.push((file, staged));
    }

    // Resolve every destination again before the first live write.
    for (file, _) in &verified {
        existing_regular_file(&destination(&root, &file.filename, true)?)?;
    }
    for (file, staged) in verified {
        let path = destination(&root, &file.filename, false)?;
        let exists = existing_regular_file(&path)?;
        if file.update_policy == UpdatePolicy::InstallIfMissing {
            if exists {
                result.preserved += 1;
                continue;
            }
            match staged.persist_noclobber(&path) {
                Ok(_) => {}
                Err(error)
                    if error.error.kind() == ErrorKind::AlreadyExists
                        && existing_regular_file(&path)? =>
                {
                    result.preserved += 1;
                    continue;
                }
                Err(error) => return Err(error).with_context(|| format!("installing {path:?}")),
            }
        } else {
            staged
                .persist(&path)
                .with_context(|| format!("installing {path:?}"))?;
        }
        result.installed += 1;
    }
    Ok(result)
}

fn destination(root: &Path, filename: &str, create: bool) -> Result<PathBuf> {
    let mut components = filename.split('/').peekable();
    let mut path = root.to_owned();
    while let Some(component) = components.next() {
        path.push(component);
        if components.peek().is_some() {
            ensure_directory(&path, create)?;
        }
    }
    Ok(path)
}

fn ensure_directory(path: &Path, create: bool) -> Result<()> {
    let mut metadata = metadata(path)?;
    if metadata.is_none() && create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).with_context(|| format!("creating {path:?}")),
        }
        metadata = Some(fs::symlink_metadata(path)?);
    }
    if let Some(metadata) = metadata {
        ensure!(
            metadata.is_dir() && !is_redirect(&metadata),
            "unsafe destination directory {path:?}"
        );
    }
    Ok(())
}

fn existing_regular_file(path: &Path) -> Result<bool> {
    if let Some(metadata) = metadata(path)? {
        ensure!(
            metadata.is_file() && !is_redirect(&metadata),
            "unsafe destination file {path:?}"
        );
        return Ok(true);
    }
    Ok(false)
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("checking {path:?}")),
    }
}

fn is_redirect(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

struct LimitedWriter<W> {
    inner: W,
    remaining: u64,
}

impl<W> LimitedWriter<W> {
    fn new(inner: W, remaining: u64) -> Self {
        Self { inner, remaining }
    }
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "download exceeded its size limit",
            ));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use brahmin_core::{
        backend::{RateLimiter, RemoteEntry},
        integrity::hash_reader,
        manifest::ManifestFile,
    };

    use super::*;

    struct FakeDrive(BTreeMap<String, Vec<u8>>);

    impl ProtonBackend for FakeDrive {
        async fn list_shared_folder(&self, _: &str) -> Result<Vec<RemoteEntry>> {
            Ok(Vec::new())
        }

        async fn download_file_stream(
            &self,
            _: &str,
            path: &str,
            writer: &mut dyn Write,
            _: Option<&mut RateLimiter<'_>>,
        ) -> Result<()> {
            writer.write_all(self.0.get(path).context("missing test file")?)?;
            Ok(())
        }
    }

    fn bundle() -> Result<(Mod, FakeDrive)> {
        let contents: [(&str, &[u8], UpdatePolicy); 2] = [
            ("sample.ba2", b"archive", UpdatePolicy::Overwrite),
            (
                "Configs/sample.ini",
                b"[sample]",
                UpdatePolicy::InstallIfMissing,
            ),
        ];
        let mut drive = BTreeMap::new();
        let mut files = Vec::new();
        for (filename, payload, update_policy) in contents {
            let path = format!("mods/{filename}");
            let (sha256, size_bytes) = hash_reader(payload)?;
            drive.insert(path.clone(), payload.to_vec());
            files.push(ManifestFile {
                filename: filename.to_owned(),
                path,
                sha256,
                size_bytes,
                update_policy,
            });
        }
        Ok((
            Mod {
                id: "sample".to_owned(),
                name: "Sample".to_owned(),
                version: "1".to_owned(),
                nexus_url: None,
                nsfw: false,
                presets: Vec::new(),
                requires: Vec::new(),
                files,
            },
            FakeDrive(drive),
        ))
    }

    #[tokio::test]
    async fn a_bad_file_leaves_the_entire_bundle_uninstalled() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("sample.ba2"), b"old archive")?;
        let (entry, mut drive) = bundle()?;
        drive
            .0
            .insert("mods/Configs/sample.ini".to_owned(), b"[broken]".to_vec());
        let error = install(&drive, "viewer", &entry, root.path())
            .await
            .err()
            .context("expected an invalid bundle")?;
        assert!(error.to_string().contains("SHA-256 mismatch"));
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"old archive");
        assert!(!root.path().join("Configs").exists());
        Ok(())
    }

    #[tokio::test]
    async fn installs_nested_files_and_preserves_user_edits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        let first = install(&drive, "viewer", &entry, root.path()).await?;
        assert_eq!(first.installed, 2);
        fs::write(root.path().join("Configs/sample.ini"), b"[edited]")?;
        let result = install(&drive, "viewer", &entry, root.path()).await?;
        assert_eq!(result.installed, 1);
        assert_eq!(result.preserved, 1);
        assert_eq!(fs::read(root.path().join("sample.ba2"))?, b"archive");
        assert_eq!(
            fs::read(root.path().join("Configs/sample.ini"))?,
            b"[edited]"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_redirected_destination_directories() -> Result<()> {
        let root = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        let (entry, drive) = bundle()?;
        std::os::unix::fs::symlink(outside.path(), root.path().join("Configs"))?;
        assert!(
            install(&drive, "viewer", &entry, root.path())
                .await
                .is_err()
        );
        assert!(!outside.path().join("sample.ini").exists());
        assert!(!root.path().join("sample.ba2").exists());
        Ok(())
    }
}
