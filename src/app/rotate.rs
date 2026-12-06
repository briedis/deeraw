//! Rotating an image a quarter turn, with its blurs, pinned arrows and what's on it.

use std::sync::Arc;

use eframe::egui::{self, ColorImage, Pos2, Rect, Vec2};

use super::DeerawApp;
use super::files::image_kind;
use crate::object::{Kind, Side};

/// Which way a quarter turn goes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Turn {
    Left,
    Right,
}

impl Turn {
    /// A point in 0..1 of a rect, after the rect turns.
    fn unit(self, p: Pos2) -> Pos2 {
        match self {
            Turn::Right => Pos2::new(1.0 - p.y, p.x),
            Turn::Left => Pos2::new(p.y, 1.0 - p.x),
        }
    }

    /// A rect in 0..1 of a rect, after the rect turns.
    fn unit_rect(self, r: Rect) -> Rect {
        Rect::from_two_pos(self.unit(r.min), self.unit(r.max))
    }

    /// A canvas point, turned around `center`.
    fn around(self, center: Pos2, p: Pos2) -> Pos2 {
        let d = p - center;
        center + match self {
            Turn::Right => Vec2::new(-d.y, d.x),
            Turn::Left => Vec2::new(d.y, -d.x),
        }
    }

    /// A canvas rect, turned around `center`.
    fn around_rect(self, center: Pos2, r: Rect) -> Rect {
        Rect::from_two_pos(self.around(center, r.min), self.around(center, r.max))
    }
}

/// `image`'s pixels turned a quarter.
fn turn_pixels(image: &ColorImage, turn: Turn) -> ColorImage {
    let [w, h] = image.size;
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..w {
        for x in 0..h {
            let (sx, sy) = match turn {
                Turn::Right => (y, h - 1 - x),
                Turn::Left => (w - 1 - y, x),
            };
            pixels.push(image.pixels[sy * w + sx]);
        }
    }
    ColorImage::new([h, w], pixels)
}

impl DeerawApp {
    /// Turns the selected image a quarter around its center. Its blurs and arrows pinned to spots
    /// on it stay on the same pixels, and the objects on it (`riders`) turn along: arrows, strokes
    /// and shapes fully, text and images only move.
    pub(super) fn rotate_selected_image(&mut self, ctx: &egui::Context, turn: Turn) {
        let Some(id) = self.selected_image() else { return };
        let riders = self.riders();
        let Some(index) = self.objects.iter().position(|o| o.id == id) else { return };
        let obj = &self.objects[index];
        let Kind::Image { uv, pixels, .. } = &obj.kind else { return };
        let full = obj.full_rect().unwrap_or(obj.rect);
        let brush_scale = full.width() / full.height();
        let center = obj.rect.center();
        let image = Arc::new(turn_pixels(&pixels.0, turn));
        let kind = image_kind(ctx, image, turn.unit_rect(*uv), id);
        let obj = &mut self.objects[index];
        obj.rect = turn.around_rect(center, obj.rect);
        obj.aspect = 1.0 / obj.aspect;
        obj.kind = kind;

        for obj in &mut self.objects {
            let rider = riders.contains(&obj.id);
            match &mut obj.kind {
                Kind::Blur { image, area, brush, .. } if *image == id => {
                    *area = turn.unit_rect(*area);
                    if let Some(brush) = brush {
                        brush.points.iter_mut().for_each(|p| *p = turn.unit(*p));
                        brush.width *= brush_scale;
                    }
                }
                Kind::Arrow { start, end, bindings, .. } => {
                    for binding in bindings.iter_mut().flatten() {
                        if let (true, Side::Point(p)) = (binding.id == id, &mut binding.side) {
                            *p = turn.unit(*p);
                        }
                    }
                    if rider {
                        *start = turn.around(center, *start);
                        *end = turn.around(center, *end);
                        obj.rect = turn.around_rect(center, obj.rect);
                    }
                }
                Kind::Stroke { points, .. } if rider => {
                    points.iter_mut().for_each(|p| *p = turn.unit(*p));
                    obj.rect = turn.around_rect(center, obj.rect);
                    obj.aspect = 1.0 / obj.aspect;
                }
                Kind::Shape { .. } if rider => {
                    obj.rect = turn.around_rect(center, obj.rect);
                    obj.aspect = 1.0 / obj.aspect;
                }
                Kind::Text { .. } | Kind::Image { .. } if rider => {
                    let moved = turn.around(center, obj.rect.center());
                    obj.rect = obj.rect.translate(moved - obj.rect.center());
                }
                _ => {}
            }
        }
        self.follow_blurs();
        self.follow_bindings();
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Color32;

    use super::*;

    #[test]
    fn turning_pixels_matches_turning_unit_points() {
        // 3 × 2, each pixel's red is its index.
        let pixels = (0..6).map(|i| Color32::from_rgb(i, 0, 0)).collect();
        let image = ColorImage::new([3, 2], pixels);
        for turn in [Turn::Left, Turn::Right] {
            let turned = turn_pixels(&image, turn);
            assert_eq!(turned.size, [2, 3]);
            for (i, p) in image.pixels.iter().enumerate() {
                let center = Pos2::new((i % 3) as f32 + 0.5, (i / 3) as f32 + 0.5);
                let to = turn.unit(Pos2::new(center.x / 3.0, center.y / 2.0));
                let (x, y) = ((to.x * 2.0) as usize, (to.y * 3.0) as usize);
                assert_eq!(turned.pixels[y * 2 + x], *p, "{turn:?} pixel {i}");
            }
        }
    }

    #[test]
    fn four_turns_come_back() {
        let r = Rect::from_min_max(Pos2::new(0.1, 0.2), Pos2::new(0.5, 0.9));
        let c = Pos2::new(3.0, 4.0);
        let canvas = Rect::from_min_max(Pos2::new(1.0, 2.0), Pos2::new(7.0, 5.0));
        for turn in [Turn::Left, Turn::Right] {
            let (mut u, mut v) = (r, canvas);
            for _ in 0..4 {
                u = turn.unit_rect(u);
                v = turn.around_rect(c, v);
            }
            assert!((u.min - r.min).length() < 1e-5 && (u.max - r.max).length() < 1e-5);
            assert!((v.min - canvas.min).length() < 1e-4 && (v.max - canvas.max).length() < 1e-4);
        }
    }
}
