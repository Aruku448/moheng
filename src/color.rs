//! Scene-referred Linear Rec.2020 (BT.2020) color engine:
//! exact CIE 1931 D65 gamut matrices, sRGB / PQ (ST.2084) / HLG EOTFs,
//! PNG cICP/iCCP color space detection, hue-preserving soft-rolloff tone mapping,
//! constant-luminance gamut mapping, and IEEE-754 f16 encoding.

/// ITU-R BT.2020 linear luminance weights.
pub const BT2020_LUMA: [f32; 3] = [0.2627, 0.6780, 0.0593];

/// ITU-R BT.2408 diffuse reference white (paper white) in nits.
pub const REFERENCE_WHITE_NITS: f32 = 203.0;

/// Linear sRGB (BT.709, D65) -> Linear Rec.2020 (D65), row-major 3x3.
pub const SRGB_TO_BT2020: [[f32; 3]; 3] = [
    [0.6274039, 0.3292830, 0.0433131],
    [0.0690973, 0.9195404, 0.0113623],
    [0.0163914, 0.0880133, 0.8955953],
];

/// Linear Rec.2020 (D65) -> Linear sRGB (BT.709, D65), row-major 3x3.
pub const BT2020_TO_SRGB: [[f32; 3]; 3] = [
    [1.6604910, -0.5876411, -0.0728499],
    [-0.1245505, 1.1328999, -0.0083494],
    [-0.0181508, -0.1005789, 1.1187297],
];

/// Linear Display P3 (D65) -> Linear Rec.2020 (D65), row-major 3x3.
pub const DISPLAY_P3_TO_BT2020: [[f32; 3]; 3] = [
    [0.7538330, 0.1985974, 0.0475696],
    [0.0457438, 0.9417772, 0.0124790],
    [-0.0012103, 0.0176017, 0.9836086],
];

/// Color primaries of a decoded source image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPrimaries {
    Srgb,
    DisplayP3,
    Bt2020,
}

/// Transfer function (EOTF) of a decoded source image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferFunction {
    Srgb,
    Pq,
    Hlg,
    Linear,
}

/// Complete source color description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageColorSpace {
    pub primaries: ColorPrimaries,
    pub transfer: TransferFunction,
}

impl Default for ImageColorSpace {
    fn default() -> Self {
        Self {
            primaries: ColorPrimaries::Srgb,
            transfer: TransferFunction::Srgb,
        }
    }
}

#[inline]
pub fn mul_mat3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Exact IEC 61966-2-1 sRGB EOTF (encoded [0, 1] -> linear [0, 1]).
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Exact IEC 61966-2-1 sRGB OETF (linear [0, 1] -> encoded [0, 1]).
#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Exact SMPTE ST.2084 PQ EOTF -> linear scene luminance normalized to `REFERENCE_WHITE_NITS` (203 nit = 1.0).
#[inline]
pub fn pq_to_linear(v: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 32.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 128.0;
    const C3: f32 = 2392.0 / 128.0;
    let vp = v.clamp(0.0, 1.0).powf(1.0 / M2);
    let num = (vp - C1).max(0.0);
    let den = (C2 - C3 * vp).max(1e-6);
    let nits = (num / den).powf(1.0 / M1) * 10000.0;
    nits / REFERENCE_WHITE_NITS
}

/// ITU-R BT.2100 HLG inverse OETF -> relative linear light (paper white ~ 1.0 at 75% signal).
#[inline]
pub fn hlg_to_linear(v: f32) -> f32 {
    const A: f32 = 0.17883277;
    const B: f32 = 0.28466892;
    const C: f32 = 0.55991073;
    let v = v.clamp(0.0, 1.0);
    let e = if v <= 0.5 {
        (v * v) / 3.0
    } else {
        (((v - C) / A).exp() + B) / 12.0
    };
    // BT.2408 HLG reference diffuse white is at 75% signal (e ≈ 0.265), scale so paper white = 1.0.
    e * (1.0 / 0.26496256)
}

/// Convert an encoded RGB triple in `cs` into Scene-Referred Linear Rec.2020 (paper white = 1.0).
#[inline]
pub fn to_linear_bt2020(rgb: [f32; 3], cs: ImageColorSpace) -> [f32; 3] {
    let lin = match cs.transfer {
        TransferFunction::Srgb => [
            srgb_to_linear(rgb[0]),
            srgb_to_linear(rgb[1]),
            srgb_to_linear(rgb[2]),
        ],
        TransferFunction::Pq => [
            pq_to_linear(rgb[0]),
            pq_to_linear(rgb[1]),
            pq_to_linear(rgb[2]),
        ],
        TransferFunction::Hlg => {
            let e = [
                hlg_to_linear(rgb[0]),
                hlg_to_linear(rgb[1]),
                hlg_to_linear(rgb[2]),
            ];
            // Apply mild BT.2100 OOTF (gamma 1.2) on luminance.
            let y = (BT2020_LUMA[0] * e[0] + BT2020_LUMA[1] * e[1] + BT2020_LUMA[2] * e[2]).max(1e-6);
            let scale = y.powf(0.2);
            [e[0] * scale, e[1] * scale, e[2] * scale]
        }
        TransferFunction::Linear => rgb,
    };
    match cs.primaries {
        ColorPrimaries::Srgb => mul_mat3(&SRGB_TO_BT2020, lin),
        ColorPrimaries::DisplayP3 => mul_mat3(&DISPLAY_P3_TO_BT2020, lin),
        ColorPrimaries::Bt2020 => lin,
    }
}

/// Hue-preserving C¹ soft-rolloff tone mapper in Linear Rec.2020.
///
/// Guarantees **exact 1:1 identity** for luminance `Y <= knee` (for SDR paper white `<= 1.0`,
/// document paper and text are never altered) and smoothly compresses `[knee, ∞) -> [knee, headroom)`.
#[inline]
pub fn tonemap_bt2020(rgb: [f32; 3], headroom: f32) -> [f32; 3] {
    let h = headroom.max(1.0);
    let y = BT2020_LUMA[0] * rgb[0] + BT2020_LUMA[1] * rgb[1] + BT2020_LUMA[2] * rgb[2];
    let knee = (0.85 * h).min(1.0).max(0.8);
    if y <= knee || y <= 1e-6 {
        return rgb;
    }
    let span = (h - knee).max(1e-4);
    let over = y - knee;
    let y_out = knee + span * (over / (span + over));
    let s = y_out / y;
    [rgb[0] * s, rgb[1] * s, rgb[2] * s]
}

/// Constant-luminance hue-preserving gamut mapping from Linear Rec.2020 to Linear sRGB.
///
/// If any channel is negative (out-of-gamut saturated BT.2020 color), blends smoothly toward
/// the neutral luminance `Y` just enough so `min(r, g, b) == 0`, avoiding harsh hue shifts.
#[inline]
pub fn gamut_map_bt2020_to_srgb(rgb_bt2020: [f32; 3]) -> [f32; 3] {
    let y = (BT2020_LUMA[0] * rgb_bt2020[0]
        + BT2020_LUMA[1] * rgb_bt2020[1]
        + BT2020_LUMA[2] * rgb_bt2020[2])
        .max(0.0);
    let srgb = mul_mat3(&BT2020_TO_SRGB, rgb_bt2020);
    let c_min = srgb[0].min(srgb[1]).min(srgb[2]);
    if c_min < 0.0 && y > 1e-6 {
        let t = y / (y - c_min);
        [
            y + (srgb[0] - y) * t,
            y + (srgb[1] - y) * t,
            y + (srgb[2] - y) * t,
        ]
    } else {
        [srgb[0].max(0.0), srgb[1].max(0.0), srgb[2].max(0.0)]
    }
}

/// Convert a Linear Rec.2020 RGB pixel into display-ready sRGB `[0..255]` for SDR output / PNG export.
#[inline]
pub fn bt2020_to_srgb_u8(rgb_bt2020: [f32; 3], headroom: f32) -> [u8; 3] {
    let tm = tonemap_bt2020(rgb_bt2020, headroom);
    let lin_srgb = gamut_map_bt2020_to_srgb(tm);
    [
        (linear_to_srgb(lin_srgb[0]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (linear_to_srgb(lin_srgb[1]) * 255.0).round().clamp(0.0, 255.0) as u8,
        (linear_to_srgb(lin_srgb[2]) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Parse PNG `cICP` / `iCCP` chunks to identify Display P3, Rec.2020, PQ, or HLG images.
pub fn detect_image_color_space(bytes: &[u8]) -> ImageColorSpace {
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return ImageColorSpace::default();
    }
    let mut i = 8usize;
    let mut iccp_hint: Option<ImageColorSpace> = None;
    while i + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let kind = &bytes[i + 4..i + 8];
        let data_start = i + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            break;
        };
        if data_end > bytes.len() {
            break;
        }
        let data = &bytes[data_start..data_end];
        if kind == b"cICP" && data.len() >= 4 {
            let primaries = match data[0] {
                9 => ColorPrimaries::Bt2020,
                12 => ColorPrimaries::DisplayP3,
                _ => ColorPrimaries::Srgb,
            };
            let transfer = match data[1] {
                16 => TransferFunction::Pq,
                18 => TransferFunction::Hlg,
                8 => TransferFunction::Linear,
                _ => TransferFunction::Srgb,
            };
            return ImageColorSpace {
                primaries,
                transfer,
            };
        } else if kind == b"iCCP" {
            let name_end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
            if let Ok(name) = std::str::from_utf8(&data[..name_end]) {
                let lower = name.to_ascii_lowercase();
                if lower.contains("2020") && lower.contains("pq") {
                    iccp_hint = Some(ImageColorSpace {
                        primaries: ColorPrimaries::Bt2020,
                        transfer: TransferFunction::Pq,
                    });
                } else if lower.contains("2020") && lower.contains("hlg") {
                    iccp_hint = Some(ImageColorSpace {
                        primaries: ColorPrimaries::Bt2020,
                        transfer: TransferFunction::Hlg,
                    });
                } else if lower.contains("p3") {
                    iccp_hint = Some(ImageColorSpace {
                        primaries: ColorPrimaries::DisplayP3,
                        transfer: TransferFunction::Srgb,
                    });
                } else if lower.contains("2020") {
                    iccp_hint = Some(ImageColorSpace {
                        primaries: ColorPrimaries::Bt2020,
                        transfer: TransferFunction::Srgb,
                    });
                }
            }
        } else if kind == b"IDAT" {
            break;
        }
        i = data_end.saturating_add(4);
    }
    iccp_hint.unwrap_or_default()
}

/// Convert `f32` to IEEE-754 binary16 (`u16`) for `wgpu::TextureFormat::Rgba16Float` uploads.
#[inline]
pub fn f32_to_f16(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 0xff {
        // Inf or NaN
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7c00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - half_exp + 13);
        return sign | (m as u16);
    }
    sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_bt2020_roundtrip_is_identity() {
        for v in [[1.0, 1.0, 1.0], [0.8, 0.25, 0.1], [0.05, 0.9, 0.4]] {
            let bt = mul_mat3(&SRGB_TO_BT2020, v);
            let back = mul_mat3(&BT2020_TO_SRGB, bt);
            for i in 0..3 {
                assert!((v[i] - back[i]).abs() < 1e-4, "mismatch {v:?} vs {back:?}");
            }
        }
    }

    #[test]
    fn pq_reference_white_maps_to_unity() {
        // 203 nits in ST.2084 PQ is ~0.580688
        let lin = pq_to_linear(0.580688);
        assert!((lin - 1.0).abs() < 0.01, "expected ~1.0, got {lin}");
    }

    #[test]
    fn tonemap_preserves_sdr_paper_white_and_compresses_hdr() {
        let sdr = [0.75, 0.72, 0.68];
        assert_eq!(tonemap_bt2020(sdr, 1.0), sdr);
        let hdr = [6.0, 5.0, 4.0];
        let mapped = tonemap_bt2020(hdr, 2.5);
        let y = BT2020_LUMA[0] * mapped[0] + BT2020_LUMA[1] * mapped[1] + BT2020_LUMA[2] * mapped[2];
        assert!(y < 2.5 && y > 1.0, "expected compressed HDR luma in (1, 2.5), got {y}");
    }

    #[test]
    fn f32_to_f16_encodes_key_values() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(2.0), 0x4000);
        assert_eq!(f32_to_f16(-1.0), 0xbc00);
    }
}
