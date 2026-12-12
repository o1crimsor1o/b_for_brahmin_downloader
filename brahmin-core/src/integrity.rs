//! Streaming SHA-256 hashing.
//!
//! Files can be many gigabytes, so nothing here buffers a whole file. Digests are returned as
//! lowercase hexadecimal. Verify a download with these before it replaces anything.

use std::io::{self, ErrorKind, Read, Write};

use sha2::{Digest, Sha256};

/// Bytes read at a time. The 8 KiB of [`io::copy`] costs a noticeable share of the hashing time in
/// system calls.
const BUFFER_SIZE: usize = 256 * 1024;

/// Returns whether `value` is 64 hexadecimal digits, in either letter case.
pub fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Copies everything from `reader` to `writer` in large blocks and returns the byte count.
///
/// Use this instead of [`io::copy`] for mod files.
///
/// # Errors
///
/// Returns any error from reading or writing, except an interrupted read, which is retried.
pub fn copy(mut reader: impl Read, mut writer: impl Write) -> io::Result<u64> {
    let mut buffer = vec![0; BUFFER_SIZE];
    let mut total = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(size) => {
                writer.write_all(&buffer[..size])?;
                total += size as u64;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Returns the SHA-256 and exact byte count from one streaming pass.
///
/// # Errors
///
/// Returns any error from reading `reader`.
pub fn hash_reader(reader: impl Read) -> io::Result<(String, u64)> {
    let mut writer = HashingWriter::new(io::sink());
    let size = copy(reader, &mut writer)?;
    Ok((writer.finish(), size))
}

/// A writer that hashes the bytes its inner writer accepts.
///
/// # Examples
///
/// ```
/// use std::io::Write;
/// use brahmin_core::integrity::HashingWriter;
///
/// let mut writer = HashingWriter::new(Vec::new());
/// writer.write_all(b"abc")?;
/// assert!(writer.finish().starts_with("ba7816bf"));
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct HashingWriter<W> {
    /// Destination for the bytes.
    inner: W,
    /// Running digest of every accepted byte.
    hash: Sha256,
}

impl<W> HashingWriter<W> {
    /// Wraps `inner` with an empty digest.
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
        }
    }

    /// Returns the lowercase hexadecimal digest. Flush the writer first if the inner writer
    /// buffers.
    pub fn finish(self) -> String {
        hex::encode(self.hash.finalize())
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        // A short write accepts only a prefix. Hashing the rest would count it twice on retry.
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

    /// A short write adds only the accepted prefix to the digest.
    #[test]
    fn hashes_only_bytes_accepted_by_the_writer() {
        let mut buffer = [0; 3];
        let mut writer = HashingWriter::new(&mut buffer[..]);

        assert_eq!(writer.write(b"abcdef").unwrap(), 3);
        assert_eq!(writer.finish(), hex::encode(Sha256::digest(b"abc")));
        assert_eq!(&buffer, b"abc");
    }
}
