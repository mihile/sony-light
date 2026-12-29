//! Authentic Sony | Sound Connect & 1000X industrial monochrome dark theme.
//!
//! Palette discipline:
//! - True neutral obsidian/graphite grays (zero navy/slate cast)
//! - Flat hairline dividers instead of nested cards-inside-cards
//! - Single restrained Sony accent blue (#4B83F2) for active controls
//! - Subtle Sony 1000X champagne-bronze (#C5A46D) solely for hardware emblem & app icon

use egui::{
    Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect,
    Sense, Stroke, StrokeKind, Vec2, Visuals,
};

// Pure neutral Sony matte dark grays (no blue tint)
pub const BG_CANVAS: Color32 = Color32::from_rgb(16, 16, 17); // #101011
pub const SURFACE_CARD: Color32 = Color32::from_rgb(28, 28, 30); // #1C1C1E
pub const SURFACE_CONTROL: Color32 = Color32::from_rgb(40, 40, 43); // #28282B
pub const SURFACE_CONTROL_HOVER: Color32 = Color32::from_rgb(52, 52, 56); // #343438
pub const SURFACE_TRACK: Color32 = Color32::from_rgb(22, 22, 24); // #161618
pub const DIVIDER: Color32 = Color32::from_rgb(44, 44, 47); // #2C2C2F
pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(48, 48, 52); // #303034

// Single restrained Sony accent + subtle 1000X hardware bronze + understated lock amber
pub const SONY_BLUE: Color32 = Color32::from_rgb(74, 132, 242); // #4A84F2
pub const SONY_BRONZE: Color32 = Color32::from_rgb(197, 164, 109); // #C5A46D (1000X gold logo)
pub const SONY_AMBER: Color32 = Color32::from_rgb(214, 134, 58); // #D6863A (muted matte orange for lock)
pub const SONY_AMBER_BG: Color32 = Color32::from_rgb(58, 37, 19); // Subtle dark amber button fill
pub const SONY_AMBER_BG_HOVER: Color32 = Color32::from_rgb(74, 47, 24);
pub const SONY_AMBER_BORDER: Color32 = Color32::from_rgb(166, 102, 44);
pub const SONY_LOW_RED: Color32 = Color32::from_rgb(229, 77, 77); // #E54D4D (low battery / danger only)

// Neutral typography hierarchy
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 242, 244);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(168, 168, 174);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(114, 114, 120);

pub fn setup_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    if let Some(bytes) = load_korean_system_font() {
        fonts
            .font_data
            .insert("korean_sys".to_owned(), FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "korean_sys".to_owned());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("korean_sys".to_owned());
    }

    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = SURFACE_CARD;
    visuals.extreme_bg_color = SURFACE_TRACK;
    visuals.faint_bg_color = SURFACE_CONTROL;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = SONY_BLUE;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);

    visuals.widgets.noninteractive.bg_fill = SURFACE_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, DIVIDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = SURFACE_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = SURFACE_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_HAIRLINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = SURFACE_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = SURFACE_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(80, 80, 86));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = SONY_BLUE;
    visuals.widgets.active.weak_bg_fill = SONY_BLUE;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.animation_time = 0.18;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.scroll.bar_width = 5.0;
        #[cfg(target_os = "android")]
        {
            // Prevent text labels from hijacking touch drags inside ScrollArea.
            style.interaction.selectable_labels = false;
            style.spacing.scroll.floating = true;
        }
    });
}

fn load_korean_system_font() -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    let candidates = [
        r"C:\Windows\Fonts\malgun.ttf",
        r"C:\Windows\Fonts\malgunsl.ttf",
        r"C:\Windows\Fonts\gulim.ttc",
        r"C:\Windows\Fonts\NanumGothic.ttf",
    ];

    #[cfg(target_os = "android")]
    let candidates = [
        "/system/fonts/NotoSansKR-Regular.otf",
        "/system/fonts/NotoSansCJK-Regular.ttc",
        "/system/fonts/SamsungKorean-Regular.ttf",
        "/system/fonts/SecKorean-Regular.ttf",
        "/system/fonts/DroidSansFallback.ttf",
    ];

    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    let candidates = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
    ];

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }
    }
    None
}

/// Clean flat Sony Sound Connect matte card (no glowing colored borders).
const LOCKED_SHAKE_SECS: f64 = 0.34;
const LOCKED_HINT_SECS: f64 = 2.4;

#[derive(Clone)]
struct LockedCardScope {
    salt: &'static str,
    msg: &'static str,
    next_idx: usize,
}

/// Pure animation curve for a locked card tap:
/// returns `(horizontal_offset_px, hint_alpha, border_glow_t, keep_repainting)`.
pub fn locked_card_feedback(now: f64, started_at: Option<f64>) -> (f32, f32, f32, bool) {
    let Some(t0) = started_at else {
        return (0.0, 0.0, 0.0, false);
    };
    let elapsed = now - t0;
    if !(0.0..LOCKED_HINT_SECS).contains(&elapsed) {
        return (0.0, 0.0, 0.0, false);
    }
    let dx = if elapsed < LOCKED_SHAKE_SECS {
        let p = (elapsed / LOCKED_SHAKE_SECS) as f32;
        let decay = (1.0 - p).powi(2);
        (p * std::f32::consts::TAU * 3.5).sin() * 6.0 * decay
    } else {
        0.0
    };
    let hint_alpha = if elapsed < 0.12 {
        (elapsed / 0.12) as f32
    } else if elapsed > LOCKED_HINT_SECS - 0.55 {
        ((LOCKED_HINT_SECS - elapsed) / 0.55).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let border_t = if elapsed < 0.10 {
        (elapsed / 0.10) as f32
    } else {
        ((LOCKED_HINT_SECS - elapsed) / (LOCKED_HINT_SECS - 0.10)).clamp(0.0, 1.0) as f32
    };
    (dx, hint_alpha, border_t, true)
}

/// Scopes per-card lock interaction inside `body`. Only the tapped card shakes,
/// pulses a subtle bronze border, and reveals an inline fading hint.
pub fn locked_cards_scope(
    ui: &mut egui::Ui,
    salt: &'static str,
    locked: bool,
    msg: &'static str,
    body: impl FnOnce(&mut egui::Ui),
) {
    if !locked {
        body(ui);
        return;
    }
    let scope_id = egui::Id::new("sony_locked_card_scope");
    let prev: Option<LockedCardScope> = ui.ctx().data(|d| d.get_temp(scope_id));
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            scope_id,
            LockedCardScope {
                salt,
                msg,
                next_idx: 0,
            },
        );
    });
    body(ui);
    ui.ctx().data_mut(|d| match prev {
        Some(p) => d.insert_temp(scope_id, p),
        None => d.remove::<LockedCardScope>(scope_id),
    });
}

pub fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let scope_id = egui::Id::new("sony_locked_card_scope");
    let lock_info = ui.ctx().data_mut(|d| {
        let mut scope = d.get_temp::<LockedCardScope>(scope_id)?;
        let idx = scope.next_idx;
        scope.next_idx += 1;
        let salt = scope.salt;
        let msg = scope.msg;
        d.insert_temp(scope_id, scope);
        Some((salt, idx, msg))
    });

    let inner_w = (ui.available_width() - 32.0).max(120.0);
    let Some((salt, idx, msg)) = lock_info else {
        return egui::Frame::NONE
            .fill(SURFACE_CARD)
            .stroke(Stroke::new(1.0, DIVIDER))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                add_contents(ui)
            })
            .inner;
    };

    let now = ui.input(|i| i.time);
    let shake_id = ui.make_persistent_id(("locked_card_shake", salt, idx));
    let tap_id = ui.make_persistent_id(("locked_card_tap", salt, idx));
    let started_at: Option<f64> = ui.ctx().data(|d| d.get_temp(shake_id));
    let (dx, hint_alpha, border_t, animating) = locked_card_feedback(now, started_at);
    if animating {
        ui.ctx().request_repaint();
    }

    let stroke_color = lerp_color(DIVIDER, SONY_BRONZE, border_t * 0.78);
    let base_rect = ui.available_rect_before_wrap();
    let shifted_rect = base_rect.translate(Vec2::new(dx, 0.0));
    let frame_resp = ui.scope_builder(egui::UiBuilder::new().max_rect(shifted_rect), |ui| {
        egui::Frame::NONE
            .fill(SURFACE_CARD)
            .stroke(Stroke::new(1.0, stroke_color))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.add_enabled_ui(false, |ui| {
                    ui.multiply_opacity(0.62);
                    add_contents(ui)
                })
                .inner
            })
            .inner
    });

    let unshifted_rect = frame_resp.response.rect.translate(Vec2::new(-dx, 0.0));
    let card_rect = ui.allocate_rect(unshifted_rect, Sense::hover()).rect;
    let hit_rect = ui.clip_rect().intersect(card_rect);

    if hint_alpha > 0.01 {
        let overlay = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new(("locked_card_overlay", salt, idx)),
            ))
            .with_clip_rect(ui.clip_rect());
        let visual_rect = card_rect.translate(Vec2::new(dx, 0.0));
        let scrim_a = (118.0 * hint_alpha) as u8;
        overlay.rect_filled(
            visual_rect,
            CornerRadius::same(12),
            Color32::from_rgba_unmultiplied(12, 12, 14, scrim_a),
        );
        let font = egui::FontId::proportional(12.0);
        let text_col = SONY_BRONZE.linear_multiply(hint_alpha);
        let galley = overlay.layout_no_wrap(msg.to_string(), font, text_col);
        let pad = Vec2::new(14.0, 7.0);
        let pill_size = (galley.size() + pad * 2.0)
            .min(Vec2::new((visual_rect.width() - 24.0).max(80.0), visual_rect.height()));
        let pill_rect = egui::Rect::from_center_size(visual_rect.center(), pill_size);
        let bg_a = (242.0 * hint_alpha) as u8;
        overlay.rect_filled(
            pill_rect,
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(20, 20, 24, bg_a),
        );
        overlay.rect_stroke(
            pill_rect,
            CornerRadius::same(10),
            Stroke::new(1.0, SONY_BRONZE.linear_multiply(hint_alpha * 0.72)),
            egui::StrokeKind::Inside,
        );
        let text_pos = pill_rect.center() - galley.size() * 0.5;
        overlay.galley(text_pos, galley, text_col);
    }

    let mut pressed_here: bool = ui.ctx().data(|d| d.get_temp(tap_id)).unwrap_or(false);
    let (pressed, released, moved, pos) = ui.input(|i| {
        let p = &i.pointer;
        let drag_dist = p
            .press_origin()
            .zip(p.interact_pos())
            .map(|(a, b)| a.distance(b))
            .unwrap_or(0.0);
        (
            p.primary_pressed(),
            p.primary_released(),
            drag_dist > 12.0,
            p.interact_pos(),
        )
    });
    if pressed {
        pressed_here = pos.is_some_and(|p| hit_rect.contains(p));
        ui.ctx().data_mut(|d| d.insert_temp(tap_id, pressed_here));
    }
    if released {
        if pressed_here && !moved && pos.is_some_and(|p| hit_rect.contains(p)) {
            ui.ctx().data_mut(|d| d.insert_temp(shake_id, now));
            ui.ctx().request_repaint();
        }
        ui.ctx().data_mut(|d| d.insert_temp(tap_id, false));
    }
    frame_resp.inner
}

/// Crisp 1px horizontal divider inside cards (Sony's signature clean row separation).
pub fn hairline(ui: &mut egui::Ui) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().line_segment(
            [rect.left_center(), rect.right_center()],
            Stroke::new(1.0, DIVIDER),
        );
    }
}

/// Width of each codec hit target in the device header.
pub(crate) const CODEC_SLOT: f32 = 48.0;

pub fn spec_tag(ui: &mut egui::Ui, text: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(36, 36, 39))
        .stroke(Stroke::new(1.0, Color32::from_rgb(66, 66, 72)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .color(TEXT_SECONDARY)
                    .size(10.5)
                    .strong(),
            );
        });
}

/// Minimal Sony 1000X hardware emblem (earbuds for WF- models, over-ear for WH- models).
pub fn draw_device_emblem(ui: &mut egui::Ui, is_tws: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(42.0, 42.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect, 11.0, Color32::from_rgb(32, 32, 35));
    p.rect_stroke(
        rect,
        11.0,
        Stroke::new(1.0, BORDER_HAIRLINE),
        StrokeKind::Inside,
    );

    let c = rect.center();
    if is_tws {
        // Two sleek matte earbuds with Sony 1000X signature bronze mic mesh dot
        let left_bud = Rect::from_center_size(Pos2::new(c.x - 8.0, c.y), Vec2::new(10.5, 16.0));
        let right_bud = Rect::from_center_size(Pos2::new(c.x + 8.0, c.y), Vec2::new(10.5, 16.0));
        p.rect_filled(left_bud, 5.2, Color32::from_rgb(62, 62, 68));
        p.rect_filled(right_bud, 5.2, Color32::from_rgb(62, 62, 68));
        p.rect_stroke(
            left_bud,
            5.2,
            Stroke::new(1.0, Color32::from_rgb(104, 104, 112)),
            StrokeKind::Inside,
        );
        p.rect_stroke(
            right_bud,
            5.2,
            Stroke::new(1.0, Color32::from_rgb(104, 104, 112)),
            StrokeKind::Inside,
        );
        // 1000X champagne bronze accent ring/dot
        p.circle_filled(Pos2::new(c.x - 8.0, c.y + 3.0), 2.1, SONY_BRONZE);
        p.circle_filled(Pos2::new(c.x + 8.0, c.y + 3.0), 2.1, SONY_BRONZE);
    } else {
        // Minimal WH-1000X over-ear silhouette
        let arch_r = 12.0;
        let steps = 16;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let angle = std::f32::consts::PI * (1.0 + i as f32 / steps as f32);
            pts.push(Pos2::new(
                c.x + arch_r * angle.cos(),
                c.y + 2.0 + arch_r * angle.sin(),
            ));
        }
        p.add(egui::Shape::line(
            pts,
            Stroke::new(2.4, Color32::from_rgb(185, 185, 192)),
        ));
        let lcup = Rect::from_center_size(Pos2::new(c.x - 11.0, c.y + 5.0), Vec2::new(6.0, 12.0));
        let rcup = Rect::from_center_size(Pos2::new(c.x + 11.0, c.y + 5.0), Vec2::new(6.0, 12.0));
        p.rect_filled(lcup, 3.0, Color32::from_rgb(190, 190, 198));
        p.rect_filled(rcup, 3.0, Color32::from_rgb(190, 190, 198));
        p.circle_filled(Pos2::new(c.x - 11.0, c.y + 3.0), 1.5, SONY_BRONZE);
        p.circle_filled(Pos2::new(c.x + 11.0, c.y + 3.0), 1.5, SONY_BRONZE);
    }
}

/// Keep hit boxes stationary while the painted surface responds to touch.
fn button_motion(response: &egui::Response) -> (Rect, f32) {
    let ctx = &response.ctx;
    let hover = ctx.animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.10);
    let down = response.is_pointer_button_down_on();
    let press = ctx.animate_bool_with_time(
        response.id.with("press"),
        down,
        if down { 0.065 } else { 0.13 },
    );
    (
        response
            .rect
            .shrink2(egui::vec2(1.6, 1.0) * smoothstep(press)),
        smoothstep(hover),
    )
}

pub fn reveal(ui: &mut egui::Ui, name: &str, visible: bool, body: impl FnOnce(&mut egui::Ui)) {
    let id = ui.make_persistent_id(name);
    let mut panel =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, visible);
    panel.set_open(visible);
    panel.show_body_unindented(ui, |ui| {
        if !visible {
            ui.disable();
        }
        body(ui);
    });
}

/// Pixel-perfect centered button in Sony flat neutral style.
pub fn centered_button(
    ui: &mut egui::Ui,
    label: &str,
    size: Vec2,
    selected: bool,
    active_fill: Color32,
    inactive_fill: Color32,
    radius: f32,
    font_size: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let (rect, hover) = if enabled {
            button_motion(&response)
        } else {
            (rect, 0.0)
        };
        let on = smoothstep(ui.ctx().animate_bool_with_time(
            response.id.with("selected"),
            selected,
            0.155,
        ));
        let (fill, edge, border, text_col) = if enabled {
            let idle = lerp_color(inactive_fill, SURFACE_CONTROL_HOVER, hover);
            let active = lerp_color(active_fill, Color32::WHITE, 0.085 * hover);
            let fill = lerp_color(idle, active, on);
            let edge = if inactive_fill == Color32::TRANSPARENT {
                hover
            } else {
                1.0
            };
            let border = lerp_color(BORDER_HAIRLINE, Color32::from_rgb(76, 76, 82), hover);
            let text_col = lerp_color(
                lerp_color(TEXT_SECONDARY, TEXT_PRIMARY, hover),
                Color32::WHITE,
                on,
            );
            (fill, edge, border, text_col)
        } else {
            let muted_active = Color32::from_rgb(66, 66, 72);
            let fill = lerp_color(inactive_fill, muted_active, on);
            let edge = if inactive_fill == Color32::TRANSPARENT {
                0.0
            } else {
                1.0
            };
            (fill, edge, BORDER_HAIRLINE, TEXT_MUTED)
        };
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, border.gamma_multiply(edge * (1.0 - on))),
            StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(font_size),
            text_col,
        );
    }
    response
}

/// Sony Sound Connect style clean underline tab button.
pub fn underline_tab(ui: &mut egui::Ui, label: &str, width: f32, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let (rect, hover) = button_motion(&response);
        let on = smoothstep(ui.ctx().animate_bool_with_time(
            response.id.with("tab"),
            selected,
            0.14,
        ));
        let text_col = lerp_color(
            lerp_color(TEXT_MUTED, TEXT_PRIMARY, hover),
            Color32::WHITE,
            on,
        );
        ui.painter().text(
            Pos2::new(rect.center().x, rect.center().y - 1.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.5),
            text_col,
        );
    }
    response
}

/// Sony-style smooth toggle switch (neutral dark gray off -> Sony Blue on).
pub fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let desired_size = Vec2::new(44.0, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, "")
    });
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let how_on = smoothstep(ui.ctx().animate_bool_with_time(
            response.id.with("toggle"),
            *on,
            0.16,
        ));
        let down = if enabled {
            ui.ctx().animate_bool_with_time(
                response.id.with("down"),
                response.is_pointer_button_down_on(),
                0.09,
            )
        } else {
            0.0
        };
        let radius = 0.5 * rect.height();
        let on_color = if enabled {
            SONY_BLUE
        } else {
            Color32::from_rgb(82, 82, 88)
        };
        let bg = Color32::from_rgb(
            egui::lerp(62.0..=on_color.r() as f32, how_on) as u8,
            egui::lerp(62.0..=on_color.g() as f32, how_on) as u8,
            egui::lerp(67.0..=on_color.b() as f32, how_on) as u8,
        );
        ui.painter().rect_filled(rect, radius, bg);
        let circle_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let center = Pos2::new(circle_x, rect.center().y);
        let knob = if enabled {
            Color32::from_rgb(245, 245, 247)
        } else {
            Color32::from_rgb(160, 160, 166)
        };
        ui.painter()
            .circle_filled(center, (0.78 + 0.085 * down) * radius, knob);
    }
    response
}

/// Sony Sound Connect precision linear slider (thin rail + Sony Blue fill + crisp white knob).
pub fn sony_slider(
    ui: &mut egui::Ui,
    value: &mut u8,
    min: u8,
    max: u8,
    width: f32,
) -> egui::Response {
    let desired = Vec2::new(width.max(80.0), 28.0);
    let (rect, mut response) = ui.allocate_exact_size(desired, Sense::click_and_drag());

    let handle_r = 8.5;
    let rail_left = rect.left() + handle_r;
    let rail_right = rect.right() - handle_r;
    let rail_w = (rail_right - rail_left).max(1.0);

    // Preview every drag frame, but avoid filling the Bluetooth queue while
    // waiting for an echo. Always commit the final position on release.
    let drag_id = response.id.with("drag");
    if response.clicked() || response.dragged() || response.drag_stopped() {
        let now = ui.input(|i| i.time);
        let last = ui.data(|d| d.get_temp::<(u8, f64, u8)>(drag_id));
        let (sent, at, preview) = last.unwrap_or((*value, f64::NEG_INFINITY, *value));
        let next = response.interact_pointer_pos().map_or(preview, |pos| {
            let t = ((pos.x - rail_left) / rail_w).clamp(0.0, 1.0);
            (min as f32 + t * (max - min) as f32).round() as u8
        });
        *value = next;
        let commit = next != sent && (!response.dragged() || now - at >= 0.075);
        if commit {
            response.mark_changed();
        }
        if response.dragged() {
            let state = if commit {
                (next, now, next)
            } else {
                (sent, at, next)
            };
            ui.data_mut(|d| d.insert_temp(drag_id, state));
        }
    }
    if !response.dragged() {
        ui.data_mut(|d| d.remove::<(u8, f64, u8)>(drag_id));
    }

    response.widget_info(|| {
        egui::WidgetInfo::slider(
            ui.is_enabled(),
            *value as f64,
            sony_mdr_core::tr("주변 사운드 강도", "Ambient Sound Level"),
        )
    });

    if ui.is_rect_visible(rect) {
        let t = if max > min {
            ((*value).clamp(min, max) - min) as f32 / (max - min) as f32
        } else {
            0.0
        };
        // Direct finger tracking. Animate only taps, presets and remote updates.
        let tracking = response.dragged() || response.drag_stopped();
        let position = ui.ctx().animate_value_with_time(
            response.id.with("position"),
            t,
            if tracking { 0.0 } else { 0.105 },
        );
        let t = if tracking { t } else { position };
        let glow = smoothstep(ui.ctx().animate_bool_with_time(
            response.id.with("glow"),
            response.hovered() || tracking,
            0.12,
        ));
        let cy = rect.center().y;
        let rail_h = 4.0;
        let rail_rect = Rect::from_min_max(
            Pos2::new(rail_left, cy - rail_h * 0.5),
            Pos2::new(rail_right, cy + rail_h * 0.5),
        );
        ui.painter()
            .rect_filled(rail_rect, rail_h * 0.5, Color32::from_rgb(56, 56, 62));

        let handle_x = rail_left + rail_w * t;
        let fill_rect = Rect::from_min_max(
            Pos2::new(rail_left, cy - rail_h * 0.5),
            Pos2::new(handle_x, cy + rail_h * 0.5),
        );
        let enabled = ui.is_enabled();
        let accent = if enabled {
            SONY_BLUE
        } else {
            Color32::from_rgb(92, 92, 98)
        };
        ui.painter().rect_filled(fill_rect, rail_h * 0.5, accent);

        let handle_center = Pos2::new(handle_x, cy);
        if enabled && glow > 0.0 {
            ui.painter().circle_filled(
                handle_center,
                handle_r + 5.0 * glow,
                SONY_BLUE.gamma_multiply(0.2 * glow),
            );
        }
        let knob = if enabled {
            Color32::WHITE
        } else {
            Color32::from_rgb(162, 162, 168)
        };
        ui.painter()
            .circle_filled(handle_center, handle_r + if enabled { glow } else { 0.0 }, knob);
    }

    response
}

/// Clean compact action button (uniform 28px height, neutral or Sony Blue primary).
pub fn action_button(ui: &mut egui::Ui, label: &str, primary: bool) -> bool {
    let w = (label.chars().count() as f32 * 10.5 + 24.0).max(56.0);
    let fill = if primary { SONY_BLUE } else { SURFACE_CONTROL };
    centered_button(
        ui,
        label,
        Vec2::new(w, 28.0),
        primary,
        fill,
        fill,
        7.0,
        12.0,
    )
    .clicked()
}

/// Crisp Sony-style rounded-square checkbox with vector checkmark.
pub fn sony_checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let box_size = Vec2::splat(18.0);
        let (rect, mut resp) = ui.allocate_exact_size(box_size, Sense::click());
        let label_resp = ui.add(
            egui::Label::new(egui::RichText::new(label).size(12.5).color(TEXT_SECONDARY))
                .sense(Sense::click()),
        );
        if resp.clicked() || label_resp.clicked() {
            *checked = !*checked;
            resp.mark_changed();
        }
        if ui.is_rect_visible(rect) {
            let on = smoothstep(ui.ctx().animate_bool_with_time(
                resp.id.with("chk"),
                *checked,
                0.12,
            ));
            let fill = lerp_color(SURFACE_TRACK, SONY_BLUE, on);
            let stroke = lerp_color(Color32::from_rgb(92, 92, 98), SONY_BLUE, on);
            ui.painter().rect_filled(rect, 4.5, fill);
            ui.painter()
                .rect_stroke(rect, 4.5, Stroke::new(1.3, stroke), StrokeKind::Inside);
            if on > 0.1 {
                let c = rect.center();
                let check_col = Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    (on * 255.0).round() as u8,
                );
                let pts = vec![
                    Pos2::new(c.x - 4.2, c.y + 0.2),
                    Pos2::new(c.x - 1.2, c.y + 3.2),
                    Pos2::new(c.x + 4.4, c.y - 3.0),
                ];
                ui.painter()
                    .add(egui::Shape::line(pts, Stroke::new(1.8, check_col)));
            }
        }
        resp
    })
    .inner
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    // egui stores premultiplied channels, including for transparent segments.
    Color32::from_rgba_premultiplied(
        egui::lerp(a.r() as f32..=b.r() as f32, t).round() as u8,
        egui::lerp(a.g() as f32..=b.g() as f32, t).round() as u8,
        egui::lerp(a.b() as f32..=b.b() as f32, t).round() as u8,
        egui::lerp(a.a() as f32..=b.a() as f32, t).round() as u8,
    )
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 0.42;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// Draw an iPhone-inspired 2-phase 3D animated vector padlock (`lock_t = 0.0` unlocked -> `1.0` locked).
///
/// Motion choreography:
/// - Unlocking (`1 -> 0`): shackle pops straight up out of the left slot, then rotates in 3D
///   around the right hinge post (~168 deg with subtle spring settle) as the body lightens to outline.
/// - Locking (`0 -> 1`): exact mechanical reverse — swung shackle rotates back into alignment,
///   then snaps straight down into the body with a subtle tactile click recoil.
pub fn paint_padlock_progress(
    painter: &egui::Painter,
    center: Pos2,
    lock_t: f32,
    color: Color32,
    hole_bg: Color32,
) {
    let lock_t = lock_t.clamp(0.0, 1.0);
    let u = 1.0 - lock_t; // unlock progress: 0.0 = locked, 1.0 = unlocked
    let color_s = smoothstep(lock_t);

    // Phase 1 (u: 0.00..=0.28): shackle rises slightly so free leg cleanly clears the body
    let lift_s = smoothstep(u / 0.28);
    // Phase 2 (u: 0.28..=1.00): shackle swings around right hinge post in 3D with calm settle
    let swing_raw = ((u - 0.28) / 0.72).clamp(0.0, 1.0);
    let swing_s = ease_out_back(swing_raw);
    let theta = swing_s * (std::f32::consts::PI * 165.0 / 180.0);
    let cos_t = theta.cos();
    let sin_t = theta.sin();

    // Very subtle body settle right as the latch seats/releases
    let recoil = ((u / 0.28).clamp(0.0, 1.0) * std::f32::consts::PI).sin() * 0.15;

    let body_w = 9.4;
    let body_h = 6.8;
    let body = Rect::from_center_size(
        Pos2::new(center.x, center.y + 2.7 + recoil),
        Vec2::new(body_w, body_h),
    );

    let r = 2.7;
    let pivot_x = center.x + r;
    let lift_px = 0.9 * lift_s;
    let arch_cy = body.top() - 1.9 - lift_px;

    // Shackle U-arch anchored at right hinge post (x_local = 0 at hinge, -2r at free left leg)
    let steps = 16;
    let mut pts = Vec::with_capacity(steps + 3);
    pts.push(Pos2::new(pivot_x, body.top() + 0.6));
    for i in 0..=steps {
        let phi = std::f32::consts::PI * (i as f32 / steps as f32);
        let x_local = r * (phi.cos() - 1.0);
        let y_local = -r * phi.sin();
        let px = pivot_x + x_local * cos_t;
        let py = arch_cy + y_local - x_local * sin_t * 0.07;
        pts.push(Pos2::new(px, py));
    }
    let free_x_local = -2.0 * r;
    let free_leg_len = 1.85;
    pts.push(Pos2::new(
        pivot_x + free_x_local * cos_t,
        arch_cy + free_leg_len - free_x_local * sin_t * 0.07,
    ));
    painter.add(egui::Shape::line(pts, Stroke::new(1.45, color)));

    // Body morphs smoothly between crisp hollow outline (unlocked) and solid filled (locked)
    if color_s > 0.01 {
        let fill_alpha = (color_s * 255.0).round() as u8;
        let fill_col = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), fill_alpha);
        painter.rect_filled(body, 1.9, fill_col);
    }
    if color_s < 0.99 {
        painter.rect_stroke(body, 1.9, Stroke::new(1.35, color), StrokeKind::Inside);
    }

    // Center keyhole dot transitions cleanly from accent -> button fill cutout
    let hole_col = lerp_color(color, hole_bg, color_s);
    let hole_r = egui::lerp(0.95..=1.15, color_s);
    painter.circle_filled(body.center(), hole_r, hole_col);
}

/// Draw a static vector padlock icon (closed when `locked`, swung open when unlocked).
pub fn paint_padlock(
    painter: &egui::Painter,
    center: Pos2,
    locked: bool,
    color: Color32,
    hole_bg: Color32,
) {
    paint_padlock_progress(
        painter,
        center,
        if locked { 1.0 } else { 0.0 },
        color,
        hole_bg,
    );
}

/// A connected dot opens into three level bars on the confirmed audio source.
/// The bars settle after the handoff so an idle device list needs no animation loop.
pub fn playback_marker(ui: &mut egui::Ui, playing: bool, connected: bool, locked: bool) -> Color32 {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 36.0), Sense::hover());
    let id = ui.make_persistent_id("source");
    let progress = ui.ctx().animate_bool_with_time(id, playing, 0.28);
    let on = smoothstep(progress);
    let lock = smoothstep(
        ui.ctx()
            .animate_bool_with_time(id.with("lock"), locked, 0.19),
    );
    let idle = if connected {
        TEXT_SECONDARY
    } else {
        TEXT_MUTED
    };
    let color = lerp_color(lerp_color(idle, SONY_BLUE, on), SONY_AMBER, lock);
    let center = rect.center();
    let painter = ui.painter();
    if on < 1.0 {
        painter.circle_filled(center, 3.6 * (1.0 - on), color);
    }
    if on > 0.0 {
        for (i, height) in [9.0, 16.0, 12.0].into_iter().enumerate() {
            let t = ((progress - 0.07 * i as f32) / 0.86).clamp(0.0, 1.0);
            let h = height * ease_out_back(t);
            let x = center.x + (i as f32 - 1.0) * 4.3 * on;
            let bar = Rect::from_center_size(Pos2::new(x, center.y), egui::vec2(2.6, h));
            painter.rect_filled(bar, 1.3, color.gamma_multiply(on));
        }
    }
    color
}

/// One fixed slot for switching, waiting for the headset, and locking the active source.
pub fn playback_button(ui: &mut egui::Ui, show_lock: bool, locked: bool, pending: bool) -> bool {
    let size = Vec2::new(76.0, 28.0);
    let (rect, response) = ui.allocate_exact_size(
        size,
        if pending {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let label = if pending {
        sony_mdr_core::tr("전환 중", "Switching")
    } else if !show_lock {
        sony_mdr_core::tr("재생 전환", "Switch")
    } else if locked {
        sony_mdr_core::tr("잠금 해제", "Unlock")
    } else {
        sony_mdr_core::tr("잠금", "Lock")
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled() && !pending, label)
    });
    let id = ui.make_persistent_id("playback_button");
    let role = smoothstep(ui.ctx().animate_bool_with_time(id, show_lock, 0.22));
    let raw_t = ui
        .ctx()
        .animate_bool_with_time(id.with("shackle"), locked, 0.285);
    if ui.is_rect_visible(rect) {
        let (rect, hover) = button_motion(&response);
        let lock = smoothstep(raw_t);
        let neutral = lerp_color(SURFACE_CONTROL, SURFACE_CONTROL_HOVER, hover);
        let amber = lerp_color(SONY_AMBER_BG, SONY_AMBER_BG_HOVER, hover);
        let lock_fill = lerp_color(neutral, amber, lock);
        let blue = lerp_color(SONY_BLUE, Color32::WHITE, 0.08 * hover);
        let fill = lerp_color(blue, lock_fill, role);
        let border = lerp_color(BORDER_HAIRLINE, SONY_AMBER_BORDER, lock);
        let fg = lerp_color(
            Color32::from_rgb(198, 142, 86),
            Color32::from_rgb(236, 166, 94),
            lock.max(hover),
        );

        let p = ui.painter();
        p.rect_filled(rect, 7.0, fill);
        p.rect_stroke(
            rect,
            7.0,
            Stroke::new(1.0, border.gamma_multiply(role)),
            StrokeKind::Inside,
        );

        // Roll both labels through the same clipped slot. Keep the progress label
        // on its way out instead of flashing "switch" again after confirmation.
        let waiting_id = id.with("waiting");
        let outgoing_wait = ui.data_mut(|data| {
            if !show_lock || role == 1.0 {
                data.insert_temp(waiting_id, pending);
            }
            data.get_temp::<bool>(waiting_id).unwrap_or(false)
        });
        let mut content = ui.painter_at(rect.shrink(2.0));
        if role < 1.0 {
            let center = rect.center() - egui::vec2(0.0, 22.0 * role);
            let white = Color32::WHITE.gamma_multiply(1.0 - role * role);
            let (text, shift) = if outgoing_wait {
                let spinner =
                    Rect::from_center_size(center - egui::vec2(22.0, 0.0), Vec2::splat(12.0));
                if role < 0.25 {
                    egui::Spinner::new().color(white).paint_at(ui, spinner);
                }
                (sony_mdr_core::tr("전환 중", "Wait…"), 8.0)
            } else {
                (sony_mdr_core::tr("재생 전환", "Switch"), 0.0)
            };
            content.text(
                center + egui::vec2(shift, 0.0),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(12.0),
                white,
            );
        }
        if role > 0.0 {
            let center = rect.center() + egui::vec2(0.0, 22.0 * (1.0 - role));
            let swing = ((0.72 - raw_t) / 0.72).clamp(0.0, 1.0);
            content.set_opacity(ui.opacity() * (1.0 - (1.0 - role).powi(2)));
            content.text(
                center - egui::vec2(11.0, 0.0),
                Align2::CENTER_CENTER,
                sony_mdr_core::tr("잠금", "Lock"),
                FontId::proportional(12.0),
                fg,
            );
            paint_padlock_progress(
                &content,
                center + egui::vec2(13.8 - 1.8 * swing, 0.0),
                raw_t,
                fg,
                fill,
            );
        }
    }
    // A double tap on "재생 전환" must not lock the new device during the morph.
    response.clicked() && !pending && (if show_lock { role == 1.0 } else { role == 0.0 })
}

/// Authentic Sony monochrome mini battery icon + percentage bar (white normal, red only when <=20%).
pub fn battery_bar(ui: &mut egui::Ui, level: u8, charging: bool) {
    let desired = Vec2::new(ui.available_width().max(48.0), 4.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter()
        .rect_filled(rect, 2.0, Color32::from_rgb(48, 48, 53));
    let frac = ui.ctx().animate_value_with_time(
        response.id.with("battery"),
        (level as f32 / 100.0).clamp(0.0, 1.0),
        0.24,
    );
    let fill = if charging {
        SONY_BLUE
    } else if level <= 20 {
        SONY_LOW_RED
    } else {
        Color32::from_rgb(220, 220, 225)
    };
    if frac > 0.0 {
        let filled = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.left() + rect.width() * frac, rect.max.y),
        );
        ui.painter().rect_filled(filled, 2.0, fill);
    }
}
