//! Style settings for new objects (style panel) and the canvas background.

use eframe::egui::{Align2, Color32, CornerRadius, Stroke, Visuals};

use crate::object::{ArrowHeads, BlurStrength, Outline, Shape};

/// Outline widths offered by the style panel (how far it reaches out), in canvas pixels.
pub const OUTLINE_WIDTHS: [f32; 3] = [2.0, 4.0, 6.0];

/// The automatic outline color around text, arrows and lines of `color`: black around white and other light
/// colors, white around the rest, so they stand out on any image.
pub fn outline_color(color: Color32) -> Color32 {
    let luma = 0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32;
    if luma > 160.0 { Color32::BLACK } else { Color32::WHITE }
}

/// Colors offered by the style panel; the first is the default.
pub const PALETTE: [(Color32, &str); 6] = [
    (Color32::BLACK, "Black"),
    (Color32::WHITE, "White"),
    (Color32::from_rgb(224, 49, 49), "Red"),
    (Color32::from_rgb(240, 140, 0), "Orange"),
    (Color32::from_rgb(47, 158, 68), "Green"),
    (Color32::from_rgb(25, 113, 194), "Blue"),
];
/// Line widths (pencil strokes, arrows and shape outlines) offered by the style panel, in canvas pixels.
pub const LINE_WIDTHS: [f32; 4] = [2.0, 3.0, 6.0, 10.0];
/// Blur brush widths offered by the style panel, in canvas pixels.
pub const BRUSH_WIDTHS: [f32; 3] = [16.0, 32.0, 64.0];
/// Font sizes offered by the style panel, in canvas pixels.
pub const FONT_SIZES: [f32; 4] = [16.0, 28.0, 44.0, 64.0];

/// Which part of the style panel is expanded.
#[derive(Clone, Copy, PartialEq)]
pub enum StyleSection {
    /// The canvas background (its button is in the toolbar).
    Background,
    Color,
    Size(SizeKind),
    /// Plain or hand-drawn pencil strokes.
    Pen,
    /// Rectangle, ellipse or diamond.
    Shape,
    /// Arrow or line (the Arrow tool draws both).
    ArrowKind,
    /// Box or brush (the Blur tool does both).
    BlurKind,
    /// What an arrow has at its start.
    StartHead,
    /// What an arrow has at its end.
    EndHead,
    /// Left, center or right.
    AlignX,
    /// Top, middle or bottom (text boxes).
    AlignY,
    Fill,
    /// None, or its color and width (text, arrows and lines).
    Outline,
}

/// Which size the style panel edits.
#[derive(Clone, Copy, PartialEq)]
pub enum SizeKind {
    /// Pencil strokes and arrows.
    Line,
    Font,
    /// The blur brush.
    Brush,
}

/// Color and sizes for new objects, set from the style panel. Remembered between launches;
/// fields missing from older settings get their defaults.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Style {
    /// For strokes, arrows, lines and shapes.
    pub color: Color32,
    /// For text, kept apart from `color` since text often sits on a background of its own.
    pub text_color: Color32,
    pub line_width: f32,
    pub font_px: f32,
    /// For pencil strokes.
    pub hand_drawn: bool,
    /// For arrows.
    pub arrow_heads: ArrowHeads,
    /// Whether the Arrow tool draws lines (no heads) instead of arrows.
    pub line: bool,
    /// For the Shape tool.
    pub shape: Shape,
    /// For blurs.
    pub blur: BlurStrength,
    /// Whether the Blur tool paints with a brush instead of dragging a box.
    pub blur_brush: bool,
    /// The blur brush's width.
    pub brush_width: f32,
    /// For text boxes.
    pub align: Align2,
    /// For text boxes and shapes; `None` is transparent (shapes are outline only).
    pub fill: Option<Color32>,
    /// Whether shapes are outlined.
    pub border: bool,
    /// For text, arrows and lines.
    pub outline: Outline,
}

impl Default for Style {
    fn default() -> Self {
        Self { color: PALETTE[0].0, text_color: PALETTE[0].0, line_width: LINE_WIDTHS[1], font_px: FONT_SIZES[1], hand_drawn: false, arrow_heads: ArrowHeads::default(), line: false, shape: Shape::default(), blur: BlurStrength::default(), blur_brush: false, brush_width: BRUSH_WIDTHS[1], align: Align2::LEFT_TOP, fill: None, border: true, outline: Outline::default() }
    }
}

impl Style {
    /// Like `Object::keep_visible`, for new shapes.
    pub fn keep_shapes_visible(&mut self, border_changed: bool) {
        if !self.border && self.fill.is_none() {
            if border_changed {
                self.fill = Some(self.color);
            } else {
                self.border = true;
            }
        }
    }

    pub fn size_mut(&mut self, kind: SizeKind) -> &mut f32 {
        match kind {
            SizeKind::Line => &mut self.line_width,
            SizeKind::Font => &mut self.font_px,
            SizeKind::Brush => &mut self.brush_width,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Background {
    Transparent,
    #[default]
    White,
    Black,
}

impl Background {
    /// `None` for transparent.
    pub fn color(self) -> Option<Color32> {
        match self {
            Background::Transparent => None,
            Background::White => Some(Color32::WHITE),
            Background::Black => Some(Color32::BLACK),
        }
    }

    /// The default drawing color that shows on this background (transparent counts as light).
    pub fn ink(self) -> Color32 {
        match self {
            Background::Transparent | Background::White => Color32::BLACK,
            Background::Black => Color32::WHITE,
        }
    }
}

/// Selected toolbar and style panel buttons.
const ACCENT: Color32 = Color32::from_rgb(37, 99, 235);

/// The look of the toolbar and style panel, which float on the canvas: light on a white or
/// transparent canvas, dark on a black one.
pub fn canvas_ui_visuals(background: Background) -> Visuals {
    let (mut visuals, fill, border, hover, text) = match background {
        Background::Transparent | Background::White => (
            Visuals::light(),
            Color32::WHITE,
            Color32::from_rgb(226, 232, 240),
            Color32::from_rgb(241, 245, 249),
            Color32::from_rgb(30, 41, 59),
        ),
        Background::Black => (
            Visuals::dark(),
            Color32::from_rgb(39, 42, 48),
            Color32::from_rgb(63, 68, 77),
            Color32::from_rgb(58, 63, 72),
            Color32::from_rgb(226, 232, 240),
        ),
    };
    visuals.window_fill = fill;
    visuals.window_stroke = Stroke::new(1.0, border);
    visuals.menu_corner_radius = CornerRadius::same(12);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    let widgets = &mut visuals.widgets;
    for w in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        w.fg_stroke.color = text;
        w.corner_radius = CornerRadius::same(8);
    }
    widgets.hovered.weak_bg_fill = hover;
    widgets.hovered.bg_stroke = Stroke::NONE;
    widgets.active.weak_bg_fill = hover;
    widgets.active.bg_stroke = Stroke::NONE;
    visuals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_contrast_with_every_palette_color() {
        let outlines: Vec<Color32> = PALETTE.iter().map(|(color, _)| outline_color(*color)).collect();
        let [black, white] = [Color32::BLACK, Color32::WHITE];
        assert_eq!(outlines, [white, black, white, white, white, white]);
    }
}
