//! A comparison may have a linked, column-labelled text log alongside
//! the numbered folders. Settings describe a documented render only.
//! Never treat a flag as a command or a recorded filename as a path.
use super::{Catalog, Fallible, Proof, Work, discovery, evolution::Stage, graph, identity, store};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Serialize)]
pub(crate) struct Record {
    pub line: usize,
    pub caption: String,
    pub proof: String,
}

fn key(file: &str, revision: &str, line: usize) -> String {
    format!("render-{line}-{}", graph::proof_id(file, revision, line))
}

fn numeric(value: &str) -> Option<&str> {
    (value.len() <= 10 && value.parse::<f32>().ok()?.is_finite()).then_some(value)
}

fn setting(row: &str) -> Option<(&str, String)> {
    let mut columns = row.split_whitespace();
    let name = columns.next()?;
    if !name.ends_with(".png") || name.contains(['/', '\\']) {
        return None;
    }
    let (w, h) = columns.next()?.split_once(['x', '×'])?;
    for n in [w, h, columns.next()?] {
        if n.parse::<u32>().ok()? == 0 {
            return None;
        }
    }
    let mode = match columns.next()? {
        "night" => "夜景",
        "studio" => "棚灯",
        "albedo" => "底色",
        "clay" => "灰模",
        "matte" => "哑光",
        _ => return None,
    };
    let light = numeric(columns.next()?)?;
    numeric(columns.next()?)?;
    let mut fields = vec![mode.to_owned()];
    if light != "0" {
        fields.push(format!("灯位 {light}°"));
    }
    let mut opts = BTreeMap::new();
    while let Some(flag) = columns.next() {
        if !flag.starts_with("--") || opts.insert(flag, columns.next()?).is_some() {
            return None;
        }
    }
    for (flag, label) in [
        ("--parallax", "视差"),
        ("--bloom", "辉光"),
        ("--emission", "发光"),
        ("--normal", "法线"),
        ("--azimuth", "方位"),
        ("--elevation", "仰角"),
    ] {
        if let Some(value) = opts.get(flag) {
            fields.push(format!("{label} {}", numeric(value)?));
        }
    }
    Some((name, fields.join(" · ")))
}

fn table(text: &str, file: &str, revision: &str) -> BTreeMap<String, Record> {
    let mut rows = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut lines = text.lines().enumerate();
    if !lines.any(|(_, line)| line.contains("图名、单幅尺寸、每像素采样、模式、灯位、曝光"))
    {
        return rows;
    }
    for (i, row) in lines {
        let Some((name, caption)) = setting(row) else {
            continue;
        };
        if !seen.insert(name) {
            rows.remove(name);
            continue;
        }
        let line = i + 1;
        rows.insert(
            name.to_owned(),
            Record {
                line,
                caption,
                proof: key(file, revision, line),
            },
        );
    }
    rows
}

pub(super) fn linked(
    c: &Catalog,
    works: &[Work],
    stage: &Stage,
    dir: &Path,
) -> BTreeMap<String, Record> {
    let mut tables = stage
        .groups
        .iter()
        .flat_map(|g| &g.items)
        .filter(|t| t.proof.is_some())
        .filter_map(|t| {
            let file = &works[t.work].carriers[t.carrier].path;
            let item = c.items.get(file)?;
            let path = identity::origin(file, item);
            if path.parent() != Some(dir) || store::extension(path) != "txt" {
                return None;
            }
            let hash = item.hash.as_deref()?;
            let text = discovery::read_verified(c, file, hash).ok()?;
            let rows = table(&text, file, hash);
            (!rows.is_empty()).then_some(rows)
        });
    match (tables.next(), tables.next()) {
        (Some(rows), None) => rows,
        _ => BTreeMap::new(),
    }
}

pub(super) fn proof(c: &Catalog, id: &str) -> Fallible<Proof> {
    let line = id
        .strip_prefix("render-")
        .and_then(|s| s.split_once('-'))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .ok_or("出图记录编号无效")?;
    for (file, item) in &c.items {
        let Some(version) = item.hash.as_deref() else {
            continue;
        };
        if key(file, version, line) != id {
            continue;
        }
        let text = discovery::read_verified(c, file, version)?;
        let (name, entry) = table(&text, file, version)
            .into_iter()
            .find(|(_, r)| r.line == line)
            .ok_or("出图记录不唯一，请核对原件")?;
        let lines = text
            .lines()
            .enumerate()
            .filter(|(i, _)| (i + 1).abs_diff(line) <= 3)
            .map(|(i, raw)| (i + 1, raw.to_owned()))
            .collect();
        return Ok(Proof {
            markdown: c.markdown(file),
            file: file.clone(),
            version: version.to_owned(),
            line,
            contribution: Some(format!("{name} · {}", entry.caption)),
            lines,
        });
    }
    Err("出图记录已变化，请刷新版本脉络".into())
}
