//! Painting objects onto the canvas (or an export).

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, emath::GuiRounding, emath::Rot2, epaint::PathShape};

use crate::markdown;
use crate::geometry::{crop_uv, diamond, uncropped_rect};
use crate::object::{ArrowHeads, BlurStrength, Head, Kind, Object, Shape};
use crate::stroke::{paint_hand_drawn, paint_plain};

/// Length of an arrow's head, in canvas pixels: base plus this much per pixel of line width.
const ARROW_HEAD: f32 = 12.0;
const ARROW_HEAD_PER_WIDTH: f32 = 2.0;
/// Room around inline (unboxed) text inside its rect, per pixel of font size, so its
/// background (which fills it) stays within the object.
const TEXT_PADDING: Vec2 = Vec2::new(0.2, 0.05);

/// Room around inline text inside its rect, for a font size (in any unit).
pub fn text_padding(font_px: f32) -> Vec2 {
    TEXT_PADDING * font_px
}
/// Angle between an arrow's line and each side of its head, in radians.
const ARROW_HEAD_SPREAD: f32 = 0.45;

/// Moves `screen` (an image's place on screen) onto whole physical pixels: images are sampled
/// linearly, so one between pixels blends each pixel with its neighbour and looks blurry at 100%.
pub fn snap_to_pixels(painter: &Painter, screen: Rect) -> Rect {
    screen.translate(screen.min.round_to_pixels(painter.pixels_per_point()) - screen.min)
}

/// `objects` are all the objects being painted, where a blur finds its image.
pub fn paint_object(painter: &Painter, obj: &Object, objects: &[Object], rect: Rect, to_screen_pos: impl Fn(Pos2) -> Pos2, scale: f32) {
    match &obj.kind {
        Kind::Image { texture, uv, .. } => {
            painter.image(texture.id(), snap_to_pixels(painter, rect), *uv, Color32::WHITE);
        }
        Kind::Blur { image, strength, .. } => {
            if let Some(image) = objects.iter().find(|o| o.id == *image) {
                paint_mosaic(painter, image, obj.rect, *strength, to_screen_pos);
            }
        }
        Kind::Stroke { points, pressures, color, width, hand_drawn } => {
            let points: Vec<Pos2> = points.iter().map(|p| rect.lerp_inside(p.to_vec2())).collect();
            if *hand_drawn {
                paint_hand_drawn(painter, &points, pressures, width * scale, *color);
            } else {
                paint_plain(painter, &points, width * scale, *color);
            }
        }
        Kind::Arrow { start, end, color, width, heads, outline, .. } => {
            let stroke = Stroke::new(width * scale, *color);
            let outline = outline.on.then(|| (outline.width * scale, outline.color_around(*color)));
            paint_arrow(painter, to_screen_pos(*start), to_screen_pos(*end), stroke, scale, heads.unwrap_or(ArrowHeads::NONE), outline);
        }
        Kind::Shape { shape, color, width, border, fill } => {
            let stroke = if *border { Stroke::new(width * scale, *color) } else { Stroke::NONE };
            paint_shape(painter, *shape, rect, stroke, *fill);
        }
        Kind::Text { text, font_px, color, align, fill, frame, outline } => {
            let frame = frame.map(|f| f * scale);
            let galley = layout_text(painter, text, font_px * scale, *color, *align, frame, false);
            let around = outline.on.then(|| layout_text(painter, text, font_px * scale, outline.color_around(*color), *align, frame, false));
            // Same placement as `TextEdit` uses, so editing doesn't shift the text.
            let (align, rect) = if frame.is_some() { (*align, rect) } else { (Align2::LEFT_TOP, rect.shrink2(text_padding(font_px * scale))) };
            let pos = align.align_size_within_rect(galley.size(), rect).min - Vec2::new(galley.rect.left(), 0.0);
            match (fill, frame) {
                (Some(fill), Some(_)) => {
                    painter.rect_filled(rect, 0.0, *fill);
                }
                (Some(fill), None) => paint_row_fills(painter, &galley, pos, font_px * scale, *fill),
                (None, _) => {}
            }
            if let Some(around) = around {
                paint_text_outline(painter, &around, pos, outline.width * scale);
            }
            painter.galley(pos, galley, *color);
        }
    }
}

/// Paints `galley` (laid out in the outline color) around `pos`, out to `width`: with the text painted
/// on top at `pos`, an outline around its letters. Copies on two rings, so wide outlines have no gaps.
pub fn paint_text_outline(painter: &Painter, galley: &Arc<egui::Galley>, pos: Pos2, width: f32) {
    const STEPS: usize = 16;
    for radius in [width, width / 2.0] {
        for i in 0..STEPS {
            let offset = Vec2::angled(i as f32 * std::f32::consts::TAU / STEPS as f32) * radius;
            painter.galley(pos + offset, galley.clone(), Color32::PLACEHOLDER);
        }
    }
}

/// Paints the part `area` (canvas pixels) of `image` pixelated at `strength`; only where it
/// overlaps the image's kept area.
pub fn paint_mosaic(painter: &Painter, image: &Object, area: Rect, strength: BlurStrength, to_screen_pos: impl Fn(Pos2) -> Pos2) {
    let Kind::Image { texture, uv, mosaics, .. } = &image.kind else { return };
    let mosaic = &mosaics.textures[strength.index()];
    let visible = area.intersect(image.rect);
    if !visible.is_positive() {
        return;
    }
    // The mosaic's blocks at the right and bottom edges may stick out of the image.
    let ([w, h], [mw, mh]) = (texture.size(), mosaic.size());
    let block = mosaics.block * strength.blocks();
    let covered = Vec2::new(w as f32 / (mw * block) as f32, h as f32 / (mh * block) as f32);
    let image_uv = crop_uv(uncropped_rect(image.rect, *uv), visible);
    let mosaic_uv = Rect::from_min_max((image_uv.min.to_vec2() * covered).to_pos2(), (image_uv.max.to_vec2() * covered).to_pos2());
    // Moved along with the image (`snap_to_pixels`), so its blocks stay on the image's pixels.
    let image_min = to_screen_pos(image.rect.min);
    let snap = snap_to_pixels(painter, Rect::from_min_size(image_min, Vec2::ZERO)).min - image_min;
    let screen = Rect::from_min_max(to_screen_pos(visible.min), to_screen_pos(visible.max)).translate(snap);
    painter.image(mosaic.id(), screen, mosaic_uv, Color32::WHITE);
}

/// Lays out a text object's text. `font_px` and `frame` (the box size) are in the same unit
/// (canvas pixels for measuring, screen points for painting). `editing` shows the markdown markup.
pub fn layout_text(painter: &Painter, text: &str, font_px: f32, color: Color32, align: Align2, frame: Option<Vec2>, editing: bool) -> Arc<egui::Galley> {
    painter.layout_job(text_layout_job(text, font_px, color, align, frame, editing))
}

/// Text with its markdown formatting. Plain text doesn't wrap; a text box wraps at its width.
/// Either way the rows are aligned horizontally by `align`.
pub fn text_layout_job(text: &str, font_px: f32, color: Color32, align: Align2, frame: Option<Vec2>, editing: bool) -> egui::text::LayoutJob {
    let mut job = markdown::layout_job(text, font_px, color, editing);
    job.wrap.max_width = frame.map_or(f32::INFINITY, |f| f.x);
    job.halign = align.x();
    job
}

/// An inline text's background: behind each (non-empty) row of `galley` painted at `pos`,
/// with the text's padding around it (so it stays within the object's rect). `font_px` is in
/// the same unit as the galley.
pub fn paint_row_fills(painter: &Painter, galley: &egui::Galley, pos: Pos2, font_px: f32, fill: Color32) {
    for row in galley.rows.iter().filter(|r| !r.row.glyphs.is_empty()) {
        let rect = row.rect().translate(pos.to_vec2());
        painter.rect_filled(rect.expand2(text_padding(font_px)), 0.0, fill);
    }
}

/// Draws `shape` filling `rect` (screen points), the outline centered on its edge.
pub fn paint_shape(painter: &Painter, shape: Shape, rect: Rect, stroke: Stroke, fill: Option<Color32>) {
    let fill = fill.unwrap_or(Color32::TRANSPARENT);
    match shape {
        Shape::Rectangle => {
            painter.rect(rect, 0.0, fill, stroke, StrokeKind::Middle);
        }
        Shape::Ellipse => {
            painter.add(PathShape::convex_polygon(ellipse_points(painter, rect), fill, stroke));
        }
        Shape::Diamond => {
            painter.add(PathShape::convex_polygon(diamond(rect).to_vec(), fill, stroke));
        }
    }
}

/// Points around the ellipse filling `rect` (screen points), about every 2 pixels so it's
/// smooth at any size (egui's own ellipse uses as few as 8 points per quarter).
fn ellipse_points(painter: &Painter, rect: Rect) -> Vec<Pos2> {
    let radius = rect.size() / 2.0;
    let pixels = std::f32::consts::TAU * radius.max_elem() * painter.pixels_per_point();
    let count = (pixels / 2.0).clamp(32.0, 1024.0) as usize;
    (0..count)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / count as f32;
            rect.center() + Vec2::new(radius.x * angle.cos(), radius.y * angle.sin())
        })
        .collect()
}

/// Draws a line from `start` to `end` (screen points) with `heads`; they grow with the stroke
/// width. `scale` is screen points per canvas pixel. `outline` (how far out, in screen points, and
/// its color) paints an outline around it first.
pub fn paint_arrow(painter: &Painter, start: Pos2, end: Pos2, stroke: Stroke, scale: f32, heads: ArrowHeads, outline: Option<(f32, Color32)>) {
    if let Some((width, color)) = outline {
        paint_arrow_pass(painter, start, end, stroke, scale, heads, width, color);
    }
    paint_arrow_pass(painter, start, end, stroke, scale, heads, 0.0, stroke.color);
}

/// The arrow in `color`, every part `grow` wider on each side (and the line that much longer at an
/// end without a head); the heads keep the size of the arrow itself.
#[allow(clippy::too_many_arguments)]
fn paint_arrow_pass(painter: &Painter, start: Pos2, end: Pos2, stroke: Stroke, scale: f32, heads: ArrowHeads, grow: f32, color: Color32) {
    let wide = Stroke::new(stroke.width + 2.0 * grow, color);
    let along = end - start;
    let length = along.length();
    if length < 1.0 {
        painter.line_segment([start, end], wide);
        return;
    }
    let ends = if heads.start != Head::None && heads.end != Head::None { 3.0 } else { 2.0 };
    let head_length = (ARROW_HEAD * scale + ARROW_HEAD_PER_WIDTH * stroke.width).min(length / ends);
    let dir = along / length;
    let line_start = paint_head(painter, start, -dir, head_length, wide, grow, heads.start);
    let line_end = paint_head(painter, end, dir, head_length, wide, grow, heads.end);
    painter.line_segment([line_start, line_end], wide);
}

/// Draws `head` with its tip at `tip`, pointing along `dir` (unit), its outline `grow` out; returns
/// where the line should end so its square end stays hidden under the head.
fn paint_head(painter: &Painter, tip: Pos2, dir: Vec2, length: f32, stroke: Stroke, grow: f32, head: Head) -> Pos2 {
    let back = -dir * length;
    let spread = Rot2::from_angle(ARROW_HEAD_SPREAD);
    let sides = [tip + spread * back, tip + spread.inverse() * back];
    match head {
        Head::None => tip + dir * grow,
        Head::Open => {
            // One path, so the sides are joined in a point however thick they are. Their square
            // ends are outlined too: the outline reaches `grow` past them.
            let sides = sides.map(|side| side + (side - tip).normalized() * grow);
            painter.add(PathShape::line(vec![sides[0], tip, sides[1]], stroke));
            // egui cuts off joins sharper than a right angle: fill in the pointed (miter) tip,
            // from the sides' outer edges to where they meet, with its inner corner hidden
            // inside the path.
            let half = stroke.width / 2.0;
            let outer = sides.map(|side| {
                let normal = (side - tip).normalized().rot90();
                tip + if normal.dot(dir) < 0.0 { -normal } else { normal } * half
            });
            let point = tip + dir * half / ARROW_HEAD_SPREAD.sin();
            painter.add(PathShape::convex_polygon(vec![outer[0], point, outer[1], tip], stroke.color, Stroke::NONE));
            tip
        }
        Head::Solid => {
            let rim = if grow > 0.0 { Stroke::new(2.0 * grow, stroke.color) } else { Stroke::NONE };
            painter.add(PathShape::convex_polygon(vec![sides[0], tip, sides[1]], stroke.color, rim));
            // Halfway into the head, which is still wider than the line there.
            tip + back * ARROW_HEAD_SPREAD.cos() / 2.0
        }
    }
}

/// Screen-aligned checkerboard standing in for a transparent background.
pub fn paint_checkerboard(painter: &Painter, rect: Rect, cell: f32, gray: u8) {
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    for row in 0..rows {
        for col in (row % 2..cols).step_by(2) {
            let min = rect.min + Vec2::new(col as f32, row as f32) * cell;
            painter.rect_filled(Rect::from_min_size(min, Vec2::splat(cell)), 0.0, Color32::from_gray(gray));
        }
    }
}
