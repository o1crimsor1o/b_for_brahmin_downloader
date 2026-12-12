//! Verified private copies of files being uploaded.
//!
//! A local file can change between its review and its upload. Uploading a copy whose hash was
//! checked while copying means the public only ever gets the reviewed bytes.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::integrity::{self, HashingWriter};

/// A private copy of an upload source, holding exactly the reviewed bytes.
///
/// The copy has the destination's basename because the CLI uploads a file under its local name. It
/// is deleted on drop, so keep this value until the CLI returns.
pub struct VerifiedSnapshot {
    /// Owns the temporary folder.
    _staging: tempfile::TempDir,
    /// Path of the copy.
    pub path: PathBuf,
}

impl VerifiedSnapshot {
    /// Copies a file under its own name.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::create_named_checked`].
    pub fn create(source: &Path, expected_hash: &str, expected_size: u64) -> Result<Self> {
        let name = source.file_name().context("expected an upload filename")?;
        Self::create_named(source, name, expected_hash, expected_size)
    }

    /// Copies a file under a different name.
    ///
    /// # Errors
    ///
    /// Fails for the same reasons as [`Self::create_named_checked`].
    pub fn create_named(
        source: &Path,
        name: &std::ffi::OsStr,
        expected_hash: &str,
        expected_size: u64,
    ) -> Result<Self> {
        Self::create_named_checked(source, name, expected_hash, expected_size, || Ok(()))
    }

    /// Copies a file, calling `check` before each read so that the caller can cancel.
    ///
    /// # Errors
    ///
    /// Fails when `name` is not a single file name, the source is a symbolic link or not a regular
    /// file, its size or hash differs from the expected values, `check` returns an error, or the
    /// copy cannot be written.
    pub fn create_named_checked(
        source: &Path,
        name: &std::ffi::OsStr,
        expected_hash: &str,
        expected_size: u64,
        check: impl FnMut() -> io::Result<()>,
    ) -> Result<Self> {
        ensure!(
            Path::new(name).file_name() == Some(name),
            "expected a single upload filename"
        );
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Refuse a link swapped in after the review, and do not block if the path is now a
            // FIFO.
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let input = options
            .open(source)
            .with_context(|| format!("opening {source:?}"))?;
        ensure!(
            input.metadata()?.is_file(),
            "source {source:?} must be a regular file"
        );

        let staging = crate::store::upload_staging()?;
        let path = staging.path().join(name);
        let mut writer = HashingWriter::new(File::create(&path)?);
        let size = integrity::copy(
            CheckedReader {
                // One byte past the expected size is enough to notice a file that grew.
                input: input.take(expected_size.saturating_add(1)),
                check,
            },
            &mut writer,
        )
        .with_context(|| format!("staging {source:?}"))?;
        writer.flush()?;
        ensure!(
            size == expected_size && writer.finish().eq_ignore_ascii_case(expected_hash),
            "source {source:?} changed before upload; review it and try again"
        );
        Ok(Self {
            _staging: staging,
            path,
        })
    }
}

/// A reader that runs a check before each read.
struct CheckedReader<R, F> {
    /// Source of the bytes.
    input: R,
    /// Check to run. Its error stops the read.
    check: F,
}

impl<R: Read, F: FnMut() -> io::Result<()>> Read for CheckedReader<R, F> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        (self.check)()?;
        self.input.read(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Later edits do not reach the copy, and a changed source is refused.
    #[test]
    fn keeps_verified_upload_bytes_separate_from_the_source() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("example.ini");
        std::fs::write(&path, b"reviewed")?;
        let (hash, size) = brahmin_core::integrity::hash_reader(File::open(&path)?)?;
        let snapshot = VerifiedSnapshot::create(&path, &hash, size)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                snapshot._staging.path().metadata()?.permissions().mode() & 0o077,
                0
            );
        }
        std::fs::write(&path, b"changed")?;
        assert_eq!(std::fs::read(snapshot.path)?, b"reviewed");
        assert!(VerifiedSnapshot::create(&path, &hash, size).is_err());
        Ok(())
    }
}
