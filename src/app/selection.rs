//! Selection handles (resize, arrow endpoints) and image crop mode.

use eframe::egui::{self, Color32, CursorIcon, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use super::{DeerawApp, MIN_TEXT_BOX, ResizeDrag, SELECTION_COLOR, Tool};
use crate::geometry::{Turn, align_candidates, align_guides, centered_on, crop_uv, keep_turned, resize_to, snap_angle, tidy_angle, uncropped_rect};
use crate::object::{ANCHOR_GAP, Kind, Object};
use crate::paint::{paint_turned, shown_turn, snap_to_pixels};

/// Size of a resize handle, in points.
const HANDLE_SIZE: f32 = 8.0;
/// Radius of an arrow's endpoint handles, in points.
const POINT_HANDLE_RADIUS: f32 = 5.0;
/// Length of a crop handle's bars (each arm of a corner bracket, an edge's bar), in points.
const CROP_HANDLE_LENGTH: f32 = 16.0;
/// Thickness of a crop handle's bars, in points.
const CROP_HANDLE_THICKNESS: f32 = 3.0;
/// Radius of the rotation handle, in points.
const ROTATION_HANDLE_RADIUS: f32 = 8.0;
/// How far the rotation handle's center is above the top arrow circle, in points.
const ROTATION_HANDLE_GAP: f32 = 18.0;

impl DeerawApp {
    pub(super) fn selection_handles(
        &mut self,
        ui: &mut egui::Ui,
        to_screen: impl Fn(Rect) -> Rect,
        to_screen_pos: impl Fn(Pos2) -> Pos2,
        to_canvas: impl Fn(Pos2) -> Pos2,
        scale: f32,
    ) {
        // Several selected: just outline each, no handles.
        if self.selected.len() > 1 {
            for obj in self.objects.iter().filter(|o| self.selected.contains(&o.id) && !o.is_brush_blur()) {
                let turn = shown_turn(obj, &self.objects).map(&to_screen_pos);
                paint_outline(ui.painter(), turn, to_screen(obj.rect).expand(2.0));
            }
            return;
        }
        let targets = self.align_targets(ui.ctx());
        let Some(index) = self.objects.iter().position(|o| self.selected.contains(&o.id)) else {
            return;
        };
        let turn = shown_turn(&self.objects[index], &self.objects);
        if self.editing != Some(self.objects[index].id) && self.objects[index].turnable() {
            self.rotation_handle(ui, index, &to_screen_pos, &to_canvas, scale);
        }
        let obj = &mut self.objects[index];
        // Brush blurs show their dashed outline instead (`paint_brush_outlines`), no handles.
        if obj.is_brush_blur() {
            return;
        }
        // Blurs, strokes and arrows don't line up with anything.
        let targets = if obj.bindable() && turn.is_none() { align_candidates(self.resize_drag.as_ref().map_or(obj.rect, |d| d.start), &targets) } else { vec![] };
        if self.editing == Some(obj.id) {
            return;
        }
        if let Kind::Arrow { start, end, mut bindings, .. } = obj.kind {
            // Arrows get a handle per endpoint instead of a resize box. A dragged endpoint
            // snaps to a nearby text or image side and attaches to it, or detaches; a free end
            // snaps to nearly horizontal, vertical or 45° lines from the other end.
            let arrow = obj.id;
            let mut points = [start, end];
            let mut dragging = None;
            for (i, point) in points.iter_mut().enumerate() {
                let center = to_screen_pos(*point);
                let id = egui::Id::unique(("point-handle", arrow, i));
                let hit = Rect::from_center_size(center, Vec2::splat(POINT_HANDLE_RADIUS * 2.0 + 4.0));
                let response = ui.interact(hit, id, Sense::drag());
                if response.drag_started_by(PointerButton::Primary) {
                    self.point_drag = Some(*point);
                }
                if let (true, Some(raw)) = (response.dragged_by(PointerButton::Primary), &mut self.point_drag) {
                    *raw += response.drag_delta() / scale;
                    let raw = *raw;
                    let snap = self.snap(to_screen_pos(raw), &to_screen_pos);
                    let other = [start, end][1 - i];
                    *point = snap.map_or(snap_angle(other, raw), |(_, anchor)| anchor);
                    // Not on a side: pinned to the spot on the image it's on, if any.
                    bindings[i] = snap.map(|(b, _)| b).or_else(|| self.pin_at(*point));
                    dragging = Some(to_screen_pos(raw));
                }
                if response.drag_stopped() {
                    self.point_drag = None;
                }
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
                // Attached or pinned ends are filled.
                let painter = ui.painter();
                let fill = if bindings[i].is_some() { SELECTION_COLOR } else { Color32::WHITE };
                painter.circle_filled(center, POINT_HANDLE_RADIUS, fill);
                painter.circle_stroke(center, POINT_HANDLE_RADIUS, Stroke::new(1.5, SELECTION_COLOR));
            }
            if let Some(pointer) = dragging {
                self.paint_snap_circles(ui.painter(), Some(pointer), false, &bindings, &to_screen_pos);
                if let Some(Object { kind: Kind::Arrow { start, end, bindings: b, .. }, .. }) =
                    self.objects.iter_mut().find(|o| o.id == arrow)
                {
                    [*start, *end] = points;
                    *b = bindings;
                }
            }
            return;
        }
        let rect = to_screen(obj.rect);
        let painter = ui.painter();
        // While resizing, the handles turn as at the start (the object's center moves).
        let turn = self.resize_drag.as_ref().map_or(turn, |d| d.turn);
        let screen_turn = turn.map(&to_screen_pos);
        paint_outline(painter, screen_turn, rect.expand(0.5));

        let is_text = matches!(obj.kind, Kind::Text { .. });
        let boxed = matches!(obj.kind, Kind::Text { frame: Some(_), .. });
        let from_center = ui.input(|i| i.modifiers.shift);
        // (x, y) direction of each handle: -1 = min edge, 1 = max edge, 0 = that axis is fixed.
        for (dx, dy) in [
            (-1, -1), (1, -1), (-1, 1), (1, 1), // corners: both axes, keep aspect ratio
            (0, -1), (0, 1), (-1, 0), (1, 0),   // edges: one axis
        ] {
            // Plain text can't be stretched, only scaled.
            if is_text && !boxed && (dx == 0 || dy == 0) {
                continue;
            }
            let center = screen_turn.apply(Pos2::new(
                [rect.min.x, rect.center().x, rect.max.x][(dx + 1) as usize],
                [rect.min.y, rect.center().y, rect.max.y][(dy + 1) as usize],
            ));
            let handle = Rect::from_center_size(center, Vec2::splat(HANDLE_SIZE));
            let id = egui::Id::unique(("handle", obj.id, dx, dy));
            let response = ui.interact(handle.expand(2.0), id, Sense::drag());
            // Where the pointer is on the unturned object.
            let pointer = response.interact_pointer_pos().map(|p| turn.undo(to_canvas(p)));
            if let (true, Some(p)) = (response.drag_started_by(PointerButton::Primary), pointer) {
                let handle_pos = obj.rect.lerp_inside(Vec2::new(dx as f32 + 1.0, dy as f32 + 1.0) / 2.0);
                let start_font_px = match obj.kind {
                    Kind::Text { font_px, .. } => font_px,
                    _ => 0.0,
                };
                let centered = centered_on(obj.rect, &targets);
                self.resize_drag = Some(ResizeDrag { start: obj.rect, grab_offset: p - handle_pos, start_font_px, centered, turn });
            }
            if let (true, Some(p), Some(drag)) =
                (response.dragged_by(PointerButton::Primary), pointer, &self.resize_drag)
            {
                // Plain text keeps whatever aspect the layout gives it; text boxes, shapes and blurs resize freely.
                let aspect = match obj.kind {
                    Kind::Text { frame: Some(_), .. } | Kind::Shape { .. } | Kind::Blur { .. } => None,
                    Kind::Text { .. } => Some(drag.start.aspect_ratio()),
                    _ => Some(obj.aspect),
                };
                let from_center = drag.centered.map(|centered| centered || from_center || self.first_image == Some(obj.id));
                obj.rect = resize_to(drag.start, dx, dy, p - drag.grab_offset, aspect, from_center);
                // Turned around its own center, which moved: kept where its fixed side showed.
                if obj.turnable() {
                    obj.rect = keep_turned(drag.start, obj.rect, obj.angle);
                }
                self.guides = align_guides(obj.rect, &targets);
                match &mut obj.kind {
                    Kind::Text { frame: Some(frame), .. } => *frame = obj.rect.size().max(Vec2::splat(MIN_TEXT_BOX)),
                    Kind::Text { font_px, .. } => *font_px = drag.start_font_px * obj.rect.height() / drag.start.height(),
                    _ => {}
                }
            }
            if response.drag_stopped() {
                self.resize_drag = None;
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(resize_cursor(dx, dy, turn.angle));
            }
            painter.rect_filled(handle, 2.0, Color32::WHITE);
            painter.rect_stroke(handle, 2.0, Stroke::new(1.0, SELECTION_COLOR), StrokeKind::Inside);
        }
    }

    /// The handle above a selected image or text (above its top arrow circle) that turns it
    /// around its center by dragging; Shift snaps to 15° steps.
    fn rotation_handle(&mut self, ui: &egui::Ui, index: usize, to_screen_pos: impl Fn(Pos2) -> Pos2, to_canvas: impl Fn(Pos2) -> Pos2, scale: f32) {
        let obj = &mut self.objects[index];
        let screen_turn = obj.turn().map(&to_screen_pos);
        let top = to_screen_pos(obj.rect.center_top());
        let up = screen_turn.vec(-Vec2::Y);
        let center = screen_turn.apply(top) + up * (ANCHOR_GAP * scale + ROTATION_HANDLE_GAP);
        let id = egui::Id::unique(("rotation-handle", obj.id));
        let response = ui.interact(Rect::from_center_size(center, Vec2::splat(2.0 * ROTATION_HANDLE_RADIUS + 6.0)), id, Sense::drag());
        let pointer = response.interact_pointer_pos().map(&to_canvas);
        let pivot = obj.rect.center();
        if let (true, Some(p)) = (response.drag_started_by(PointerButton::Primary), pointer) {
            self.turn_drag = Some(obj.angle - (p - pivot).angle());
        }
        if let (true, Some(p), Some(offset)) = (response.dragged_by(PointerButton::Primary), pointer, self.turn_drag) {
            obj.angle = tidy_angle(offset + (p - pivot).angle(), ui.input(|i| i.modifiers.shift));
        }
        if response.drag_stopped() {
            self.turn_drag = None;
        }
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        paint_rotation_handle(ui.painter(), center);
    }

    /// The id of the selected image, if exactly one image is selected.
    pub(super) fn selected_image(&self) -> Option<u64> {
        let [id] = self.selected[..] else { return None };
        self.objects.iter().any(|o| o.id == id && matches!(o.kind, Kind::Image { .. })).then_some(id)
    }

    /// Starts cropping the selected image, or finishes the current crop.
    pub(super) fn toggle_crop(&mut self) {
        if self.cropping.is_some() {
            self.cropping = None;
        } else if let Some(id) = self.selected_image() {
            self.tool = Tool::Select;
            self.cropping = Some(id);
        }
    }

    /// Crop mode: the whole source image shows dimmed around the kept part. The kept part's
    /// edges and corners drag freely within the source; dragging inside it slides it over the
    /// source. Enter, Escape, C, clicking elsewhere or switching tools finishes. The crop stays
    /// editable: `uv` keeps the whole texture around.
    pub(super) fn crop_ui(&mut self, ui: &mut egui::Ui, to_screen: impl Fn(Rect) -> Rect, to_canvas: impl Fn(Pos2) -> Pos2, scale: f32) {
        let Some(id) = self.cropping else { return };
        let finish = ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape));
        let still_cropping = !finish && self.tool == Tool::Select && self.selected == [id];
        let obj = self.objects.iter_mut().find(|o| o.id == id).filter(|_| still_cropping);
        let Some(Object { rect: kept, aspect, angle, kind: Kind::Image { texture, uv, .. }, .. }) = obj else {
            self.cropping = None;
            return;
        };
        // A turned image is cropped turned: everything below is worked out unturned, then turned.
        let turn = Turn { angle: *angle, pivot: kept.center() };
        let screen_turn = turn.map(|p| to_screen(Rect::from_min_max(p, p)).min);
        let unturn_vec = |v: Vec2| Turn { angle: -turn.angle, ..turn }.vec(v);
        let before = *kept;
        let full = uncropped_rect(*kept, *uv);
        let painter = ui.painter();
        let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        paint_turned(painter, screen_turn, |painter| {
            painter.image(texture.id(), snap_to_pixels(painter, to_screen(full)), whole, Color32::WHITE.gamma_multiply(0.35));
            painter.image(texture.id(), snap_to_pixels(painter, to_screen(*kept)), *uv, Color32::WHITE);
            painter.rect_stroke(to_screen(full), 0.0, Stroke::new(1.0, Color32::GRAY), StrokeKind::Outside);
            painter.rect_stroke(to_screen(*kept), 0.0, Stroke::new(1.5, SELECTION_COLOR), StrokeKind::Outside);
        });

        // Turned, only inside the kept part (its widget covers its bounding box).
        let on_kept = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| to_screen(*kept).contains(screen_turn.undo(p)));
        let move_id = egui::Id::unique(("crop-move", id));
        if on_kept || ui.ctx().is_being_dragged(move_id) {
            let inside = ui.interact(screen_turn.bounds(to_screen(*kept)), move_id, Sense::drag());
            if inside.dragged_by(PointerButton::Primary) {
                let moved = kept.translate(unturn_vec(inside.drag_delta() / scale));
                let min = moved.min.clamp(full.min, full.max - kept.size());
                *kept = Rect::from_min_size(min, kept.size());
            }
            if inside.hovered() || inside.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::Move);
            }
        }

        for (dx, dy) in [(-1, -1), (1, -1), (-1, 1), (1, 1), (0, -1), (0, 1), (-1, 0), (1, 0)] {
            let screen = to_screen(*kept);
            let center = Pos2::new(
                [screen.min.x, screen.center().x, screen.max.x][(dx + 1) as usize],
                [screen.min.y, screen.center().y, screen.max.y][(dy + 1) as usize],
            );
            let bars = crop_handle_bars(screen, dx, dy);
            let hit = bars.iter().fold(Rect::from_center_size(center, Vec2::splat(HANDLE_SIZE + 4.0)), |hit, bar| hit.union(*bar));
            let response = ui.interact(screen_turn.bounds(hit), egui::Id::unique(("crop-handle", id, dx, dy)), Sense::drag());
            let pointer = response.interact_pointer_pos().map(|p| turn.undo(to_canvas(p)));
            if let (true, Some(p)) = (response.drag_started_by(PointerButton::Primary), pointer) {
                let handle_pos = kept.lerp_inside(Vec2::new(dx as f32 + 1.0, dy as f32 + 1.0) / 2.0);
                self.resize_drag = Some(ResizeDrag { start: *kept, grab_offset: p - handle_pos, start_font_px: 0.0, centered: [false; 2], turn: Turn::NONE });
            }
            if let (true, Some(p), Some(drag)) =
                (response.dragged_by(PointerButton::Primary), pointer, &self.resize_drag)
            {
                *kept = resize_to(drag.start, dx, dy, p - drag.grab_offset, None, [false; 2]).intersect(full);
            }
            if response.drag_stopped() {
                self.resize_drag = None;
            }
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(resize_cursor(dx, dy, turn.angle));
            }
            // White with a dark rim, so it shows on light and dark images alike.
            paint_turned(painter, screen_turn, |painter| {
                for bar in &bars {
                    painter.rect_filled(bar.expand(1.0), 0.0, Color32::from_black_alpha(160));
                }
                for bar in &bars {
                    painter.rect_filled(*bar, 0.0, Color32::WHITE);
                }
            });
        }
        // The kept part's center is what it turns around: when it moves, everything shifts so
        // that, turned, nothing moves on screen (the drag's start rect too, to stay in step).
        let shift = keep_turned(before, *kept, turn.angle).min - kept.min;
        *kept = kept.translate(shift);
        let full = full.translate(shift);
        if let Some(drag) = &mut self.resize_drag {
            drag.start = drag.start.translate(shift);
        }
        *uv = crop_uv(full, *kept);
        // Corner resizing keeps the cropped part's undistorted proportions.
        let [w, h] = texture.size();
        *aspect = (uv.width() * w as f32) / (uv.height() * h as f32);
    }
}

/// The outline of `rect` (screen) turned by `turn` (screen).
fn paint_outline(painter: &egui::Painter, turn: Turn, rect: Rect) {
    let corners = turn.corners(rect).to_vec();
    painter.add(egui::epaint::PathShape::closed_line(corners, Stroke::new(1.0, SELECTION_COLOR)));
}

/// A round button with a circular arrow in it, centered on `center`.
fn paint_rotation_handle(painter: &egui::Painter, center: Pos2) {
    painter.circle_filled(center, ROTATION_HANDLE_RADIUS, Color32::WHITE);
    painter.circle_stroke(center, ROTATION_HANDLE_RADIUS, Stroke::new(1.0, SELECTION_COLOR));
    // Three quarters of a circle, clockwise from the top, with a head at its end.
    let radius = ROTATION_HANDLE_RADIUS * 0.5;
    let at = |angle: f32| center + Vec2::angled(angle) * radius;
    let (from, to) = (-std::f32::consts::FRAC_PI_2, std::f32::consts::PI);
    let arc: Vec<Pos2> = (0..=16).map(|k| at(from + (to - from) * k as f32 / 16.0)).collect();
    let stroke = Stroke::new(1.5, SELECTION_COLOR);
    painter.add(egui::epaint::PathShape::line(arc, stroke));
    let tip = at(to);
    let along = Vec2::angled(to + std::f32::consts::FRAC_PI_2);
    let side = along.rot90() * 2.2;
    painter.add(egui::epaint::PathShape::convex_polygon(vec![tip + along * 2.5, tip + side, tip - side], SELECTION_COLOR, Stroke::NONE));
}

/// The resize cursor for the handle at (`dx`, `dy`) of an object turned by `angle`: the one
/// closest to the direction it resizes in.
fn resize_cursor(dx: i32, dy: i32, angle: f32) -> CursorIcon {
    let direction = Vec2::new(dx as f32, dy as f32).angle() + angle;
    // Mod 180°, in 45° steps: 0 horizontal, 1 NW-SE, 2 vertical, 3 NE-SW.
    let step = (direction / std::f32::consts::FRAC_PI_4).round().rem_euclid(4.0) as i32;
    match step {
        0 => CursorIcon::ResizeHorizontal,
        1 => CursorIcon::ResizeNwSe,
        2 => CursorIcon::ResizeVertical,
        _ => CursorIcon::ResizeNeSw,
    }
}

/// The bars a crop handle is drawn with, inside the kept part's screen rect: an L-shaped
/// bracket at a corner, one bar along the edge at an edge's midpoint. They shrink on small
/// crops so neighbouring handles don't run into each other.
fn crop_handle_bars(screen: Rect, dx: i32, dy: i32) -> Vec<Rect> {
    let length = CROP_HANDLE_LENGTH.min(screen.width() / 3.0).min(screen.height() / 3.0);
    let t = CROP_HANDLE_THICKNESS;
    let (sx, sy) = (dx as f32, dy as f32);
    let x = [screen.min.x, screen.center().x, screen.max.x][(dx + 1) as usize];
    let y = [screen.min.y, screen.center().y, screen.max.y][(dy + 1) as usize];
    let corner = Pos2::new(x, y);
    match (dx, dy) {
        (0, _) => vec![Rect::from_two_pos(Pos2::new(x - length / 2.0, y), Pos2::new(x + length / 2.0, y - sy * t))],
        (_, 0) => vec![Rect::from_two_pos(Pos2::new(x, y - length / 2.0), Pos2::new(x - sx * t, y + length / 2.0))],
        _ => vec![
            Rect::from_two_pos(corner, corner - Vec2::new(sx * length, sy * t)),
            Rect::from_two_pos(corner, corner - Vec2::new(sx * t, sy * length)),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_handle_bars_sit_inside_the_kept_part() {
        let screen = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(200.0, 100.0));
        for (dx, dy) in [(-1, -1), (1, -1), (-1, 1), (1, 1), (0, -1), (0, 1), (-1, 0), (1, 0)] {
            for bar in crop_handle_bars(screen, dx, dy) {
                assert!(screen.contains_rect(bar), "{dx},{dy}: {bar:?}");
            }
        }
        // Top-left corner: a horizontal and a vertical arm from the corner.
        let [h, v] = crop_handle_bars(screen, -1, -1)[..] else { panic!() };
        assert_eq!(h, Rect::from_min_size(screen.min, Vec2::new(CROP_HANDLE_LENGTH, CROP_HANDLE_THICKNESS)));
        assert_eq!(v, Rect::from_min_size(screen.min, Vec2::new(CROP_HANDLE_THICKNESS, CROP_HANDLE_LENGTH)));
    }
}
