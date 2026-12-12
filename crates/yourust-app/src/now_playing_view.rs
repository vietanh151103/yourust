//! Cached artwork and layout helpers for the Now Playing page.

use crate::artwork::DynamicPalette;
use crate::config::UiFont;
use crate::theme_glass::{LYRIC_RASTER_SCALE, SHELL};
use crate::ui::Message;
use ::image::{GrayImage, Rgba, RgbaImage};
use iced::advanced::graphics::text::{cosmic_text, font_system};
use iced::advanced::widget::{self, operation, Tree};
use iced::advanced::{layout, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::widget::{container, image, scrollable};
use iced::{
    event, mouse, touch, Element, Event, Length, Rectangle, Renderer, Size, Task, Theme, Vector,
};
use std::collections::VecDeque;
use std::ops::Range;

pub fn lyric_row_id(index: usize) -> container::Id {
    container::Id::new(format!("now-playing-lyric-{index}"))
}

/// Distinguishes pointer-driven scrolling from viewport events produced by widget operations.
pub fn track_lyric_scroll<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(LyricScrollInput {
        inner: content.into(),
    })
}

struct LyricScrollInput<'a> {
    inner: Element<'a, Message>,
}

impl Widget<Message, Theme, Renderer> for LyricScrollInput<'_> {
    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn tag(&self) -> widget::tree::Tag {
        self.inner.as_widget().tag()
    }

    fn state(&self) -> widget::tree::State {
        self.inner.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.inner.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.inner.as_widget().diff(tree);
    }

    fn layout(
        &self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.inner.as_widget().layout(tree, renderer, limits)
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn operation::Operation,
    ) {
        self.inner
            .as_widget()
            .operate(tree, layout, renderer, operation);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        let input = matches!(
            &event,
            Event::Mouse(
                mouse::Event::WheelScrolled { .. }
                    | mouse::Event::CursorMoved { .. }
                    | mouse::Event::ButtonPressed(mouse::Button::Left)
            ) | Event::Touch(touch::Event::FingerMoved { .. })
        );
        if !input {
            return self.inner.as_widget_mut().on_event(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        let mut messages = Vec::new();
        let mut child_shell = Shell::new(&mut messages);
        let status = self.inner.as_widget_mut().on_event(
            tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut child_shell,
            viewport,
        );
        shell.merge(child_shell, |message| match message {
            Message::LyricViewport { viewport, .. } => Message::LyricViewport {
                viewport,
                manual: true,
            },
            other => other,
        });
        status
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.inner
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        self.inner
            .as_widget_mut()
            .overlay(tree, layout, renderer, translation)
    }
}

/// Finds the laid-out row, including line wrapping, before selecting its scroll offset.
pub fn lyric_anchor(id: scrollable::Id, index: usize) -> Task<Option<f32>> {
    struct Anchor {
        scroller: widget::Id,
        row: widget::Id,
        viewport: Option<(Rectangle, Rectangle)>,
        centered_offset: Option<f32>,
    }

    impl operation::Operation<Option<f32>> for Anchor {
        fn scrollable(
            &mut self,
            _state: &mut dyn operation::Scrollable,
            id: Option<&widget::Id>,
            bounds: Rectangle,
            content: Rectangle,
            _translation: Vector,
        ) {
            if id == Some(&self.scroller) {
                self.viewport = Some((bounds, content));
            }
        }

        fn container(
            &mut self,
            id: Option<&widget::Id>,
            bounds: Rectangle,
            children: &mut dyn FnMut(&mut dyn operation::Operation<Option<f32>>),
        ) {
            if let Some((viewport, content)) = self.viewport {
                if id == Some(&self.row) {
                    let anchor = viewport.height * SHELL.typography.lyric.anchor_from_top;
                    let row_center = bounds.y - content.y + bounds.height / 2.0;
                    self.centered_offset = Some(
                        (row_center - anchor)
                            .clamp(0.0, (content.height - viewport.height).max(0.0)),
                    );
                }
            }
            if self.centered_offset.is_none() {
                children(self);
            }
        }

        fn finish(&self) -> operation::Outcome<Option<f32>> {
            operation::Outcome::Some(self.centered_offset)
        }
    }

    widget::operate(Anchor {
        scroller: id.into(),
        row: lyric_row_id(index).into(),
        viewport: None,
        centered_offset: None,
    })
}

/// Renders a tiny transparent bloom once per artwork change.
pub fn baked_cover_glow(palette: DynamicPalette) -> image::Handle {
    const SIZE: u32 = 96;
    let tokens = &SHELL.elevation.cover_glow;
    let softness = (tokens.blur_px / SHELL.size.now_playing.cover_min).max(0.01);
    let pixels = RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let x = (x as f32 + 0.5) / SIZE as f32;
        let y = (y as f32 + 0.5) / SIZE as f32;
        let distance = ((x - 0.5).abs() - 0.40)
            .max(0.0)
            .hypot(((y - 0.5).abs() - 0.40).max(0.0));
        let falloff = (1.0 - distance / (softness * 1.4)).clamp(0.0, 1.0);
        let color = palette.primary.lerp(palette.secondary, (x + y) * 0.5);
        Rgba([
            (color.r.mul_add(0.65, 0.35) * 255.0) as u8,
            (color.g.mul_add(0.65, 0.35) * 255.0) as u8,
            (color.b.mul_add(0.65, 0.35) * 255.0) as u8,
            (tokens.alpha * falloff * falloff * 255.0) as u8,
        ])
    });
    image::Handle::from_rgba(SIZE, SIZE, pixels.into_raw())
}

#[derive(Clone)]
pub struct LyricRaster {
    pub handle: image::Handle,
    pub width: f32,
    pub height: f32,
}

#[derive(PartialEq)]
struct RasterKey {
    text: String,
    font: UiFont,
    size: u16,
    width: u16,
    distance: usize,
    bold: bool,
}

#[derive(Default)]
pub struct LyricBlurCache {
    entries: VecDeque<(RasterKey, LyricRaster)>,
    glyphs: Option<cosmic_text::SwashCache>,
}

impl LyricBlurCache {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.glyphs = None;
    }

    pub fn get(
        &mut self,
        text: &str,
        font: UiFont,
        size: u16,
        width: u16,
        distance: usize,
        bold: bool,
    ) -> Option<LyricRaster> {
        let key = RasterKey {
            text: text.to_owned(),
            font,
            size,
            width,
            distance,
            bold,
        };
        if let Some(index) = self.entries.iter().position(|(cached, _)| cached == &key) {
            let entry = self.entries.remove(index)?;
            let raster = entry.1.clone();
            self.entries.push_back(entry);
            return Some(raster);
        }
        let glyphs = self.glyphs.get_or_insert_with(cosmic_text::SwashCache::new);
        let raster = rasterize(&key, glyphs)?;
        if self.entries.len() >= 64 {
            self.entries.pop_front();
        }
        self.entries.push_back((key, raster.clone()));
        Some(raster)
    }
}

fn rasterize(key: &RasterKey, glyphs: &mut cosmic_text::SwashCache) -> Option<LyricRaster> {
    let blur = SHELL.typography.lyric.blur_by_distance_px[key.distance] * LYRIC_RASTER_SCALE;
    let padding = (blur * 2.0).ceil() as i32;
    let width = (f32::from(key.width) * LYRIC_RASTER_SCALE).round() as u32;
    let inner = (width as i32 - padding * 2).max(1) as f32;
    let size = f32::from(key.size) * LYRIC_RASTER_SCALE;
    let mut system = font_system().write().ok()?;
    let fonts = system.raw();
    let mut buffer = cosmic_text::Buffer::new(fonts, cosmic_text::Metrics::new(size, size * 1.25));
    buffer.set_wrap(fonts, cosmic_text::Wrap::WordOrGlyph);
    buffer.set_size(fonts, Some(inner), None);
    let attrs = cosmic_text::Attrs::new()
        .family(cosmic_text::Family::Name(key.font.family_name()))
        .weight(if key.bold {
            cosmic_text::Weight::BOLD
        } else {
            cosmic_text::Weight::NORMAL
        });
    buffer.set_text(fonts, &key.text, attrs, cosmic_text::Shaping::Advanced);
    let height = buffer
        .layout_runs()
        .last()
        .map(|run| (run.line_top + run.line_height).ceil() as u32)?;
    if width == 0 || height == 0 || height > 512 {
        return None;
    }

    let mut mask = GrayImage::new(width, height);
    buffer.draw(
        fonts,
        glyphs,
        cosmic_text::Color::rgb(255, 255, 255),
        |x, y, _, _, color| {
            let x = x + padding;
            if x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < height {
                let pixel = mask.get_pixel_mut(x as u32, y as u32);
                pixel[0] = pixel[0].max(color.a());
            }
        },
    );
    drop(system);
    let mask = ::image::imageops::blur(&mask, blur);
    let image = RgbaImage::from_fn(width, height, |x, y| Rgba([255, 255, 255, mask[(x, y)][0]]));
    Some(LyricRaster {
        handle: image::Handle::from_rgba(width, height, image.into_raw()),
        width: width as f32 / LYRIC_RASTER_SCALE,
        height: height as f32 / LYRIC_RASTER_SCALE,
    })
}

/// Keeps one spare row on either side of the visible slice to cover small scroll changes.
pub fn visible_queue_rows(len: usize, offset: f32, height: f32, row_height: f32) -> Range<usize> {
    let full_height = len as f32 * row_height;
    let offset = offset.clamp(0.0, (full_height - height).max(0.0));
    let start = (offset / row_height) as usize;
    let end = ((offset + height) / row_height).ceil() as usize;
    start.saturating_sub(1)..end.saturating_add(1).min(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_window_only_builds_the_visible_rows_and_clamps_after_removal() {
        let row = SHELL.size.queue_panel.row_height;
        assert_eq!(
            visible_queue_rows(1000, 200.0 * row, 10.0 * row, row),
            199..211
        );
        assert_eq!(visible_queue_rows(5, 200.0 * row, 10.0 * row, row), 0..5);
        assert_eq!(visible_queue_rows(11, 200.0 * row, 4.0 * row, row), 6..11);
    }

    #[test]
    fn lyric_raster_caches_distinct_blur_intensities() {
        let mut cache = LyricBlurCache::default();
        let raster = |cache: &mut LyricBlurCache, distance| {
            cache
                .get(
                    "Một đường mây 月光 밤",
                    UiFont::default(),
                    28,
                    360,
                    distance,
                    true,
                )
                .expect("rasterized lyric")
        };
        let near = raster(&mut cache, 1);
        assert_eq!(near.handle, raster(&mut cache, 1).handle);
        let far = raster(&mut cache, 3);
        assert_ne!(near.handle, far.handle);
        let image::Handle::Rgba { pixels, .. } = far.handle else {
            panic!("expected a raster")
        };
        assert!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        assert!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 0));
    }
}
