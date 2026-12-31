//! Only actual indexed files can be offered for playback. A link, including
//! one naming a missing local file, remains a backstage record.
mod resume;
use super::{Catalog, Request, identity, overview, store};
pub(crate) use resume::Resume;
use serde::Serialize;
use std::{cmp::Ordering, fs::File, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Audio,
    Video,
}

impl MediaKind {
    pub(crate) fn of(ext: &str) -> Option<Self> {
        match ext {
            "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(Self::Image),
            "wav" | "flac" | "ogg" | "mp3" | "m4a" | "aac" | "opus" => Some(Self::Audio),
            "mp4" | "webm" | "mkv" | "mov" | "avi" | "m4v" => Some(Self::Video),
            _ => None,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct Media {
    pub kind: MediaKind,
    pub title: String,
    pub path: String,
    pub file_id: String,
    #[serde(skip)]
    source: store::Asset,
    // A clip needs both the same recording and the same directing document.
    #[serde(skip)]
    pub(super) script: Option<store::Asset>,
}

impl Media {
    pub(crate) fn same_recording(&self, other: &Self) -> bool {
        self.file_id == other.file_id && self.source.same_version(&other.source)
    }

    pub(crate) fn same_script(&self, other: &Self) -> bool {
        match (&self.script, &other.script) {
            (Some(a), Some(b)) => a.same_version(b),
            (None, None) => true,
            _ => false,
        }
    }

    pub(super) fn at(c: &Catalog, id: &str) -> Option<Self> {
        let path = Path::new(id);
        let kind = MediaKind::of(&store::extension(path))?;
        // The registered path and file ID, never a label or another edition,
        // determine both the visible title and which asset can be opened.
        Some(Self {
            kind,
            title: super::printable(path.file_stem()?.to_str()?),
            path: id.to_owned(),
            file_id: identity::file_id(c, id),
            source: c.asset(id)?,
            script: None,
        })
    }

    pub(super) fn list(c: &Catalog, project: &str) -> Vec<Self> {
        let prefix = format!("{project}/");
        let mut items = c
            .items
            .range(prefix.clone()..)
            .take_while(|(id, _)| id.starts_with(&prefix))
            .filter_map(|(id, _)| Self::at(c, id))
            .collect::<Vec<_>>();
        items.sort_by(|a, b| {
            a.priority()
                .cmp(&b.priority())
                .then_with(|| natural(&a.path, &b.path))
        });
        items
    }

    fn priority(&self) -> u8 {
        match self.kind {
            MediaKind::Image => {
                let stem = self
                    .title
                    .split(['·', '-', '_', ' ', '　', '.'])
                    .next()
                    .unwrap_or("");
                let cover = ["cover", "front", "folder", "封面", "专辑封面"]
                    .iter()
                    .any(|name| stem.eq_ignore_ascii_case(name));
                if cover { 0 } else { 3 }
            }
            MediaKind::Audio => 1,
            MediaKind::Video => 2,
        }
    }

    pub fn open(&self) -> Result<File, String> {
        if let Some(script) = &self.script {
            script
                .open()
                .map_err(|_| "时码文稿已变化，请按 R 刷新画布")?;
        }
        self.source
            .open()
            .map_err(|_| "媒体不可用或已变化，请按 R 刷新全景".into())
    }

    pub fn canvas(&self) -> Request {
        overview::open(&self.path, &self.file_id)
    }

    pub(crate) fn decisions(&self) -> Request {
        Request::Decisions(super::decisions::Selection {
            path: self.path.clone(),
            file_id: Some(self.file_id.clone()),
            revision: Some(self.source.revision_key()),
        })
    }
}

// Disc 2 precedes Disc 10 and track 2 precedes track 10. Compare significant
// digit counts first to avoid integer overflow on arbitrary filenames.
fn natural(a: &str, b: &str) -> Ordering {
    fn number(s: &[u8]) -> (&[u8], &[u8]) {
        let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
        let zeros = s[..n].iter().take_while(|&&c| c == b'0').count();
        (&s[zeros..n], &s[n..])
    }
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let (Some((&x, xs)), Some((&y, ys))) = (a.split_first(), b.split_first()) {
        let order;
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (i, rest_a) = number(a);
            let (j, rest_b) = number(b);
            order = i.len().cmp(&j.len()).then_with(|| i.cmp(j));
            (a, b) = (rest_a, rest_b);
        } else {
            order = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
            (a, b) = (xs, ys);
        }
        if !order.is_eq() {
            return order;
        }
    }
    a.len().cmp(&b.len())
}
