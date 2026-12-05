//! UI around the canvas: layers panel, toolbar, style panel and the corner controls.

use eframe::egui::{self, Align2, Color32, CursorIcon, Pos2, Rect, Sense, Vec2};

use super::{DeerawApp, Tool};
use crate::export::bounds;
use crate::geometry::pan_for_zoom;
use crate::object::{ArrowHeads, BlurStrength, Head, Kind, Outline, Shape};
use crate::style::{BRUSH_WIDTHS, Background, FONT_SIZES, LINE_WIDTHS, OUTLINE_WIDTHS, PALETTE, SizeKind, StyleSection, canvas_ui_visuals};
use crate::widgets::{Icon, auto_color_button, align_x_button, align_y_button, arrow_head_button, align_name, blur_button, color_swatch, color_swatch_sized, icon_button, no_border_button, outline_button, pen_button, pressed, shortcut_text, size_button};

/// How long a notice shows, in seconds, including its fade-out.
const NOTICE_SECONDS: f64 = 2.5;
const NOTICE_FADE: f64 = 0.5;
/// Between the toolbar, the style panel and the options above it, in points.
const STACK_GAP: f32 = 6.0;
/// Toolbar icons, in points.
const TOOLBAR_ICON_SIZE: f32 = 24.0;

impl DeerawApp {
    pub(super) fn layers_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Layers");
        ui.separator();
        if self.objects.is_empty() {
            ui.weak("Paste an image with Ctrl+V,\nor draw with the tools below");
        }
        let mut clicked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Topmost first, like most layer panels.
            for obj in self.objects.iter().rev() {
                let selected = self.selected.contains(&obj.id);
                let response = ui.selectable_label(selected, obj.name());
                if response.clicked() {
                    clicked = Some(obj.id);
                }
                let r = obj.rect;
                let mut info = format!(
                    "pos {:.0}, {:.0}  size {:.0}×{:.0}",
                    r.min.x,
                    r.min.y,
                    r.width(),
                    r.height()
                );
                match &obj.kind {
                    Kind::Image { texture, uv, .. } => {
                        let [w, h] = texture.size();
                        info += &format!("\nsource {w}×{h}");
                        if *uv != Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)) {
                            let crop = uv.size() * Vec2::new(w as f32, h as f32);
                            info += &format!(", cropped to {:.0}×{:.0}", crop.x, crop.y);
                        }
                    }
                    Kind::Stroke { points, width, hand_drawn, .. } => {
                        let pen = if *hand_drawn { ", hand-drawn" } else { "" };
                        info += &format!("\n{} points, width {width:.0}px{pen}", points.len())
                    }
                    Kind::Shape { width, border, fill, .. } => {
                        let border = if *border { format!("width {width:.0}px") } else { "no border".to_owned() };
                        info += &format!("\n{border}, {}", fill_name(*fill));
                    }
                    Kind::Text { font_px, align, frame, .. } => {
                        info += &format!("\nfont {font_px:.0}px, {}", align_name(*align));
                        if frame.is_some() {
                            info += ", box";
                        }
                    }
                    Kind::Arrow { width, heads, bindings, .. } => {
                        info += &format!("\nwidth {width:.0}px");
                        if let Some(heads) = heads {
                            info += &format!(", heads {} / {}", heads.start.name(), heads.end.name());
                        }
                        for (end, binding) in ["start", "end"].iter().zip(bindings) {
                            if let Some(b) = binding {
                                info += &format!(", {end} on #{} {:?}", b.id, b.side);
                            }
                        }
                    }
                    Kind::Blur { image, strength, .. } => info += &format!("\n{}, on image #{image}", strength.name()),
                }
                ui.weak(info);
            }
        });
        if let Some(id) = clicked {
            let ctrl = ui.input(|i| i.modifiers.command);
            self.click_select(id, ctrl);
        }
    }

    /// The current notice, next to where the pointer was (or at the canvas center), for
    /// `NOTICE_SECONDS`, fading out at the end.
    pub(super) fn notice(&mut self, ui: &egui::Ui, canvas_rect: Rect) {
        let Some(notice) = &self.notice else { return };
        let age = ui.input(|i| i.time) - notice.shown_at;
        if age > NOTICE_SECONDS {
            self.notice = None;
            return;
        }
        let opacity = ((NOTICE_SECONDS - age) / NOTICE_FADE).min(1.0) as f32;
        let pos = notice.pos.filter(|p| canvas_rect.contains(*p)).unwrap_or(canvas_rect.center());
        egui::Area::new(egui::Id::unique("notice"))
            .fixed_pos(pos + Vec2::new(16.0, 16.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                ui.set_opacity(opacity);
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(&notice.text));
            });
        ui.ctx().request_repaint();
    }

    /// The window title shows the size of the drawing, from the objects' rects, so a copy
    /// (trimmed to visible pixels) can come out a little smaller.
    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let title = match bounds(&self.objects) {
            Some(bounds) => {
                let size = bounds.size().ceil();
                format!("Deeraw ({} × {})", size.x, size.y)
            }
            None => "Deeraw".to_owned(),
        };
        if self.title.as_ref() != Some(&title) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = Some(title);
        }
    }

    /// The current canvas background; clicking it opens the others above it.
    fn background_button(&mut self, ui: &mut egui::Ui) {
        let name = match self.background {
            Background::Transparent => "Canvas background: transparent",
            Background::White => "Canvas background: white",
            Background::Black => "Canvas background: black",
        };
        let button = Vec2::splat(TOOLBAR_ICON_SIZE) + Vec2::new(12.0, 8.0);
        let color = self.background.color();
        self.style_toggle(ui, StyleSection::Background, |ui, open| {
            let response = color_swatch_sized(ui, open, name, color, button, 18.0);
            pressed(ui, &response)
        });
    }

    /// The canvas backgrounds to pick from; true when one was clicked.
    fn background_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let mut clicked_any = false;
        for (background, name) in [
                (Background::Transparent, "Transparent background"),
            (Background::White, "White background"),
            (Background::Black, "Black background"),
        ] {
            if color_swatch(ui, self.background == background, name, background.color()) {
                self.set_background(background);
                clicked_any = true;
            }
        }
        clicked_any
    }

    /// Just above the toolbar, centered above the current tool (with Select, the tool that draws
    /// the first selected object): the current color and line width / font size. Clicking either
    /// expands its options upwards, centered above that button (as does the toolbar's background
    /// swatch, above this panel if it's shown). With a drawing tool it sets the style of new objects; with
    /// the Select tool it restyles the selected objects, each setting only those that have it
    /// (a mix of strokes and text shows both a line width and a font size).
    pub(super) fn style_panel(&mut self, ui: &egui::Ui, toolbar: Rect) {
        let targets: Vec<usize> = match self.tool {
            Tool::Select => (0..self.objects.len()).filter(|&i| self.selected.contains(&self.objects[i].id)).collect(),
            // The Blur tool also edits the selected blurs.
            Tool::Blur => (0..self.objects.len())
                .filter(|&i| self.selected.contains(&self.objects[i].id) && self.objects[i].blur_strength_mut().is_some())
                .collect(),
            // A drawing tool also restyles the selected objects it draws (such as the one just drawn),
            // and the Text tool the text being typed.
            tool => (0..self.objects.len())
                .filter(|&i| {
                    let obj = &self.objects[i];
                    self.editing == Some(obj.id) || (self.selected.contains(&obj.id) && drawing_tool(&obj.kind) == Some(tool))
                })
                .collect(),
        };
        let (show_color, size_kinds) = match self.tool {
            Tool::Pencil | Tool::Arrow | Tool::Shape => (true, vec![SizeKind::Line]),
            Tool::Blur => (false, if self.style.blur_brush { vec![SizeKind::Brush] } else { vec![] }),
            Tool::Text => (true, vec![SizeKind::Font]),
            Tool::Select => {
                let kinds: Vec<SizeKind> = targets.iter().filter_map(|&i| self.objects[i].size_mut().map(|(k, _)| k)).collect();
                let size_kinds = [SizeKind::Line, SizeKind::Font].into_iter().filter(|k| kinds.contains(k)).collect();
                (!kinds.is_empty(), size_kinds)
            }
        };
        // Text has its own default color. With Select, which defaults a picked color sets.
        let is_text = |i: usize| matches!(self.objects[i].kind, Kind::Text { .. });
        let (for_text, for_lines) = match self.tool {
            Tool::Text => (true, false),
            Tool::Select => (targets.iter().any(|&i| is_text(i)), targets.iter().any(|&i| !is_text(i))),
            _ => (false, true),
        };
        // Current values: the first selected object that has the setting, else the defaults.
        let color = targets
            .iter()
            .find_map(|&i| self.objects[i].color_mut().map(|c| *c))
            .unwrap_or(if for_lines { self.style.color } else { self.style.text_color });
        let sizes: Vec<(SizeKind, f32)> = size_kinds
            .iter()
            .map(|&kind| {
                let size = targets.iter().find_map(|&i| match self.objects[i].size_mut() {
                    Some((k, size)) if k == kind => Some(*size),
                    _ => None,
                });
                (kind, size.unwrap_or(*self.style.size_mut(kind)))
            })
            .collect();
        let show_pen = match self.tool {
            Tool::Pencil => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].hand_drawn_mut().is_some()),
            _ => false,
        };
        let hand_drawn = targets
            .iter()
            .find_map(|&i| self.objects[i].hand_drawn_mut().map(|h| *h))
            .unwrap_or(self.style.hand_drawn);
        let is_arrow = |i: usize| matches!(self.objects[i].kind, Kind::Arrow { .. });
        let show_arrow_kind = match self.tool {
            Tool::Arrow => true,
            Tool::Select => targets.iter().any(|&i| is_arrow(i)),
            _ => false,
        };
        let line = targets
            .iter()
            .find_map(|&i| match self.objects[i].kind {
                Kind::Arrow { heads, .. } => Some(heads.is_none()),
                _ => None,
            })
            .unwrap_or(self.style.line);
        let show_heads = match self.tool {
            Tool::Arrow => !self.style.line,
            Tool::Select => targets.iter().any(|&i| self.objects[i].arrow_heads_mut().is_some()),
            _ => false,
        };
        let heads = targets
            .iter()
            .find_map(|&i| self.objects[i].arrow_heads_mut().map(|h| *h))
            .unwrap_or(self.style.arrow_heads);
        let show_outline = match self.tool {
            Tool::Arrow | Tool::Text => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].outline_mut().is_some()),
            _ => false,
        };
        let outline = targets
            .iter()
            .find_map(|&i| self.objects[i].outline_mut().map(|o| *o))
            .unwrap_or(self.style.outline);
        let show_align = match self.tool {
            Tool::Text => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].align_mut().is_some()),
            _ => false,
        };
        let align = targets
            .iter()
            .find_map(|&i| self.objects[i].align_mut().map(|a| *a))
            .unwrap_or(self.style.align);
        // Vertical alignment is for text boxes: not shown when the targets are only inline text.
        let text_with = |boxed: bool| targets.iter().any(|&i| matches!(&self.objects[i].kind, Kind::Text { frame, .. } if frame.is_some() == boxed));
        let show_align_y = show_align && (text_with(true) || !text_with(false));
        let show_shape = match self.tool {
            Tool::Shape => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].shape_mut().is_some()),
            _ => false,
        };
        let shape = targets
            .iter()
            .find_map(|&i| self.objects[i].shape_mut().map(|s| *s))
            .unwrap_or(self.style.shape);
        // Shapes' line width section also offers no border.
        let show_border = match self.tool {
            Tool::Shape => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].border_mut().is_some()),
            _ => false,
        };
        let border = targets
            .iter()
            .find_map(|&i| self.objects[i].border_mut().map(|b| *b))
            .unwrap_or(self.style.border);
        let show_blur = match self.tool {
            Tool::Blur => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].blur_strength_mut().is_some()),
            _ => false,
        };
        let blur = targets
            .iter()
            .find_map(|&i| self.objects[i].blur_strength_mut().map(|s| *s))
            .unwrap_or(self.style.blur);
        let show_fill = match self.tool {
            Tool::Text | Tool::Shape => true,
            Tool::Select => targets.iter().any(|&i| self.objects[i].fill_mut().is_some()),
            _ => false,
        };
        let fill = targets
            .iter()
            .find_map(|&i| self.objects[i].fill_mut().map(|f| *f))
            .unwrap_or(self.style.fill);
        match self.style_open {
            Some(StyleSection::Color) if !show_color => self.style_open = None,
            Some(StyleSection::Size(kind)) if !size_kinds.contains(&kind) => self.style_open = None,
            Some(StyleSection::AlignX) if !show_align => self.style_open = None,
            Some(StyleSection::AlignY) if !show_align_y => self.style_open = None,
            Some(StyleSection::Fill) if !show_fill => self.style_open = None,
            Some(StyleSection::Outline) if !show_outline => self.style_open = None,
            Some(StyleSection::Shape) if !show_shape => self.style_open = None,
            Some(StyleSection::Pen) if !show_pen => self.style_open = None,
            Some(StyleSection::ArrowKind) if !show_arrow_kind => self.style_open = None,
            Some(StyleSection::BlurKind) if self.tool != Tool::Blur => self.style_open = None,
            Some(StyleSection::StartHead | StyleSection::EndHead) if !show_heads => self.style_open = None,
            _ => {}
        }

        let mut new_color = None;
        let mut new_size = None;
        let mut new_align_x = None;
        let mut new_align_y = None;
        let mut new_fill = None;
        let mut new_pen = None;
        let mut new_heads = None;
        let mut new_line = None;
        let mut new_shape = None;
        let mut new_blur = None;
        let mut new_blur_brush = None;
        let blur_brush = self.style.blur_brush;
        let mut new_border = None;
        let mut new_outline = None;
        // The stack above the toolbar grows upwards: this panel, then the open section's options.
        let mut top = toolbar.top();
        if show_color || show_blur {
            let area = egui::Area::new(egui::Id::unique("style"))
                .pivot(Align2::CENTER_BOTTOM)
                .fixed_pos(Pos2::new(self.tool_anchor.x, toolbar.top() - STACK_GAP))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    ui.set_visuals(canvas_ui_visuals(self.background));
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if show_arrow_kind {
                                self.style_toggle(ui, StyleSection::ArrowKind, |ui, open| icon_button(ui, open, arrow_kind_icon(line), 14.0, arrow_kind_name(line)));
                            }
                            if show_shape {
                                self.style_toggle(ui, StyleSection::Shape, |ui, open| icon_button(ui, open, shape_icon(shape), 14.0, shape.name()));
                            }
                            if self.tool == Tool::Blur {
                                self.style_toggle(ui, StyleSection::BlurKind, |ui, open| icon_button(ui, open, blur_kind_icon(blur_brush), 14.0, blur_kind_name(blur_brush)));
                            }
                            // Just three options: shown in the bar, not as a section.
                            if show_blur {
                                for option in BlurStrength::ALL {
                                    if blur_button(ui, blur == option, option) {
                                        new_blur = Some(option);
                                    }
                                }
                            }
                            if show_color {
                                let name = PALETTE.iter().find(|(c, _)| *c == color).map_or("Color", |(_, n)| n);
                                self.style_toggle(ui, StyleSection::Color, |ui, open| color_swatch(ui, open, name, Some(color)));
                            }
                            for &(kind, size) in &sizes {
                                self.style_toggle(ui, StyleSection::Size(kind), |ui, open| match kind {
                                    SizeKind::Line if show_border && !border => icon_button(ui, open, Icon::StrokeWidth, 14.0, "No border"),
                                    SizeKind::Line => icon_button(ui, open, Icon::StrokeWidth, 14.0, &format!("Line width: {size:.0}px")),
                                    SizeKind::Font | SizeKind::Brush => size_button(ui, open, kind, size),
                                });
                            }
                            if show_outline {
                                self.style_toggle(ui, StyleSection::Outline, |ui, open| outline_button(ui, open, outline));
                            }
                            if show_pen {
                                self.style_toggle(ui, StyleSection::Pen, |ui, open| pen_button(ui, open, hand_drawn));
                            }
                            if show_heads {
                                self.style_toggle(ui, StyleSection::StartHead, |ui, open| {
                                    arrow_head_button(ui, open, heads.start, true, &format!("Start: {}", heads.start.name()))
                                });
                                self.style_toggle(ui, StyleSection::EndHead, |ui, open| {
                                    arrow_head_button(ui, open, heads.end, false, &format!("End: {}", heads.end.name()))
                                });
                            }
                            if show_align {
                                self.style_toggle(ui, StyleSection::AlignX, |ui, open| align_x_button(ui, open, align.x()));
                            }
                            if show_align_y {
                                self.style_toggle(ui, StyleSection::AlignY, |ui, open| align_y_button(ui, open, align.y()));
                            }
                            if show_fill {
                                self.style_toggle(ui, StyleSection::Fill, |ui, open| color_swatch(ui, open, &fill_name(fill), fill));
                            }
                        });
                    });
                });
            redo_frame_if_resized(ui.ctx(), &area.response);
            top = area.response.rect.top();
        }
        if let Some(section) = self.style_open {
            let area = egui::Area::new(egui::Id::unique("style-options"))
                .pivot(Align2::CENTER_BOTTOM)
                .fixed_pos(Pos2::new(self.style_anchor.x, top - STACK_GAP))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    ui.set_visuals(canvas_ui_visuals(self.background));
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| match section {
                            StyleSection::Background => {
                                if self.background_picker(ui) {
                                    self.style_open = None;
                                }
                            }
                            StyleSection::Shape => {
                                for option in Shape::ALL {
                                    if icon_button(ui, shape == option, shape_icon(option), 14.0, option.name()) {
                                        new_shape = Some(option);
                                    }
                                }
                            }
                            StyleSection::ArrowKind => {
                                for option in [false, true] {
                                    if icon_button(ui, line == option, arrow_kind_icon(option), 14.0, arrow_kind_name(option)) {
                                        new_line = Some(option);
                                    }
                                }
                            }
                            StyleSection::BlurKind => {
                                for option in [false, true] {
                                    if icon_button(ui, blur_brush == option, blur_kind_icon(option), 14.0, blur_kind_name(option)) {
                                        new_blur_brush = Some(option);
                                    }
                                }
                            }
                            StyleSection::Color => {
                                for (swatch, name) in PALETTE {
                                    if color_swatch(ui, color == swatch, name, Some(swatch)) {
                                        new_color = Some(swatch);
                                    }
                                }
                            }
                            StyleSection::Size(kind) => {
                                let current = sizes.iter().find(|(k, _)| *k == kind).map(|(_, s)| *s);
                                let options = match kind {
                                    SizeKind::Line => &LINE_WIDTHS[..],
                                    SizeKind::Font => &FONT_SIZES[..],
                                    SizeKind::Brush => &BRUSH_WIDTHS[..],
                                };
                                let shapes = show_border && kind == SizeKind::Line;
                                if shapes && no_border_button(ui, !border, "No border") {
                                    new_border = Some(false);
                                }
                                for &option in options {
                                    if size_button(ui, current == Some(option) && (border || !shapes), kind, option) {
                                        new_size = Some((kind, option));
                                        if shapes {
                                            new_border = Some(true);
                                        }
                                    }
                                }
                            }
                            StyleSection::Pen => {
                                for option in [false, true] {
                                    if pen_button(ui, hand_drawn == option, option) {
                                        new_pen = Some(option);
                                    }
                                }
                            }
                            StyleSection::StartHead | StyleSection::EndHead => {
                                let start = section == StyleSection::StartHead;
                                let current = if start { heads.start } else { heads.end };
                                for head in Head::ALL {
                                    if arrow_head_button(ui, current == head, head, start, head.name()) {
                                        new_heads = Some(if start { ArrowHeads { start: head, ..heads } } else { ArrowHeads { end: head, ..heads } });
                                    }
                                }
                            }
                            StyleSection::Fill => {
                                if color_swatch(ui, fill.is_none(), "Transparent", None) {
                                    new_fill = Some(None);
                                }
                                for (swatch, name) in PALETTE {
                                    if color_swatch(ui, fill == Some(swatch), name, Some(swatch)) {
                                        new_fill = Some(Some(swatch));
                                    }
                                }
                            }
                            // Picking a color or a width turns the outline on.
                            StyleSection::Outline => {
                                if no_border_button(ui, !outline.on, "No outline") {
                                    new_outline = Some(Outline { on: false, ..outline });
                                }
                                if auto_color_button(ui, outline.on && outline.color.is_none()) {
                                    new_outline = Some(Outline { on: true, color: None, ..outline });
                                }
                                for (swatch, name) in PALETTE {
                                    if color_swatch(ui, outline.on && outline.color == Some(swatch), name, Some(swatch)) {
                                        new_outline = Some(Outline { on: true, color: Some(swatch), ..outline });
                                    }
                                }
                                ui.separator();
                                for width in OUTLINE_WIDTHS {
                                    if size_button(ui, outline.on && outline.width == width, SizeKind::Line, width) {
                                        new_outline = Some(Outline { on: true, width, ..outline });
                                    }
                                }
                            }
                            StyleSection::AlignX => {
                                for x in [egui::Align::Min, egui::Align::Center, egui::Align::Max] {
                                    if align_x_button(ui, align.x() == x, x) {
                                        new_align_x = Some(x);
                                    }
                                }
                            }
                            StyleSection::AlignY => {
                                for y in [egui::Align::Min, egui::Align::Center, egui::Align::Max] {
                                    if align_y_button(ui, align.y() == y, y) {
                                        new_align_y = Some(y);
                                    }
                                }
                            }
                        });
                    });
                });
            redo_frame_if_resized(ui.ctx(), &area.response);
        }

        if new_color.is_none() && new_size.is_none() && new_align_x.is_none() && new_align_y.is_none() && new_fill.is_none() && new_pen.is_none() && new_heads.is_none() && new_line.is_none() && new_shape.is_none() && new_blur.is_none() && new_blur_brush.is_none() && new_border.is_none() && new_outline.is_none() {
            return;
        }
        self.style_open = None;
        if let Some(color) = new_color {
            if for_lines {
                self.style.color = color;
            }
            if for_text {
                self.style.text_color = color;
            }
            for &i in &targets {
                if let Some(c) = self.objects[i].color_mut() {
                    *c = color;
                }
            }
        }
        if let Some(fill) = new_fill {
            self.style.fill = fill;
            self.style.keep_shapes_visible(false);
            for &i in &targets {
                if let Some(f) = self.objects[i].fill_mut() {
                    *f = fill;
                }
                self.objects[i].keep_visible(false);
            }
        }
        if let Some(border) = new_border {
            self.style.border = border;
            self.style.keep_shapes_visible(true);
            for &i in &targets {
                if let Some(b) = self.objects[i].border_mut() {
                    *b = border;
                }
                self.objects[i].keep_visible(true);
            }
        }
        if let Some(outline) = new_outline {
            self.style.outline = outline;
            for &i in &targets {
                if let Some(o) = self.objects[i].outline_mut() {
                    *o = outline;
                }
            }
        }
        if let Some(pen) = new_pen {
            self.style.hand_drawn = pen;
            for &i in &targets {
                if let Some(h) = self.objects[i].hand_drawn_mut() {
                    *h = pen;
                }
            }
        }
        if let Some(heads) = new_heads {
            self.style.arrow_heads = heads;
            for &i in &targets {
                if let Some(h) = self.objects[i].arrow_heads_mut() {
                    *h = heads;
                }
            }
        }
        // Lines turn into arrows with the default heads.
        if let Some(line) = new_line {
            self.style.line = line;
            for &i in &targets {
                if let Kind::Arrow { heads, .. } = &mut self.objects[i].kind {
                    *heads = (!line).then_some(heads.unwrap_or(self.style.arrow_heads));
                }
            }
        }
        if let Some(shape) = new_shape {
            self.style.shape = shape;
            for &i in &targets {
                if let Some(s) = self.objects[i].shape_mut() {
                    *s = shape;
                }
            }
        }
        if let Some(brush) = new_blur_brush {
            self.style.blur_brush = brush;
        }
        if let Some(strength) = new_blur {
            self.style.blur = strength;
            for &i in &targets {
                if let Some(s) = self.objects[i].blur_strength_mut() {
                    *s = strength;
                }
            }
        }
        // Each axis on its own, so the other one stays as each object has it.
        let set_axis = |a: &mut Align2| {
            *a = Align2([new_align_x.unwrap_or(a.x()), new_align_y.unwrap_or(a.y())]);
        };
        if new_align_x.is_some() || new_align_y.is_some() {
            set_axis(&mut self.style.align);
            for &i in &targets {
                if let Some(a) = self.objects[i].align_mut() {
                    set_axis(a);
                }
            }
        }
        if let Some((kind, size)) = new_size {
            *self.style.size_mut(kind) = size;
            for &i in &targets {
                if let Some((k, s)) = self.objects[i].size_mut()
                    && k == kind
                {
                    *s = size;
                }
            }
        }
    }

    /// A button that opens `section` (or closes it if open); while open, its options are
    /// centered above it.
    pub(super) fn style_toggle(
        &mut self,
        ui: &mut egui::Ui,
        section: StyleSection,
        button: impl FnOnce(&mut egui::Ui, bool) -> bool,
    ) {
        let open = self.style_open == Some(section);
        let response = ui.scope(|ui| button(ui, open));
        if open {
            self.style_anchor = response.response.rect.center();
        }
        if response.inner {
            self.style_open = (!open).then_some(section);
        }
    }

    /// Shows the zoom level; clicking it resets to 100% around the canvas center.
    pub(super) fn zoom_indicator(&mut self, ui: &mut egui::Ui, canvas_rect: Rect, ppp: f32) {
        let label = format!("{:.0}%", self.zoom() * 100.0);
        // A fixed width, so the toolbar doesn't change size with the zoom level.
        let response = ui
            .add_sized([44.0, TOOLBAR_ICON_SIZE], egui::Label::new(label).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Reset to 100%");
        if pressed(ui, &response) {
            let old_scale = self.zoom() / ppp;
            self.zoom_level = 0;
            self.fit_size = None;
            let center = canvas_rect.center() - canvas_rect.min;
            self.pan = pan_for_zoom(self.pan, center, old_scale, self.zoom() / ppp);
        }
    }

    /// The tools, then the canvas background and zoom level. Returns the toolbar's screen rect.
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui, canvas_rect: Rect, ppp: f32) -> Rect {
        let area = egui::Area::new(egui::Id::unique("toolbar"))
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(canvas_rect.center_bottom() - Vec2::new(0.0, 16.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                ui.set_visuals(canvas_ui_visuals(self.background));
                egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // The browser doesn't let an app read or write the clipboard on request.
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            #[cfg(any(target_os = "macos", windows))]
                            {
                                let hint = if cfg!(target_os = "macos") {
                                    "Screenshot: drag over part of the screen to add it (Space picks a window, Escape cancels)"
                                } else {
                                    "Screenshot: drag over part of the screen to add it (Escape cancels)"
                                };
                                if icon_button(ui, self.screenshot.is_some(), Icon::Screenshot, TOOLBAR_ICON_SIZE, hint) {
                                    self.start_screenshot(ui.ctx());
                                }
                            }
                            let ctx = ui.ctx().clone();
                            let shortcut = |key| shortcut_text(&ctx, &egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, key));
                            let paste_hint = format!("Paste an image or text ({})", shortcut(egui::Key::V));
                            if icon_button(ui, false, Icon::Paste, TOOLBAR_ICON_SIZE, &paste_hint) {
                                // Like Edit > Paste: placed at the canvas center.
                                self.menu_paste_frame = Some(ui.ctx().cumulative_frame_nr());
                                ui.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                            }
                            let copy_hint = format!("Copy the drawing as an image ({})", shortcut(egui::Key::C));
                            let has_objects = !self.objects.is_empty();
                            if ui.add_enabled_ui(has_objects, |ui| icon_button(ui, false, Icon::Copy, TOOLBAR_ICON_SIZE, &copy_hint)).inner {
                                ui.send_viewport_cmd(egui::ViewportCommand::RequestCopy);
                            }
                            ui.separator();
                        }
                        let mut centers = Vec::new();
                        for (tool, icon, hint) in [
                            (Tool::Select, Icon::Select, "Select (V)"),
                            (Tool::Pencil, Icon::Pencil, "Pencil (P)"),
                            (Tool::Arrow, arrow_kind_icon(self.style.line), if self.style.line { "Line (L)" } else { "Arrow (A)" }),
                            (Tool::Shape, shape_icon(self.style.shape), "Shape (S)"),
                            (Tool::Blur, Icon::Blur, "Blur (B): drag on an image to pixelate that part"),
                            (Tool::Text, Icon::Text, "Text (T)"),
                        ] {
                            let button = ui.scope(|ui| icon_button(ui, self.tool == tool, icon, TOOLBAR_ICON_SIZE, hint));
                            if button.inner {
                                self.tool = tool;
                                self.blur_from_select = false;
                            }
                            centers.push((tool, button.response.rect.center()));
                        }
                        // With Select, the style panel belongs to the tool that draws the selection.
                        let anchor = match self.tool {
                            Tool::Select => self
                                .selected
                                .iter()
                                .find_map(|id| self.objects.iter().find(|o| o.id == *id).and_then(|o| drawing_tool(&o.kind))),
                            tool => Some(tool),
                        };
                        if let Some(&(_, center)) = centers.iter().find(|(tool, _)| Some(*tool) == anchor) {
                            self.tool_anchor = center;
                        }
                        // Only offered while an image is selected (or being cropped).
                        if self.cropping.is_some() || self.selected_image().is_some() {
                            ui.separator();
                            if icon_button(ui, self.cropping.is_some(), Icon::Crop, TOOLBAR_ICON_SIZE, "Crop image (C, or double-click it)") {
                                self.toggle_crop();
                            }
                        }
                        ui.separator();
                        // Disabled (faded) when there's nothing to undo or redo.
                        let shortcut = |key| shortcut_text(ui.ctx(), &egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, key));
                        let (undo_hint, redo_hint) = (format!("Undo ({})", shortcut(egui::Key::Z)), format!("Redo ({})", shortcut(egui::Key::Y)));
                        let can_undo = self.history.can_undo();
                        if ui.add_enabled_ui(can_undo, |ui| icon_button(ui, false, Icon::Undo, TOOLBAR_ICON_SIZE, &undo_hint)).inner {
                            self.history.undo(&mut self.objects);
                        }
                        let can_redo = self.history.can_redo();
                        if ui.add_enabled_ui(can_redo, |ui| icon_button(ui, false, Icon::Redo, TOOLBAR_ICON_SIZE, &redo_hint)).inner {
                            self.history.redo(&mut self.objects);
                        }
                        ui.separator();
                        self.background_button(ui);
                        self.zoom_indicator(ui, canvas_rect, ppp);
                    });
                });
            });
        redo_frame_if_resized(ui.ctx(), &area.response);
        area.response.rect
    }
}

/// The tool that draws objects of `kind`; images have none.
fn drawing_tool(kind: &Kind) -> Option<Tool> {
    match kind {
        Kind::Stroke { .. } => Some(Tool::Pencil),
        Kind::Arrow { .. } => Some(Tool::Arrow),
        Kind::Shape { .. } => Some(Tool::Shape),
        Kind::Blur { .. } => Some(Tool::Blur),
        Kind::Text { .. } => Some(Tool::Text),
        Kind::Image { .. } => None,
    }
}

/// The Arrow tool's icon and name in arrow or line mode.
fn blur_kind_icon(brush: bool) -> Icon {
    if brush { Icon::Brush } else { Icon::Rectangle }
}

fn blur_kind_name(brush: bool) -> &'static str {
    if brush { "Blur brush: paint over an image" } else { "Blur box: drag over an image" }
}

fn arrow_kind_icon(line: bool) -> Icon {
    if line { Icon::Line } else { Icon::Arrow }
}

fn arrow_kind_name(line: bool) -> &'static str {
    if line { "Line" } else { "Arrow" }
}

fn shape_icon(shape: Shape) -> Icon {
    match shape {
        Shape::Rectangle => Icon::Rectangle,
        Shape::Ellipse => Icon::Ellipse,
        Shape::Diamond => Icon::Diamond,
    }
}

/// E.g. "fill: transparent", "fill: Red".
fn fill_name(fill: Option<Color32>) -> String {
    let name = match fill {
        None => "transparent",
        Some(fill) => PALETTE.iter().find(|(c, _)| *c == fill).map_or("color", |(_, n)| n),
    };
    format!("Fill: {name}")
}

/// An area placed by a pivot other than its top left corner is positioned using last frame's
/// size, so for one frame after its content changes size (e.g. opening another style section)
/// it's drawn in the wrong place. This redoes that frame, now with the new size.
fn redo_frame_if_resized(ctx: &egui::Context, response: &egui::Response) {
    let id = response.id.with("last-size");
    let size = response.rect.size();
    let last = ctx.data_mut(|d| {
        let last = d.get_temp::<Vec2>(id);
        d.insert_temp(id, size);
        last
    });
    if last.is_some_and(|last| last != size) {
        ctx.request_discard("canvas panel resized");
    }
}
