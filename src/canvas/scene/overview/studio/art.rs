//! Procedural jackets for works without a verified image. No file access, no
//! media inference: the work id seeds decoration, never a relationship.
use image::RgbaImage;
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap,
    PixmapPaint, Point, RadialGradient, Rect, SpreadMode, Stroke, Transform,
};

mod landscape;
mod prints;

const HERO: (u32, u32) = (1040, 528);
const TILE: (u32, u32) = (320, 288);

/// A small, repeatable sequence for paper grain and landscape variations.
struct Sequence(u32);
impl Sequence {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 16_777_216.
    }
}

fn color(rgb: u32, opacity: f32) -> Color {
    Color::from_rgba8(
        (rgb >> 16) as u8,
        (rgb >> 8) as u8,
        rgb as u8,
        (255. * opacity) as u8,
    )
}

fn ink(rgb: u32, opacity: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(rgb, opacity));
    p
}

fn box_at([x, y, w, h]: [f32; 4]) -> Rect {
    Rect::from_xywh(x, y, w, h).unwrap()
}

struct Sheet {
    map: Pixmap,
    tr: Transform,
}
impl Sheet {
    fn new((width, height): (u32, u32), tr: Transform) -> Self {
        Self {
            map: Pixmap::new(width, height).unwrap(),
            tr,
        }
    }
    fn fill(&mut self, r: [f32; 4], p: &Paint) {
        self.map.fill_rect(box_at(r), p, self.tr, None);
    }
    fn rect(&mut self, r: [f32; 4], rgb: u32, alpha: f32) {
        self.fill(r, &ink(rgb, alpha))
    }
    fn gradient(&mut self, r: [f32; 4], slant: f32, colors: &[u32]) {
        let [x, y, w, h] = r;
        let stops = colors
            .iter()
            .enumerate()
            .map(|(i, &c)| GradientStop::new(i as f32 / (colors.len() - 1) as f32, color(c, 1.)))
            .collect();
        let shader = LinearGradient::new(
            Point::from_xy(x, y),
            Point::from_xy(x + w * slant, y + h),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap();
        self.fill(
            r,
            &Paint {
                shader,
                ..Paint::default()
            },
        );
    }
    fn glow(&mut self, x: f32, y: f32, r: f32, rgb: u32, alpha: f32) {
        let center = Point::from_xy(x, y);
        let stops = vec![
            GradientStop::new(0., color(rgb, alpha)),
            GradientStop::new(1., color(rgb, 0.)),
        ];
        let shader = RadialGradient::new(
            center,
            center,
            r,
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap();
        self.fill(
            [x - r, y - r, 2. * r, 2. * r],
            &Paint {
                shader,
                ..Paint::default()
            },
        );
    }
    fn polygon(&mut self, points: &[[f32; 2]], rgb: u32, alpha: f32) {
        let mut path = polyline(points);
        path.close();
        self.map.fill_path(
            &path.finish().unwrap(),
            &ink(rgb, alpha),
            FillRule::Winding,
            self.tr,
            None,
        )
    }
    fn disc(&mut self, x: f32, y: f32, r: f32, rgb: u32, alpha: f32) {
        let shape = PathBuilder::from_circle(x, y, r).unwrap();
        self.map
            .fill_path(&shape, &ink(rgb, alpha), FillRule::Winding, self.tr, None)
    }
    fn stroke(&mut self, path: PathBuilder, rgb: u32, width: f32, alpha: f32) {
        self.map.stroke_path(
            &path.finish().unwrap(),
            &ink(rgb, alpha),
            &Stroke {
                width,
                ..Stroke::default()
            },
            self.tr,
            None,
        )
    }
    fn line(&mut self, points: &[[f32; 2]], rgb: u32, width: f32, alpha: f32) {
        self.stroke(polyline(points), rgb, width, alpha)
    }
    fn orbit(&mut self, [x, y, w, h]: [f32; 4], angle: f32, rgb: u32, width: f32, alpha: f32) {
        let mut path = PathBuilder::new();
        path.push_oval(box_at([x - w, y - h, w * 2., h * 2.]));
        let prev = self.tr;
        self.tr = prev.pre_rotate_at(angle, x, y);
        self.stroke(path, rgb, width, alpha);
        self.tr = prev;
    }
}

fn polyline(points: &[[f32; 2]]) -> PathBuilder {
    let mut path = PathBuilder::new();
    path.move_to(points[0][0], points[0][1]);
    for &[x, y] in &points[1..] {
        path.line_to(x, y)
    }
    path
}

fn corners(map: &mut Pixmap, r: u32) {
    let w = map.width();
    let h = map.height();
    for y in 0..r {
        for x in 0..r {
            let dx = (r - x) as f32 - 0.5;
            let dy = (r - y) as f32 - 0.5;
            let alpha = (r as f32 + 0.5 - dx.hypot(dy)).clamp(0., 1.);
            for row in [y, h - 1 - y] {
                for col in [x, w - 1 - x] {
                    let off = ((row * w + col) * 4) as usize;
                    for c in &mut map.data_mut()[off..off + 4] {
                        *c = (*c as f32 * alpha) as u8
                    }
                }
            }
        }
    }
}

// Cache only a screen-sized, premultiplied preview. Fit the long side by
// cropping the edges, never distort the source, and keep the full original
// for the separate viewer. Wide headers also shade the title area.
pub(super) fn photo(image: &RgbaImage, aspect: f32) -> RgbaImage {
    crop(image, aspect, HERO, true)
}

pub(super) fn tile(image: &RgbaImage, aspect: f32) -> RgbaImage {
    crop(
        image,
        aspect,
        (256, (256. / aspect).round().clamp(96., 288.) as u32),
        false,
    )
}

fn crop(image: &RgbaImage, aspect: f32, (w, h): (u32, u32), scrim: bool) -> RgbaImage {
    let mut out = Pixmap::new(w, h).unwrap();
    out.fill(color(0x181820, 1.));
    let ratio = aspect * h as f32 / w as f32;
    let sy = (h as f32 / image.height() as f32).max(w as f32 * ratio / image.width() as f32);
    let sx = sy / ratio;
    let tr = Transform::from_row(
        sx,
        0.,
        0.,
        sy,
        (w as f32 - image.width() as f32 * sx) * 0.5,
        (h as f32 - image.height() as f32 * sy) * 0.5,
    );
    let src =
        tiny_skia::PixmapRef::from_bytes(image.as_raw(), image.width(), image.height()).unwrap();
    out.draw_pixmap(
        0,
        0,
        src,
        &PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        },
        tr,
        None,
    );
    if scrim {
        for row in out.data_mut().chunks_exact_mut(w as usize * 4) {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let t = (x as f32 / w as f32 * 1.45).min(1.);
                let light = 0.24 + 0.76 * t * t * t;
                for c in &mut pixel[..3] {
                    *c = (*c as f32 * light) as u8;
                }
            }
        }
    }
    corners(&mut out, if scrim { 32 } else { 16 });
    RgbaImage::from_raw(w, h, out.take()).unwrap()
}

pub(super) fn draw(role: &str, seed: u64, wide: bool) -> RgbaImage {
    let mut rng = Sequence(seed as u32 ^ (seed >> 32) as u32);
    let (width, height) = if wide { HERO } else { TILE };
    let sy = height as f32 / 420.;
    let sx = if wide { width as f32 / 840. } else { sy };
    let tr = Transform::from_row(
        sx,
        0.,
        0.,
        sy,
        if wide {
            0.
        } else {
            width as f32 * 0.5 - 463. * sx
        },
        0.,
    );
    let mut paper = Sheet::new((width, height), tr);
    let style = match role {
        "设计" => ["光海", "星夜", "构想"][(seed % 3) as usize],
        "回顾" if seed % 2 == 1 => "轨道",
        r => r,
    };
    match style {
        "试映记录" | "影像" | "星夜" | "夜景" | "回顾" | "构想" | "图像" => {
            landscape::draw(&mut paper, style, wide, &mut rng)
        }
        _ => prints::draw(&mut paper, style, wide, seed),
    }
    // Fold the scrim and grain into the cached artwork. Keep the right half
    // luminous while text on the left must stay readable in both UI themes.
    let rows = paper.map.data_mut().chunks_exact_mut(width as usize * 4);
    for (y, row) in rows.enumerate() {
        let bottom = ((y as f32 / height as f32 - 0.56) * 1.06).max(0.);
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let light = if wide {
                let t = x as f32 / width as f32;
                (0.30 + t * 0.80 + (t - 0.42).max(0.) * 0.85).min(1.) * (1. - bottom)
            } else {
                1.
            };
            let grain = (rng.next() - 0.5) * 6.;
            for (c, base) in p[..3].iter_mut().zip([9., 9., 18.]) {
                *c = ((*c as f32 - base) * light + base + grain + 0.5) as u8;
            }
        }
    }
    corners(&mut paper.map, if wide { 32 } else { 21 });
    RgbaImage::from_raw(width, height, paper.map.take()).unwrap()
}

// Paper is only the substrate. Actual text, cue points and line numbers
// are typeset by the native canvas at the current scale, not baked into a bitmap.
pub(super) fn paper(role: &str, seed: u64, wide: bool) -> RgbaImage {
    let (w, h) = if wide { HERO } else { TILE };
    let mut p = Sheet::new((w, h), Transform::identity());
    let mut rng = Sequence(seed as u32 ^ (seed >> 32) as u32);
    let (a, b, c) = match role {
        "试映记录" => (0x201b39, 0x58385b, 0xff995b),
        "分镜" | "分镜稿" => (0x14222d, 0x40647c, 0xa0d7d7),
        "诗译" => (0x452438, 0x975558, 0xf5ba83),
        "演出本" => (0x1a2037, 0x3d547e, 0x86c9fd),
        "试听记录" => (0x331820, 0x994e38, 0xffb545),
        "代码" | "数据" => (0x0d1b25, 0x194861, 0x57dbce),
        "光海" => (0x082229, 0x165555, 0x80ffd3),
        "星夜" => (0x151737, 0x384c82, 0x8396ff),
        "构想" => (0x342424, 0x86614e, 0xe9bc7f),
        _ => [
            (0x1d2835, 0x465b81, 0xabb2ff),
            (0x192525, 0x386554, 0xe0ee8a),
            (0x271836, 0x804c6b, 0xf2a4a2),
            (0x141b35, 0x595485, 0x9bb8ff),
        ][(seed % 4) as usize],
    };
    let width = w as f32;
    let height = h as f32;
    let origin = if wide { width * 0.53 } else { 0. };
    let page = width - origin;
    p.gradient([0., 0., width, height], 0.7, &[a, b]);
    p.glow(
        width - page * rng.next() * 0.52,
        height * 1.11,
        height * 0.84,
        c,
        0.94,
    );
    p.glow(origin + page * 0.21, -height * 0.38, height * 0.8, c, 0.42);
    let light = matches!(
        role,
        "诗译" | "分镜" | "分镜稿" | "演出本" | "文稿" | "来源" | "构想"
    );
    if light {
        let stock = match role {
            "演出本" => [0xc9d9f0, 0xebf2f9, 0xacc3e4],
            "分镜" | "分镜稿" => [0xc1d9d9, 0xf5f3e8, 0xd0dad4],
            "诗译" => [0xffdfa8, 0xf8ead1, 0xf2b59a],
            _ => [0xe9d9bd, 0xfff5de, 0xf2d0ba],
        };
        let pad = if wide { height * 0.07 } else { 0. };
        let rect = [origin, pad, page - pad, height - pad * 2.];
        if wide {
            p.rect(
                [origin - 5., pad + 6., page - pad, height - pad * 2.],
                0x14121b,
                0.25,
            );
        }
        p.gradient(rect, 0.22, &stock);
        // Pixel-align the paper grain. At tile size a fractional strip can
        // straddle two pixels without covering either in tiny-skia's AA pass.
        let strip = (page * 0.004).round().max(1.);
        for i in 0..5 {
            p.rect(
                [
                    (origin + page * 0.046).round() + i as f32 * strip,
                    pad,
                    strip,
                    height - 2. * pad,
                ],
                a,
                0.12 - i as f32 * 0.022,
            );
        }
        p.rect(
            [
                (origin + page * 0.03).round(),
                pad,
                strip,
                height - 2. * pad,
            ],
            b,
            0.52,
        );
    } else if role == "试映记录" {
        for k in 0..22 {
            let left = origin + page * (k as f32 + 0.3) / 22.;
            for top in [0.044, 0.925] {
                p.rect(
                    [left, top * height, page * 0.023, height * 0.026],
                    0xfff0d6,
                    0.46,
                );
            }
        }
    }
    for row in p.map.data_mut().chunks_exact_mut(w as usize * 4) {
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let t = if wide {
                (x as f32 / origin).min(1.)
            } else {
                1.
            };
            let grain = (rng.next() - 0.5) * 8.;
            for value in &mut px[..3] {
                *value = (*value as f32 * (0.49 + 0.51 * t * t) + grain).clamp(0., 255.) as u8;
            }
        }
    }
    corners(&mut p.map, if wide { 32 } else { 21 });
    RgbaImage::from_raw(w, h, p.map.take()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guide_can_be_a_small_local_branch_and_a_full_page() {
        for wide in [false, true] {
            let page = paper("文稿", 13, wide);
            assert_eq!(page.dimensions(), if wide { HERO } else { TILE });
            assert_eq!(page.get_pixel(page.width() / 2, page.height() / 2)[3], 255);
        }
    }
    #[test]
    fn wide_image_preview_masks_corners_without_touching_the_original() {
        let source = RgbaImage::from_pixel(180, 100, image::Rgba([220, 170, 95, 255]));
        let out = photo(&source, 1.88);
        assert_eq!(out.dimensions(), HERO);
        assert_eq!(out.get_pixel(0, 0).0, [0; 4]);
        assert!(out.get_pixel(104, 260)[0] < out.get_pixel(900, 260)[0]);
        assert_eq!(source.get_pixel(0, 0).0, [220, 170, 95, 255]);
    }

    #[test]
    fn jackets_are_premultiplied_and_stable() {
        for role in [
            "试映记录",
            "诗译",
            "工程",
            "星夜",
            "分镜",
            "光海",
            "试听记录",
            "实验",
            "代码",
        ] {
            let pic = draw(role, 23, false);
            assert_eq!(pic.dimensions(), TILE);
            assert_eq!(pic.get_pixel(0, 0).0, [0; 4]);
            assert_eq!(pic.get_pixel(160, 144)[3], 255);
            assert!(pic.pixels().all(|p| p.0[..3].iter().all(|v| *v <= p[3])));
        }
        assert_eq!(draw("试映记录", 23, true).dimensions(), HERO);
        assert_eq!(draw("试映记录", 23, false), draw("试映记录", 23, false));
        assert_ne!(draw("试映记录", 23, false), draw("试映记录", 24, false));
    }
}
