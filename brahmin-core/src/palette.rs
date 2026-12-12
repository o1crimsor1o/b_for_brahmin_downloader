//! The Brahmin family palette shared with B for Brahmin Bot (its `src/theme.py` is the reference), the
//! B for Brahmin mod manager, and B for Brahmin Item Search.
//!
//! Every group is a titled box: a header strip with an accent edge and an uppercase title, outlined in [`BOX`].
//! Fields are outlined in [`BOX`] too. Selection is the [`ACCENT`] bar with [`INK`] text. [`LINE`] is only for
//! thin rules inside a box.

/// An sRGB color as red, green, and blue bytes.
pub type Rgb = (u8, u8, u8);

/// Window background behind every box.
pub const BACKGROUND: Rgb = (0x19, 0x12, 0x16);
/// Fill of a box body.
pub const SURFACE: Rgb = (0x22, 0x1A, 0x1E);
/// Fill of buttons and other raised controls.
pub const RAISED: Rgb = (0x2C, 0x22, 0x28);
/// Fill of a box's header strip and of hovered controls.
pub const HEADER: Rgb = (0x33, 0x25, 0x2D);
/// Fill of the app's title band.
pub const BAND: Rgb = (0x5B, 0x1E, 0x3C);
/// Fill of text inputs.
pub const FIELD: Rgb = (0x13, 0x0D, 0x10);
/// Thin rules inside a box. Too low in contrast to outline a control.
pub const LINE: Rgb = (0x55, 0x39, 0x4A);
/// Box and field outlines, at least 3:1 against the surfaces they sit on.
pub const BOX: Rgb = (0x9A, 0x5C, 0x72);
/// Selection, links, and header edges.
pub const ACCENT: Rgb = (0xF4, 0xA3, 0xBE);
/// Brighter accent for the pressed state.
pub const ACCENT_HI: Rgb = (0xFF, 0xC4, 0xD7);
/// Body text, at least 7:1 against every surface.
pub const TEXT: Rgb = (0xF7, 0xE8, 0xEC);
/// Secondary text, at least 4.5:1 against every surface.
pub const TEXT_DIM: Rgb = (0xBD, 0xA3, 0xAD);
/// Text drawn on an accent fill.
pub const INK: Rgb = (0x2B, 0x0F, 0x1C);
/// Errors and destructive actions.
pub const DANGER: Rgb = (0xFF, 0x7A, 0x4D);
/// Completed or healthy states.
pub const SUCCESS: Rgb = (0xA6, 0xDB, 0x7E);
/// Warnings that do not stop the user.
pub const WARNING: Rgb = (0xFF, 0xC4, 0x6B);

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the WCAG relative luminance of a color.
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

    /// Returns the WCAG contrast ratio of two colors, from 1 to 21.
    fn contrast(front: Rgb, back: Rgb) -> f64 {
        let (front, back) = (luminance(front), luminance(back));
        (front.max(back) + 0.05) / (front.min(back) + 0.05)
    }

    /// Every documented color pairing keeps its minimum contrast ratio.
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
