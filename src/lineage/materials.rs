//! Verify the materials of a documented merge only on explicit request.
//! Comparison is downstream of the graph. It must never add a relation.
use super::{Catalog, Fallible, Media, Overview, Work, evolution::Evolution, identity, store};
use image::{ColorType, ImageDecoder, Limits, codecs::png::PngDecoder};
use serde::Serialize;
use std::{
    fmt::Write,
    io::{Cursor, Read},
};

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Set {
    pub versions: [Bundle; 3],
    pub proofs: [String; 2],
    pub part: String,
    pub line: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Bundle {
    pub label: String,
    pub guide: String,
    pub guide_file: String,
    pub files: [Texture; 3],
}
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Texture {
    pub path: String,
    pub file_id: String,
}

// Each edition can have a different export stem. Only take paths already
// confirmed as the one complete LabPBR bundle, never scan nearby folders.
fn bundle(c: &Catalog, work: &Work, b: &Evolution, i: usize) -> Option<Bundle> {
    let v = &work.identity.versions[i];
    fn original<'a>(c: &'a Catalog, id: &'a str) -> Option<&'a str> {
        identity::origin(id, &c.items[id]).file_name()?.to_str()
    }
    let stem = v
        .files
        .iter()
        .find_map(|id| original(c, id)?.strip_suffix(".obj"))?;
    let texture = |suffix: &str| {
        let name = format!("{stem}{suffix}");
        let path = v
            .files
            .iter()
            .find(|id| original(c, id) == Some(name.as_str()))?;
        Some(Texture {
            path: path.clone(),
            file_id: identity::file_id(c, path),
        })
    };
    Some(Bundle {
        label: format!("{} · {}", v.label, b.stages[i].name),
        guide_file: identity::file_id(c, v.guide.as_deref()?),
        guide: v.guide.clone()?,
        files: [texture(".png")?, texture("_n.png")?, texture("_s.png")?],
    })
}

pub(super) fn linked(c: &Catalog, work: &Work, b: &Evolution, k: usize) -> Option<Set> {
    let mut inputs = b
        .links
        .iter()
        .filter(|l| l.to == k && l.from < k && l.relation.is_some());
    let (a, d) = (inputs.next()?, inputs.next()?);
    if inputs.next().is_some()
        || a.from == d.from
        || a.line != d.line
        || a.merge.is_none()
        || a.merge != d.merge
    {
        return None;
    }
    let (base, part) = match (a.label.as_str(), d.label.as_str()) {
        ("底本", "底本") => return None,
        ("底本", _) => (a, d),
        (_, "底本") => (d, a),
        _ => return None,
    };
    Some(Set {
        versions: [
            bundle(c, work, b, base.from)?,
            bundle(c, work, b, part.from)?,
            bundle(c, work, b, k)?,
        ],
        proofs: [base.proof.clone(), part.proof.clone()],
        part: part.label.clone(),
        line: base.line,
    })
}

#[derive(Serialize)]
pub struct Audit {
    pub set: Set,
    pub maps: Vec<Map>,
}
#[derive(Serialize)]
pub struct Map {
    pub name: &'static str,
    pub size: [u32; 2],
    pub base: Delta,
    pub component: Delta,
}
#[derive(Serialize)]
pub struct Delta {
    pub identical: bool,
    pub rgb: usize,
    pub alpha: usize,
}

struct Raw {
    bytes: Vec<u8>,
    rgba: Vec<u8>,
    size: [u32; 2],
}
impl Texture {
    fn media(&self, c: &Catalog) -> Fallible<Media> {
        Media::at(c, &self.path)
            .filter(|m| m.file_id == self.file_id)
            .ok_or_else(|| "贴图身份已变化，请刷新版本脉络".into())
    }
    fn read(&self, c: &Catalog) -> Fallible<Raw> {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let file = self.media(c)?.open()?;
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err("贴图超过核对上限".into());
        }
        let mut limits = Limits::default();
        limits.max_image_width = Some(2048);
        limits.max_image_height = Some(2048);
        limits.max_alloc = Some(48 * 1024 * 1024);
        let decoder = PngDecoder::with_limits(Cursor::new(&bytes), limits)?;
        if decoder.color_type() != ColorType::Rgba8 || decoder.is_apng()? {
            return Err("核对需要 8 位 RGBA 静态 PNG 贴图".into());
        }
        let (w, h) = decoder.dimensions();
        if w > 2048 || h > 2048 {
            return Err("贴图尺寸超过核对上限".into());
        }
        // Retain the original encoded channels, including RGB below fully
        // transparent pixels. Display thumbnails are premultiplied and lossy.
        let mut rgba = vec![0; decoder.total_bytes() as usize];
        decoder.read_image(&mut rgba)?;
        Ok(Raw {
            bytes,
            rgba,
            size: [w, h],
        })
    }
}

impl Raw {
    fn difference(&self, other: &Self) -> Fallible<Delta> {
        if self.size != other.size {
            return Err("贴图尺寸不同，无法逐像素核对".into());
        }
        let mut change = Delta {
            identical: self.bytes == other.bytes,
            rgb: 0,
            alpha: 0,
        };
        let (left, _) = self.rgba.as_chunks::<4>();
        let (right, _) = other.rgba.as_chunks::<4>();
        for (a, b) in left.iter().zip(right) {
            change.rgb += usize::from(a[..3] != b[..3]);
            change.alpha += usize::from(a[3] != b[3]);
        }
        Ok(change)
    }
}
pub(super) const NAMES: [&str; 3] = ["底色", "法线图", "参数图"];

pub(super) fn check(subject: &str, expected: Option<&Set>) -> Fallible<Audit> {
    let c = store::load(&[])?;
    let map = Overview::from_catalog(&c, subject)?;
    let id = super::resolve_report(&c, subject, 1)?.subject;
    let set = map
        .evolutions
        .iter()
        .flat_map(|b| &b.stages)
        .filter_map(|s| s.materials.as_deref())
        .find(|set| set.versions[2].guide == id)
        .ok_or("此版本未同时找到底本、局部沿用依据和三套完整的 LabPBR 贴图")?;
    if expected.is_some_and(|old| old != set) {
        return Err("版本依据或贴图已变化，请刷新版本脉络".into());
    }
    measure(&c, set)
}

pub(super) fn measure(c: &Catalog, set: &Set) -> Fallible<Audit> {
    let mut maps = vec![];
    for (i, name) in NAMES.into_iter().enumerate() {
        let current = set.versions[2].files[i].read(c)?;
        maps.push(Map {
            name,
            size: current.size,
            base: current.difference(&set.versions[0].files[i].read(c)?)?,
            component: current.difference(&set.versions[1].files[i].read(c)?)?,
        });
    }
    for f in set.versions.iter().flat_map(|v| &v.files) {
        f.media(c)?.open()?;
    }
    Ok(Audit {
        set: set.clone(),
        maps,
    })
}

impl Delta {
    pub(crate) fn describe(&self) -> String {
        if self.identical {
            "逐字节相同".into()
        } else if self.rgb == 0 && self.alpha == 0 {
            "像素相同，文件字节不同".into()
        } else {
            format!("RGB 差 {} 处，Alpha 差 {} 处", self.rgb, self.alpha)
        }
    }
}
impl Audit {
    pub fn describe(&self) -> String {
        let [base, part, result] = &self.set.versions;
        let mut text = format!(
            "{} · 贴图核对\n底本 {}　{} 来自 {}\n",
            result.label, base.label, self.set.part, part.label
        );
        for m in &self.maps {
            writeln!(
                text,
                "{}　{} × {}\n  对比{}　{}\n  对比{}　{}",
                m.name,
                m.size[0],
                m.size[1],
                base.label,
                m.base.describe(),
                part.label,
                m.component.describe()
            )
            .unwrap();
        }
        text
    }
}
