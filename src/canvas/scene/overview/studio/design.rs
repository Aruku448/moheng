use super::{Color, art};
use image::RgbaImage;
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

type Chroma = [f32; 3];
const FADE: Duration = Duration::from_millis(280);

struct Cover {
    page: bool,
    role: String,
    id: String,
    image: Arc<RgbaImage>,
}

#[derive(Default)]
pub(in crate::canvas) struct Design {
    tiles: Vec<Cover>,
    heroes: Vec<Cover>,
    photo: Option<(Weak<RgbaImage>, f32, Arc<RgbaImage>)>,
    crops: Vec<(Weak<RgbaImage>, f32, Arc<RgbaImage>)>,
    // Also accepts real images from the viewer, without extending their lifetime.
    samples: Vec<(Weak<RgbaImage>, Chroma)>,
    fade: Option<Fade>,
}

impl Design {
    pub(in crate::canvas::scene) fn cover(
        &mut self,
        role: &str,
        id: &str,
        wide: bool,
    ) -> Arc<RgbaImage> {
        self.cached(role, id, wide, false)
    }

    pub(in crate::canvas::scene) fn page(
        &mut self,
        role: &str,
        excerpt: &str,
        wide: bool,
    ) -> Arc<RgbaImage> {
        self.cached(role, excerpt, wide, true)
    }

    fn cached(&mut self, role: &str, id: &str, wide: bool, page: bool) -> Arc<RgbaImage> {
        let (cache, limit) = if wide {
            (&mut self.heroes, 2)
        } else {
            (&mut self.tiles, 22)
        };
        let entry = if let Some(i) = cache
            .iter()
            .position(|c| c.page == page && c.role == role && c.id == id)
        {
            cache.remove(i)
        } else {
            if cache.len() == limit {
                cache.remove(0);
            }
            let hash = blake3::hash(id.as_bytes());
            let seed = u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap());
            Cover {
                page,
                role: role.to_owned(),
                id: id.to_owned(),
                image: Arc::new(if page {
                    art::paper(role, seed, wide)
                } else {
                    art::draw(role, seed, wide)
                }),
            }
        };
        let image = entry.image.clone();
        cache.push(entry);
        image
    }

    pub(in crate::canvas::scene) fn photo(
        &mut self,
        source: &Arc<RgbaImage>,
        aspect: f32,
    ) -> Arc<RgbaImage> {
        let key = Arc::downgrade(source);
        if let Some((old, ratio, img)) = &self.photo
            && old.ptr_eq(&key)
            && (ratio - aspect).abs() < 0.003
        {
            return img.clone();
        }
        let img = Arc::new(art::photo(source, aspect));
        self.photo = Some((key, aspect, img.clone()));
        img
    }

    pub(in crate::canvas::scene) fn tile(
        &mut self,
        source: &Arc<RgbaImage>,
        aspect: f32,
    ) -> Arc<RgbaImage> {
        let key = Arc::downgrade(source);
        self.crops.retain(|(k, _, _)| k.strong_count() > 0);
        if let Some((_, _, pixels)) = self
            .crops
            .iter()
            .find(|(k, a, _)| k.ptr_eq(&key) && (a - aspect).abs() < 0.005)
        {
            return pixels.clone();
        }
        if self.crops.len() >= 32 {
            self.crops.remove(0);
        }
        let pixels = Arc::new(art::tile(source, aspect));
        self.crops.push((key, aspect, pixels.clone()));
        pixels
    }

    pub(in crate::canvas) fn animating(&self) -> bool {
        self.fade
            .as_ref()
            .is_some_and(|f| f.from != f.to && f.start.elapsed() < FADE)
    }

    pub(in crate::canvas::scene) fn tint(&mut self, image: &Arc<RgbaImage>, dark: bool) -> Color {
        self.samples.retain(|(key, _)| key.strong_count() > 0);
        let key = Arc::downgrade(image);
        let to = if let Some((_, c)) = self.samples.iter().find(|(k, _)| k.ptr_eq(&key)) {
            *c
        } else {
            let c = sample(image);
            self.samples.push((key, c));
            c
        };
        let now = Instant::now();
        let fade = self.fade.get_or_insert(Fade {
            from: to,
            to,
            start: now,
        });
        if fade.to != to {
            *fade = Fade {
                from: fade.at(now),
                to,
                start: now,
            };
        }
        let [r, g, b] = fade.at(now).map(|c| {
            if dark {
                (40. + c * 64.).clamp(18., 62.) / 255.
            } else {
                (231. + c * 72.).clamp(197., 252.) / 255.
            }
        });
        [r, g, b, 1.]
    }
}

struct Fade {
    from: Chroma,
    to: Chroma,
    start: Instant,
}
impl Fade {
    fn at(&self, now: Instant) -> Chroma {
        let t = ((now - self.start).as_secs_f32() / FADE.as_secs_f32()).min(1.);
        let eased = t * t * (3. - 2. * t);
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * eased)
    }
}

// Keep chroma separate from lightness so switching themes preserves the hue.
// Favour saturated midtones, retaining a neutral contribution from grey areas.
fn sample(image: &RgbaImage) -> Chroma {
    let mut sum = [0.; 3];
    let mut weight = 0_f32;
    let dx = image.width().div_ceil(48).max(1);
    let dy = image.height().div_ceil(32).max(1);
    for y in (dy / 2..image.height()).step_by(dy as usize) {
        for x in (dx / 2..image.width()).step_by(dx as usize) {
            let [r, g, b, a] = image.get_pixel(x, y).0.map(f32::from);
            let high = r.max(g).max(b);
            let low = r.min(g).min(b);
            let mid = (low + high) * 0.5;
            if a < 240. || !(23.0..233.0).contains(&mid) {
                continue;
            }
            let value = high.max(60.);
            let saturation = (high - low) / value;
            let w = (0.08 + saturation * saturation) * (256. - mid);
            let mean = (r + g + b) / 3.;
            for (acc, channel) in sum.iter_mut().zip([r, g, b]) {
                *acc += (channel - mean) / value * w;
            }
            weight += w;
        }
    }
    sum.map(|c| c / weight.max(1.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_and_transparent_pixels_do_not_add_a_cast() {
        let mut image = RgbaImage::from_pixel(2, 1, image::Rgba([120, 120, 120, 255]));
        for pixel in [[0, 255, 0, 0], [255, 245, 245, 255], [0, 0, 15, 255]] {
            image.put_pixel(0, 0, image::Rgba(pixel));
            assert_eq!(sample(&image), [0.; 3]);
        }
    }

    #[test]
    fn theme_switch_reuses_colour_and_image_switch_fades() {
        let mut d = Design::default();
        let red = Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([220, 50, 10, 255])));
        let dark = d.tint(&red, true);
        let light = d.tint(&red, false);
        assert!(light[0] > light[1] && light[1] > dark[0] && dark[0] > dark[1]);
        assert_eq!(d.samples.len(), 1);
        assert!(!d.animating());
        drop(red);
        assert_eq!(d.tint(&Arc::new(RgbaImage::new(1, 1)), false), light);
        assert_eq!(d.samples.len(), 1);
        assert!(d.animating());
    }
}
