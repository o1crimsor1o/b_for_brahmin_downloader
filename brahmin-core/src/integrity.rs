use std::io::{self, Read, Write};

use sha2::{Digest, Sha256};

pub fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Returns the SHA-256 and exact byte count from one streaming pass.
pub fn hash_reader(mut reader: impl Read) -> io::Result<(String, u64)> {
    let mut writer = HashingWriter::new(io::sink());
    let size = io::copy(&mut reader, &mut writer)?;
    Ok((writer.finish(), size))
}

pub struct HashingWriter<W> {
    inner: W,
    hash: Sha256,
}

impl<W> HashingWriter<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
        }
    }

    pub fn finish(self) -> String {
        hex::encode(self.hash.finalize())
    }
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
        let mut writer = HashingWriter::new(&mut buffer[..]);

        assert_eq!(writer.write(b"abcdef").unwrap(), 3);
        assert_eq!(writer.finish(), hex::encode(Sha256::digest(b"abc")));
        assert_eq!(&buffer, b"abc");
    }
}
