//! Vector icons: embedded Lucide SVGs, recoloured to white, rasterized by egui_extras at the exact
//! on-screen pixel size, and tinted per use (PhotoCraft lesson: never use Unicode glyphs as icons).

use std::sync::OnceLock;

use craft_ui::buttons::{ButtonVisuals, IconButton, IconButtonStyle};
use craft_ui::icons::{SvgIconSet, SvgStyle};

use egui::{Color32, Rect, Response, Stroke, Vec2};

use crate::icon_data::ICONS;
use crate::theme::{self, Tokens};

fn white_icons() -> &'static SvgIconSet {
    static MAP: OnceLock<SvgIconSet> = OnceLock::new();
    MAP.get_or_init(|| SvgIconSet::new(ICONS, SvgStyle { current_color: "#ffffff", stroke_width: Some("1.75") }, "bytes://icons/", "square"))
}

pub fn exists(name: &str) -> bool {
    white_icons().contains(name)
}

pub(crate) fn source(name: &str) -> egui::ImageSource<'static> {
    // PdfCraft caches an unknown name under the resolved fallback name.
    white_icons().source(white_icons().canonical_name(name).unwrap_or("square"))
}

pub fn image(name: &str, size: f32, tint: Color32) -> egui::Image<'static> {
    egui::Image::new(source(name)).fit_to_exact_size(Vec2::splat(size)).tint(tint)
}

pub fn paint(ui: &egui::Ui, rect: Rect, name: &str, size: f32, tint: Color32) {
    image(name, size, tint).paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(size)));
}

/// A verdict's icon on a ground of its own, so it reads on any row, strip or page: a pass is
/// platinum on green, a failure red lines on black and a warning black on dark gold with a black
/// outline (avoiding bright gold directly on platinum). Any other icon is drawn plainly in `tint`.
pub fn paint_status(ui: &egui::Ui, rect: Rect, name: &str, size: f32, tint: Color32) {
    let (ground, ink) = status_look(rect, name, size, tint);
    ui.painter().add(ground);
    paint(ui, rect, name, size, ink);
}

/// The ground and the icon's colour for [`paint_status`], on the icon's 24-unit grid.
fn status_look(rect: Rect, name: &str, size: f32, tint: Color32) -> (egui::Shape, Color32) {
    let at = |x: f32, y: f32| rect.center() + egui::vec2(x, y) * size / 24.0;
    let disc = |fill, rim| {
        egui::Shape::from(egui::epaint::CircleShape { center: rect.center(), radius: size * 10.0 / 24.0, fill, stroke: Stroke::new(1.0, rim) })
    };
    match name {
        "circle-check" => (disc(theme::RHODESIAN_GREEN, theme::PLATINUM), theme::PLATINUM),
        "circle-x" => (disc(Color32::BLACK, theme::DARK_GOLD), theme::RED),
        "triangle-alert" => {
            let corners = vec![at(0.0, -8.5), at(9.0, 8.5), at(-9.0, 8.5)];
            (egui::Shape::convex_polygon(corners, theme::DARK_GOLD, Stroke::new(1.0, Color32::BLACK)), Color32::BLACK)
        }
        _ => (egui::Shape::Noop, tint),
    }
}

/// [`paint_status`] as a widget.
pub fn status(ui: &mut egui::Ui, name: &str, size: f32, tint: Color32) -> Response {
    let ground = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(image(name, size, status_look(Rect::ZERO, name, size, tint).1));
    ui.painter().set(ground, status_look(response.rect, name, size, tint).0);
    response
}

/// Square icon button: transparent until hovered; `selected` gets the accent treatment.
/// `tooltip` is both its accessible name and its one tooltip.
pub fn button(ui: &mut egui::Ui, name: &str, box_size: f32, selected: bool, tooltip: &str) -> Response {
    labeled_button(ui, name, box_size, selected, tooltip, tooltip)
}

/// [`button`] whose tooltip says more than its accessible name (`label`). It shows that one
/// tooltip, so callers add no `on_hover_text` of their own (#6548: two tooltips stacked).
pub fn labeled_button(ui: &mut egui::Ui, name: &str, box_size: f32, selected: bool, label: &str, tooltip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    // The shared button paints no fill of its own: the eased press wash below replaces it.
    let clear = |icon| ButtonVisuals { fill: Color32::TRANSPARENT, stroke: Stroke::NONE, icon };
    let style = IconButtonStyle {
        normal: clear(t.icon),
        hovered: clear(t.icon),
        pressed: Some(clear(t.icon)),
        selected: clear(t.accent_text),
        corner_radius: t.radius.into(),
        focus_stroke: Stroke::new(2.0, t.mark),
    };
    let label = if label.is_empty() { name } else { label };
    // The wash eases from the response, so reserve its place under the icon and focus ring.
    let wash = ui.painter().add(egui::Shape::Noop);
    let mut painted = None;
    let resp = IconButton::new(label, Vec2::splat(box_size), &style).selected(selected).show(ui, |_, rect, tint| painted = Some((rect, tint)));
    if let Some((rect, tint)) = painted {
        let press = theme::Press::track(ui, &resp);
        ui.painter().set(wash, egui::Shape::Vec(press.wash_shapes(&t, rect, t.radius, selected, false)));
        // The glyph shrinks a little and drops a pixel while the pointer is down.
        let size = (box_size * 0.5).round() * (1.0 - 0.08 * press.down);
        paint(ui, rect.translate(press.offset()), name, size, tint);
    }
    let resp = theme::hand(resp);
    if tooltip.is_empty() { resp } else { resp.on_hover_text(tooltip) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_catalog_icon_exists() {
        for g in pdfcraft_engine::catalog::TOOL_GROUPS {
            assert!(super::exists(g.icon), "missing icon {}", g.icon);
            for s in g.sections {
                for i in s.items {
                    assert!(super::exists(i.icon), "missing icon {}", i.icon);
                }
            }
        }
    }

    #[test]
    fn a_verdict_has_a_ground_of_its_own() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), Vec2::splat(24.0));
        let look = |name| status_look(rect, name, 24.0, Color32::BLUE);
        let disc =
            |fill, rim| egui::Shape::from(egui::epaint::CircleShape { center: rect.center(), radius: 10.0, fill, stroke: Stroke::new(1.0, rim) });
        assert_eq!(look("circle-check"), (disc(theme::RHODESIAN_GREEN, theme::PLATINUM), theme::PLATINUM));
        assert_eq!(look("circle-x"), (disc(Color32::BLACK, theme::DARK_GOLD), theme::RED));
        assert_eq!(look("clock"), (egui::Shape::Noop, Color32::BLUE));
        let (ground, ink) = look("triangle-alert");
        let corners = vec![egui::pos2(22.0, 23.5), egui::pos2(31.0, 40.5), egui::pos2(13.0, 40.5)];
        assert_eq!((ground, ink), (egui::Shape::convex_polygon(corners, theme::DARK_GOLD, Stroke::new(1.0, Color32::BLACK)), Color32::BLACK));
        // At half the size the ground halves with the icon.
        assert_eq!(
            status_look(rect, "circle-x", 12.0, Color32::BLUE).0,
            egui::Shape::from(egui::epaint::CircleShape {
                center: rect.center(),
                radius: 5.0,
                fill: Color32::BLACK,
                stroke: Stroke::new(1.0, theme::DARK_GOLD),
            })
        );
    }

    #[test]
    fn every_command_icon_exists() {
        for c in pdfcraft_engine::commands::COMMANDS {
            assert!(super::exists(c.icon), "missing icon {} ({})", c.icon, c.id);
        }
    }

    #[test]
    fn shared_catalog_preserves_existing_icons_and_fallback_uri() {
        assert_eq!(ICONS.len(), 191);
        assert!(exists("minimize-2"));
        for (name, original) in ICONS {
            let expected =
                String::from_utf8_lossy(original).replace("currentColor", "#ffffff").replace("stroke-width=\"2\"", "stroke-width=\"1.75\"");
            let egui::ImageSource::Bytes { uri, bytes } = source(name) else { panic!("expected SVG bytes") };
            assert_eq!(uri.as_ref(), format!("bytes://icons/{name}.svg"));
            assert_eq!(bytes.as_ref(), expected.as_bytes(), "{name}");
        }
        let egui::ImageSource::Bytes { uri, bytes } = source("missing-icon") else { panic!("expected SVG bytes") };
        let egui::ImageSource::Bytes { bytes: fallback, .. } = source("square") else { panic!("expected SVG bytes") };
        assert_eq!(uri.as_ref(), "bytes://icons/square.svg");
        assert_eq!(bytes.as_ref(), fallback.as_ref());
        assert!(!exists("missing-icon"));
    }

    #[test]
    fn shared_button_preserves_pointer_responses() {
        // The shared button must respond like the original allocate-and-paint path in both
        // themes. Its painting differs on purpose (the eased press wash, the selected outline
        // and the sinking glyph); the keyboard-focus outline is covered in craft-ui.
        fn frame(
            ctx: &egui::Context,
            events: Vec<egui::Event>,
            selected: bool,
            enabled: bool,
            legacy: bool,
        ) -> (egui::Response, Vec<egui::epaint::ClippedShape>) {
            let mut response = None;
            let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                response = Some(
                    ui.add_enabled_ui(enabled, |ui| {
                        if legacy {
                            let t = Tokens::get(ui.ctx());
                            let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
                            if selected {
                                ui.painter().rect_filled(rect, t.radius, t.accent_soft);
                            } else if response.is_pointer_button_down_on() {
                                ui.painter().rect_filled(rect, t.radius, t.pressed);
                            } else if response.hovered() {
                                ui.painter().rect_filled(rect, t.radius, t.hover);
                            }
                            let tint = if selected { t.accent_text } else { t.icon };
                            paint(ui, rect, "square", (28.0_f32 * 0.5).round(), tint);
                            response
                        } else {
                            button(ui, "square", 28.0, selected, "")
                        }
                    })
                    .inner,
                );
            });
            output.textures_delta.clear();
            (response.unwrap(), output.shapes)
        }
        for theme in [crate::theme::ThemeKind::Dark, crate::theme::ThemeKind::Light] {
            for selected in [false, true] {
                for enabled in [false, true] {
                    let old = egui::Context::default();
                    let new = egui::Context::default();
                    for ctx in [&old, &new] {
                        crate::theme::apply(ctx, theme);
                        egui_extras::install_image_loaders(ctx);
                    }
                    let mut center = egui::Pos2::ZERO;
                    for step in 0..7 {
                        let events = match step {
                            2 => vec![egui::Event::PointerMoved(center)],
                            3 | 4 => vec![egui::Event::PointerButton {
                                pos: center,
                                button: egui::PointerButton::Primary,
                                pressed: step == 3,
                                modifiers: egui::Modifiers::NONE,
                            }],
                            5 => vec![egui::Event::PointerMoved(egui::pos2(300.0, 200.0))],
                            _ => vec![],
                        };
                        let (a, _) = frame(&old, events.clone(), selected, enabled, true);
                        let (b, after) = frame(&new, events, selected, enabled, false);
                        center = a.rect.center();
                        assert_eq!(a.rect, b.rect);
                        assert_eq!(
                            (a.clicked(), a.hovered(), a.is_pointer_button_down_on()),
                            (b.clicked(), b.hovered(), b.is_pointer_button_down_on())
                        );
                        assert!(!after.is_empty(), "{theme:?}, selected={selected}, enabled={enabled}, step={step}");
                    }
                }
            }
        }
    }
}
