// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

const KINDS: [ThemeKind; 2] = [ThemeKind::Light, ThemeKind::Dark];

/// Every colour the interface may use, unmixed. Paper is white too, but it is the document's.
const PALETTE: [Color32; 12] =
    [Color32::BLACK, PLATINUM, BRIGHT_GOLD, DARK_GOLD, NHS_BLUE, RED, TYRIAN_PURPLE, CRIMSON, RHODESIAN_GREEN, ONYX, SLATE, SILVER];

/// Every colour token of both themes is a palette colour, not a mix, and the page's shadow is a
/// translucent black. Destructured in full, so a new token has to be added here.
#[test]
fn every_token_is_a_palette_colour() {
    for kind in KINDS {
        let Tokens {
            kind: _,
            titlebar,
            chrome,
            panel,
            pasteboard,
            card,
            border,
            divider,
            text,
            text_muted,
            text_faint,
            icon,
            hover,
            pressed,
            selected,
            accent,
            accent_text,
            mark,
            accent_soft,
            field,
            badge_new,
            success,
            warning,
            danger,
            info,
            page_shadow,
            radius: _,
        } = Tokens::for_kind(kind);
        let surfaces = [titlebar, chrome, panel, pasteboard, card, border, divider, hover, pressed, selected, accent, accent_soft, field, badge_new];
        let inks = [text, text_muted, text_faint, icon, accent_text, mark, success, warning, danger, info];
        for (n, c) in surfaces.into_iter().chain(inks).enumerate() {
            assert!(PALETTE.contains(&c), "{kind:?} token {n}: {c:?}");
            assert_ne!(c, RED, "{kind:?} token {n}: red draws lines and icons only");
        }
        assert_eq!((page_shadow.r(), page_shadow.g(), page_shadow.b()), (0, 0, 0), "{kind:?}");
        assert!((1..255).contains(&page_shadow.a()), "{kind:?}");
    }
    for c in [ON_PAGE_SELECT, ON_PAGE_LABEL, ON_PAGE_HINT, ON_PAGE_ALERT, COMMENT_DEFAULT] {
        assert!(PALETTE.contains(&c), "{c:?}");
    }
    for group in pdfcraft_engine::catalog::TOOL_GROUPS {
        let [r, g, b] = group.hue;
        assert!(PALETTE.contains(&Color32::from_rgb(r, g, b)), "{}", group.id);
    }
}

/// egui's own controls take their colours from [`apply`], in every state, and nothing keeps the
/// greys and blues egui starts with.
#[test]
fn stock_controls_use_palette_colours() {
    for kind in KINDS {
        let ctx = egui::Context::default();
        apply(&ctx, kind);
        let t = Tokens::for_kind(kind);
        let v = ctx.global_style().visuals.clone();
        let w = &v.widgets;
        let mut colours = vec![v.panel_fill, v.window_fill, v.window_stroke.color, v.extreme_bg_color, v.faint_bg_color, v.code_bg_color];
        colours.extend([v.selection.bg_fill, v.selection.stroke.color, v.hyperlink_color, v.warn_fg_color, v.error_fg_color]);
        colours.extend([v.text_cursor.stroke.color, v.text_color(), v.weak_text_color(), v.strong_text_color()]);
        for s in [&w.noninteractive, &w.inactive, &w.hovered, &w.active, &w.open] {
            colours.extend([s.bg_fill, s.weak_bg_fill, s.fg_stroke.color]);
            if !s.bg_stroke.is_empty() {
                colours.push(s.bg_stroke.color);
            }
        }
        for (n, c) in colours.into_iter().enumerate() {
            assert!(c == Color32::TRANSPARENT || PALETTE.contains(&c), "{kind:?} colour {n}: {c:?}");
        }
        // A table row under the pointer is only a fill, so it isn't the panel's own colour.
        assert_ne!(w.hovered.bg_fill, t.panel, "{kind:?}");
        // Fields and buttons are the panel's colour, so their line has to show them.
        assert_eq!(w.inactive.bg_stroke, Stroke::new(1.0, t.border));
        // Hovered, held or focused, and open buttons are outlined; the one with the keyboard more.
        assert_eq!((w.hovered.bg_stroke, w.open.bg_stroke), (Stroke::new(1.0, t.text_muted), Stroke::new(1.0, t.text_muted)));
        assert_eq!(w.active.bg_stroke, Stroke::new(2.0, t.mark));
    }
}

/// The pairs the interface draws, against WCAG 2 AA: 4.5:1 for text, 3:1 for borders, icons and
/// focus marks that carry meaning.
#[test]
fn the_pairs_the_interface_draws_read() {
    for kind in KINDS {
        let t = Tokens::for_kind(kind);
        let quiet = [("chrome", t.chrome), ("panel", t.panel), ("card", t.card), ("field", t.field), ("hover", t.hover)];
        let strong = [("strip", t.titlebar), ("page area", t.pasteboard), ("pressed", t.pressed), ("selected", t.selected), ("soft", t.accent_soft)];
        let on = |inks: &[(&'static str, Color32)], grounds: &[(&'static str, Color32)], least: f32| {
            for (ink, fg) in inks {
                for (ground, bg) in grounds {
                    let r = contrast(*fg, *bg);
                    assert!(r >= least, "{kind:?} {ink} on {ground}: {r:.2}:1, needs {least}:1");
                }
            }
        };
        let everywhere = [quiet, strong].concat();
        on(
            &[
                ("text", t.text),
                ("muted text", t.text_muted),
                ("faint text", t.text_faint),
                ("links", t.accent_text),
                ("info", t.info),
                ("warnings", t.warning),
                ("errors", t.danger),
            ],
            &everywhere,
            4.5,
        );
        on(&[("success", t.success)], &quiet, 4.5);
        on(&[("icons", t.icon), ("marks", t.mark)], &everywhere, 3.0);
        on(&[("borders", t.border)], &quiet, 3.0);
        on(&[("hover lines", t.text_muted)], &everywhere, 3.0);
        on(
            &[("platinum", PLATINUM)],
            &[("accent", t.accent), ("hovered accent", TYRIAN_PURPLE), ("badge", t.badge_new), ("pass", RHODESIAN_GREEN)],
            4.5,
        );
        // The status icons, whatever is behind them: their ground is their own.
        on(&[("failure", RED)], &[("its ground", Color32::BLACK)], 3.0);
        on(&[("warning", Color32::BLACK)], &[("its ground", DARK_GOLD)], 4.5);
        for group in pdfcraft_engine::catalog::TOOL_GROUPS {
            on(&[(group.id, t.tool_tint(group.hue))], &everywhere, 3.0);
        }
    }
}

/// The dark theme is true black for OLED screens; the light one is platinum with silver behind it,
/// so the strip and the page area stand apart from the panels and cards.
#[test]
fn surfaces_are_true_black_or_platinum_on_silver() {
    let dark = Tokens::for_kind(ThemeKind::Dark);
    for c in [dark.titlebar, dark.chrome, dark.panel, dark.pasteboard, dark.card, dark.field] {
        assert_eq!(c, Color32::BLACK);
    }
    // Black on black: the lines keep the surfaces apart.
    assert!(contrast(dark.divider, Color32::BLACK) >= 3.0);
    let light = Tokens::for_kind(ThemeKind::Light);
    for c in [light.chrome, light.panel, light.card, light.field] {
        assert_eq!(c, PLATINUM);
    }
    assert_eq!((light.titlebar, light.pasteboard), (SILVER, SILVER));
    // A selected page is a card that lifts off the page area.
    assert_eq!((light.selected_card(), dark.selected_card()), (PLATINUM, TYRIAN_PURPLE));
}

/// Resting, hovered, pressed, selected and focused controls each look different, in both themes,
/// and none is a blend of two colours.
#[test]
fn every_state_looks_different() {
    let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), Vec2::new(200.0, 30.0));
    let press = |hover, down, focus| Press { hover, down, focus };
    for kind in KINDS {
        let t = Tokens::for_kind(kind);
        let shapes = |p: Press, selected| p.wash_shapes(&t, rect, 6, selected, false);
        assert!(shapes(press(0.0, 0.0, false), false).is_empty(), "{kind:?}: nothing behind a resting control");
        let look = |p: Press, selected| {
            shapes(p, selected)
                .into_iter()
                .map(|s| match s {
                    egui::Shape::Rect(r) => (r.rect, r.fill, r.stroke),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let line = Stroke::new(1.0, t.text_muted);
        let ring = Stroke::new(2.0, t.mark);
        let bar = (selected_bar(rect, false), t.mark, Stroke::NONE);
        assert_eq!(look(press(1.0, 0.0, false), false), [(rect, t.hover, line)]);
        assert_eq!(look(press(1.0, 1.0, false), false), [(rect, t.pressed, line)]);
        assert_eq!(look(press(0.0, 0.0, true), false), [(rect, Color32::TRANSPARENT, ring)]);
        assert_eq!(look(press(0.0, 0.0, false), true), [(rect, t.accent_soft, Stroke::NONE), bar]);
        assert_eq!(look(press(1.0, 0.0, false), true), [(rect, t.accent_soft, line), bar]);
        assert_ne!(t.hover, t.pressed);

        // Part of the way the fill is one of the two colours, never a third.
        assert_eq!(press(0.4, 0.0, false).fill(t.card, t.hover, t.pressed), t.card);
        assert_eq!(press(0.6, 0.4, false).fill(t.card, t.hover, t.pressed), t.hover);
        assert_eq!(press(0.6, 0.6, false).fill(t.card, t.hover, t.pressed), t.pressed);
        let rest = Stroke::new(1.0, t.border);
        assert_eq!(press(0.4, 0.4, false).edge(&t, rest), rest);
        assert_eq!(press(0.0, 0.6, false).edge(&t, rest), line);

        // The primary button: Tyrian purple under the pointer, a platinum line while it is held.
        assert_eq!(press(0.0, 0.0, false).accent(&t), (CRIMSON, Stroke::NONE));
        assert_eq!(press(1.0, 0.4, false).accent(&t), (TYRIAN_PURPLE, Stroke::NONE));
        assert_eq!(press(1.0, 1.0, false).accent(&t), (TYRIAN_PURPLE, Stroke::new(2.0, PLATINUM)));
        assert_eq!(press(0.0, 0.0, true).accent(&t), (CRIMSON, Stroke::new(2.0, t.text)));
    }
}

/// A row's bar runs down its leading side (the right, in right-to-left languages); a square
/// control's and a card's runs along the foot.
#[test]
fn the_selected_bar_follows_the_shape_and_the_direction() {
    let at = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
    let row = at(10.0, 20.0, 210.0, 50.0);
    assert_eq!(selected_bar(row, false), at(10.0, 26.0, 13.0, 44.0));
    assert_eq!(selected_bar(row, true), at(207.0, 26.0, 210.0, 44.0));
    let button = at(10.0, 20.0, 30.0, 40.0);
    assert_eq!(selected_bar(button, false), at(14.0, 37.0, 26.0, 40.0));
    assert_eq!(selected_bar(at(0.0, 0.0, 40.0, 20.0), false), at(0.0, 4.0, 3.0, 16.0), "twice as wide as tall is a row");
}

#[test]
fn tool_tints_read_on_every_ground_in_both_themes() {
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    let (light, dark) = (Tokens::for_kind(ThemeKind::Light), Tokens::for_kind(ThemeKind::Dark));
    for (hue, on_light, on_dark) in [
        (TYRIAN_PURPLE, TYRIAN_PURPLE, PLATINUM),
        (CRIMSON, CRIMSON, BRIGHT_GOLD),
        (NHS_BLUE, TYRIAN_PURPLE, SILVER),
        (RED, CRIMSON, BRIGHT_GOLD),
        (DARK_GOLD, ONYX, DARK_GOLD),
    ] {
        assert_eq!(light.tool_tint(rgb(hue)), on_light);
        assert_eq!(dark.tool_tint(rgb(hue)), on_dark);
    }
}

#[test]
fn a_note_is_outlined() {
    for kind in KINDS {
        let t = Tokens::for_kind(kind);
        let frame = t.note_frame(8);
        assert_eq!((frame.fill, frame.stroke, frame.inner_margin), (t.hover, Stroke::new(1.0, t.divider), egui::Margin::same(8)));
        assert!(frame.stroke.color != t.panel && frame.stroke.color != t.hover, "{kind:?}");
    }
}

/// Overlays sit on page content, so they need 3:1 against white paper and a black photograph.
#[test]
fn on_page_colours_read_on_white_and_black_pages() {
    for (name, c) in [("select", ON_PAGE_SELECT), ("label", ON_PAGE_LABEL), ("hint", ON_PAGE_HINT), ("alert", ON_PAGE_ALERT)] {
        for page in [Color32::WHITE, Color32::BLACK] {
            let r = contrast(c, page);
            assert!(r >= 3.0, "{name} on {page:?}: {r:.2}:1");
        }
    }
}

/// Text on chips over a page: name tags, the comment count, the Done button at rest, hovered and
/// pressed, the rotation label (blue on platinum), the error tag and calculation-order steps.
#[test]
fn on_page_chip_text_reads() {
    for (name, fg, bg) in [
        ("platinum on label", PLATINUM, ON_PAGE_LABEL),
        ("platinum on hovered label", PLATINUM, TYRIAN_PURPLE),
        ("platinum on pressed label", PLATINUM, Color32::BLACK),
        ("platinum on a looped step", PLATINUM, CRIMSON),
        ("black on dark gold", Color32::BLACK, DARK_GOLD),
        ("a scan's error on white", CRIMSON, Color32::WHITE),
    ] {
        let r = contrast(fg, bg);
        assert!(r >= 4.5, "{name}: {r:.2}:1");
    }
}

/// A comment's title bar is its colour 80% of the way from white; every swatch's title reads.
#[test]
fn comment_titles_read_in_every_swatch() {
    for (name, rgb) in crate::comments::SWATCHES {
        let c = crate::comments::color32(rgb);
        let title = Color32::WHITE.lerp_to_gamma(c, 0.8);
        let r = contrast(ink_on(title), title);
        assert!(r >= 4.5, "{name}: {r:.2}:1");
    }
}

/// Interface colours live in this file, so an upstream merge can't bring its blue back
/// unnoticed. Colours a document or the user chose arrive as variables, not literals. A line with
/// 3 bytes in hexadecimal is a colour whatever builds it. The print preview tints a page's
/// picture grey.
#[test]
fn chrome_literals_stay_in_the_theme() {
    let found = interface_lines(&|path, line| {
        let literal = ["from_rgb(0x", "from_rgba_unmultiplied(0x", "from_rgba_premultiplied(0x"].iter().any(|p| line.contains(p))
            || line.matches(", 0x").count() >= 2;
        literal || (line.contains("from_gray(") && !path.ends_with("print_ui/body.rs"))
    });
    assert!(found.is_empty(), "colour literals outside theme.rs: {found:#?}");
}

/// A blend of 2 palette colours is not a palette colour. Only [`readable`] blends, for a
/// document's own colours.
#[test]
fn interface_colours_are_never_blended() {
    let found = interface_lines(&|_, line| line.contains("lerp_to_gamma"));
    assert!(found.is_empty(), "blended colours outside theme.rs: {found:#?}");
}

/// Red draws lines and icons only: as text it is 3.63:1 on platinum. Error text takes
/// `Tokens::danger`, or crimson on white paper.
#[test]
fn red_text_goes_through_danger() {
    let found = interface_lines(&|_, line| {
        line.contains("RichText") && ["ERROR", "UNDRAWABLE", "ON_PAGE_ALERT", "theme::RED"].iter().any(|w| line.contains(w))
    });
    assert!(found.is_empty(), "red text outside `danger`: {found:#?}");
}

/// `file:line` for each line of interface code, outside theme.rs and tests, that `keep` accepts.
fn interface_lines(keep: &dyn Fn(&std::path::Path, &str) -> bool) -> Vec<String> {
    fn walk(dir: &std::path::Path, keep: &dyn Fn(&std::path::Path, &str) -> bool, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, keep, found);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("theme.rs") && !path.to_string_lossy().contains("tests") {
                let source = std::fs::read_to_string(&path).unwrap();
                let code = source.split("#[cfg(test)]").next().unwrap_or_default();
                for (n, line) in code.lines().enumerate() {
                    if keep(&path, line) {
                        found.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), keep, &mut found);
    found
}

/// Labels write menu paths with `▸`, as in 'Preferences ▸ JavaScript'. Inter lacks it, so text
/// takes it from JetBrains Mono, with or without the optional craft-fonts faces.
#[test]
fn every_text_style_draws_the_menu_path_arrow() {
    let mut fonts = Fonts::new(TextOptions::default(), font_definitions());
    for (family, name) in primary_families() {
        assert!(fonts.has_glyphs(&FontId::new(13.0, family), "▸"), "{name}");
    }
}
