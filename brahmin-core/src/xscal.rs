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

/// Check declared compatibility and return the PE timestamp and image size.
pub fn validate_library(
    reader: impl Read,
    storefront: &str,
    expected_build: &str,
) -> Result<(u32, u32)> {
    let header = read_header(reader)?;
    // Target IDs from upstream's v2 Steam and Game Pass library headers.
    let target: u32 = match storefront {
        "steam" => 1,
        "xbox" => 2,
        _ => anyhow::bail!("unknown xScal storefront {storefront}"),
    };
    ensure!(
        header[16..20] == target.to_le_bytes(),
        "embedded xScal storefront disagrees with declared storefront {storefront}"
    );
    let version = |offset| u16::from_le_bytes([header[offset], header[offset + 1]]);
    let actual = format!(
        "{}.{}.{}.{}",
        version(20),
        version(22),
        version(24),
        version(26)
    );
    ensure!(
        actual == expected_build,
        "embedded build {actual} disagrees with declared build {expected_build}"
    );
    Ok((
        u32::from_le_bytes(header[28..32].try_into()?),
        u32::from_le_bytes(header[32..36].try_into()?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_embedded_build_even_when_the_mapping_looks_valid() {
        let mut header = [0; 72];
        header[..8].copy_from_slice(b"XSCALAL\0");
        header[8..12].copy_from_slice(&2_u32.to_le_bytes());
        header[16..20].copy_from_slice(&1_u32.to_le_bytes());
        for (bytes, component) in header[20..28].chunks_exact_mut(2).zip([1_u16, 7, 256, 11]) {
            bytes.copy_from_slice(&component.to_le_bytes());
        }
        assert!(validate_library(&header[..], "steam", "1.7.256.11").is_ok());
        header[28..32].copy_from_slice(&0x1234_5678_u32.to_le_bytes());
        header[32..36].copy_from_slice(&0x8765_4321_u32.to_le_bytes());
        assert_eq!(
            validate_library(&header[..], "steam", "1.7.256.11").unwrap(),
            (0x1234_5678, 0x8765_4321)
        );
        assert!(validate_library(&header[..], "steam", "1.7.256.12").is_err());
        assert!(validate_library(&header[..28], "steam", "1.7.256.11").is_err());
        assert!(validate_library(&header[..], "xbox", "1.7.256.11").is_err());
        header[16..20].copy_from_slice(&2_u32.to_le_bytes());
        assert!(validate_library(&header[..], "xbox", "1.7.256.11").is_ok());
        header[8] = 3;
        assert!(validate_library(&header[..], "xbox", "1.7.256.11").is_err());
    }
}
