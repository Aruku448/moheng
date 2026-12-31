//! Native canvas commands in physical pixels, submitted in painter's order.
use moheng::{
    atlas::Atlas,
    batch::Batch,
    contract::Quad,
    culling::CullIndex,
    fonts::{FontSet, TextFace, is_cjk_char, quantize_em},
    theme::ThemePalette,
};
use unicode_segmentation::UnicodeSegmentation;

type Color = [f32; 4];

#[derive(Default)]
pub(super) struct Ink {
    atlas: Atlas,
    quads: Vec<Quad>,
}

impl Ink {
    #[cfg(test)]
    pub fn commands(&self) -> &[Quad] {
        &self.quads
    }

    pub fn mark(&self) -> usize {
        self.quads.len()
    }

    /// Fade a group of labels, strokes and pictures without changing
    /// their atlas entries or the colours in neighbouring branches.
    pub fn fade_since(&mut self, mark: usize, amount: f32) {
        if amount < 1. {
            for quad in &mut self.quads[mark..] {
                quad.color[3] *= amount;
                quad.border[3] *= amount;
            }
        }
    }

    pub fn begin(&mut self) {
        self.quads.clear();
        // A frame may span pages. Reclaim excess pages between frames, never
        // while there are quads referring to them.
        if self.atlas.pages.len() > 1 {
            self.atlas.clear_in_place();
        }
    }

    /// Paint the scene below the shared header; glyph and image UVs stay
    /// unchanged. Use the same translation for the scene's hit regions.
    pub fn below(&mut self, top: f32) {
        for quad in &mut self.quads {
            quad.rect[1] += top;
        }
    }

    pub fn picture(
        &mut self,
        slot: usize,
        bounds: [f32; 4],
        image: &std::sync::Arc<image::RgbaImage>,
    ) {
        self.round_picture(slot, bounds, image, 0.);
    }

    pub fn round_picture(
        &mut self,
        slot: usize,
        bounds: [f32; 4],
        image: &std::sync::Arc<image::RgbaImage>,
        radius: f32,
    ) {
        let [x, y, w, h] = bounds;
        let scale = (w / image.width() as f32).min(h / image.height() as f32);
        let iw = (image.width() as f32 * scale).round().max(1.);
        let ih = (image.height() as f32 * scale).round().max(1.);
        self.sprite(
            slot,
            [x + (w - iw) * 0.5, y + (h - ih) * 0.5, iw, ih],
            image,
            radius,
        );
    }

    /// Only illustrated jackets are sized to the layout. User pictures keep their aspect ratio.
    pub fn poster(
        &mut self,
        slot: usize,
        rect: [f32; 4],
        image: &std::sync::Arc<image::RgbaImage>,
    ) {
        self.sprite(slot, rect, image, 0.);
    }
    fn sprite(
        &mut self,
        slot: usize,
        rect: [f32; 4],
        image: &std::sync::Arc<image::RgbaImage>,
        radius: f32,
    ) {
        let Some(sprite) = self.atlas.preview(slot, image) else {
            return;
        };
        self.quads.push(Quad {
            rect,
            uv: sprite.uv,
            color: [1.; 4],
            border: [0.; 4],
            params: [1., radius, 0., sprite.layer as f32],
        });
    }

    pub fn rect(&mut self, rect: [f32; 4], radius: f32, fill: Color, stroke: f32, border: Color) {
        if rect[2] > 0.0 && rect[3] > 0.0 {
            self.quads.push(Quad {
                rect,
                uv: [0.; 4],
                color: fill,
                border,
                params: [0., radius, stroke, 0.],
            });
        }
    }

    /// A single antialiased round-cap segment. Its bounds include the caps
    /// and the antialias fringe for correct GPU clipping and CPU culling.
    pub fn line(&mut self, from: [f32; 2], to: [f32; 2], width: f32, ink: Color) {
        if width <= 0.0 || ink[3] <= 0.0 {
            return;
        }
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        let pad = width * 0.5 + 0.5;
        self.quads.push(Quad {
            rect: [
                from[0].min(to[0]) - pad,
                from[1].min(to[1]) - pad,
                dx.abs() + 2.0 * pad,
                dy.abs() + 2.0 * pad,
            ],
            uv: [0.; 4],
            color: ink,
            border: [dx * 0.5, dy * 0.5, 0., 0.],
            params: [2., width * 0.5, 0., 0.],
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        fonts: &FontSet,
        x: f32,
        baseline: f32,
        size: f32,
        bold: bool,
        ink: Color,
        width: f32,
        s: &str,
    ) {
        if width <= 0.0 || size <= 0.0 || ink[3] <= 0.0 || s.is_empty() {
            return;
        }
        let face = if bold {
            TextFace::Bold
        } else {
            TextFace::Regular
        };
        let (tenths, em) = quantize_em(size);
        let ellipsis = fonts.char_advance('…', face, em);
        let mut pen = x;
        let mut prev = None;
        let mut cut = (self.quads.len(), x);
        // Track the last cluster at which an ellipsis fits. Long names need
        // only one pass over their visible prefix, with the same kerning as text.
        for cluster in s.graphemes(true) {
            for c in cluster.chars() {
                let ch = if c.is_control() { ' ' } else { c };
                if let Some(left) = prev {
                    pen += fonts.kern(left, ch, face, em);
                }
                prev = Some(ch);
                let (base, phase) = if tenths <= 280 && !is_cjk_char(ch) {
                    (pen.floor(), ((pen - pen.floor()) * 4.) as u8)
                } else {
                    (pen.round(), 0)
                };
                let sprite = self
                    .atlas
                    .glyph_quantized_subpx(fonts, ch, face, tenths, phase);
                if sprite.w != 0 && sprite.h != 0 {
                    self.quads.push(Quad {
                        rect: [
                            base + sprite.left as f32,
                            baseline.round() + sprite.top as f32,
                            sprite.w as f32,
                            sprite.h as f32,
                        ],
                        uv: sprite.uv,
                        color: ink,
                        border: [0.; 4],
                        params: [1., 0., 0., sprite.layer as f32],
                    });
                }
                pen += sprite.advance;
                if pen - x > width {
                    self.quads.truncate(cut.0);
                    if ellipsis <= width {
                        self.text(fonts, cut.1, baseline, em, bold, ink, f32::INFINITY, "…");
                    }
                    return;
                }
            }
            if pen - x + ellipsis <= width {
                cut = (self.quads.len(), pen);
            }
        }
    }

    /// The batch slot belongs to this canvas, not to the reader viewport.
    pub fn upload(
        &mut self,
        slot: &mut Option<Batch>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        palette: ThemePalette,
    ) {
        let dirty = self.atlas.take_dirty_rows().unwrap_or_default();
        if let [page] = self.atlas.pages.as_slice()
            && let Some(batch) = slot
            && batch.replace(device, queue, page, dirty, &self.quads)
        {
            batch.set_palette(palette);
            return;
        }
        let mut batch = Batch::new_prepared(
            device,
            queue,
            format,
            &self.atlas.pages,
            &self.atlas.used_rows(),
            &self.quads,
            CullIndex::new(&self.quads),
        );
        batch.set_palette(palette);
        *slot = Some(batch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_reuses_one_texture_region_and_fits_without_stretching() {
        let mut ink = Ink::default();
        for n in 0..32 {
            ink.begin();
            let img = std::sync::Arc::new(image::RgbaImage::from_pixel(
                640,
                360,
                image::Rgba([n, 0, 0, 255]),
            ));
            ink.picture(0, [0., 0., 320., 320.], &img);
            assert_eq!(ink.quads[0].rect, [0., 70., 320., 180.]);
            assert_eq!(ink.atlas.rows(), (0, 362));
            assert_eq!(ink.atlas.pages[0][4 * 2049], n);
        }
    }

    #[test]
    fn canvas_strokes_preserve_order_and_coverage() {
        let mut ink = Ink::default();
        ink.line([4., 30.], [32., 2.], 3., [1.; 4]);
        ink.rect([1., 5., 6., 8.], 1., [1.; 4], 0., [0.; 4]);
        ink.line([4., 4.], [4., 4.], 1., [1.; 4]);
        assert_eq!(ink.quads[0].rect, [2., 0., 32., 32.]);
        assert_eq!(ink.quads[0].border, [14., -14., 0., 0.]);
        assert_eq!(ink.quads[2].rect, [3., 3., 2., 2.]);
        let cull = CullIndex::new(&ink.quads);
        assert_eq!(cull.visible(0., 10.), vec![0..3]);
        assert_eq!(cull.visible(31., 35.), vec![0..1]);
        ink.begin();
        assert!(ink.quads.is_empty());
    }
}
