//! Project one verified, one-hop report onto a concrete file or fragment.
//! Work membership never propagates adoption to siblings or other editions.
use super::{
    Catalog, Fallible, Media, Step,
    discovery::Budget,
    extract::Kind,
    fragment::{self, Fragment},
    graph::Evidence,
    identity::{self, Identity},
    overview, printable, resolve_report, store, studio,
};
use moheng::{index::slugify_heading, span::Span};
use serde::Serialize;
use std::{collections::BTreeSet, fmt::Write};

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Focus {
    pub subject: String,
    pub expected_file: Option<String>,
    pub fragment: Option<String>,
    /// The reader's current, unsaved selection, tied to its immutable snapshot.
    pub selection: Option<(String, Vec<Span>)>,
}

impl Focus {
    pub fn new(subject: String) -> Self {
        Self {
            subject,
            ..Self::default()
        }
    }
}

// Rendering metadata for this carrier only. Neither preview text nor a
// media capability participates in identity, graph traversal or JSON.
#[derive(Default)]
pub struct CanvasArt {
    pub role: &'static str,
    pub title: String,
    pub caption: String,
    pub attempt: bool,
    pub preview: String,
    pub line: Option<usize>,
    pub illustrations: Vec<super::Illustration>,
    pub proof: Option<String>,
    pub markdown: Option<std::sync::Arc<super::MarkdownFile>>,
    pub media: Option<Media>,
}

#[derive(Serialize)]
pub struct Branch {
    #[serde(skip)]
    pub art: CanvasArt,
    #[serde(skip)]
    kind: Kind,
    pub target: Identity,
    pub relation: &'static str,
    pub evidence: Vec<Evidence>,
    pub local_fragments: Vec<String>,
    pub target_fragment: Option<String>,
}

impl Branch {
    pub fn short_label(&self) -> &'static str {
        studio::label(self.kind)
    }
}

#[derive(Serialize)]
pub struct Neighborhood {
    #[serde(skip)]
    pub timeline: super::Timeline,
    #[serde(skip)]
    pub art: CanvasArt,
    pub identity: Identity,
    /// Browsing context for a study. This does not merge its identity
    /// with the parent work or assert that it was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edition: Option<identity::EditionLocation>,
    pub fragments: Vec<Fragment>,
    pub selected: Option<String>,
    pub inputs: Vec<Branch>,
    pub outputs: Vec<Branch>,
    pub clues: usize,
    pub skipped_texts: usize,
    #[serde(skip)]
    pub focus: Focus,
    #[serde(skip)]
    carriers: std::collections::BTreeMap<String, String>,
}

fn text(c: &Catalog, item: &Identity) -> Fallible<String> {
    let hash = item.revision.as_deref().ok_or("来源没有可核对的文本")?;
    let raw = store::read_text(&c.path(&item.path).ok_or("来源不在已选范围内")?)?;
    if blake3::hash(raw.as_bytes()).to_hex().as_str() != hash {
        return Err("来源版本已变化，请重新选择片段".into());
    }
    Ok(raw)
}

fn choose<'a>(all: &'a [Fragment], selector: &str) -> Fallible<&'a Fragment> {
    let line = selector
        .strip_prefix('L')
        .and_then(|n| n.parse::<usize>().ok());
    let mut matches = all.iter().filter(|f| match line {
        Some(n) => f.line == n && f.kind != "excerpt",
        None => f.id == selector || (f.title == selector && !selector.starts_with("frag-")),
    });
    let first = matches
        .next()
        .ok_or("片段未找到或来源版本已变化，请重新选择")?;
    if matches.next().is_some() {
        return Err("片段有歧义，请指定唯一的片段编号".into());
    }
    Ok(first)
}

fn attached<'a>(
    all: &'a [Fragment],
    item: &Identity,
    proof: &Evidence,
    source: bool,
) -> Vec<&'a Fragment> {
    let anchor = if source {
        &proof.from_anchor
    } else {
        &proof.to_anchor
    };
    if let Some(anchor) = anchor {
        let slug = slugify_heading(anchor);
        let hits: Vec<_> = all
            .iter()
            .filter(|f| f.heading_slug.as_ref() == Some(&slug))
            .collect();
        return if hits.len() == 1 { hits } else { vec![] };
    }
    if proof.file != item.path || item.revision.as_ref() != Some(&proof.version) {
        return vec![];
    }
    let row = all
        .iter()
        .find(|f| matches!(f.kind.as_str(), "line" | "timed") && f.line == proof.line);
    all.iter()
        .filter(|f| {
            if f.kind == "excerpt" {
                // The gap between disjoint selections is never part of an excerpt.
                // Markdown records carry the link range. Requiring intersection
                // avoids attributing adjacent links on the same row to the selection.
                if let Some([start, end]) = proof.evidence_span {
                    f.spans.iter().any(|&[a, b]| a < end && b > start)
                } else {
                    row.is_some_and(|r| f.spans.iter().any(|&[a, b]| a <= r.start && r.end <= b))
                }
            } else {
                (f.line..=f.end_line).contains(&proof.line)
            }
        })
        .collect()
}

fn branches(
    c: &Catalog,
    map: &Neighborhood,
    steps: Vec<Step>,
    incoming: bool,
) -> Fallible<Vec<Branch>> {
    let mut result = Vec::new();
    for step in steps {
        let mut edge = step.edge;
        let mut local = BTreeSet::new();
        edge.evidence.retain(|proof| {
            let hits = attached(&map.fragments, &map.identity, proof, !incoming);
            if map
                .selected
                .as_ref()
                .is_some_and(|id| !hits.iter().any(|f| &f.id == id))
            {
                return false;
            }
            local.extend(hits.into_iter().map(|f| f.id.clone()));
            true
        });
        if edge.evidence.is_empty() {
            continue;
        }
        let endpoint = if incoming { edge.from } else { edge.to };
        let mut target = identity::identify(c, &endpoint.id);
        target.status = endpoint.status;
        let mut target_fragment = None;
        if target.revision.is_some()
            && edge.evidence.iter().any(|p| {
                p.file == target.path
                    || (if incoming {
                        &p.from_anchor
                    } else {
                        &p.to_anchor
                    })
                    .is_some()
            })
        {
            let all = fragment::fragments(c, &target.path, &target.file_id, &target.version_id)?;
            // Only refocus automatically when every proof points at the same
            // destination. Prefer a timed cue or a row over its parent heading.
            let specific = |p: &Evidence| {
                attached(&all, &target, p, incoming)
                    .into_iter()
                    .min_by_key(|f| f.kind == "section")
                    .map(|f| f.id.clone())
            };
            let first = specific(&edge.evidence[0]);
            if first.is_some() && edge.evidence.iter().skip(1).all(|p| specific(p) == first) {
                target_fragment = first;
            }
        }
        result.push(Branch {
            art: CanvasArt::default(),
            kind: edge.kind,
            target,
            relation: edge.relation,
            evidence: edge.evidence,
            local_fragments: local.into_iter().collect(),
            target_fragment,
        });
    }
    Ok(result)
}

impl Neighborhood {
    pub fn cue(&self) -> Option<&super::Cue> {
        self.timeline.for_fragment(self.selected.as_deref())
    }
    pub fn load(subject: &str, fragment: Option<&str>) -> Fallible<Self> {
        Self::project(
            &store::load(&[])?,
            Focus {
                fragment: fragment.map(str::to_owned),
                ..Focus::new(subject.into())
            },
        )
    }
    pub(super) fn from_catalog(c: &Catalog, focus: Focus) -> Fallible<Self> {
        let mut map = Self::project(c, focus)?;
        // Only the native canvas needs covers. CLI and slice requests do
        // not need to open extra neighboring files or allocate thumbnails.
        map.prepare_art(c);
        map.timeline = super::Timeline::local(c, &map);
        Ok(map)
    }
    fn project(c: &Catalog, mut focus: Focus) -> Fallible<Self> {
        let report = resolve_report(c, &focus.subject, 1)?;
        if !report.subject.contains('/') {
            return Err("请选择具体成果。项目概览请使用 --lineage-view".into());
        }
        let id = identity::identify(c, &report.subject);
        if focus
            .expected_file
            .as_ref()
            .is_some_and(|file| file != &id.file_id)
        {
            return Err("作品路径已被复用或来源已变化，请刷新全景".into());
        }
        let mut fragments = fragment::fragments(c, &id.path, &id.file_id, &id.version_id)?;
        let spans = if let Some((hash, spans)) = &focus.selection {
            if Some(hash) != id.revision.as_ref() {
                return Err("选区来自不同版本，请重读后重选".into());
            }
            Some(spans.clone())
        } else if let Some(key) = focus
            .subject
            .strip_prefix('@')
            .filter(|k| k.starts_with("ex-"))
        {
            Some(crate::evidence::verified_spans(key, &text(c, &id)?)?)
        } else {
            None
        };
        if let Some(spans) = spans {
            let f = fragment::excerpt(c, &id.path, &id.file_id, &id.version_id, &spans)?;
            focus.fragment.get_or_insert_with(|| f.id.clone());
            fragments.insert(0, f);
        }
        let selected = focus
            .fragment
            .as_deref()
            .map(|s| choose(&fragments, s).map(|f| f.id.clone()))
            .transpose()?;
        focus.fragment = selected.clone();
        let mut map = Self {
            art: CanvasArt::default(),
            timeline: Default::default(),
            carriers: Default::default(),
            edition: identity::location(c, &id.path),
            identity: id,
            fragments,
            selected,
            inputs: vec![],
            outputs: vec![],
            focus,
            clues: report.clues.len(),
            skipped_texts: report.skipped_texts,
        };
        map.inputs = branches(c, &map, report.upstream, true)?;
        map.outputs = branches(c, &map, report.downstream, false)?;
        Ok(map)
    }
    fn prepare_art(&mut self, c: &Catalog) {
        self.carriers = self
            .identity
            .versions
            .iter()
            .flat_map(|v| v.files.iter())
            .map(|path| (path.clone(), identity::file_id(c, path)))
            .collect();
        let ids = std::iter::once(&self.identity)
            .chain(self.inputs.iter().chain(&self.outputs).map(|b| &b.target));
        let labels = overview::canvas_labels(c, ids);
        // Central work first. Branches beyond this budget retain their
        // headings, type and direct evidence without opening more files.
        let mut budget = Budget::new(c, 4 * 1024 * 1024, 12);
        let mut render = |id: &Identity, selected: Option<&Fragment>| {
            let (caption, category) = &labels[&id.path];
            let card = budget.card(c, id, caption, category, selected);
            let media = Media::at(c, &id.path).filter(|m| m.file_id == id.file_id);
            CanvasArt {
                role: card.role,
                title: card.title,
                caption: caption.clone(),
                attempt: card.attempt,
                preview: card.preview,
                line: card.line,
                illustrations: card.illustrations,
                proof: card.proof,
                markdown: c.markdown(&id.path),
                media,
            }
        };
        self.art = render(&self.identity, self.selected_fragment());
        for b in self.inputs.iter_mut().chain(&mut self.outputs) {
            b.art = render(&b.target, None);
        }
    }

    pub fn carrier_focus(&self, path: &str) -> Focus {
        Focus {
            expected_file: self.carriers.get(path).cloned(),
            ..Focus::new(path.to_owned())
        }
    }
    pub fn fragment_focus(&self, index: usize) -> Focus {
        let f = &self.fragments[index];
        if f.kind == "excerpt" {
            Focus {
                fragment: Some(f.id.clone()),
                ..self.focus.clone()
            }
        } else {
            Focus {
                fragment: Some(f.id.clone()),
                ..Focus::new(self.identity.path.clone())
            }
        }
    }
    pub fn selected_fragment(&self) -> Option<&Fragment> {
        let id = self.selected.as_ref()?;
        self.fragments.iter().find(|f| &f.id == id)
    }
    pub fn original(focus: Focus) -> Fallible<(Self, Vec<String>)> {
        let c = store::load(&[])?;
        let map = Self::project(&c, focus)?;
        let f = map.selected_fragment().ok_or("未选择片段")?;
        let raw = text(&c, &map.identity)?;
        let parts = f
            .spans
            .iter()
            .map(|&[a, b]| {
                raw.get(a..b)
                    .map(str::to_owned)
                    .ok_or_else(|| "片段范围无效".into())
            })
            .collect::<Fallible<_>>()?;
        Ok((map, parts))
    }
    pub fn describe(&self) -> String {
        let i = &self.identity;
        let mut s = format!(
            "作品　{}  {}\n版本　{}  {}\n文件　{}  {}  〔{}〕\n{}\n",
            i.work_title,
            i.work_id,
            i.version_label,
            i.version_id,
            i.path,
            i.file_id,
            i.status,
            i.basis
        );
        if let Some(hash) = &i.revision {
            writeln!(s, "内容指纹　{hash}").unwrap();
        }
        for v in &i.versions {
            writeln!(s, "  {}　{}", v.label, v.files.join("、")).unwrap();
        }
        writeln!(s, "\n局部片段（{}）", self.fragments.len()).unwrap();
        for f in &self.fragments {
            let tick = if self.selected.as_ref() == Some(&f.id) {
                "→"
            } else {
                " "
            };
            writeln!(
                s,
                "{tick} L{}–{}　{}　{}",
                f.line, f.end_line, f.title, f.id
            )
            .unwrap();
        }
        for (name, branches) in [("依据与输入", &self.inputs), ("采用与输出", &self.outputs)]
        {
            writeln!(s, "\n{name}（{}）", branches.len()).unwrap();
            for b in branches {
                writeln!(
                    s,
                    "  {}　{}  {}  {}  〔{}〕",
                    b.relation,
                    b.target.work_title,
                    b.target.version_label,
                    b.target.path,
                    b.target.status
                )
                .unwrap();
                for p in &b.evidence {
                    writeln!(s, "    {}:{}  #{}", p.file, p.line, p.key).unwrap();
                }
            }
        }
        writeln!(s, "\n文件另有 {} 条引用与提及，未计入采用。", self.clues).unwrap();
        if self.skipped_texts > 0 {
            writeln!(s, "本组有 {} 份文本未解析。", self.skipped_texts).unwrap();
        }
        s.split('\n').map(printable).collect::<Vec<_>>().join("\n")
    }
}
