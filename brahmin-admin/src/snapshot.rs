use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use brahmin_core::integrity::HashingWriter;

/// Keep the verified bytes under the destination basename until the CLI returns.
pub struct VerifiedSnapshot {
    _staging: tempfile::TempDir,
    pub path: PathBuf,
}

impl VerifiedSnapshot {
    pub fn create(source: &Path, expected_hash: &str, expected_size: u64) -> Result<Self> {
        let name = source.file_name().context("expected an upload filename")?;
        Self::create_named(source, name, expected_hash, expected_size)
    }

    pub fn create_named(
        source: &Path,
        name: &std::ffi::OsStr,
        expected_hash: &str,
        expected_size: u64,
    ) -> Result<Self> {
        Self::create_named_checked(source, name, expected_hash, expected_size, || Ok(()))
    }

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
        let size = io::copy(
            &mut CheckedReader {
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

struct CheckedReader<R, F> {
    input: R,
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
