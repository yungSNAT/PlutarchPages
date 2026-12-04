//! The owner's Mermaid colour scheme. Craft draws the interface from theme tokens, so the
//! interface colours live in `themes/plutarch-mermaid.json` (platinum chrome in light mode, true
//! black in dark mode, crimson as the one accent, gold frames and links, red, gold, St Patrick's
//! blue and Rhodesian green for status). This module loads that theme and holds the colours the
//! app still draws itself, over pages and in comments, which no theme token covers.

use std::sync::{Arc, OnceLock};

use craft::theme::ThemeDef;
use egui::Color32;

pub const PLATINUM: Color32 = Color32::from_rgb(0xE5, 0xE4, 0xE2);
pub const BRIGHT_GOLD: Color32 = Color32::from_rgb(0xFF, 0xD3, 0x2A);
pub const DARK_GOLD: Color32 = Color32::from_rgb(0x9B, 0x77, 0x35);
pub const LAVENDER: Color32 = Color32::from_rgb(0x74, 0x5E, 0xB1);
pub const ST_PATRICKS_BLUE: Color32 = Color32::from_rgb(0x23, 0x29, 0x7A);
pub const RED: Color32 = Color32::from_rgb(0xE7, 0x16, 0x2F);
pub const TYRIAN_PURPLE: Color32 = Color32::from_rgb(0x66, 0x02, 0x3C);
pub const CRIMSON: Color32 = Color32::from_rgb(0x99, 0x00, 0x24);
/// Passed results only.
pub const RHODESIAN_GREEN: Color32 = Color32::from_rgb(0x0F, 0x4B, 0x32);

/// Selection, handles and guides drawn over a page. Pages can hold anything from white paper to
/// a black photograph, whatever the theme, so these are the colours that read on both.
pub const ON_PAGE_SELECT: Color32 = LAVENDER;
/// Text over a page, and the fill behind platinum text there (a selected field's name tag, the
/// Done button). A platinum edge keeps a chip of it apart from a black page.
pub const ON_PAGE_LABEL: Color32 = ST_PATRICKS_BLUE;
/// A second on-page mark that has to read apart from the selection (hover, text under the pointer).
pub const ON_PAGE_HINT: Color32 = DARK_GOLD;
/// Errors and redaction marks over a page.
pub const ON_PAGE_ALERT: Color32 = RED;
/// A comment without a colour of its own: its pop-up window and the connector to it.
pub const COMMENT_DEFAULT: Color32 = BRIGHT_GOLD;

const MERMAID: &[u8] = include_bytes!("../themes/plutarch-mermaid.json");

/// The Mermaid theme, parsed once. `None` only if the bundled file fails to parse, which the tests
/// rule out; the app then keeps craft's default theme.
pub fn mermaid() -> Option<Arc<ThemeDef>> {
    static THEME: OnceLock<Option<Arc<ThemeDef>>> = OnceLock::new();
    THEME.get_or_init(|| craft::theme::format::parse(MERMAID).ok().map(|file| Arc::new(file.theme))).clone()
}

#[cfg(test)]
#[path = "palette/tests.rs"]
mod tests;
