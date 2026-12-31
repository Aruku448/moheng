//! Paired alternatives can be unnumbered. A review page must be linked from
//! the same local summary as a guide which explicitly links BOTH models.
//! Only a static image + adjacent caption + local model link forms a pair.
//! Javascript, external references and commands in source files stay inert.
use super::*;
use moheng::images::percent_decode;
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

struct Figure {
    image: String,
    element: Option<String>,
    src: String,
    target: String,
    label: String,
    section: usize,
    source: Source,
}

pub(super) struct Pair {
    pub guide: String,
    pub summary: String,
    figures: Vec<Figure>,
    variants: Vec<Variant>,
    screenshot: Option<(String, Source)>,
    others: Vec<(String, Source)>,
    via: Source,
}

fn local(cx: &Context<'_>, file: &str, raw: &str) -> Option<String> {
    let raw = percent_decode(raw.split(['#', '?']).next()?);
    if raw.is_empty() || raw.contains([':', '\\', '\0']) || Path::new(&raw).is_absolute() {
        return None;
    }
    let e = cx.resolver.resolve(file, &Target::Local(raw), None);
    (matches!(e.status, "文件" | "原路径已移动")
        && e.id.split('/').next() == Some(cx.project)
        && cx.c.items.contains_key(&e.id))
    .then_some(e.id)
}

fn attr(tag: &str, name: &str) -> Option<String> {
    static ATTR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\s([a-z_-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    let mut matches = ATTR
        .captures_iter(tag)
        .filter(|c| c[1].eq_ignore_ascii_case(name));
    let hit = matches.next()?;
    matches.next().is_none().then(|| {
        hit.get(2)
            .or_else(|| hit.get(3))
            .unwrap()
            .as_str()
            .to_owned()
    })
}

fn figures(cx: &Context<'_>, doc: &Document) -> (Vec<Figure>, BTreeMap<usize, String>) {
    static SECTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<section\b[^>]*>").unwrap());
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(<img\s[^>]*>)\s*<figcaption\b[^>]*>(.*?)</figcaption>").unwrap()
    });
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(<a\s[^>]*>)([^<]*)</a>").unwrap());
    let mut out = vec![];
    let mut sections = BTreeMap::new();
    let mut current = 0;
    let mut block = None;
    for (i, line) in doc.text.lines().enumerate() {
        let lower = line.to_ascii_lowercase();
        if let Some(end) = block {
            if lower.contains(end) {
                block = None;
            }
            continue;
        }
        if let Some((_, end)) = [
            ("<!--", "-->"),
            ("<script", "</script>"),
            ("<style", "</style>"),
            ("<template", "</template>"),
        ]
        .into_iter()
        .find(|(start, _)| lower.contains(start))
        {
            if !lower.contains(end) {
                block = Some(end);
            }
            continue;
        }
        if line.len() > 8192 {
            continue;
        }
        if let Some(tag) = SECTION.find(line) {
            current = i + 1;
            if let Some(id) = attr(tag.as_str(), "id") {
                sections.insert(current, id);
            }
        }
        for cap in PAIR.captures_iter(line) {
            let Some(src) = attr(&cap[1], "src") else {
                continue;
            };
            let Some(image) = local(cx, &doc.file, &src) else {
                continue;
            };
            for link in LINK.captures_iter(&cap[2]) {
                let Some(target) = attr(&link[1], "href").and_then(|p| local(cx, &doc.file, &p))
                else {
                    continue;
                };
                if !link[2].trim().is_empty() {
                    out.push(Figure {
                        section: current,
                        image: image.clone(),
                        element: attr(&cap[1], "id"),
                        src: src.clone(),
                        target,
                        label: link[2].trim().to_owned(),
                        source: doc.source(i + 1),
                    });
                }
            }
        }
        if lower.contains("</section>") {
            current = 0;
        }
    }
    (out, sections)
}

struct Variant {
    image: String,
    label: String,
    source: Source,
}

// A literal two-way switch can name additional photographs not used as
// default <img> sources. Recognise only a closed list and two fixed setters.
// Both DOM ids, prefixes and initial options must reproduce the static pair.
// Never guess the other shot from a filename alone, or evaluate the script.
fn variants(cx: &Context<'_>, doc: &Document, figures: &[Figure]) -> Vec<Variant> {
    static TOGGLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"^choose\(['"][\w-]+['"],\[((?:['"][\w-]+['"],){1,7}['"][\w-]+['"])\],['"]([\w-]+)['"],(\w+)=>\{([^{}]+)\}\);?$"#
    ).unwrap()
    });
    static SET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^set\(['"]([\w-]+)['"],['"]([\w/-]+)['"]\+(\w+)\)$"#).unwrap()
    });
    let mut script = false;
    let mut found = None;
    for (i, line) in doc.text.lines().enumerate() {
        let line = line.trim();
        if line == "<script>" {
            script = true;
            continue;
        }
        if line.starts_with("</script>") {
            script = false;
            continue;
        }
        if !script || line.len() > 1024 {
            continue;
        }
        let Some(toggle) = TOGGLE.captures(line) else {
            continue;
        };
        let setters = toggle[4]
            .split(';')
            .filter_map(|s| {
                let parts = SET.captures(s)?;
                (parts[3] == toggle[3]).then_some((parts.get(1)?.as_str(), parts.get(2)?.as_str()))
            })
            .collect::<BTreeMap<_, _>>();
        if setters.len() != 2 || toggle[4].split(';').count() != 2 {
            continue;
        }
        let Some(prefixes) = figures
            .iter()
            .map(|f| {
                let prefix = setters.get(f.element.as_deref()?)?;
                let start = f.src.strip_suffix(&format!("{prefix}{}.png", &toggle[2]))?;
                Some(format!("{start}{prefix}"))
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let modes = toggle[1]
            .split(',')
            .map(|s| s.trim_matches(['\'', '"']))
            .collect::<Vec<_>>();
        if !modes.contains(&&toggle[2]) || found.is_some() {
            return vec![];
        }
        let mut photos = vec![];
        for mode in modes.into_iter().filter(|m| *m != &toggle[2]) {
            let pair = figures
                .iter()
                .zip(&prefixes)
                .map(|(f, prefix)| {
                    let image = local(cx, &doc.file, &format!("{prefix}{mode}.png"))?;
                    Some(Variant {
                        image,
                        label: format!("{} · {mode}", f.label),
                        source: doc.source(i + 1),
                    })
                })
                .collect::<Option<Vec<_>>>();
            if let Some(pair) = pair
                && pair[0].image != pair[1].image
            {
                photos.extend(pair)
            }
        }
        found = Some(photos);
    }
    found.unwrap_or_default()
}

// A checked screenshot export can lead back to its exact section even when
// the exported PNG isn't embedded anywhere. Recognise only literal pairs in
// a local '#'+name -> tag+'.png' loop, never execute or interpolate Python.
fn captured(cx: &Context<'_>, page: &str, section: &str) -> Option<(String, Source)> {
    static LOOP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^for\s+(\w+)\s*,\s*(\w+)\s+in\s+\[(.+)\]\s*:"#).unwrap());
    static PAIRS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\(\s*['"]([\w-]+)['"]\s*,\s*['"]([^'"/\\]+)['"]\s*\)"#).unwrap()
    });
    static OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^(\w+)\.locator\(['"]#['"]\+(\w+)\)\.screenshot\(path=(\w+)/['"]([^'"]+)['"]/\((\w+)\+['"]\.png['"]\)\)$"#).unwrap()
    });
    let root = identity::origin(page, &cx.c.items[page]).parent()?;
    let name = Path::new(page).file_name()?.to_str()?;
    let mut candidates = BTreeMap::new();
    let scripts = cx.c.items.iter().filter(|(id, item)| {
        let path = identity::origin(id, item);
        path.extension().is_some_and(|e| e == "py")
            && path.parent().and_then(Path::parent) == Some(root)
    });
    for (file, _) in scripts.take(32) {
        let Ok(doc) = Document::read(cx.c, file) else {
            continue;
        };
        if !doc.text.contains(section) || !doc.text.contains(".screenshot(") {
            continue;
        }
        let mut previous = "";
        for (i, line) in doc.text.lines().enumerate() {
            let before = previous;
            previous = line.trim();
            let Some(tags) = LOOP.captures(before) else {
                continue;
            };
            let code = line.split_whitespace().collect::<String>();
            let Some(target) = OUTPUT.captures(&code) else {
                continue;
            };
            if tags[1] != target[2] || tags[2] != target[5] {
                continue;
            }
            let base = &target[3];
            let browser = &target[1];
            let clean = |s: &str| s.trim().replace([' ', '\t', '"', '\''], "");
            if !doc
                .text
                .lines()
                .any(|s| clean(s) == format!("{base}=Path(__file__).resolve().parents[1]"))
                || !doc.text.lines().any(|s| {
                    clean(s) == format!("{browser}.goto(({base}/{}).as_uri())", clean(name))
                })
            {
                continue;
            }
            for pair in PAIRS.captures_iter(&tags[3]) {
                if &pair[1] != section {
                    continue;
                }
                let rel = format!("{}/{}.png", &target[4], &pair[2]);
                if let Some(id) = local(cx, page, &rel) {
                    candidates.insert(id, doc.source(i));
                }
            }
        }
    }
    if candidates.len() == 1 {
        candidates.pop_first()
    } else {
        None
    }
}

fn model(path: &str) -> bool {
    matches!(
        store::extension(Path::new(path)).as_str(),
        "bbmodel" | "obj" | "blend" | "glb" | "kra" | "psd"
    )
}

impl Context<'_> {
    pub(super) fn pair(&self, subject: &str) -> Option<Pair> {
        if identity::edition_guide(self.c, subject).is_some() {
            return None;
        }
        let origin = identity::origin(subject, &self.c.items[subject]);
        let mut found = None;
        let mut budget = 10;
        for (summary, item) in &self.c.items {
            if !markdown(summary)
                || !origin.starts_with(identity::origin(summary, item).parent()?)
                || !item
                    .facts
                    .iter()
                    .any(|f| matches!(&f.from, Target::Local(s) if s.ends_with(".html")))
            {
                continue;
            }
            let links = self.links(summary);
            let root = identity::origin(summary, item).parent()?;
            let pages: BTreeSet<_> = links
                .iter()
                .filter(|(_, f)| {
                    f.ends_with(".html")
                        && identity::origin(f, &self.c.items[f]).parent() == Some(root)
                })
                .map(|(_, f)| f)
                .collect();
            if pages.is_empty() {
                continue;
            }
            let guides: Vec<_> = links
                .iter()
                .filter(|(_, g)| markdown(g))
                .filter_map(|(line, g)| {
                    let assets: BTreeSet<_> = self
                        .links(g)
                        .into_iter()
                        .map(|(_, id)| id)
                        .filter(|id| model(id))
                        .collect();
                    (assets.len() >= 2).then_some((line, g, assets))
                })
                .collect();
            if guides.is_empty() {
                continue;
            }
            for html in pages {
                if budget == 0 {
                    return None;
                }
                budget -= 1;
                let Ok(doc) = Document::read(self.c, html) else {
                    continue;
                };
                let (all, sections) = figures(self, &doc);
                let mut groups = BTreeMap::<_, Vec<_>>::new();
                let mut others = vec![];
                for f in all {
                    if model(&f.target) {
                        groups.entry(f.section).or_default().push(f)
                    } else {
                        others.push(f)
                    }
                }
                for (section, figures) in groups {
                    if figures.len() != 2
                        || figures[0].target == figures[1].target
                        || figures[0].image == figures[1].image
                    {
                        continue;
                    }
                    let mut matches = guides.iter().filter(|(_, _, assets)| {
                        figures.iter().all(|f| assets.contains(&f.target))
                    });
                    let Some((line, guide, _)) = matches.next() else {
                        continue;
                    };
                    if matches.next().is_some() {
                        continue;
                    }
                    let screenshot = sections
                        .get(&section)
                        .filter(|id| sections.values().filter(|v| v == id).count() == 1)
                        .and_then(|id| captured(self, html, id));
                    let dir = identity::origin(guide, &self.c.items[*guide]).parent()?;
                    let variants = variants(self, &doc, &figures);
                    let related: BTreeMap<_, _> = others
                        .iter()
                        .filter(|fig| {
                            identity::origin(&fig.target, &self.c.items[&fig.target])
                                .starts_with(dir)
                        })
                        .map(|f| (f.image.clone(), f.source.clone()))
                        .collect();
                    if subject != *guide
                        && !figures
                            .iter()
                            .any(|f| f.image == subject || f.target == subject)
                        && !variants.iter().any(|f| f.image == subject)
                        && !related.contains_key(subject)
                        && !screenshot.as_ref().is_some_and(|(id, _)| id == subject)
                    {
                        continue;
                    }
                    if found.is_some() {
                        return None;
                    }
                    found = Some(Pair {
                        guide: (*guide).clone(),
                        summary: summary.clone(),
                        figures,
                        variants,
                        screenshot,
                        others: related.into_iter().collect(),
                        via: Document::read(self.c, summary).ok()?.source(**line),
                    });
                }
            }
        }
        found
    }
}

impl Pair {
    pub(super) fn collect(&self, cx: &Context<'_>, out: &mut Review) -> Fallible<()> {
        let c = cx.c;
        let summary = Document::read(c, &self.summary)?;
        let name = out.title.split_whitespace().last().unwrap_or("").to_owned();
        if name.chars().count() >= 2 {
            // The shared heading may cover several works. Retain only the
            // sentences naming this work, never all text around a link.
            summary.collect(out, |_, sentence| sentence.contains(&name));
        }
        out.trail.push(Trace {
            label: out.title.clone(),
            source: self.via.clone(),
        });
        if let Some((screenshot, src)) = &self.screenshot {
            out.picture(c, screenshot, Some(src.clone()));
            out.trail.push(Trace {
                label: "截图导出记录".into(),
                source: src.clone(),
            });
        }
        for f in &self.figures {
            out.picture(c, &f.image, Some(f.source.clone()));
            if let Some(pic) = out.images.iter_mut().find(|p| p.media.path == f.image) {
                pic.label = f.label.clone();
                pic.source = Some(f.source.clone());
            }
            out.trail.push(Trace {
                label: f.label.clone(),
                source: f.source.clone(),
            });
        }
        for v in &self.variants {
            out.picture(c, &v.image, Some(v.source.clone()));
            if let Some(pic) = out.images.iter_mut().find(|p| p.media.path == v.image) {
                pic.label = v.label.clone();
            }
        }
        for (image, source) in &self.others {
            out.picture(c, image, Some(source.clone()));
        }
        if let Some(root) = identity::origin(&self.summary, &c.items[&self.summary]).parent() {
            let mut reports = cx
                .links(&self.summary)
                .into_iter()
                .filter(|(_, p)| p.ends_with(".json"))
                .take(8)
                .filter_map(|(_, p)| audit(&Document::read(c, &p).ok()?, root, c, &self.figures));
            if let Some(rows) = reports.next()
                && reports.next().is_none()
            {
                out.statements.extend(rows);
            }
        }
        Ok(())
    }
}

// A linked inspection report can state *which parts the file lists* as
// emissive. Don't infer intensity, appearance or any historical intent from it.
// Require unambiguous directory keys for both alternatives and keep the exact
// line containing the field, not a match on a model's basename.
fn audit(doc: &Document, root: &Path, c: &Catalog, figures: &[Figure]) -> Option<Vec<Statement>> {
    let data: serde_json::Value = serde_json::from_str(&doc.text).ok()?;
    let obj = data.as_object()?;
    let mut rows = vec![];
    for figure in figures {
        let model = identity::origin(&figure.target, &c.items[&figure.target]);
        let dir = model.parent()?.strip_prefix(root).ok()?.to_str()?;
        let values = obj.get(dir)?.get("发光")?.as_array()?;
        let light: Vec<_> = values
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| s.chars().count() <= 40 && !s.chars().any(char::is_control))
            })
            .collect::<Option<_>>()?;
        if light.len() > 8 {
            return None;
        }
        let key = serde_json::to_string(dir).ok()?;
        let mut keys = doc.text.match_indices(&key);
        let (start, _) = keys.next()?;
        if keys.next().is_some() {
            return None;
        }
        let segment = &doc.text[start + key.len()..];
        let entry = segment.trim_start().strip_prefix(':')?.trim_start();
        // Find the end of this JSON object without interpreting braces in strings.
        let mut parser = serde_json::Deserializer::from_str(entry).into_iter::<serde_json::Value>();
        if parser.next()?.ok()?.as_object()? != obj[dir].as_object()? {
            return None;
        }
        let part = &entry[..parser.byte_offset()];
        let mut fields = part.match_indices("\"发光\"");
        let (pos, _) = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        let offset = doc.text.len() - entry.len() + pos;
        let line = 1 + doc.text[..offset].bytes().filter(|b| *b == b'\n').count();
        let value = if light.is_empty() {
            "空列表".into()
        } else {
            light.join("、")
        };
        rows.push(Statement {
            origin: Origin::File,
            kind: Kind::Observed,
            text: format!("{}的校稿记录在「发光」栏列出{}。", figure.label, value),
            source: doc.source(line),
        });
    }
    Some(rows)
}
