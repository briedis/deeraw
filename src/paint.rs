//! Painting objects onto the canvas (or an export).

use std::sync::Arc;

use eframe::egui::{self, Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, emath::GuiRounding, emath::Rot2, epaint::PathShape};

use crate::markdown;
use crate::geometry::{Turn, crop_uv, diamond, uncropped_rect};
use crate::object::{ArrowHeads, BlurStrength, Brush, Head, Kind, Object, Shape};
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

/// `objects` are all the objects being painted, where a blur finds its image. `rect` is
/// `obj.rect` on screen, unturned; a turned object (or a blur on a turned image) shows turned.
pub fn paint_object(painter: &Painter, obj: &Object, objects: &[Object], rect: Rect, to_screen_pos: impl Fn(Pos2) -> Pos2, scale: f32) {
    let turn = shown_turn(obj, objects).map(&to_screen_pos);
    paint_turned(painter, turn, |painter| paint_unturned(painter, obj, objects, rect, to_screen_pos, scale));
}

/// What `paint` paints, turned by `turn` (screen points).
pub fn paint_turned(painter: &Painter, turn: Turn, paint: impl FnOnce(&Painter)) {
    if turn.is_none() {
        return paint(painter);
    }
    // Painted on a throwaway layer, whose shapes are taken back and turned.
    let layer = egui::LayerId::new(painter.layer_id().order, egui::Id::unique("deeraw-turned"));
    paint(&Painter::new(painter.ctx().clone(), layer, Rect::EVERYTHING));
    let list = painter.ctx().graphics_mut(|graphics| std::mem::take(graphics.entry(layer)));
    let rot = Rot2::from_angle(turn.angle);
    let pixel = 1.0 / painter.pixels_per_point();
    for clipped in list.all_entries() {
        let mut shape = clipped.shape.clone();
        if let egui::Shape::Mesh(mesh) = &shape {
            // A clip rect can't turn: clip the mesh itself (brush blurs, cut to their image).
            if clipped.clip_rect != Rect::EVERYTHING {
                shape = egui::Shape::mesh(clip_mesh(mesh, clipped.clip_rect));
            } else if let Some(feathered) = feather_quad(mesh, pixel) {
                shape = egui::Shape::mesh(feathered);
            }
        }
        painter.add(turn_shape(shape, rot, turn.pivot));
    }
}

/// `shape` turned by `rot` around `pivot`.
fn turn_shape(shape: egui::Shape, rot: Rot2, pivot: Pos2) -> egui::Shape {
    let turn = |p: Pos2| pivot + rot * (p - pivot);
    match shape {
        egui::Shape::Vec(shapes) => egui::Shape::Vec(shapes.into_iter().map(|s| turn_shape(s, rot, pivot)).collect()),
        egui::Shape::Mesh(mesh) => {
            let mut mesh = Arc::unwrap_or_clone(mesh);
            mesh.rotate(rot, pivot);
            egui::Shape::mesh(mesh)
        }
        egui::Shape::Text(mut text) => {
            text.pos = turn(text.pos);
            text.angle += rot.angle();
            egui::Shape::Text(text)
        }
        egui::Shape::Rect(r) => {
            let corners = [r.rect.left_top(), r.rect.right_top(), r.rect.right_bottom(), r.rect.left_bottom()];
            egui::Shape::Path(PathShape::convex_polygon(corners.map(turn).to_vec(), r.fill, r.stroke))
        }
        egui::Shape::Path(mut path) => {
            path.points.iter_mut().for_each(|p| *p = turn(*p));
            egui::Shape::Path(path)
        }
        egui::Shape::LineSegment { points, stroke } => egui::Shape::LineSegment { points: points.map(turn), stroke },
        egui::Shape::Circle(mut circle) => {
            circle.center = turn(circle.center);
            egui::Shape::Circle(circle)
        }
        shape => shape,
    }
}

/// An image's quad (as `Shape::image` makes it) with soft edges: a band `width` wide across each
/// edge fading out, as egui's feathering does for shapes, so it isn't jagged once turned.
/// `None` for any other mesh.
fn feather_quad(mesh: &egui::Mesh, width: f32) -> Option<egui::Mesh> {
    let [a, b, c, d] = mesh.vertices[..] else { return None };
    let rect = Rect::from_min_max(a.pos, c.pos);
    if mesh.indices.len() != 6 || b.pos != rect.right_top() || d.pos != rect.left_bottom() || !rect.is_positive() {
        return None;
    }
    let uv = Rect::from_min_max(a.uv, c.uv);
    let corners = |r: Rect| [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    let mut out = egui::Mesh::with_texture(mesh.texture_id);
    // Inner ring (opaque) then outer ring (transparent), both showing the edge pixels.
    let inner = rect.shrink(width / 2.0);
    let outer = rect.expand(width / 2.0);
    for (r, color) in [(inner, a.color), (outer, egui::Color32::TRANSPARENT)] {
        for (pos, uv) in corners(r).into_iter().zip(corners(uv)) {
            out.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
    }
    out.add_triangle(0, 1, 2);
    out.add_triangle(0, 2, 3);
    for k in 0..4 {
        let next = (k + 1) % 4;
        out.add_triangle(k, next, 4 + next);
        out.add_triangle(k, 4 + next, 4 + k);
    }
    Some(out)
}

/// The part of `mesh` inside `rect`: each triangle cut to it.
fn clip_mesh(mesh: &egui::Mesh, rect: Rect) -> egui::Mesh {
    use egui::epaint::Vertex;
    let lerp = |a: &Vertex, b: &Vertex, t: f32| Vertex { pos: a.pos.lerp(b.pos, t), uv: a.uv.lerp(b.uv, t), color: a.color };
    // Each side as: how far a point is inside it.
    let sides: [&dyn Fn(Pos2) -> f32; 4] =
        [&|p| p.x - rect.min.x, &|p| rect.max.x - p.x, &|p| p.y - rect.min.y, &|p| rect.max.y - p.y];
    let mut out = egui::Mesh::with_texture(mesh.texture_id);
    for tri in mesh.indices.chunks_exact(3) {
        let mut polygon: Vec<Vertex> = tri.iter().map(|&i| mesh.vertices[i as usize]).collect();
        for inside in sides {
            let input = std::mem::take(&mut polygon);
            for (k, a) in input.iter().enumerate() {
                let b = &input[(k + 1) % input.len()];
                let (da, db) = (inside(a.pos), inside(b.pos));
                if da >= 0.0 {
                    polygon.push(*a);
                }
                if (da >= 0.0) != (db >= 0.0) {
                    polygon.push(lerp(a, b, da / (da - db)));
                }
            }
            if polygon.is_empty() {
                break;
            }
        }
        if polygon.len() >= 3 {
            let first = out.vertices.len() as u32;
            out.vertices.extend(&polygon);
            for k in 1..polygon.len() as u32 - 1 {
                out.add_triangle(first, first + k, first + k + 1);
            }
        }
    }
    out
}

/// How `obj` shows turned, canvas pixels: its own turn, or for a blur its image's.
pub fn shown_turn(obj: &Object, objects: &[Object]) -> Turn {
    match obj.kind {
        Kind::Blur { image, .. } => objects.iter().find(|o| o.id == image).map_or(Turn::NONE, Object::turn),
        _ => obj.turn(),
    }
}

fn paint_unturned(painter: &Painter, obj: &Object, objects: &[Object], rect: Rect, to_screen_pos: impl Fn(Pos2) -> Pos2, scale: f32) {
    match &obj.kind {
        Kind::Image { texture, uv, .. } => {
            painter.image(texture.id(), snap_to_pixels(painter, rect), *uv, Color32::WHITE);
        }
        Kind::Blur { image, strength, brush, .. } => {
            if let Some(image) = objects.iter().find(|o| o.id == *image) {
                match brush {
                    Some(Brush { points, width }) => {
                        let points: Vec<Pos2> = points.iter().map(|p| obj.rect.lerp_inside(p.to_vec2())).collect();
                        let width = width * image.full_rect().map_or(0.0, |r| r.width());
                        paint_mosaic_brush(painter, image, &points, width, *strength, to_screen_pos);
                    }
                    None => paint_mosaic(painter, image, obj.rect, *strength, to_screen_pos),
                }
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

/// Paints `image` pixelated at `strength` under a stroke through `points` (canvas pixels),
/// `width` wide with round ends and joins; only where it overlaps the image's kept area.
pub fn paint_mosaic_brush(painter: &Painter, image: &Object, points: &[Pos2], width: f32, strength: BlurStrength, to_screen_pos: impl Fn(Pos2) -> Pos2) {
    let Kind::Image { texture, uv, mosaics, .. } = &image.kind else { return };
    let mosaic = &mosaics.textures[strength.index()];
    let ([w, h], [mw, mh]) = (texture.size(), mosaic.size());
    let block = mosaics.block * strength.blocks();
    let covered = Vec2::new(w as f32 / (mw * block) as f32, h as f32 / (mh * block) as f32);
    let full = uncropped_rect(image.rect, *uv);
    let image_min = to_screen_pos(image.rect.min);
    let snap = snap_to_pixels(painter, Rect::from_min_size(image_min, Vec2::ZERO)).min - image_min;
    // Each canvas point's place on screen and in the mosaic.
    let vertex = |p: Pos2| egui::epaint::Vertex {
        pos: to_screen_pos(p) + snap,
        uv: (((p - full.min) / full.size()) * covered).to_pos2(),
        color: Color32::WHITE,
    };
    // A disc at each point and a quad along each segment; they overlap, but all show the same
    // mosaic pixels, so that doesn't show.
    let radius = width / 2.0;
    let screen_radius = to_screen_pos(Pos2::new(radius, 0.0)).x - to_screen_pos(Pos2::ZERO).x;
    let segments = (screen_radius.sqrt() * 4.0).clamp(8.0, 64.0) as u32;
    let mut mesh = egui::Mesh::with_texture(mosaic.id());
    for &p in points {
        let center = mesh.vertices.len() as u32;
        mesh.vertices.push(vertex(p));
        for k in 0..segments {
            let angle = k as f32 / segments as f32 * std::f32::consts::TAU;
            mesh.vertices.push(vertex(p + Vec2::angled(angle) * radius));
            mesh.add_triangle(center, center + 1 + k, center + 1 + (k + 1) % segments);
        }
    }
    for pair in points.windows(2) {
        let normal = (pair[1] - pair[0]).normalized().rot90() * radius;
        if normal.any_nan() || normal == Vec2::ZERO {
            continue;
        }
        let i = mesh.vertices.len() as u32;
        for p in [pair[0] + normal, pair[0] - normal, pair[1] - normal, pair[1] + normal] {
            mesh.vertices.push(vertex(p));
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    let kept = Rect::from_min_max(to_screen_pos(image.rect.min), to_screen_pos(image.rect.max)).translate(snap);
    painter.with_clip_rect(painter.clip_rect().intersect(kept)).add(mesh);
}

/// The dashes of a line around a brush stroke through `points`, `width` wide: the edge of
/// everything within `width / 2` of its path. `dash` is a dash's length, in the same unit.
pub fn brush_outline(points: &[Pos2], width: f32, dash: f32) -> Vec<[Pos2; 2]> {
    let radius = width / 2.0;
    let Some(&first) = points.first() else { return vec![] };
    if !(radius > 0.0 && dash > 0.0) {
        return vec![];
    }
    // The stroke as segments (a lone point as a zero-length one), in a grid of `radius`-sized
    // cells, so each candidate edge is only tested against the segments near it.
    let segments: Vec<[Pos2; 2]> = if points.len() == 1 { vec![[first, first]] } else { points.windows(2).map(|s| [s[0], s[1]]).collect() };
    let cell = |p: Pos2| ((p.x / radius).floor() as i32, (p.y / radius).floor() as i32);
    let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
    for (i, [a, b]) in segments.iter().enumerate() {
        let (min, max) = (cell(a.min(*b)), cell(a.max(*b)));
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                grid.entry((x, y)).or_default().push(i);
            }
        }
    }
    // Candidate edges: each point's circle and each segment's two sides, cut into dash-long
    // pieces; every other piece is kept where both its ends are on the outer edge.
    let mut paths: Vec<Vec<Pos2>> = vec![];
    for &c in points {
        let n = ((std::f32::consts::TAU * radius / dash).ceil() as usize).max(8);
        paths.push((0..=n).map(|k| c + Vec2::angled(k as f32 / n as f32 * std::f32::consts::TAU) * radius).collect());
    }
    for &[a, b] in &segments {
        let along = b - a;
        let normal = along.normalized().rot90() * radius;
        if normal.any_nan() || along.length() < dash / 8.0 {
            continue;
        }
        let n = (along.length() / dash).ceil() as usize;
        for side in [normal, -normal] {
            paths.push((0..=n).map(|k| a + along * (k as f32 / n as f32) + side).collect());
        }
    }
    let inside = radius - dash / 8.0;
    let mut near: Vec<usize> = vec![];
    let mut dashes = vec![];
    for path in paths {
        let bounds = Rect::from_points(&path).expand(radius);
        let (min, max) = (cell(bounds.min), cell(bounds.max));
        near.clear();
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                near.extend(grid.get(&(x, y)).into_iter().flatten());
            }
        }
        near.sort_unstable();
        near.dedup();
        let outer = |p: Pos2| near.iter().all(|&i| crate::geometry::distance_to_segment(p, segments[i][0], segments[i][1]) >= inside);
        let outer: Vec<bool> = path.iter().map(|&p| outer(p)).collect();
        for k in (0..path.len().saturating_sub(1)).step_by(2) {
            if outer[k] && outer[k + 1] {
                dashes.push([path[k], path[k + 1]]);
            }
        }
    }
    dashes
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
