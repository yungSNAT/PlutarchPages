//! What the main screens really paint, in both themes: only palette colours, and text that reads on
//! the fill behind it. The token tests in `theme.rs` can't see a colour a panel mixes for itself.

use std::collections::BTreeSet;

use egui::{Color32, Rect, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_ui_egui::PdfCraftApp;
use pdfcraft_ui_egui::theme::{self, ThemeKind, contrast};

use crate::support::fixtures::pdf_pages;

/// The palette, and the white of paper.
const ALLOWED: [Color32; 13] = [
    Color32::BLACK,
    theme::PLATINUM,
    theme::BRIGHT_GOLD,
    theme::DARK_GOLD,
    theme::NHS_BLUE,
    theme::RED,
    theme::TYRIAN_PURPLE,
    theme::CRIMSON,
    theme::RHODESIAN_GREEN,
    theme::ONYX,
    theme::SLATE,
    theme::SILVER,
    Color32::WHITE,
];

#[derive(Default)]
struct Audit {
    /// Opaque fills so far, in painting order. `None` is a picture, which could be any colour.
    grounds: Vec<(Rect, Option<Color32>)>,
    faults: BTreeSet<String>,
}

impl Audit {
    fn colour(&mut self, what: &str, c: Color32, at: Rect) {
        // Translucent: a shadow, a scrim, a mark over a page or a disabled control.
        if c.is_opaque() && !ALLOWED.contains(&c) {
            self.faults.insert(format!("{what} {c:?} at {at:.0?}"));
        }
    }

    fn fill(&mut self, c: Color32, at: Rect, clip: Rect) {
        self.colour("fill", c, at);
        if c.is_opaque() {
            self.grounds.push((at.intersect(clip), Some(c)));
        }
    }

    fn shape(&mut self, shape: &Shape, clip: Rect) {
        let at = shape.visual_bounding_rect();
        if !clip.intersects(at) {
            return;
        }
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| self.shape(s, clip)),
            Shape::Mesh(_) => self.grounds.push((at.intersect(clip), None)),
            Shape::Rect(r) if r.brush.is_some() => self.grounds.push((at.intersect(clip), None)),
            Shape::Rect(r) => {
                self.fill(r.fill, r.rect, clip);
                if !r.stroke.is_empty() {
                    self.colour("line", r.stroke.color, at);
                }
            }
            Shape::Circle(c) => {
                self.fill(c.fill, at, clip);
                if !c.stroke.is_empty() {
                    self.colour("line", c.stroke.color, at);
                }
            }
            Shape::Path(p) => {
                if p.fill != Color32::TRANSPARENT {
                    self.fill(p.fill, at, clip);
                }
                if !p.stroke.is_empty()
                    && let egui::epaint::ColorMode::Solid(c) = p.stroke.color
                {
                    self.colour("line", c, at);
                }
            }
            Shape::LineSegment { stroke, .. } => self.colour("line", stroke.color, at),
            Shape::Text(text) => {
                // A disabled control's text is half see-through: only its fallback colour says so.
                if !text.fallback_color.is_opaque() {
                    return;
                }
                let ground = self.grounds.iter().rev().find(|(r, _)| r.contains(at.center())).and_then(|(_, c)| *c);
                for section in &text.galley.job.sections {
                    let own = if section.format.color == Color32::PLACEHOLDER { text.fallback_color } else { section.format.color };
                    let ink = text.override_text_color.unwrap_or(own).gamma_multiply(text.opacity_factor);
                    let words = format!("text {:?}", text.galley.text());
                    self.colour(&words, ink, at);
                    let ground = if section.format.background.is_opaque() { Some(section.format.background) } else { ground };
                    if let Some(ground) = ground
                        && ink.is_opaque()
                        && contrast(ink, ground) < 4.5
                    {
                        self.faults.insert(format!("{words}: {ink:?} on {ground:?} is {:.2}:1", contrast(ink, ground)));
                    }
                }
            }
            _ => {}
        }
    }
}

fn check(h: &mut Harness<'static, PdfCraftApp>, screen: &str, faults: &mut Vec<String>) {
    // Long enough for a window to finish fading in.
    h.run_steps(30);
    let mut audit = Audit::default();
    for s in &h.output().shapes {
        audit.shape(&s.shape, s.clip_rect);
    }
    assert!(audit.grounds.len() > 5, "{screen}: nothing was painted");
    faults.extend(audit.faults.into_iter().map(|f| format!("{screen}: {f}")));
}

fn screens(kind: ThemeKind, name: &'static str) -> Vec<String> {
    let mut faults = Vec::new();
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 780.0)).build_eframe(move |_| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.set_option("theme", name).unwrap();
        app
    });
    h.run_steps(4);
    assert_eq!(h.state().theme, kind);
    let set = |h: &mut Harness<'static, PdfCraftApp>, option: &str, value: &str| {
        h.state_mut().set_option(option, value).unwrap_or_else(|e| panic!("{option} {value}: {e}"));
    };
    check(&mut h, &format!("{name} start"), &mut faults);
    h.get_by_label("Open file").hover();
    check(&mut h, &format!("{name} start, Open file hovered"), &mut faults);

    h.state_mut().open_bytes("pages.pdf", None, pdf_pages(4)).unwrap();
    crate::support::settle(&mut h);
    check(&mut h, &format!("{name} document"), &mut faults);
    for panel in ["comments", "bookmarks", "pages", "signatures", "fields"] {
        set(&mut h, "panel", panel);
        check(&mut h, &format!("{name} {panel}"), &mut faults);
    }
    set(&mut h, "find", "page");
    check(&mut h, &format!("{name} find"), &mut faults);
    for dialog in ["protect", "split", "preferences", "accessibility-options"] {
        set(&mut h, "dialog", dialog);
        check(&mut h, &format!("{name} {dialog}"), &mut faults);
        h.key_press(egui::Key::Tab);
        check(&mut h, &format!("{name} {dialog}, focused"), &mut faults);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
    }
    set(&mut h, "organize", "on");
    set(&mut h, "select", "2,3");
    check(&mut h, &format!("{name} organise"), &mut faults);
    set(&mut h, "palette", "page");
    check(&mut h, &format!("{name} command palette"), &mut faults);
    faults
}

#[test]
fn the_light_theme_paints_palette_colours_that_read() {
    let faults = screens(ThemeKind::Light, "light");
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

#[test]
fn the_dark_theme_paints_palette_colours_that_read() {
    let faults = screens(ThemeKind::Dark, "dark");
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}
