//! The Blur tool: pixelated rectangles attached to images.

use eframe::egui::{self, PointerButton, Pos2, Rect, Vec2};

use super::{DeerawApp, Drawing, Notice, Tool};
use crate::geometry::{MIN_SIZE, Turn, crop_uv, uncropped_rect};
use crate::mosaic::{load_mosaics, source_block};
use crate::object::{Brush, Kind, Object};

/// A brush blur's dashed outline, in canvas pixels, and the stroke and dash length it was worked
/// out for; see `paint_brush_outlines`.
pub(super) struct BrushOutline {
    points: Vec<Pos2>,
    width: f32,
    dash: f32,
    dashes: Vec<[Pos2; 2]>,
    shadow: Vec<[Pos2; 2]>,
}

impl DeerawApp {
    /// Drag a box over (part of) an image to blur that part of it. It can start outside: it
    /// blurs the first image the box touches (the topmost, if it touches several at once).
    /// A box that never touches an image just says so.
    /// Existing blurs can be selected, moved and resized as with Select; clicking empty canvas
    /// deselects and goes back to Select.
    pub(super) fn blur_tool(&mut self, background: &egui::Response, to_canvas: impl Fn(Pos2) -> Pos2) {
        if background.clicked() {
            self.selected.clear();
            self.tool = Tool::Select;
        }
        let pointer = background.interact_pointer_pos().map(&to_canvas);
        if self.style.blur_brush {
            self.brush_tool(background, pointer, to_canvas);
            return;
        }
        if let (true, Some(p)) = (background.drag_started_by(PointerButton::Primary), pointer) {
            let origin = background.ctx.input(|i| i.pointer.press_origin()).map_or(p, &to_canvas);
            self.drawing = Some(Drawing::Blur(None, origin, p));
            self.blur_from_select = false;
        }
        if let (true, Some(p), Some(Drawing::Blur(image, start, end))) =
            (background.dragged_by(PointerButton::Primary), pointer, &mut self.drawing)
        {
            *end = p;
            if image.is_none() {
                *image = image_touching(&self.objects, Rect::from_two_pos(*start, p));
            }
        }
        if background.drag_stopped() {
            if let Some(Drawing::Blur(None, ..)) = self.drawing {
                let (pos, now) = background.ctx.input(|i| (i.pointer.hover_pos(), i.time));
                self.notice = Some(Notice { text: "Blur works on images: drag over one".into(), pos, shown_at: now });
            }
            self.finish_drawing();
        }
    }

    /// Brush mode: paint over (part of) an image to blur under the stroke. As with the box, the
    /// stroke may start outside: it blurs the first image it touches.
    fn brush_tool(&mut self, background: &egui::Response, pointer: Option<Pos2>, to_canvas: impl Fn(Pos2) -> Pos2) {
        let radius = self.style.brush_width / 2.0;
        if let (true, Some(p)) = (background.drag_started_by(PointerButton::Primary), pointer) {
            let origin = background.ctx.input(|i| i.pointer.press_origin()).map_or(p, &to_canvas);
            self.drawing = Some(Drawing::BlurBrush(None, vec![origin]));
            self.blur_from_select = false;
        }
        if let (true, Some(p), Some(Drawing::BlurBrush(image, points))) =
            (background.dragged_by(PointerButton::Primary), pointer, &mut self.drawing)
        {
            // Close points add nothing but triangles.
            if points.last().is_none_or(|last| last.distance(p) >= radius / 4.0) {
                points.push(p);
            }
            if image.is_none() {
                *image = image_touching(&self.objects, Rect::from_center_size(p, Vec2::splat(2.0 * radius)));
            }
        }
        if background.drag_stopped() {
            if let Some(Drawing::BlurBrush(None, ..)) = self.drawing {
                let (pos, now) = background.ctx.input(|i| (i.pointer.hover_pos(), i.time));
                self.notice = Some(Notice { text: "Blur works on images: paint over one".into(), pos, shown_at: now });
            }
            self.finish_drawing();
        }
    }

    /// Adds a brush blur along `points` (canvas pixels), `width` wide, right above `image`,
    /// and selects it. Its rect is the stroke's bounds, cut to the image's kept area.
    pub(super) fn add_brush_blur(&mut self, image: u64, points: &[Pos2], width: f32) {
        let Some(index) = self.objects.iter().position(|o| o.id == image) else { return };
        let Kind::Image { uv, .. } = self.objects[index].kind else { return };
        let Some(&first) = points.first() else { return };
        let bounds = points.iter().fold(Rect::from_min_max(first, first), |r, &p| r.union(Rect::from_min_max(p, p)));
        let rect = bounds.expand(width / 2.0).intersect(self.objects[index].rect);
        if rect.width().min(rect.height()) < MIN_SIZE {
            return;
        }
        let full = uncropped_rect(self.objects[index].rect, uv);
        let area = crop_uv(full, rect);
        let points = points.iter().map(|&p| ((p - rect.min) / rect.size()).to_pos2()).collect();
        let brush = Some(Brush { points, width: width / full.width() });
        let id = self.next_id;
        self.next_id += 1;
        let kind = Kind::Blur { image, area, strength: self.style.blur, brush };
        self.objects.insert(index + 1, Object { id, rect, aspect: rect.aspect_ratio(), angle: 0.0, kind });
        self.selected = vec![id];
    }

    /// Adds a blur of `rect` (canvas pixels, cut to the image's kept area) right above `image`,
    /// so annotations on the image stay on top, and selects it.
    pub(super) fn add_blur(&mut self, image: u64, rect: Rect) {
        let Some(index) = self.objects.iter().position(|o| o.id == image) else { return };
        let Kind::Image { uv, .. } = self.objects[index].kind else { return };
        let rect = rect.intersect(self.objects[index].rect);
        if rect.width().min(rect.height()) < MIN_SIZE {
            return;
        }
        let area = crop_uv(uncropped_rect(self.objects[index].rect, uv), rect);
        let id = self.next_id;
        self.next_id += 1;
        self.objects.insert(index + 1, Object { id, rect, aspect: rect.aspect_ratio(), angle: 0.0, kind: Kind::Blur { image, area, strength: self.style.blur, brush: None } });
        self.selected = vec![id];
    }

    /// Moves blurs onto their images' current place (`rect` from `area`). Blurs whose image is
    /// gone stay where they are.
    pub(super) fn follow_blurs(&mut self) {
        for i in 0..self.objects.len() {
            let Kind::Blur { image, area, .. } = self.objects[i].kind else { continue };
            let Some(full) = self.full_image_rect(image) else { continue };
            self.objects[i].rect = Rect::from_min_max(full.lerp_inside(area.min.to_vec2()), full.lerp_inside(area.max.to_vec2()));
        }
    }

    /// After the selected blurs were moved or resized: their `area` from their `rect`, so
    /// `follow_blurs` keeps them there.
    pub(super) fn update_blur_areas(&mut self) {
        for i in 0..self.objects.len() {
            let Kind::Blur { image, .. } = self.objects[i].kind else { continue };
            if !self.selected.contains(&self.objects[i].id) {
                continue;
            }
            let Some(full) = self.full_image_rect(image) else { continue };
            let rect = self.objects[i].rect;
            if let Kind::Blur { area, .. } = &mut self.objects[i].kind {
                *area = crop_uv(full, rect);
            }
        }
    }

    /// Rebuilds the mosaics of images with blurs whose size changed, so blocks stay
    /// `mosaic::BLOCK` canvas pixels however the image is scaled. Not while a button is held
    /// (mid-resize the old blocks just scale along), so it runs once per resize, before that
    /// step is recorded for undo.
    pub(super) fn update_mosaics(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let blurred: Vec<u64> = self.objects.iter().filter_map(|o| o.blurred_image()).collect();
        for obj in self.objects.iter_mut().filter(|o| blurred.contains(&o.id)) {
            let Kind::Image { texture, uv, pixels, mosaics } = &mut obj.kind else { continue };
            let scale = obj.rect.width() / (uv.width() * texture.size()[0] as f32);
            let block = source_block(scale);
            if block != mosaics.block {
                *mosaics = load_mosaics(ctx, &format!("mosaic-{}", obj.id), &pixels.0, block);
            }
        }
    }

    /// A brush blur's stroke: its points and width, in canvas pixels.
    pub(super) fn brush_stroke(&self, obj: &Object) -> Option<(Vec<Pos2>, f32)> {
        let Kind::Blur { image, brush: Some(brush), .. } = &obj.kind else { return None };
        let full = self.full_image_rect(*image)?;
        Some((brush.points.iter().map(|p| obj.rect.lerp_inside(p.to_vec2())).collect(), brush.width * full.width()))
    }

    /// Dashed outlines around brush blurs: the selected ones, and with the Blur tool all of them
    /// (fainter), so it's clear what's blurred where. Worked out in canvas pixels and kept in
    /// `brush_outlines` until the stroke or the zoom changes.
    pub(super) fn paint_brush_outlines(&mut self, painter: &egui::Painter, to_screen_pos: impl Fn(Pos2) -> Pos2, scale: f32) {
        const DASH: f32 = 4.0;
        let mut shown = vec![];
        let mut shapes = vec![];
        for obj in &self.objects {
            let selected = self.selected.contains(&obj.id);
            if !selected && self.tool != Tool::Blur {
                continue;
            }
            let Some((points, width)) = self.brush_stroke(obj) else { continue };
            let dash = DASH / scale;
            let cached = self.brush_outlines.get(&obj.id).is_some_and(|c| c.points == points && c.width == width && c.dash == dash);
            if !cached {
                let dashes = crate::paint::brush_outline(&points, width, dash);
                // A dark edge just outside, so the light outline shows on light images too.
                let shadow = crate::paint::brush_outline(&points, width + 2.0 / scale, dash);
                self.brush_outlines.insert(obj.id, BrushOutline { points, width, dash, dashes, shadow });
            }
            shown.push(obj.id);
            let outline = &self.brush_outlines[&obj.id];
            let turn = obj.blurred_image().map_or(Turn::NONE, |i| self.image_turn(i));
            let to_screen_pos = |p| to_screen_pos(turn.apply(p));
            let mut add = |dashes: &[[Pos2; 2]], color| {
                let stroke = egui::Stroke::new(1.5, color);
                shapes.extend(dashes.iter().map(|&[a, b]| egui::Shape::line_segment([to_screen_pos(a), to_screen_pos(b)], stroke)));
            };
            if !selected {
                add(&outline.shadow, egui::Color32::from_black_alpha(100));
            }
            add(&outline.dashes, if selected { super::SELECTION_COLOR } else { egui::Color32::from_white_alpha(160) });
        }
        self.brush_outlines.retain(|id, _| shown.contains(id));
        painter.extend(shapes);
    }

    /// How image `id` is turned (none if it's gone).
    pub(super) fn image_turn(&self, id: u64) -> Turn {
        self.objects.iter().find(|o| o.id == id).map_or(Turn::NONE, Object::turn)
    }

    /// Where image `id`'s whole, uncropped texture is (canvas pixels).
    fn full_image_rect(&self, id: u64) -> Option<Rect> {
        self.objects.iter().find_map(|o| match o.kind {
            Kind::Image { uv, .. } if o.id == id => Some(uncropped_rect(o.rect, uv)),
            _ => None,
        })
    }
}

/// The topmost image overlapping `rect` (canvas pixels).
fn image_touching(objects: &[Object], rect: Rect) -> Option<u64> {
    objects.iter().rev().find(|o| matches!(o.kind, Kind::Image { .. }) && o.bounds().intersects(rect)).map(|o| o.id)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::{ColorImage, Vec2};

    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    #[test]
    fn blurs_stay_on_their_image() {
        let ctx = egui::Context::default();
        let mut app = DeerawApp::default();
        app.add_image(&ctx, Arc::new(ColorImage::filled([100, 50], egui::Color32::RED)), Pos2::new(50.0, 25.0));
        let image = app.objects[0].id;
        // Cut to the image.
        app.add_blur(image, rect(50.0, 10.0, 200.0, 20.0));
        let blur = app.objects[1].id;
        assert_eq!(app.objects[1].rect, rect(50.0, 10.0, 100.0, 20.0));

        // The image moves and doubles in size: the blur goes along.
        app.objects[0].rect = rect(100.0, 100.0, 300.0, 200.0);
        app.follow_blurs();
        assert_eq!(app.objects[1].rect, rect(200.0, 120.0, 300.0, 140.0));

        // The blur itself moves: it stays where it was put.
        app.selected = vec![blur];
        app.objects[1].translate(Vec2::new(-50.0, 0.0));
        app.update_blur_areas();
        app.follow_blurs();
        assert_eq!(app.objects[1].rect, rect(150.0, 120.0, 250.0, 140.0));

        // Not on an image, or too small: nothing.
        app.add_blur(image, rect(0.0, 0.0, 10.0, 10.0));
        app.add_blur(image, rect(110.0, 110.0, 112.0, 150.0));
        assert_eq!(app.objects.len(), 2);

        // A drag from outside picks the image once it's reached.
        assert_eq!(image_touching(&app.objects, rect(0.0, 0.0, 90.0, 90.0)), None);
        assert_eq!(image_touching(&app.objects, rect(0.0, 0.0, 120.0, 120.0)), Some(image));

        // The image is now twice its size: its blocks get half as many source pixels.
        app.update_mosaics(&ctx);
        let Kind::Image { mosaics, .. } = &app.objects[0].kind else { panic!() };
        assert_eq!(mosaics.block, 6);

        // Deleting the image deletes its blur.
        app.selected = vec![image];
        app.delete_selected();
        assert!(app.objects.is_empty());
    }

    #[test]
    fn brush_blurs_follow_their_image() {
        let ctx = egui::Context::default();
        let mut app = DeerawApp::default();
        app.add_image(&ctx, Arc::new(ColorImage::filled([100, 50], egui::Color32::RED)), Pos2::new(50.0, 25.0));
        let image = app.objects[0].id;
        // From (10, 25) to (90, 25), 20 wide: cut to the image's top and bottom.
        app.add_brush_blur(image, &[Pos2::new(10.0, 25.0), Pos2::new(90.0, 25.0)], 20.0);
        assert_eq!(app.objects[1].rect, rect(0.0, 15.0, 100.0, 35.0));
        let Kind::Blur { brush: Some(brush), .. } = &app.objects[1].kind else { panic!() };
        assert_eq!(brush.points, [Pos2::new(0.1, 0.5), Pos2::new(0.9, 0.5)]);
        assert_eq!(brush.width, 0.2);

        // The image doubles in size: so does the stroke's box.
        app.objects[0].rect = rect(0.0, 0.0, 200.0, 100.0);
        app.follow_blurs();
        let r = app.objects[1].rect;
        assert!(r.min.distance(Pos2::new(0.0, 30.0)) < 1e-3 && r.max.distance(Pos2::new(200.0, 70.0)) < 1e-3, "{r:?}");

        // A stroke that only grazes the image is too thin to keep.
        app.add_brush_blur(image, &[Pos2::new(-15.0, 50.0)], 20.0);
        assert_eq!(app.objects.len(), 2);
    }
}
