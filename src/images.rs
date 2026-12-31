//! Local & remote external image loading, XDG disk caching (`~/.cache/moheng/images/`),
//! Scene-Referred Linear Rec.2020 decoding (including 16-bit / PQ / HLG / Display P3 PNGs),
//! linear-light continuous-domain box-filter downsampling, and IEEE-754 f16 mipmap chains.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::color::{
    ImageColorSpace, bt2020_to_srgb_u8, detect_image_color_space, f32_to_f16, to_linear_bt2020,
};
use crate::config::RemoteImagePolicy;
use crate::index::content_hash;

/// Maximum pixel dimension retained per decoded image (keeps memory & upload bounded).
const MAX_DECODED_DIM: u32 = 2048;
/// Cap concurrent background downloads so opening image-heavy docs stays polite.
const MAX_CONCURRENT_FETCHES: usize = 4;

static ACTIVE_FETCHES: AtomicUsize = AtomicUsize::new(0);

/// Decoded premultiplied Scene-Referred Linear Rec.2020 bitmap (paper white = 1.0; HDR > 1.0).
#[derive(Debug)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub color_space: ImageColorSpace,
    /// Premultiplied Linear Rec.2020 RGBA floats, row-major (`width * height * 4`).
    pub linear_bt2020: Vec<f32>,
}

impl DecodedImage {
    /// Build a full linear-light energy-conserving mipmap chain encoded as IEEE-754 `f16` RGBA
    /// ready for `wgpu::TextureFormat::Rgba16Float`.
    pub fn build_f16_mip_chain(&self) -> Vec<(u32, u32, Vec<u16>)> {
        let mut levels = Vec::new();
        let mut cur_w = self.width.max(1);
        let mut cur_h = self.height.max(1);
        let mut cur = self.linear_bt2020.clone();

        loop {
            let f16_data: Vec<u16> = cur.iter().map(|&v| f32_to_f16(v)).collect();
            levels.push((cur_w, cur_h, f16_data));
            if cur_w == 1 && cur_h == 1 {
                break;
            }
            let next_w = (cur_w / 2).max(1);
            let next_h = (cur_h / 2).max(1);
            cur = downsample_linear_2x(&cur, cur_w, cur_h, next_w, next_h);
            cur_w = next_w;
            cur_h = next_h;
        }
        levels
    }

    /// Tone-map and gamut-map Linear Rec.2020 into premultiplied sRGB `u8` RGBA for SDR PNG export.
    pub fn to_srgb_premul_u8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity((self.width * self.height * 4) as usize);
        for px in self.linear_bt2020.chunks_exact(4) {
            let a = px[3].clamp(0.0, 1.0);
            if a <= 1e-5 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let straight = [px[0] / a, px[1] / a, px[2] / a];
            let srgb = bt2020_to_srgb_u8(straight, 1.0);
            let a_u8 = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            let a16 = a_u8 as u16;
            out.push(((srgb[0] as u16 * a16 + 127) / 255) as u8);
            out.push(((srgb[1] as u16 * a16 + 127) / 255) as u8);
            out.push(((srgb[2] as u16 * a16 + 127) / 255) as u8);
            out.push(a_u8);
        }
        out
    }
}

/// Resolution state of a Markdown image during non-blocking layout.
pub enum ImageState {
    Ready(Arc<DecodedImage>),
    Loading,
    Missing,
}

/// Aspect-ratio-preserving closed-form box fit:
/// `s = min(1, max_w / src_w, max_h / src_h)`.
#[inline]
pub fn fit_box(src_w: f32, src_h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    if src_w <= 0.0 || src_h <= 0.0 || max_w <= 0.0 || max_h <= 0.0 {
        return (0.0, 0.0);
    }
    let s = (max_w / src_w).min(max_h / src_h).min(1.0);
    (src_w * s, src_h * s)
}

/// Exact 2x box-average downsampler in physical linear light (energy-conserving mip step).
fn downsample_linear_2x(src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<f32> {
    let (sw_u, sh_u, dw_u, dh_u) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut dst = vec![0.0_f32; dw_u * dh_u * 4];
    for dy in 0..dh_u {
        let sy0 = (dy * 2).min(sh_u - 1);
        let sy1 = (sy0 + 1).min(sh_u - 1);
        for dx in 0..dw_u {
            let sx0 = (dx * 2).min(sw_u - 1);
            let sx1 = (sx0 + 1).min(sw_u - 1);
            let p00 = (sy0 * sw_u + sx0) * 4;
            let p10 = (sy0 * sw_u + sx1) * 4;
            let p01 = (sy1 * sw_u + sx0) * 4;
            let p11 = (sy1 * sw_u + sx1) * 4;
            let out = (dy * dw_u + dx) * 4;
            for c in 0..4 {
                dst[out + c] = 0.25 * (src[p00 + c] + src[p10 + c] + src[p01 + c] + src[p11 + c]);
            }
        }
    }
    dst
}

/// Exact continuous-domain 2D box-filter downsampler in physical linear light.
pub fn downsample_linear_rgba(src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<f32> {
    let (sw_u, sh_u, dw_u, dh_u) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut dst = vec![0.0_f32; dw_u * dh_u * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return dst;
    }
    let rx = sw as f32 / dw as f32;
    let ry = sh as f32 / dh as f32;
    let inv_area = 1.0 / (rx * ry);

    for dy in 0..dh_u {
        let sy0 = dy as f32 * ry;
        let sy1 = (dy + 1) as f32 * ry;
        let iy0 = (sy0.floor() as usize).min(sh_u - 1);
        let iy1 = (sy1.ceil() as usize).min(sh_u);

        for dx in 0..dw_u {
            let sx0 = dx as f32 * rx;
            let sx1 = (dx + 1) as f32 * rx;
            let ix0 = (sx0.floor() as usize).min(sw_u - 1);
            let ix1 = (sx1.ceil() as usize).min(sw_u);

            let mut acc = [0.0_f32; 4];
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                let row = sy * sw_u;
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    let off = (row + sx) * 4;
                    acc[0] += src[off] * w;
                    acc[1] += src[off + 1] * w;
                    acc[2] += src[off + 2] * w;
                    acc[3] += src[off + 3] * w;
                }
            }
            let out = (dy * dw_u + dx) * 4;
            for c in 0..4 {
                dst[out + c] = acc[c] * inv_area;
            }
        }
    }
    dst
}

/// Percent-decode a UTF-8 URL path component (used for Markdown links & image paths).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

#[inline]
pub fn is_remote_url(raw: &str) -> bool {
    let t = raw.trim().trim_matches(|c| c == '<' || c == '>');
    t.starts_with("http://") || t.starts_with("https://")
}

/// Resolve a Markdown image/link target relative to `base_dir` (returns `None` for remote URLs).
pub fn resolve_local_path(base_dir: Option<&Path>, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches(|c| c == '<' || c == '>');
    if trimmed.is_empty()
        || is_remote_url(trimmed)
        || trimmed.starts_with("data:")
        || trimmed.starts_with("mailto:")
    {
        return None;
    }
    let decoded = if let Some(rest) = trimmed.strip_prefix("file://") {
        percent_decode(rest.strip_prefix("localhost").unwrap_or(rest))
    } else {
        percent_decode(trimmed)
    };
    let p = PathBuf::from(&decoded);
    if p.is_absolute() {
        Some(p)
    } else {
        Some(base_dir.map_or(p.clone(), |dir| dir.join(&p)))
    }
}

/// Return XDG image cache directory (`$XDG_CACHE_HOME/moheng/images` or `~/.cache/moheng/images`).
pub fn disk_cache_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("moheng").join("images"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".cache").join("moheng").join("images"))
}

fn cache_path_for_url(url: &str) -> Option<PathBuf> {
    let dir = disk_cache_dir()?;
    Some(dir.join(format!("{}.img", content_hash(url.as_bytes()))))
}

/// Per-document decoded image cache with non-blocking remote HTTP/HTTPS fetch + XDG disk cache.
pub struct ImageCache {
    base_dir: Option<PathBuf>,
    policy: RemoteImagePolicy,
    entries: HashMap<String, Option<Arc<DecodedImage>>>,
    in_flight: HashSet<String>,
    completed: Arc<Mutex<Vec<(String, Option<Arc<DecodedImage>>)>>>,
    on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl ImageCache {
    pub fn new(base_dir: Option<PathBuf>) -> Self {
        Self::new_with_notify(base_dir, None)
    }

    pub fn new_with_notify(
        base_dir: Option<PathBuf>,
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self::new_with_policy(base_dir, RemoteImagePolicy::Allow, on_ready)
    }

    pub fn new_with_policy(
        base_dir: Option<PathBuf>,
        policy: RemoteImagePolicy,
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            base_dir,
            policy,
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            completed: Arc::new(Mutex::new(Vec::new())),
            on_ready,
        }
    }

    /// Read-only/offscreen layouts have no completion callback and can only
    /// use existing cache entries, even when the live reader may fetch.
    pub(crate) fn effective_remote_policy(&self) -> RemoteImagePolicy {
        match self.policy {
            RemoteImagePolicy::Allow if self.on_ready.is_none() => RemoteImagePolicy::CacheOnly,
            other => other,
        }
    }

    /// Drain finished background downloads into the in-memory cache.
    pub fn poll_completed(&mut self) -> bool {
        let finished = {
            let mut guard = match self.completed.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if guard.is_empty() {
                return false;
            }
            std::mem::take(&mut *guard)
        };
        let mut any = false;
        for (url, img) in finished {
            self.in_flight.remove(&url);
            self.entries.insert(url, img);
            any = true;
        }
        any
    }

    pub fn load_state(&mut self, src: &str) -> ImageState {
        if let Some(cached) = self.entries.get(src) {
            return match cached {
                Some(img) => ImageState::Ready(Arc::clone(img)),
                None => ImageState::Missing,
            };
        }

        if let Some(path) = resolve_local_path(self.base_dir.as_deref(), src) {
            let loaded = decode_file(&path).map(Arc::new);
            self.entries.insert(src.to_owned(), loaded.clone());
            return match loaded {
                Some(img) => ImageState::Ready(img),
                None => ImageState::Missing,
            };
        }

        let url = src.trim().trim_matches(|c| c == '<' || c == '>');
        if is_remote_url(url) {
            if self.policy == RemoteImagePolicy::Deny {
                self.entries.insert(src.to_owned(), None);
                return ImageState::Missing;
            }
            if let Some(cache_path) = cache_path_for_url(url) {
                if cache_path.is_file() {
                    if let Some(img) = decode_file(&cache_path).map(Arc::new) {
                        self.entries.insert(src.to_owned(), Some(Arc::clone(&img)));
                        return ImageState::Ready(img);
                    }
                    let _ = fs::remove_file(&cache_path);
                }
            }
            if self.effective_remote_policy() == RemoteImagePolicy::CacheOnly {
                self.entries.insert(src.to_owned(), None);
                return ImageState::Missing;
            }

            if self.in_flight.contains(src) {
                return ImageState::Loading;
            }
            if let Some(notify) = self.on_ready.clone() {
                self.in_flight.insert(src.to_owned());
                let key = src.to_owned();
                let url_owned = url.to_owned();
                let completed = Arc::clone(&self.completed);
                thread::spawn(move || {
                    while ACTIVE_FETCHES
                        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                            (n < MAX_CONCURRENT_FETCHES).then_some(n + 1)
                        })
                        .is_err()
                    {
                        thread::sleep(Duration::from_millis(25));
                    }
                    let decoded = fetch_and_cache_remote(&url_owned).map(Arc::new);
                    ACTIVE_FETCHES.fetch_sub(1, Ordering::Relaxed);

                    if let Ok(mut guard) = completed.lock() {
                        guard.push((key, decoded));
                    }
                    notify();
                });
                return ImageState::Loading;
            }
        }

        self.entries.insert(src.to_owned(), None);
        ImageState::Missing
    }
}

fn fetch_and_cache_remote(url: &str) -> Option<DecodedImage> {
    let cache_path = cache_path_for_url(url)?;
    let parent = cache_path.parent()?;
    fs::create_dir_all(parent).ok()?;

    // A resize or a quick reopen can overlap a previous worker for the same
    // URL. Only publish complete, decoded files, and never share a partial file.
    let deadline = Instant::now() + Duration::from_secs(15);
    for attempt in 0..2 {
        let tmp = tempfile::NamedTempFile::new_in(parent)
            .ok()?
            .into_temp_path();
        let remaining = deadline.checked_duration_since(Instant::now())?;
        if remaining < Duration::from_millis(100) {
            return None;
        }
        let status = Command::new("curl")
            .args(["-fsSL", "--globoff", "--proto", "=http,https", "--max-time"])
            .arg(format!("{:.3}", remaining.as_secs_f64()))
            .args(["--max-filesize", "20971520", "-A", "Moheng/0.1", "-o"])
            .arg(&tmp)
            .arg(url)
            .status()
            .ok()?;
        if status.success() {
            let image = decode_file(&tmp)?;
            let _ = tmp.persist(&cache_path);
            return Some(image);
        }
        // A reset (including during TLS negotiation) or a truncated transfer
        // gets one retry within the same deadline. Do not retry HTTP errors,
        // certificate verification failures, size limits or bad image data.
        if attempt != 0 || !matches!(status.code(), Some(18 | 35 | 52 | 55 | 56 | 92)) {
            break;
        }
        thread::sleep(Duration::from_millis(400));
    }
    None
}

fn decode_file(path: &Path) -> Option<DecodedImage> {
    let bytes = fs::read(path).ok()?;
    decode_bytes(&bytes)
}

fn decode_bytes(bytes: &[u8]) -> Option<DecodedImage> {
    let color_space = detect_image_color_space(bytes);
    let dyn_img = image::load_from_memory(bytes).ok()?;
    // Preserve full 16-bit precision for 10/12/16-bit HDR PNGs!
    let is_high_bit_depth = matches!(
        dyn_img.color(),
        image::ColorType::L16
            | image::ColorType::La16
            | image::ColorType::Rgb16
            | image::ColorType::Rgba16
            | image::ColorType::Rgb32F
            | image::ColorType::Rgba32F
    );

    let (sw, sh, mut linear_bt2020) = if is_high_bit_depth {
        let rgba16 = dyn_img.to_rgba16();
        let (w, h) = rgba16.dimensions();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for px in rgba16.into_raw().chunks_exact(4) {
            let a = px[3] as f32 / 65535.0;
            let lin = to_linear_bt2020(
                [
                    px[0] as f32 / 65535.0,
                    px[1] as f32 / 65535.0,
                    px[2] as f32 / 65535.0,
                ],
                color_space,
            );
            out.push(lin[0] * a);
            out.push(lin[1] * a);
            out.push(lin[2] * a);
            out.push(a);
        }
        (w, h, out)
    } else {
        let rgba8 = dyn_img.to_rgba8();
        let (w, h) = rgba8.dimensions();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for px in rgba8.into_raw().chunks_exact(4) {
            let a = px[3] as f32 / 255.0;
            let lin = to_linear_bt2020(
                [
                    px[0] as f32 / 255.0,
                    px[1] as f32 / 255.0,
                    px[2] as f32 / 255.0,
                ],
                color_space,
            );
            out.push(lin[0] * a);
            out.push(lin[1] * a);
            out.push(lin[2] * a);
            out.push(a);
        }
        (w, h, out)
    };

    if sw == 0 || sh == 0 {
        return None;
    }

    if sw > MAX_DECODED_DIM || sh > MAX_DECODED_DIM {
        let (fw, fh) = fit_box(
            sw as f32,
            sh as f32,
            MAX_DECODED_DIM as f32,
            MAX_DECODED_DIM as f32,
        );
        let dw = (fw.round() as u32).max(1);
        let dh = (fh.round() as u32).max(1);
        linear_bt2020 = downsample_linear_rgba(&linear_bt2020, sw, sh, dw, dh);
        return Some(DecodedImage {
            width: dw,
            height: dh,
            color_space,
            linear_bt2020,
        });
    }

    Some(DecodedImage {
        width: sw,
        height: sh,
        color_space,
        linear_bt2020,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_box_preserves_aspect_without_upscaling() {
        assert_eq!(fit_box(400.0, 200.0, 800.0, 600.0), (400.0, 200.0));
        assert_eq!(fit_box(1600.0, 800.0, 800.0, 600.0), (800.0, 400.0));
        assert_eq!(fit_box(800.0, 1200.0, 800.0, 600.0), (400.0, 600.0));
    }

    #[test]
    fn linear_box_filter_preserves_hdr_energy() {
        let src = vec![2.5_f32, 1.5, 0.5, 1.0].repeat(8 * 8);
        let dst = downsample_linear_rgba(&src, 8, 8, 3, 5);
        assert_eq!(dst.len(), 3 * 5 * 4);
        for px in dst.chunks_exact(4) {
            assert!((px[0] - 2.5).abs() < 1e-4);
            assert!((px[1] - 1.5).abs() < 1e-4);
            assert!((px[2] - 0.5).abs() < 1e-4);
            assert!((px[3] - 1.0).abs() < 1e-4);
        }
    }
}
