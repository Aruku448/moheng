//! Cover metadata is independent of the file that can actually be opened.
//! Reuse the same art direction at every scale, even for local-only requests.
use super::*;
use crate::{
    UserEvent,
    canvas::viewer::Viewer,
    lineage::{Illustration, Media, MediaKind},
};
use std::sync::Arc;
use winit::event_loop::EventLoopProxy;

mod manuscript;

pub(super) fn display_title<'a>(role: &str, name: &'a str, caption: &'a str, v: &str) -> &'a str {
    if role == "试听记录" {
        return name.rsplit(" · ").next().unwrap_or(name);
    }
    if name.chars().count() > 24 && !caption.is_empty() && caption.chars().count() < 20 {
        return if v.is_empty() {
            caption
        } else {
            caption
                .strip_suffix(v)
                .filter(|s| !s.is_empty())
                .unwrap_or(caption)
        };
    }
    name.split(['　'])
        .next()
        .unwrap_or(name)
        .split(" · ")
        .next()
        .unwrap_or(name)
}
pub(super) fn cover_style(
    role: &'static str,
    name: &str,
    preview: &str,
    attempt: bool,
) -> &'static str {
    match role {
        "设计" if preview.contains("已撤回") || preview.contains("样片") => "星夜",
        "设计" if name.contains("排练") => "光海",
        "设计" if !attempt => "构想",
        other => other,
    }
}

pub(super) struct Jacket<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub version: &'a str,
    pub role: &'static str,
    pub style: &'static str,
    pub status: &'a str,
    pub media: Option<&'a Media>,
    pub excerpt: &'a str,
    pub lines: Option<(usize, usize)>,
    pub illustrations: &'a [Illustration],
}
impl Jacket<'_> {
    pub fn subtitle(&self) -> String {
        let role = if self.status == "文件" {
            self.role
        } else {
            self.status
        };
        if self.version.is_empty() || self.version == "未标版本" {
            role.to_owned()
        } else {
            format!("{role}   ·   {}", self.version)
        }
    }
}

pub(super) struct Library<'a> {
    pub design: &'a mut Design,
    pub viewer: &'a mut Viewer,
    pub proxy: &'a EventLoopProxy<UserEvent>,
}
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Waveform,
    Original(MediaKind),
    Embedded(usize),
    Text,
    Placeholder,
}
pub(super) struct Picture {
    pixels: Arc<image::RgbaImage>,
    source: Source,
    wide: bool,
}
impl Picture {
    pub(super) fn split(&self) -> bool {
        !self.wide
            && matches!(
                self.source,
                Source::Original(_) | Source::Embedded(_) | Source::Waveform
            )
    }
    pub(super) fn manuscript(&self) -> bool {
        self.source == Source::Text
    }
}
impl Library<'_> {
    pub fn hero(&mut self, j: &Jacket) -> Picture {
        self.fit(j, Some(2.))
    }

    pub fn tile(&mut self, j: &Jacket, rect: Rect) -> Picture {
        let mut pic = self.fit(j, None);
        if pic.split() {
            pic.pixels = self.design.tile(&pic.pixels, rect[2] / rect[3]);
        }
        pic
    }

    // Keep the source of the image independent from the primary action.
    // In particular an illustration does not turn a document into a photo.
    pub fn fit(&mut self, j: &Jacket, aspect: Option<f32>) -> Picture {
        let wide = aspect.is_some();
        let mut load = |m: &Media| self.viewer.poster(m, self.proxy, wide);
        let found = if let Some(media) = j.media {
            load(media).map(|img| {
                (
                    img.pixels,
                    if img.waveform {
                        Source::Waveform
                    } else {
                        Source::Original(media.kind)
                    },
                )
            })
        } else {
            j.illustrations
                .iter()
                .enumerate()
                .find_map(|(k, a)| load(&a.media).map(|img| (img.pixels, Source::Embedded(k))))
        };
        if let Some((img, source)) = found {
            let fill = aspect.filter(|_| {
                img.width() as f32 / img.height() as f32 >= 1.45
                    && source != Source::Original(MediaKind::Audio)
            });
            let pixels = match fill {
                Some(ratio) => self.design.photo(&img, ratio),
                None => img,
            };
            return Picture {
                pixels,
                source,
                wide: fill.is_some(),
            };
        }
        if j.lines.is_some() && !j.excerpt.trim().is_empty() {
            Picture {
                pixels: self.design.page(j.style, j.excerpt, wide),
                source: Source::Text,
                wide,
            }
        } else {
            Picture {
                pixels: self.design.cover(j.style, j.id, wide),
                source: Source::Placeholder,
                wide,
            }
        }
    }
    pub fn tint(&mut self, pic: &Picture, dark: bool) -> Color {
        self.design.tint(&pic.pixels, dark)
    }
}

impl Frame<'_> {
    fn artwork(&mut self, j: &Jacket, pic: &Picture, slot: usize, r: Rect) {
        self.ink
            .poster(usize::MAX - 70 - slot, self.rect(r), &pic.pixels);
        match pic.source {
            Source::Placeholder => self.imprint(j.style, j.title, j.version, r, pic.wide),
            Source::Text => self.typeset(j, r, pic.wide),
            _ => (),
        }
    }

    pub(super) fn focal_art(&mut self, j: &Jacket, pic: &Picture, rect: Rect, base: Color) {
        let [x, y, w, h] = rect;
        if pic.split() {
            self.panel(rect, h * 0.06, base, CLEAR);
            self.ink.picture(
                usize::MAX - 140,
                self.rect([x + w * 0.47, y + h * 0.05, w * 0.50, h * 0.90]),
                &pic.pixels,
            );
        } else {
            self.artwork(j, pic, 0, rect);
        }
        let label = match pic.source {
            Source::Original(MediaKind::Image) | Source::Text => return,
            Source::Original(MediaKind::Video) => "视频关键帧",
            Source::Original(MediaKind::Audio) => "内嵌封面",
            Source::Waveform => "前段波形",
            Source::Embedded(k) => &format!("文中插图  ·  第 {} 行  ›", j.illustrations[k].line),
            Source::Placeholder => "示意封面",
        };
        let em = (w * 0.027).clamp(10., 13.);
        let width = self.measure_title(label, em) + 22.;
        let area = [x + w - width - 12., y + 11., width, em + 12.];
        let hot = if let Source::Embedded(k) = pic.source {
            self.hit(area, Action::Open(j.illustrations[k].media.canvas()))
        } else {
            false
        };
        self.panel(
            area,
            16.,
            opacity(rgb(0x101016), if hot { 0.99 } else { 0.72 }),
            CLEAR,
        );
        self.text(
            [area[0] + 11., area[1] + 6. + em * 0.85],
            width - 12.,
            em,
            false,
            rgb(0xf6f5fc),
            label,
        );
    }

    // The photo or illustrated cover is the primary hit area. Supporting
    // actions below it remain separate so a tap never opens two surfaces.
    pub(super) fn focal(&mut self, j: &Jacket, pic: &Picture, rect: Rect, cmd: Action) {
        let [x, y, w, h] = rect;
        let hover = self.control(rect, cmd);
        for n in 1..=5 {
            let r = n as f32 * 2.;
            self.panel(
                [x - r, y + 0.35 * r, w + 2. * r, h + r],
                h * 0.06 + r,
                opacity(rgb(0), 0.034),
                CLEAR,
            );
        }
        if hover > 0. {
            self.panel(
                [x - 2., y - 2., w + 4., h + 4.],
                h * 0.06 + 2.,
                opacity(self.colors.accent, hover),
                CLEAR,
            );
        }
        let white = rgb(0xffffff);
        let px = x + w * 0.059;
        let width = w * if pic.split() { 0.375 } else { 0.45 };
        self.focal_art(j, pic, rect, rgb(0x242431));
        self.text(
            [px, y + h * 0.42],
            width,
            (h * 0.07).clamp(13., 16.),
            true,
            white,
            &j.subtitle(),
        );
        self.fitted([px, y + h * 0.655], width, h * 0.154, 18., white, j.title);
    }
    pub(super) fn jacket_tile(&mut self, j: &Jacket, pic: &Picture, slot: usize, r: Rect) {
        self.artwork(j, pic, slot + 1, r);
        if pic.source == Source::Placeholder && r[2] >= 80. {
            let [x, y, w, h] = r;
            let em = (h * 0.079).clamp(9., 12.);
            let label = "示意";
            let width = em * 2. + 14.;
            self.panel(
                [x + w - width - 6., y + 6., width, em + 8.],
                10.,
                opacity(rgb(0x11111b), 0.68),
                CLEAR,
            );
            self.text(
                [x + w - width + 1., y + 10. + em * 0.85],
                width,
                em,
                false,
                rgb(0xffffff),
                label,
            );
        }
    }
    pub(super) fn satellite(
        &mut self,
        j: &Jacket,
        lib: &mut Library<'_>,
        slot: usize,
        [cx, cy]: [f32; 2],
        cmd: Action,
        subtitle: &str,
    ) {
        let w = 174.;
        let h = 143.;
        let hover = self.hit(
            [cx - w * 0.5 - 7., cy - h * 0.5 - 8., w + 14., h + 62.],
            cmd,
        );
        let y = cy - h * 0.5 - if hover { 5. } else { 0. };
        let x = cx - w * 0.5;
        let rect = [x, y, w, h];
        let pic = lib.tile(j, rect);
        self.jacket_tile(j, &pic, slot, rect);
        let p = self.colors;
        self.text(
            [x, y + h + 25.],
            w + 12.,
            17.,
            true,
            if hover { p.accent } else { p.ink },
            j.title,
        );
        self.text([x, y + h + 47.], w + 16., 13., false, p.muted, subtitle);
    }
}
