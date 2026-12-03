//! The Brahmin family palette shared with B for Brahmin Bot (its `src/theme.py` is the reference), the
//! B for Brahmin mod manager, and B for Brahmin Item Search.
//!
//! Every group is a titled box: a header strip with an accent edge and an uppercase title, outlined in [`BOX`].
//! Fields are outlined in [`BOX`] too. Selection is the [`ACCENT`] bar with [`INK`] text. [`LINE`] is only for
//! thin rules inside a box.

pub type Rgb = (u8, u8, u8);

pub const BACKGROUND: Rgb = (0x19, 0x12, 0x16);
pub const SURFACE: Rgb = (0x22, 0x1A, 0x1E);
pub const RAISED: Rgb = (0x2C, 0x22, 0x28);
pub const HEADER: Rgb = (0x33, 0x25, 0x2D);
pub const BAND: Rgb = (0x5B, 0x1E, 0x3C);
pub const FIELD: Rgb = (0x13, 0x0D, 0x10);
pub const LINE: Rgb = (0x55, 0x39, 0x4A);
pub const BOX: Rgb = (0x9A, 0x5C, 0x72);
pub const ACCENT: Rgb = (0xF4, 0xA3, 0xBE);
pub const ACCENT_HI: Rgb = (0xFF, 0xC4, 0xD7);
pub const TEXT: Rgb = (0xF7, 0xE8, 0xEC);
pub const TEXT_DIM: Rgb = (0xBD, 0xA3, 0xAD);
pub const INK: Rgb = (0x2B, 0x0F, 0x1C);
pub const DANGER: Rgb = (0xFF, 0x7A, 0x4D);
pub const SUCCESS: Rgb = (0xA6, 0xDB, 0x7E);
pub const WARNING: Rgb = (0xFF, 0xC4, 0x6B);

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance((r, g, b): Rgb) -> f64 {
        let channel = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast(front: Rgb, back: Rgb) -> f64 {
        let (front, back) = (luminance(front), luminance(back));
        (front.max(back) + 0.05) / (front.min(back) + 0.05)
    }

    #[test]
    fn text_boxes_and_selection_stay_readable() {
        let surfaces = [BACKGROUND, SURFACE, RAISED, HEADER, FIELD];
        for surface in surfaces {
            assert!(contrast(TEXT, surface) >= 7.0, "text on {surface:?}");
            assert!(
                contrast(TEXT_DIM, surface) >= 4.5,
                "secondary text on {surface:?}"
            );
            assert!(contrast(ACCENT, surface) >= 4.5, "accent on {surface:?}");
            for status in [DANGER, SUCCESS, WARNING] {
                assert!(
                    contrast(status, surface) >= 4.5,
                    "{status:?} on {surface:?}"
                );
            }
        }
        for surface in [BACKGROUND, SURFACE, RAISED, FIELD] {
            assert!(contrast(BOX, surface) >= 3.0, "box outline on {surface:?}");
        }
        assert!(contrast(TEXT, BAND) >= 7.0);
        assert!(contrast(ACCENT, BAND) >= 4.5);
        assert!(contrast(INK, ACCENT) >= 7.0);
        assert!(contrast(INK, ACCENT_HI) >= 7.0);
    }
}
