#![allow(clippy::unwrap_used, clippy::expect_used)]

use craft::theme::{Appearance, ColorToken, Contrast, Mode, Rgba, Size, TextSize, contrast_ratio, resolve};

use super::*;

fn tokens(mode: Mode) -> craft::theme::Resolved {
    let appearance = Appearance { mode, contrast: Contrast::Standard, size: Size::Comfortable, text_size: TextSize::Small, reduced_motion: false };
    resolve(&mermaid().expect("the bundled theme parses"), appearance, None)
}

fn colour(resolved: &craft::theme::Resolved, path: &str) -> Rgba {
    resolved.tokens.color(ColorToken::from_path(path).expect(path))
}

fn rgba(c: Color32) -> Rgba {
    Rgba([c.r(), c.g(), c.b(), 255])
}

const SURFACES: [&str; 9] = [
    "surface.chrome",
    "surface.background",
    "surface.panel",
    "surface.canvas",
    "surface.raised",
    "surface.sunken",
    "state.hover",
    "state.pressed",
    "state.selected",
];

/// The theme resolves in both modes, and craft reports no pair below its minimum; the warnings are
/// printed so a failing run shows which derived or pinned pair to fix.
///
/// One pair is measured as drawn instead: the dark accent is Crimson, a fill behind platinum text
/// (menu rows, checked boxes), so craft's check of `accent.solid` as a mark on black gives way to
/// platinum on each accent fill; the outline of a selected control is Red, which reads on black.
///
/// Known gap, awaiting the owner's decision: light `text.faint` `#5c5b5a` on `#cecdcb` (the chrome
/// strip and pressed rows) is 4.27:1, under 4.5:1, and no palette grey reaches 4.5:1 there (the
/// neutral border `#5B5B63` is 4.23:1). The pair is pinned at its measured ratio so any change shows.
#[test]
fn the_theme_resolves_with_no_contrast_warnings() {
    const KNOWN_GAP: [ColorToken; 2] = [ColorToken::SurfaceChrome, ColorToken::StatePressed];
    for mode in [Mode::Light, Mode::Dark] {
        let resolved = tokens(mode);
        let known = |w: &&craft::theme::ContrastCheck| mode == Mode::Light && w.fg == ColorToken::TextFaint && KNOWN_GAP.contains(&w.bg);
        for gap in resolved.warnings.iter().filter(known) {
            assert!((gap.ratio - 4.27).abs() < 0.01, "known gap text.faint on {:?}: {:.2}:1", gap.bg, gap.ratio);
        }
        let warnings: Vec<_> = resolved
            .warnings
            .iter()
            .filter(|w| !(mode == Mode::Dark && w.fg == ColorToken::AccentSolid && w.minimum < 4.5))
            .filter(|w| !known(w))
            .collect();
        assert!(warnings.is_empty(), "{mode:?}: {warnings:#?}");
    }
    let t = tokens(Mode::Dark);
    for fill in ["accent.solid", "accent.hover", "accent.pressed"] {
        let r = contrast_ratio(colour(&t, "text.on_accent"), colour(&t, fill));
        assert!(r >= 4.5, "platinum on {fill}: {r:.2}:1");
    }
    assert_eq!(colour(&t, "accent.border"), rgba(RED));
    for bg in ["surface.panel", "surface.raised", "surface.sunken"] {
        let r = contrast_ratio(colour(&t, "accent.border"), colour(&t, bg));
        assert!(r >= 3.0, "accent.border on {bg}: {r:.2}:1");
    }
}

#[test]
fn dark_is_true_black() {
    let t = tokens(Mode::Dark);
    for path in ["surface.chrome", "surface.background", "surface.panel", "surface.canvas"] {
        assert_eq!(colour(&t, path), Rgba([0, 0, 0, 255]), "{path}");
    }
    assert_eq!(colour(&t, "text.normal"), rgba(PLATINUM));
    assert_eq!(colour(&t, "accent.solid"), rgba(CRIMSON));
}

#[test]
fn light_is_platinum_with_a_darker_strip() {
    let t = tokens(Mode::Light);
    for path in ["surface.background", "surface.panel", "surface.raised"] {
        assert_eq!(colour(&t, path), rgba(PLATINUM), "{path}");
    }
    let strip = colour(&t, "surface.chrome");
    assert!(contrast_ratio(strip, rgba(PLATINUM)) > 1.1, "the strip must read apart from the panels");
    assert_eq!(colour(&t, "status.good.fg"), rgba(RHODESIAN_GREEN));
}

/// Status text reads on every surface, hovered, pressed and selected rows included, and danger
/// reads apart from the accent (both are reds).
#[test]
fn status_colours_stay_readable_on_every_surface() {
    for mode in [Mode::Light, Mode::Dark] {
        let t = tokens(mode);
        for fg in ["status.good.fg", "status.warn.fg", "status.bad.fg", "status.info.fg"] {
            for bg in SURFACES {
                let r = contrast_ratio(colour(&t, fg), colour(&t, bg));
                assert!(r >= 4.5, "{mode:?} {fg} on {bg}: {r:.2}:1");
            }
        }
        let r = contrast_ratio(colour(&t, "status.bad.fg"), colour(&t, "accent.solid"));
        assert!(r >= 1.5, "{mode:?} danger against the accent: {r:.2}:1");
    }
}

/// Hover and the control edges read against the rest surface under the true-black theme, whether
/// craft derives them or the theme pins them.
#[test]
fn dark_hover_and_edges_are_visible() {
    let t = tokens(Mode::Dark);
    let rest = colour(&t, "surface.panel");
    for path in ["state.hover", "line.control_edge", "line.border"] {
        let r = contrast_ratio(colour(&t, path), rest);
        assert!(r >= 1.12, "{path} on black: {r:.2}:1");
    }
}

#[test]
fn on_page_colours_read_on_white_and_black_pages() {
    for (name, c) in [("select", ON_PAGE_SELECT), ("hint", ON_PAGE_HINT), ("alert", ON_PAGE_ALERT)] {
        for page in [Color32::WHITE, Color32::BLACK] {
            let r = contrast_ratio(rgba(c), rgba(page));
            assert!(r >= 3.0, "{name} on {page:?}: {r:.2}:1");
        }
    }
}

#[test]
fn on_page_chip_text_reads() {
    let light = tokens(Mode::Light);
    for (name, fg, bg) in [
        ("platinum on label", rgba(PLATINUM), rgba(ON_PAGE_LABEL)),
        ("platinum on hovered label", rgba(PLATINUM), rgba(ON_PAGE_LABEL.lerp_to_gamma(TYRIAN_PURPLE, 0.25))),
        ("black on alert", rgba(Color32::BLACK), rgba(ON_PAGE_ALERT)),
        ("black on dark gold", rgba(Color32::BLACK), rgba(DARK_GOLD)),
        ("label on light hover", rgba(ON_PAGE_LABEL), colour(&light, "state.hover")),
        ("label on light pressed", rgba(ON_PAGE_LABEL), colour(&light, "state.pressed")),
    ] {
        let r = contrast_ratio(fg, bg);
        assert!(r >= 4.5, "{name}: {r:.2}:1");
    }
}
