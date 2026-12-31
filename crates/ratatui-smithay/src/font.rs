mod markers;

use std::{borrow::Cow, collections::VecDeque};

use anyhow::{Context, Result, anyhow};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamilyName, FontStyle, FontWeight, GenericFamily,
    Layout, LayoutContext, LineHeight, PositionedLayoutItem, StyleProperty,
};
use rustc_hash::FxHashMap;
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
    text::Codepoint,
};
use unicode_width::UnicodeWidthChar;

const GLYPH_CACHE_CAPACITY: usize = 4096;
const FONT_SIZE_CACHE_CAPACITY: usize = 12;

/// Identifies a terminal glyph independently of its cell colors.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct GlyphKey {
    pub(super) text: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strikeout: bool,
    pub(super) columns: u16,
}

/// Stores a cached glyph clipped to its cell span.
#[derive(Clone, Debug)]
pub(super) struct GlyphMask {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) alpha: Vec<u8>,
    /// Premultiplied RGBA, allocated only for glyphs with color images.
    pub(super) color: Option<Vec<u8>>,
}

impl GlyphMask {
    // Align the visible pixels of strokes and markers from different fonts.
    pub(super) fn ink_center(&self) -> (isize, isize) {
        let (mut left, mut top, mut right, mut bottom) = (self.width, self.height, 0, 0);
        for (i, &coverage) in self.alpha.iter().enumerate() {
            if coverage > 0 {
                let (x, y) = (i % self.width, i / self.width);
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
            }
        }
        (((left + right) / 2) as isize, ((top + bottom) / 2) as isize)
    }

    fn overlay(&mut self, mark: &Self) {
        let (x, y) = self.ink_center();
        let (mx, my) = mark.ink_center();
        for (i, &alpha) in mark.alpha.iter().enumerate() {
            let tx = (i % mark.width).wrapping_add_signed(x - mx);
            let ty = (i / mark.width).wrapping_add_signed(y - my);
            if tx < self.width && ty < self.height {
                let base = &mut self.alpha[ty * self.width + tx];
                *base = (*base).max(alpha);
            }
        }
    }
}

type CachedSize = (
    usize,
    usize,
    FxHashMap<GlyphKey, GlyphMask>,
    VecDeque<GlyphKey>,
);

/// Shapes text with Parley and rasterizes its glyphs with Swash.
pub(super) struct FontRenderer {
    font_family: String,
    font_size: f32,
    cell_width: usize,
    cell_height: usize,
    layout_context: LayoutContext<()>,
    font_context: FontContext,
    font_families: Vec<FontFamilyName<'static>>,
    scale_context: ScaleContext,
    glyph_cache: FxHashMap<GlyphKey, GlyphMask>,
    glyph_order: VecDeque<GlyphKey>,
    size_cache: FxHashMap<u32, CachedSize>,
    size_order: VecDeque<u32>,
}

impl FontRenderer {
    /// Creates a font renderer and measures one terminal cell.
    pub(super) fn new(font_size: f32, font_family: impl Into<String>) -> Result<Self> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(anyhow!("font size must be a positive finite number"));
        }

        let font_family = font_family.into();
        let font_families = vec![
            FontFamilyName::Named(Cow::Owned(font_family.clone())),
            FontFamilyName::Generic(GenericFamily::UiMonospace),
            FontFamilyName::Generic(GenericFamily::Monospace),
        ];
        let mut font_context = FontContext::new();
        let mut layout_context = LayoutContext::new();
        let metrics = Self::shape_layout(
            &mut layout_context,
            &mut font_context,
            &font_families,
            "M",
            font_size,
            false,
            false,
            None,
        );
        let line = metrics
            .lines()
            .next()
            .context("measure terminal font cell")?;
        let cell_width = metrics.full_width().round().max(1.0) as usize;
        let cell_height = line.metrics().line_height.round().max(1.0) as usize;

        Ok(Self {
            font_family,
            font_size,
            cell_width,
            cell_height,
            layout_context,
            font_context,
            font_families,
            scale_context: ScaleContext::new(),
            glyph_cache: FxHashMap::default(),
            glyph_order: VecDeque::new(),
            size_cache: FxHashMap::default(),
            size_order: VecDeque::new(),
        })
    }

    /// Reuse font discovery and recently rasterized glyphs across zoom levels.
    pub(super) fn set_size(&mut self, font_size: f32) -> Result<()> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(anyhow!("font size must be a positive finite number"));
        }
        if font_size == self.font_size {
            return Ok(());
        }
        let key = font_size.to_bits();
        let cached = self.size_cache.remove(&key);
        self.size_order.retain(|size| *size != key);
        // Measure before changing any state, so an error leaves the renderer usable.
        let (width, height) = if let Some((width, height, _, _)) = &cached {
            (*width, *height)
        } else {
            let metrics = Self::shape_layout(
                &mut self.layout_context,
                &mut self.font_context,
                &self.font_families,
                "M",
                font_size,
                false,
                false,
                None,
            );
            let line = metrics
                .lines()
                .next()
                .context("measure terminal font cell")?;
            (
                metrics.full_width().round().max(1.0) as usize,
                line.metrics().line_height.round().max(1.0) as usize,
            )
        };
        let previous = self.font_size.to_bits();
        let old = (
            self.cell_width,
            self.cell_height,
            std::mem::take(&mut self.glyph_cache),
            std::mem::take(&mut self.glyph_order),
        );
        self.size_cache.insert(previous, old);
        self.size_order.push_back(previous);
        if self.size_order.len() > FONT_SIZE_CACHE_CAPACITY
            && let Some(expired) = self.size_order.pop_front()
        {
            self.size_cache.remove(&expired);
        }
        if let Some((_, _, glyphs, order)) = cached {
            self.glyph_cache = glyphs;
            self.glyph_order = order;
        }
        self.font_size = font_size;
        self.cell_width = width;
        self.cell_height = height;
        Ok(())
    }

    /// Returns how many cells fit in the requested pixel dimensions.
    pub(super) fn cell_size(&self, width: i32, height: i32) -> (u16, u16) {
        (
            (width.max(1) as usize / self.cell_width).max(1) as u16,
            (height.max(1) as usize / self.cell_height).max(1) as u16,
        )
    }

    /// Returns the measured pixel width of one terminal cell.
    pub(super) fn cell_width(&self) -> usize {
        self.cell_width
    }

    /// Returns the measured pixel height of one terminal cell.
    pub(super) fn cell_height(&self) -> usize {
        self.cell_height
    }

    /// Returns the configured font family for diagnostics.
    pub(super) fn font_family(&self) -> &str {
        &self.font_family
    }

    /// Returns the configured font size for diagnostics.
    pub(super) fn font_size(&self) -> f32 {
        self.font_size
    }

    /// Adds a missing glyph mask to the bounded cache.
    pub(super) fn ensure_glyph(&mut self, key: &GlyphKey) -> Result<()> {
        if self.glyph_cache.contains_key(key) {
            return Ok(());
        }

        let glyph = self.rasterize_glyph(key)?;
        if self.glyph_cache.len() >= GLYPH_CACHE_CAPACITY
            && let Some(expired) = self.glyph_order.pop_front()
        {
            self.glyph_cache.remove(&expired);
        }
        self.glyph_cache.insert(key.clone(), glyph);
        self.glyph_order.push_back(key.clone());
        Ok(())
    }

    /// Returns a cached glyph mask when available.
    pub(super) fn glyph(&self, key: &GlyphKey) -> Option<&GlyphMask> {
        self.glyph_cache.get(key)
    }

    /// Shapes and rasterizes one decorated cell into a reusable monochrome mask.
    fn rasterize_glyph(&mut self, key: &GlyphKey) -> Result<GlyphMask> {
        // A box stroke and a one-cell marker forced into one column are an
        // overstrike. Keep the stroke intact and cache the combined mask.
        let mut chars = key.text.chars();
        if key.columns == 1
            && let (Some(stroke @ '─'..='╿'), Some(marker), None) =
                (chars.next(), chars.next(), chars.next())
            && marker.width() == Some(1)
        {
            let (line, mark) = key.text.split_at(stroke.len_utf8());
            let mut glyph = self.rasterize_text(key, line)?;
            if glyph.marker(marker) {
                return Ok(glyph);
            }
            let overlay = self.rasterize_text(key, mark)?;
            glyph.overlay(&overlay);
            return Ok(glyph);
        }
        self.rasterize_text(key, &key.text)
    }

    fn rasterize_text(&mut self, key: &GlyphKey, text: &str) -> Result<GlyphMask> {
        let width = self.cell_width * usize::from(key.columns);
        let height = self.cell_height;
        let mut alpha = vec![0; width * height];
        let mut color: Option<Vec<u8>> = None;
        // Prefer emoji fonts for full-width emoji even without VS16. Keep
        // narrow text symbols (including digits) in the terminal font.
        let emoji = text.contains('\u{fe0f}')
            || (key.columns == 2
                && text.chars().next().is_some_and(Codepoint::is_emoji)
                && !text.contains('\u{fe0e}'));
        let emoji_families = emoji.then(|| {
            std::iter::once(FontFamilyName::Generic(GenericFamily::Emoji))
                .chain(self.font_families.iter().cloned())
                .collect::<Vec<_>>()
        });
        let layout = Self::shape_layout(
            &mut self.layout_context,
            &mut self.font_context,
            emoji_families.as_deref().unwrap_or(&self.font_families),
            text,
            self.font_size,
            key.bold,
            key.italic,
            Some(height as f32),
        );
        let block_character = text
            .chars()
            .next()
            .is_some_and(|character| (0x2580..=0x259f).contains(&(character as u32)));

        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font = run.font();
                let font_ref = FontRef::from_index(font.data.as_ref(), font.index as usize)
                    .context("load font for glyph rasterization")?;
                let mut scaler = self
                    .scale_context
                    .builder(font_ref)
                    .size(run.font_size())
                    .hint(true)
                    .normalized_coords(run.normalized_coords().iter().copied())
                    .build();
                let renderer = Render::new(&[
                    Source::ColorOutline(0),
                    Source::ColorBitmap(StrikeWith::BestFit),
                    Source::Outline,
                ]);

                for glyph in glyph_run.positioned_glyphs() {
                    let Ok(glyph_id) = u16::try_from(glyph.id) else {
                        continue;
                    };
                    let Some(image) = renderer.render(&mut scaler, glyph_id) else {
                        continue;
                    };
                    let left = glyph.x.floor() as i32 + image.placement.left;
                    let top = glyph.y.round() as i32 - image.placement.top;
                    let image_width = image.placement.width as usize;
                    let image_height = image.placement.height as usize;

                    for image_y in 0..image_height {
                        let y = top + image_y as i32;
                        if y < 0 || y >= height as i32 {
                            continue;
                        }
                        for image_x in 0..image_width {
                            let x = left + image_x as i32;
                            if x < 0 || x >= width as i32 {
                                continue;
                            }
                            let source_index = image_y * image_width + image_x;
                            let channels = match image.content {
                                Content::Mask => 1,
                                Content::SubpixelMask | Content::Color => 4,
                            };
                            let source_index = source_index * channels;
                            let Some(pixel) = image.data.get(source_index..source_index + channels)
                            else {
                                continue;
                            };
                            let destination_index = y as usize * width + x as usize;
                            if image.content == Content::Color {
                                if pixel[3] == 0 {
                                    continue;
                                }
                                let colors =
                                    color.get_or_insert_with(|| vec![0; width * height * 4]);
                                let destination = &mut colors[destination_index * 4..][..4];
                                let opacity = u32::from(pixel[3]);
                                let inverse = 255 - opacity;
                                for channel in 0..3 {
                                    let source = if matches!(image.source, Source::ColorOutline(_))
                                    {
                                        u32::from(pixel[channel])
                                    } else {
                                        (u32::from(pixel[channel]) * opacity + 127) / 255
                                    };
                                    destination[channel] = (source
                                        + (u32::from(destination[channel]) * inverse + 127) / 255)
                                        .min(255)
                                        as u8;
                                }
                                destination[3] =
                                    (opacity + (u32::from(destination[3]) * inverse + 127) / 255)
                                        .min(255) as u8;
                                continue;
                            }
                            let mut coverage = match image.content {
                                Content::Mask => pixel[0],
                                Content::SubpixelMask => {
                                    ((u16::from(pixel[0])
                                        + u16::from(pixel[1])
                                        + u16::from(pixel[2]))
                                        / 3) as u8
                                }
                                Content::Color => unreachable!(),
                            };
                            if block_character {
                                coverage = if coverage > 0 { 255 } else { 0 };
                            }
                            alpha[destination_index] = alpha[destination_index].max(coverage);
                        }
                    }
                }
            }
        }

        Ok(GlyphMask {
            width,
            height,
            alpha,
            color,
        })
    }

    /// Shapes text with the configured system font stack and terminal style.
    fn shape_layout(
        layout_context: &mut LayoutContext<()>,
        font_context: &mut FontContext,
        font_families: &[FontFamilyName<'static>],
        text: &str,
        font_size: f32,
        bold: bool,
        italic: bool,
        line_height: Option<f32>,
    ) -> Layout<()> {
        let mut builder = layout_context.ranged_builder(font_context, text, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(font_families.into()));
        builder.push_default(StyleProperty::FontSize(font_size));
        builder.push_default(StyleProperty::FontWeight(if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        }));
        builder.push_default(StyleProperty::FontStyle(if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }));
        if let Some(line_height) = line_height {
            builder.push_default(StyleProperty::LineHeight(LineHeight::Absolute(line_height)));
        }
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        layout.align(Alignment::Start, AlignmentOptions::default());
        layout
    }
}

#[cfg(test)]
mod tests {
    use super::GlyphMask;

    #[test]
    fn marker_is_centered_on_the_stroke_without_erasing_it() {
        let mask = |alpha| GlyphMask {
            width: 5,
            height: 5,
            alpha,
            color: None,
        };
        let mut line = mask(vec![0; 25]);
        line.alpha[5..10].fill(255);
        let mut head = mask(vec![0; 25]);
        head.alpha[10] = 128;
        head.alpha[15..18].fill(255);
        head.alpha[20] = 128;
        line.overlay(&head);
        assert_eq!(line.alpha[1], 128);
        assert_eq!(line.alpha[5..10], [255; 5]);
        assert_eq!(line.alpha[11], 128);
        assert!(line.alpha[15..].iter().all(|&a| a == 0));
    }
}
