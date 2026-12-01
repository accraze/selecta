//! Turntable-style editor: a platter that turns at the deck's speed on the left, Mode, Time and
//! Spin-Up on the right, and a Pull Up button. Holding the record itself also pulls up.

use crate::{Mode, SelectaParams, Shared};
use nih_plug::prelude::*;
use nih_plug_egui::egui::{
    self, emath::Rot2, emath::TSTransform, epaint::TextShape, Align2, Color32, FontId, Painter,
    Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use nih_plug_egui::{create_egui_editor, resizable_window::ResizableWindow};
use std::f32::consts::{PI, TAU};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub const WIDTH: u32 = 520;
pub const HEIGHT: u32 = 300;
const DESIGN: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(WIDTH as f32, HEIGHT as f32));

const KNOB_RADIUS: f32 = 24.0;
/// Knobs turn +-135 degrees from straight up
const SWEEP: f32 = 0.75 * PI;
/// 33 1/3 rpm in radians per second, the platter at speed 1
const RPM33: f32 = 100.0 / 3.0 / 60.0 * TAU;

const PLATTER: Pos2 = Pos2::new(150.0, 150.0);
const PLATTER_RADIUS: f32 = 124.0;
const RECORD_RADIUS: f32 = 116.0;
const LABEL_RADIUS: f32 = 42.0;
/// Center line of the control column
const COLUMN: f32 = 415.0;

const WHITE: Color32 = Color32::from_rgb(236, 234, 228);
const GOLD: Color32 = Color32::from_rgb(214, 172, 84);
const RED: Color32 = Color32::from_rgb(178, 34, 38);
const PLINTH: Color32 = Color32::from_rgb(30, 30, 33);

pub fn create(params: Arc<SelectaParams>, shared: Arc<Shared>) -> Option<Box<dyn Editor>> {
    create_egui_editor(
        params.editor_state.clone(),
        (),
        |_, _| {},
        move |ctx, setter, _| {
            // The platter turns without any param change
            ctx.request_repaint();
            ResizableWindow::new("resize")
                .min_size(DESIGN.size() / 2.0)
                .show(ctx, &params.editor_state, |ui| {
                    let window = ui.max_rect();
                    ui.painter()
                        .rect_filled(window, 0.0, Color32::from_gray(48));

                    // Draw at the design size on its own layer, then scale that layer (input
                    // included) to fit the window, leaving the resize handle in the margin.
                    let scale =
                        (window.width() / DESIGN.width()).min(window.height() / DESIGN.height());
                    let offset = window.center().to_vec2() - DESIGN.center().to_vec2() * scale;
                    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new("deck"));
                    ctx.set_transform_layer(layer, TSTransform::new(offset, scale));
                    ui.scope_builder(UiBuilder::new().layer_id(layer).max_rect(DESIGN), |ui| {
                        ui.set_clip_rect(DESIGN);
                        deck(ui, setter, &params, &shared);
                    });
                });
        },
    )
}

fn deck(ui: &Ui, setter: &ParamSetter, params: &SelectaParams, shared: &Shared) {
    let body = ui.max_rect().shrink(10.0);
    let p = ui.painter();
    p.rect_filled(body, 12.0, PLINTH);
    p.rect_stroke(
        body,
        12.0,
        Stroke::new(2.0_f32, Color32::from_gray(80)),
        StrokeKind::Inside,
    );
    for corner in [body.right_top(), body.right_bottom()] {
        screw(p, corner + (body.center() - corner).normalized() * 18.0);
    }

    let speed = f32::from_bits(shared.speed.load(Ordering::Relaxed));
    let engaged = shared.engaged.load(Ordering::Relaxed);
    let platter = platter(ui, speed);
    tonearm(p);

    // Title
    let title = Pos2::new(COLUMN, 36.0);
    for offset in [Vec2::ZERO, Vec2::new(1.0, 0.0)] {
        p.text(
            title + offset,
            Align2::CENTER_CENTER,
            "SELECTA",
            FontId::proportional(30.0),
            WHITE,
        );
    }
    p.text(
        title + Vec2::new(0.0, 22.0),
        Align2::CENTER_CENTER,
        "W H E E L - U P   D E C K",
        FontId::proportional(9.0),
        GOLD,
    );

    mode_switch(ui, setter, &params.mode, Pos2::new(COLUMN, 100.0));
    knob(ui, setter, &params.time, Pos2::new(COLUMN - 45.0, 175.0));
    knob(ui, setter, &params.spin_up, Pos2::new(COLUMN + 45.0, 175.0));
    let button = pull_button(ui, Pos2::new(COLUMN, 255.0), engaged);

    let down = button.is_pointer_button_down_on() || platter.is_pointer_button_down_on();
    momentary(ui, setter, &params.pull, down);
}

/// Holds `param` on while `down`, and lets go only of a press this editor made, so host
/// automation or a held MIDI note isn't cancelled by the mouse.
fn momentary(ui: &Ui, setter: &ParamSetter, param: &BoolParam, down: bool) {
    let id = ui.id().with("pressing");
    let pressing = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if down && !pressing {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, true);
    } else if !down && pressing {
        setter.set_parameter(param, false);
        setter.end_set_parameter(param);
    }
    ui.data_mut(|d| d.insert_temp(id, down));
}

/// Draws the platter and record turned to where `speed` has carried them, and returns the
/// record's response so pressing it can pull up.
fn platter(ui: &Ui, speed: f32) -> Response {
    let id = ui.id().with("platter");
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let angle = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0) + speed * RPM33 * dt;
    let angle = angle.rem_euclid(TAU);
    ui.data_mut(|d| d.insert_temp(id, angle));

    let response = ui.interact(
        Rect::from_center_size(PLATTER, Vec2::splat(2.0 * RECORD_RADIUS)),
        id.with("touch"),
        Sense::click_and_drag(),
    );
    let c = PLATTER;
    let p = ui.painter();

    // Platter with strobe dots on the rim
    p.circle_filled(
        c + Vec2::new(0.0, 4.0),
        PLATTER_RADIUS,
        Color32::from_black_alpha(140),
    );
    p.circle_filled(c, PLATTER_RADIUS, Color32::from_gray(150));
    p.circle_stroke(
        c,
        PLATTER_RADIUS,
        Stroke::new(1.0_f32, Color32::from_gray(200)),
    );
    for i in 0..72 {
        let a = angle + i as f32 * TAU / 72.0;
        p.circle_filled(c + dir(a) * 120.5, 1.4, Color32::from_gray(70));
    }

    // Vinyl: grooves, darker gaps between tracks, and a fixed sheen from the room light
    p.circle_filled(c, RECORD_RADIUS, Color32::from_gray(12));
    let mut r = LABEL_RADIUS + 8.0;
    while r < RECORD_RADIUS - 3.0 {
        let gap = [72.0, 92.0].iter().any(|g: &f32| (r - g).abs() < 1.0);
        let shade = if gap { 6 } else { 20 + (r as u8 % 3) * 3 };
        p.circle_stroke(c, r, Stroke::new(1.0_f32, Color32::from_gray(shade)));
        r += 2.0;
    }
    for center in [-0.8, PI - 0.8] {
        sheen(p, c, center);
    }
    p.circle_stroke(
        c,
        RECORD_RADIUS,
        Stroke::new(1.0_f32, Color32::from_gray(40)),
    );

    // Label, which turns with the record
    p.circle_filled(c, LABEL_RADIUS, RED);
    p.circle_stroke(c, LABEL_RADIUS - 4.0, Stroke::new(1.0_f32, GOLD));
    rotated_text(p, c, angle, Vec2::new(0.0, -17.0), "SELECTA", 13.0, GOLD);
    rotated_text(p, c, angle, Vec2::new(0.0, 18.0), "33 RPM", 10.0, WHITE);
    p.circle_filled(c, 3.5, Color32::from_gray(200));
    p.circle_filled(c + Vec2::new(-1.0, -1.0), 1.2, WHITE);
    response
}

/// A soft highlight across the grooves, centered on `center` radians.
fn sheen(p: &Painter, c: Pos2, center: f32) {
    // One gradient wedge: vertex alpha peaks in the middle and fades to nothing at the sides and
    // ends, so it blends smoothly and the grooves underneath give it the texture
    const STEPS: usize = 32;
    const HALF_WIDTH: f32 = 0.4;
    let radii = [LABEL_RADIUS + 6.0, 80.0, RECORD_RADIUS - 3.0];
    let ring_alpha = [0.0, 1.0, 0.3];
    let mut mesh = egui::Mesh::default();
    for i in 0..=STEPS {
        let u = i as f32 / STEPS as f32 * 2.0 - 1.0;
        let across = (1.0 - u * u).powi(2);
        let a = center + u * HALF_WIDTH;
        for (r, ring) in radii.iter().zip(ring_alpha) {
            let alpha = (22.0 * across * ring) as u8;
            mesh.colored_vertex(c + dir(a) * *r, Color32::from_white_alpha(alpha));
        }
    }
    let rings = radii.len() as u32;
    for i in 0..STEPS as u32 {
        for j in 0..rings - 1 {
            let (a, b) = (i * rings + j, (i + 1) * rings + j);
            mesh.add_triangle(a, b, a + 1);
            mesh.add_triangle(b, b + 1, a + 1);
        }
    }
    p.add(mesh);
}

fn tonearm(p: &Painter) {
    let pivot = Pos2::new(298.0, 52.0);
    let head = Pos2::new(222.0, 196.0);
    let elbow = Pos2::new(292.0, 150.0);
    // Counterweight, arm, headshell, then the pivot on top
    p.circle_filled(pivot + Vec2::new(4.0, -22.0), 10.0, Color32::from_gray(60));
    p.circle_stroke(
        pivot + Vec2::new(4.0, -22.0),
        10.0,
        Stroke::new(1.0_f32, Color32::from_gray(110)),
    );
    for (w, g) in [(6.0_f32, 20), (3.5_f32, 185)] {
        p.line_segment([pivot, elbow], Stroke::new(w, Color32::from_gray(g)));
        p.line_segment([elbow, head], Stroke::new(w, Color32::from_gray(g)));
    }
    let along = (head - elbow).normalized();
    let side = along.rot90();
    let shell = [
        head - side * 6.0,
        head + side * 6.0,
        head + side * 5.0 + along * 18.0,
        head - side * 5.0 + along * 18.0,
    ];
    p.add(egui::Shape::convex_polygon(
        shell.to_vec(),
        Color32::from_gray(50),
        Stroke::new(1.0_f32, Color32::from_gray(160)),
    ));
    p.circle_filled(pivot, 15.0, Color32::from_gray(55));
    p.circle_stroke(pivot, 15.0, Stroke::new(1.5_f32, Color32::from_gray(120)));
    p.circle_filled(pivot, 6.0, Color32::from_gray(170));
}

/// Draws `text` centered at `offset` from `c` in the record's frame, turned by `angle`.
fn rotated_text(
    p: &Painter,
    c: Pos2,
    angle: f32,
    offset: Vec2,
    text: &str,
    size: f32,
    color: Color32,
) {
    let galley = p.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let rot = Rot2::from_angle(angle);
    let pos = c + rot * (offset - galley.size() / 2.0);
    p.add(TextShape::new(pos, galley, color).with_angle(angle));
}

fn pull_button(ui: &Ui, center: Pos2, lit: bool) -> Response {
    let rect = Rect::from_center_size(center, Vec2::new(150.0, 44.0));
    let response = ui.interact(rect, ui.id().with("pull"), Sense::click_and_drag());
    let pressed = response.is_pointer_button_down_on();
    let p = ui.painter();
    p.rect_filled(
        rect.translate(Vec2::new(0.0, 3.0)),
        8.0,
        Color32::from_black_alpha(160),
    );
    let face = if pressed {
        rect.translate(Vec2::new(0.0, 2.0))
    } else {
        rect
    };
    let fill = if lit {
        Color32::from_rgb(220, 50, 46)
    } else {
        Color32::from_rgb(110, 24, 26)
    };
    p.rect_filled(face, 8.0, fill);
    p.rect_stroke(
        face,
        8.0,
        Stroke::new(1.5_f32, if lit { GOLD } else { Color32::from_gray(70) }),
        StrokeKind::Inside,
    );
    if lit {
        p.rect_filled(
            face.expand(6.0),
            12.0,
            Color32::from_rgb(255, 60, 40).gamma_multiply(0.08),
        );
    }
    p.text(
        face.center(),
        Align2::CENTER_CENTER,
        "PULL UP",
        FontId::proportional(17.0),
        WHITE,
    );
    response
}

fn mode_switch(ui: &Ui, setter: &ParamSetter, param: &EnumParam<Mode>, center: Pos2) {
    const SPACING: f32 = 64.0;
    let options = Mode::variants();
    let slot = Rect::from_center_size(center, Vec2::new(SPACING * options.len() as f32, 14.0));

    let response = ui.interact(slot.expand(10.0), ui.id().with("mode"), Sense::click());
    if let (true, Some(pos)) = (response.clicked(), response.interact_pointer_pos()) {
        let index = ((pos.x - slot.left()) / SPACING).clamp(0.0, options.len() as f32 - 1.0);
        setter.begin_set_parameter(param);
        setter.set_parameter(param, Mode::from_index(index as usize));
        setter.end_set_parameter(param);
    }

    let p = ui.painter();
    p.rect_filled(slot, 7.0, Color32::from_gray(4));
    p.rect_stroke(
        slot,
        7.0,
        Stroke::new(1.0_f32, Color32::from_gray(60)),
        StrokeKind::Outside,
    );
    let x = |i: usize| slot.left() + SPACING * (i as f32 + 0.5);
    let current = param.value().to_index();
    for (i, label) in options.iter().enumerate() {
        p.text(
            Pos2::new(x(i), slot.top() - 5.0),
            Align2::CENTER_BOTTOM,
            label.to_uppercase(),
            FontId::proportional(11.0),
            if i == current {
                WHITE
            } else {
                Color32::from_gray(130)
            },
        );
    }
    let lever = Pos2::new(x(current), center.y);
    p.circle_filled(lever, 6.0, Color32::from_gray(185));
    p.circle_filled(lever + Vec2::new(-1.5, -1.5), 2.0, Color32::from_gray(240));
}

/// Unit vector for an angle, measured clockwise from straight up.
fn dir(angle: f32) -> Vec2 {
    Vec2::new(angle.sin(), -angle.cos())
}

fn knob(ui: &Ui, setter: &ParamSetter, param: &FloatParam, center: Pos2) {
    let rect = Rect::from_center_size(center, Vec2::splat(2.0 * KNOB_RADIUS + 12.0));
    let response = ui.interact(rect, ui.id().with(param.name()), Sense::click_and_drag());

    // Accumulate drags in egui memory since the param value can lag behind the host round trip
    if response.drag_started() {
        setter.begin_set_parameter(param);
        ui.data_mut(|d| d.insert_temp(response.id, param.unmodulated_normalized_value()));
    }
    if response.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) {
            0.0005
        } else {
            0.005
        };
        let delta = response.drag_delta();
        let start = ui
            .data(|d| d.get_temp(response.id))
            .unwrap_or(param.unmodulated_normalized_value());
        let value = (start + (delta.x - delta.y) * speed).clamp(0.0, 1.0);
        ui.data_mut(|d| d.insert_temp(response.id, value));
        setter.set_parameter_normalized(param, value);
    }
    if response.drag_stopped() {
        setter.end_set_parameter(param);
    }
    if response.double_clicked() {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, param.default_plain_value());
        setter.end_set_parameter(param);
    }

    if response.hovered() {
        let (notches, shift) = ui.input(|i| {
            let notches: f32 = i
                .events
                .iter()
                .map(|e| match e {
                    // Smooth-scrolling touchpads report points; treat ~50 points as one notch
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta,
                        ..
                    } => delta.y / 50.0,
                    egui::Event::MouseWheel { delta, .. } => delta.y,
                    _ => 0.0,
                })
                .sum();
            (notches, i.modifiers.shift)
        });
        if notches != 0.0 {
            let step = if shift { 0.002 } else { 0.02 };
            let value = (param.unmodulated_normalized_value() + notches * step).clamp(0.0, 1.0);
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, value);
            setter.end_set_parameter(param);
        }
    }

    let value = param.unmodulated_normalized_value();
    let angle = -SWEEP + 2.0 * SWEEP * value;
    let p = ui.painter();

    for i in 0..=10 {
        let a = -SWEEP + 2.0 * SWEEP * i as f32 / 10.0;
        let r = if i % 5 == 0 { 2.0 } else { 1.2 };
        p.circle_filled(center + dir(a) * (KNOB_RADIUS + 9.0), r, WHITE);
    }

    // Knurled skirt that turns with the knob
    p.circle_filled(
        center + Vec2::new(0.0, 3.0),
        KNOB_RADIUS,
        Color32::from_black_alpha(160),
    );
    p.circle_filled(center, KNOB_RADIUS, Color32::from_gray(8));
    for i in 0..40 {
        let a = angle + i as f32 * TAU / 40.0;
        p.line_segment(
            [
                center + dir(a) * (KNOB_RADIUS - 6.0),
                center + dir(a) * (KNOB_RADIUS - 0.5),
            ],
            Stroke::new(1.5_f32, Color32::from_gray(42)),
        );
    }
    p.circle_filled(center, KNOB_RADIUS - 7.0, Color32::from_gray(26));
    p.circle_stroke(
        center,
        KNOB_RADIUS - 7.0,
        Stroke::new(1.0_f32, Color32::from_gray(58)),
    );
    p.line_segment(
        [
            center + dir(angle) * 7.0,
            center + dir(angle) * (KNOB_RADIUS - 9.0),
        ],
        Stroke::new(3.0_f32, GOLD),
    );

    p.text(
        center - Vec2::new(0.0, KNOB_RADIUS + 16.0),
        Align2::CENTER_BOTTOM,
        param.name().to_uppercase(),
        FontId::proportional(12.0),
        WHITE,
    );
    // Always shown: times are worth reading at a glance
    p.text(
        center + Vec2::new(0.0, KNOB_RADIUS + 14.0),
        Align2::CENTER_TOP,
        param.normalized_value_to_string(value, true),
        FontId::proportional(11.0),
        Color32::from_gray(170),
    );
}

fn screw(p: &Painter, center: Pos2) {
    p.circle_filled(center, 5.0, Color32::from_gray(90));
    p.circle_stroke(center, 5.0, Stroke::new(1.0_f32, Color32::from_gray(40)));
    p.line_segment(
        [center - dir(0.6) * 3.5, center + dir(0.6) * 3.5],
        Stroke::new(1.5_f32, Color32::from_gray(35)),
    );
}
