//! Compatibility metadata for the xScal v2 address library.
use std::io::Read;

use anyhow::{Context, Result, ensure};

fn read_header(mut reader: impl Read) -> Result<[u8; 72]> {
    // xScal's v2 format stores its four little-endian runtime version fields
    // in the unencrypted 72-byte header (src/address/address_library_format.hpp).
    let mut header = [0; 72];
    reader
        .read_exact(&mut header)
        .context("truncated xScal header")?;
    ensure!(
        &header[..8] == b"XSCALAL\0" && header[8..12] == 2_u32.to_le_bytes(),
        "expected an xScal v2 address library"
    );
    Ok(header)
}

/// Read the PE timestamp and image size recorded by the library producer.
pub fn library_executable_identity(reader: impl Read) -> Result<(u32, u32)> {
    let header = read_header(reader)?;
    Ok((
        u32::from_le_bytes(header[28..32].try_into()?),
        u32::from_le_bytes(header[32..36].try_into()?),
    ))
}

pub fn validate_library_build(reader: impl Read, expected: &str) -> Result<()> {
    let header = read_header(reader)?;
    let version = |offset| u16::from_le_bytes([header[offset], header[offset + 1]]);
    let actual = format!(
        "{}.{}.{}.{}",
        version(20),
        version(22),
        version(24),
        version(26)
    );
    ensure!(
        actual == expected,
        "embedded build {actual} disagrees with declared build {expected}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_embedded_build_even_when_the_mapping_looks_valid() {
        let mut header = [0; 72];
        header[..8].copy_from_slice(b"XSCALAL\0");
        header[8..12].copy_from_slice(&2_u32.to_le_bytes());
        for (bytes, component) in header[20..28].chunks_exact_mut(2).zip([1_u16, 7, 256, 11]) {
            bytes.copy_from_slice(&component.to_le_bytes());
        }
        assert!(validate_library_build(&header[..], "1.7.256.11").is_ok());
        header[28..32].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
        header[32..36].copy_from_slice(&0x8765_4321_u32.to_le_bytes());
        assert_eq!(
            library_executable_identity(&header[..]).unwrap(),
            (0x1234_5678, 0x8765_4321)
        );
        assert!(validate_library_build(&header[..], "1.7.256.12").is_err());
        assert!(validate_library_build(&header[..28], "1.7.256.11").is_err());
        header[8] = 3;
        assert!(validate_library_build(&header[..], "1.7.256.11").is_err());
    }
}
