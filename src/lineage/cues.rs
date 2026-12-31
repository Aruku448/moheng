//! A timecode is an address in a specific recording, never a new adoption
//! edge. Only links in the same verified text can bind the two. Nothing here
//! is persisted in the project index or changes the CLI projection.
use super::{
    Catalog, Fallible, Focus, Media, MediaKind, Neighborhood, Request,
    discovery::read_verified,
    extract::{Kind, Target},
    fragment::{self, Fragment},
    graph::{self, Resolver},
    identity, printable, store,
};
use moheng::images::percent_decode;
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

pub(super) fn reader_focus(c: &Catalog, path: &str, hash: &str, at: usize) -> Fallible<Focus> {
    let path = c.logical(Path::new(path)).ok_or("文稿不在已登记的项目内")?;
    let id = identity::identify(c, &path);
    if id.revision.as_deref() != Some(hash) {
        return Err("时码文稿未收录或已更新，请重新读取".into());
    }
    let cue = fragment::fragments(c, &path, &id.file_id, &id.version_id)?
        .into_iter()
        .find(|f| f.clock.is_some_and(|span| span.contains_byte(at)))
        .ok_or("未找到该时码，请核对原文")?;
    Ok(Focus {
        subject: path,
        expected_file: Some(id.file_id),
        fragment: Some(cue.id),
        selection: None,
    })
}

#[derive(Default)]
pub struct Timeline {
    pub items: Vec<Cue>,
    pub limited: bool,
}

#[derive(Default)]
pub struct Targets {
    pub files: Vec<Media>,
    pub unavailable: bool,
}

pub struct Cue {
    pub focus: Focus,
    pub line: usize,
    pub start: u64,
    pub end: Option<u64>,
    pub preview: String,
    pub basis: Option<String>,
    proof: Option<String>,
    pub targets: Arc<Targets>,
}

impl Cue {
    pub fn unambiguous(&self) -> bool {
        !self.targets.unavailable && self.targets.files.len() == 1
    }
    pub fn evidence(&self) -> Request {
        if let Some(key) = &self.proof {
            Request::Proof(key.clone())
        } else {
            Request::Slice(self.focus.clone())
        }
    }
    pub fn covers(&self, ms: u64) -> bool {
        match self.end {
            Some(end) => self.start <= ms && ms < end,
            // A point is not an inferred interval stretching to the next cue.
            None => ms == self.start,
        }
    }
}

fn av(raw: &str) -> bool {
    matches!(
        MediaKind::of(&store::extension(Path::new(raw))),
        Some(MediaKind::Audio | MediaKind::Video)
    )
}

impl Targets {
    fn add(&mut self, c: &Catalog, resolver: &Resolver, path: &str, target: &Target) {
        let resolved = resolver.resolve(path, target, None);
        if matches!(resolved.status, "文件" | "原路径已移动")
            && let Some(mut media) = Media::at(c, &resolved.id)
            && media.kind != MediaKind::Image
            && let Some(script) = c.asset(path)
        {
            if !self.files.iter().any(|m| m.file_id == media.file_id) {
                if self.files.len() == 16 {
                    self.unavailable = true;
                    return;
                }
                media.script = Some(script);
                self.files.push(media);
            }
        } else {
            self.unavailable = true;
        }
    }
}

impl Timeline {
    pub fn for_fragment(&self, id: Option<&str>) -> Option<&Cue> {
        self.items
            .iter()
            .find(|q| q.focus.fragment.as_deref() == id)
    }
    pub fn for_media<'a>(
        &'a self,
        file_id: &'a str,
        chosen: Option<&'a str>,
    ) -> impl Iterator<Item = &'a Cue> {
        self.items.iter().filter(move |q| {
            (q.unambiguous() || chosen.is_some() && q.focus.fragment.as_deref() == chosen)
                && q.targets.files.iter().any(|m| m.file_id == file_id)
        })
    }
    pub(super) fn local(c: &Catalog, m: &Neighborhood) -> Self {
        if let Some(media) = &m.art.media {
            return Self::reverse(c, std::slice::from_ref(media));
        }
        let mut out = Self::default();
        if m.fragments.iter().any(|f| f.start_ms.is_some()) {
            let path = &m.identity.path;
            if let Some(hash) = &m.identity.revision
                && let Ok(text) = read_verified(c, path, hash)
            {
                out.add(c, &Resolver::new(c), path, &text, &m.fragments, None);
                // A clip opened from a script can have independent timing
                // notes in other documents, even in another project.
                if let Some(cue) = out.for_fragment(m.selected.as_deref()) {
                    let targets = cue.targets.clone();
                    out.extend_related(c, &targets.files, Some(path));
                }
            } else {
                out.limited = true;
            }
        }
        out
    }

    // First filter by a resolved media link in the existing catalog. Only
    // then verify and parse bounded Markdown sources, including other projects.
    pub(super) fn reverse(c: &Catalog, media: &[Media]) -> Self {
        let mut out = Self::default();
        out.extend_related(c, media, None);
        out
    }
    fn extend_related(&mut self, c: &Catalog, media: &[Media], exclude: Option<&str>) {
        let paths: BTreeSet<_> = media
            .iter()
            .filter(|m| m.kind != MediaKind::Image)
            .map(|m| m.path.as_str())
            .collect();
        if paths.is_empty() {
            return;
        }
        let resolver = Resolver::new(c);
        let mut bytes = 16 * 1024 * 1024;
        let mut docs = 0;
        for (path, item) in &c.items {
            if Some(path.as_str()) == exclude {
                continue;
            }
            let Some(hash) = &item.hash else { continue };
            if !matches!(
                store::extension(Path::new(path)).as_str(),
                "md" | "markdown"
            ) || !item.facts.iter().any(|fact| {
                matches!(&fact.from,Target::Local(raw) if av(raw))
                    && paths.contains(resolver.resolve(path, &fact.from, None).id.as_str())
            }) {
                continue;
            }
            if docs >= 64 || bytes == 0 || self.items.len() >= 4096 {
                self.limited = true;
                break;
            }
            docs += 1;
            let Ok(text) = read_verified(c, path, hash) else {
                self.limited = true;
                continue;
            };
            if text.len() > bytes {
                self.limited = true;
                break;
            }
            bytes -= text.len();
            let id = identity::identify(c, path);
            let fragments =
                fragment::from_text(path, item, &id.file_id, &id.version_id, hash, &text);
            self.add(c, &resolver, path, &text, &fragments, Some(&paths));
        }
        self.items.sort_by_key(|q| q.start);
    }

    fn add(
        &mut self,
        c: &Catalog,
        resolver: &Resolver,
        path: &str,
        text: &str,
        fragments: &[Fragment],
        only: Option<&BTreeSet<&str>>,
    ) {
        let Some(item) = c.items.get(path) else {
            return;
        };
        let Some(first) = fragments.iter().find(|f| f.start_ms.is_some()) else {
            return;
        };
        let lines: Vec<_> = text.lines().take(32).collect();
        let indexed: BTreeMap<_, _> = item
            .facts
            .iter()
            .filter_map(|f| Some((f.evidence_span?, f)))
            .collect();
        let mut links = BTreeMap::<usize, Targets>::new();
        let mut bases = BTreeMap::new();
        for f in &item.facts {
            if f.to != Target::Here || f.kind.clue() {
                continue;
            }
            if f.kind == Kind::Embed && matches!(&f.from,Target::Local(raw) if av(raw)) {
                continue;
            }
            let label = f
                .label
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("查看原文");
            bases.entry(f.line).or_insert_with(|| {
                format!("{} · {}", super::studio::label(f.kind), printable(label))
            });
        }
        // Remote links are intentionally absent from the local index. Read
        // the verified Markdown too so even an unavailable alternative
        // prevents silent fallback to a different recording.
        let mut line = 1;
        let mut prev = 0;
        for (event, span) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
            let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = event
            else {
                continue;
            };
            if !av(&percent_decode(
                dest_url.split(['?', '#']).next().unwrap_or_default(),
            )) {
                continue;
            }
            line += text[prev..span.start]
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
            prev = span.start;
            match indexed.get(&[span.start, span.end]) {
                Some(f)
                    if f.to == Target::Here && matches!(f.kind, Kind::Reference | Kind::Embed) =>
                {
                    links
                        .entry(line)
                        .or_default()
                        .add(c, resolver, path, &f.from);
                }
                // A named creative input is not a playback target.
                Some(_) => {}
                None => links.entry(line).or_default().unavailable = true,
            }
        }
        // Same-row references take precedence even if unavailable. Only a
        // front-of-document media declaration can also target later rows.
        let mut header = Targets::default();
        for (&line, targets) in links.range(..first.line) {
            if line > 32 {
                break;
            }
            if !lines.get(line - 1).is_some_and(|s| declaration(s)) {
                continue;
            }
            header.unavailable |= targets.unavailable;
            for media in &targets.files {
                if !header.files.iter().any(|m| m.file_id == media.file_id) {
                    if header.files.len() >= 16 {
                        header.unavailable = true;
                        break;
                    }
                    header.files.push(media.clone());
                }
            }
        }
        let header = Arc::new(header);
        for f in fragments {
            let Some(start) = f.start_ms else { continue };
            let targets = links
                .remove(&f.line)
                .map(Arc::new)
                .unwrap_or_else(|| header.clone());
            if let Some(scope) = only
                && (targets.unavailable
                    || targets.files.len() != 1
                    || !scope.contains(targets.files[0].path.as_str()))
            {
                continue;
            }
            let basis = bases.remove(&f.line);
            let proof = basis
                .as_ref()
                .map(|_| graph::proof_id(path, &f.revision, f.line));
            self.items.push(Cue {
                focus: Focus {
                    subject: path.into(),
                    fragment: Some(f.id.clone()),
                    expected_file: Some(f.file_id.clone()),
                    selection: None,
                },
                line: f.line,
                start,
                end: f.end_ms,
                preview: {
                    let line = f.preview.trim_start();
                    let caption = f
                        .clock
                        .and_then(|span| line.strip_prefix(&text[span.as_range()]))
                        .unwrap_or(line);
                    let caption = caption.trim_start_matches([' ', '|', '：', ':']);
                    let caption = caption.strip_prefix("起 ").unwrap_or(caption);
                    // If the line already starts with the exact credit shown
                    // beside it, reserve the remaining space for the note.
                    let extra = basis.as_deref().and_then(|b| b.split_once(" · ")).and_then(
                        |(kind, name)| {
                            let tail = caption.strip_prefix(kind)?.strip_prefix(name)?;
                            (tail.is_empty() || tail.starts_with(['，', '。', ',', ' ']))
                                .then_some(tail)
                        },
                    );
                    printable(
                        extra
                            .unwrap_or(caption)
                            .trim_start_matches(['，', '。', ',', ' ']),
                    )
                },
                basis,
                proof,
                targets,
            });
            if self.items.len() >= 4096 {
                self.limited = true;
                break;
            }
        }
    }
}

fn declaration(line: &str) -> bool {
    let line = line.trim();
    let Some((prefix, _)) = line.split_once('[') else {
        return false;
    };
    let prefix = prefix
        .trim_end_matches([' ', '!', '：', ':', '#'])
        .to_ascii_lowercase();
    if !prefix.is_empty() {
        return matches!(
            prefix.as_str(),
            "视频"
                | "音频"
                | "媒体"
                | "影片"
                | "成片"
                | "音源"
                | "播放"
                | "试映"
                | "试听"
                | "video"
                | "audio"
                | "media"
        );
    }
    // An isolated row of links may list several editions with arbitrary
    // names. Prose about a linked example is not a media declaration.
    let mut inside = 0usize;
    for event in Parser::new(line) {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => inside += 1,
            Event::End(pulldown_cmark::TagEnd::Link | pulldown_cmark::TagEnd::Image) => inside -= 1,
            Event::Text(t)
                if inside == 0
                    && !t
                        .chars()
                        .all(|c| c.is_whitespace() || "·/、,，|｜+&".contains(c)) =>
            {
                return false;
            }
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests;
