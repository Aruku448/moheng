use super::*;
use moheng::excerpt::agent_read_excerpt;
use moheng::index::RelocateStatus::*;
use std::fs;
use std::path::Path;

fn directory() -> Result<PathBuf, String> {
    excerpts_dir().ok_or_else(|| "无法确定摘录目录".into())
}

fn records(dir: &Path) -> Result<Vec<TraceableExcerpt>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.to_string()),
    };
    let mut out = Vec::new();
    for item in entries {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        if !item.file_type().is_ok_and(|t| t.is_file())
            || !path.to_string_lossy().ends_with(".moheng-excerpt.json")
        {
            continue;
        }
        match fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| TraceableExcerpt::from_json(&s))
        {
            Ok(ex) if path == dir.join(format!("{}.moheng-excerpt.json", ex.id)) => out.push(ex),
            _ => eprintln!("跳过无效摘录 {:?}", path),
        }
    }
    out.sort_by(|a, b| (b.created_at_unix, &b.id).cmp(&(a.created_at_unix, &a.id)));
    Ok(out)
}

fn resolve<'a>(all: &'a [TraceableExcerpt], id: &str) -> Result<&'a TraceableExcerpt, String> {
    let mut hits = all.iter().filter(|e| e.id.starts_with(id));
    let ex = hits.next().ok_or("找不到摘录")?;
    if id.is_empty() || hits.next().is_some() {
        return Err("请提供更完整的摘录编号".into());
    }
    Ok(ex)
}

fn check(
    ex: &TraceableExcerpt,
    source: Option<&str>,
) -> (String, Option<Span>, moheng::excerpt::AgentReadResult) {
    let result = agent_read_excerpt(ex, source, 0);
    let (label, span) = match &result.status {
        Some(Unchanged { spans }) => ("版本一致".into(), spans.first().copied()),
        Some(RelocatedExact {
            spans,
            heading_changed,
        }) => (
            if *heading_changed {
                "原文已定位，章节变化"
            } else {
                "原文已定位"
            }
            .into(),
            spans.first().copied(),
        ),
        Some(RelocatedModified {
            spans,
            confidence,
            semantic,
            ..
        }) => (
            format!("疑似改写 {:.0}% {semantic:?}，请复核", confidence * 100.),
            spans.first().copied(),
        ),
        Some(Ambiguous { candidates }) => (format!("有 {} 个候选，未跳转", candidates.len()), None),
        Some(Lost { .. }) => ("未找回".into(), None),
        None => ("来源不可读，未核验".into(), None),
    };
    if span.is_some_and(|s| source.and_then(|t| t.get(s.as_range())).is_none()) {
        return ("无效摘录范围".into(), None, result);
    }
    if span.is_some()
        && (result.verified_text.is_none()
            || matches!(
                result.status,
                Some(Unchanged { .. } | RelocatedExact { .. })
            ) && result.verified_text.as_ref() != Some(&result.fallback_quote))
    {
        return ("摘录范围与原文不符".into(), None, result);
    }
    (label, span, result)
}

fn automatic(ex: &TraceableExcerpt) -> Result<PathBuf, String> {
    let v = &ex.anchor.doc_version;
    let path = Path::new(&v.path);
    match project::Project::find(path).map_err(|e| e.to_string())? {
        Some(p) => p.locate(v).map_err(|e| e.to_string()),
        None => Ok(path.to_owned()),
    }
}

pub fn verified_spans(id: &str, text: &str) -> Result<Vec<Span>, String> {
    let all = records(&directory()?)?;
    let ex = resolve(&all, id)?;
    let (_, span, checked) = check(ex, Some(text));
    match checked.status {
        Some(Unchanged { spans } | RelocatedExact { spans, .. }) if span.is_some() => Ok(spans),
        _ => Err("摘录已变动、丢失或存在歧义，请先用 --trace 核对".into()),
    }
}

pub fn recorded_version(id: &str) -> Result<moheng::index::DocVersion, String> {
    let all = records(&directory()?)?;
    Ok(resolve(&all, id)?.anchor.doc_version.clone())
}

pub fn auto_path(id: &str) -> Result<PathBuf, String> {
    let all = records(&directory()?)?;
    let path = automatic(resolve(&all, id)?)?;
    if !path.is_absolute() || !path.is_file() {
        return Err("原路径不可用，请指定文件".into());
    }
    Ok(path)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let dir = directory()?;
    match args {
        [op, file, quote] if op == "--capture" => {
            let path = fs::canonicalize(file).map_err(|e| e.to_string())?;
            let src = Source::open(&path).map_err(|e| e.to_string())?;
            let start = src.find(quote).ok_or("原文没有匹配")?;
            if quote.is_empty() || src.rfind(quote) != Some(start) {
                return Err("请提供唯一且非空的原文".into());
            }
            let anchor = create_anchor(
                path.to_str().ok_or("路径不是 UTF-8")?,
                &src,
                &[Span::new(start, start + quote.len())],
            );
            let mut ex = TraceableExcerpt::new(anchor, DocRect::default(), None, false);
            save_excerpt(&dir, &mut ex, None)?;
            if let Err(err) = project::Project::find(&path) {
                eprintln!("摘录已保存，索引刷新失败：{err}")
            }
            println!("{}", ex.id);
        }
        [op] if op == "--evidence" => {
            for ex in records(&dir)? {
                println!(
                    "{}  {:?}  {:?}  {:?}",
                    ex.id,
                    ex.anchor.doc_version.path,
                    ex.anchor.heading_path,
                    ex.anchor.quote.chars().take(60).collect::<String>()
                );
            }
        }
        [op, id, rest @ ..] if op == "--trace" && rest.len() <= 1 => {
            let all = records(&dir)?;
            let ex = resolve(&all, id)?;
            let original = &ex.anchor.doc_version.path;
            let project = if rest.is_empty() {
                project::Project::find(Path::new(original)).map_err(|e| e.to_string())?
            } else {
                None
            };
            let resolved = match rest.first() {
                Some(path) => PathBuf::from(path),
                None => match &project {
                    Some(p) => p.locate(&ex.anchor.doc_version).map_err(|err| {
                        format!("{err}\n原路径 {original:?}\n原文 {:?}", ex.anchor.quote)
                    })?,
                    None => PathBuf::from(original),
                },
            };
            let path = resolved.as_path();
            let src = if (path.is_absolute() || !rest.is_empty()) && path.is_file() {
                Source::open(path).ok()
            } else {
                None
            };
            let (state, span, r) = check(ex, src.as_deref());
            println!(
                "{}  {}\n来源 {:?}  {:?}\n原版本 {}\n原文 {:?}\n核对文件 {:?}\n当前版本 {}",
                ex.id,
                state,
                original,
                ex.anchor.heading_path,
                r.original_version_hash,
                r.fallback_quote,
                path,
                r.current_version_hash.as_deref().unwrap_or("未知")
            );
            if let Some(p) = project {
                for (kind, target) in p.related(path).map_err(|e| e.to_string())? {
                    println!("{kind} {target:?}")
                }
            }
            if ex.snapshot_png_path.is_some() && dir.join(format!("{}.png", ex.id)).is_file() {
                println!("原截图 {:?}", dir.join(format!("{}.png", ex.id)))
            }
            if let Some(s) = span {
                let line = src.as_ref().unwrap()[..s.start]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1;
                println!(
                    "第 {line} 行，首段字节范围 {}..{}\n现文 {:?}",
                    s.start,
                    s.end,
                    r.verified_text.unwrap()
                );
                if matches!(r.status, Some(RelocatedModified { .. })) {
                    return Err("改写候选需要人工复核".into());
                }
            } else {
                if let Some(Ambiguous { candidates }) = r.status {
                    println!("候选字节范围 {candidates:?}")
                }
                return Err("未确认当前出处".into());
            }
        }
        _ => {
            return Err(
                "用法：moheng --evidence | --capture 文件 唯一原文 | --trace 编号 [新路径]".into(),
            );
        }
    }
    Ok(())
}

impl App {
    pub(super) fn goto_evidence(&mut self, id: &str) -> Result<(), String> {
        let all = records(&directory()?)?;
        let ex = resolve(&all, id)?;
        let (label, span, _) = check(ex, Some(&self.source));
        self.status_flash = Some(format!("{} · {}", ex.id, label));
        self.evidence_id = Some(ex.id.clone());
        if let Some(s) = span {
            self.request_location(s, true);
        }
        Ok(())
    }

    pub(super) fn evidence_path(&self) -> Result<String, String> {
        let path = self.file_path.as_ref().ok_or("请打开本地文件")?;
        fs::canonicalize(path)
            .map_err(|e| e.to_string())?
            .into_os_string()
            .into_string()
            .map_err(|_| "路径不是 UTF-8".into())
    }
    pub fn evidence_action(&mut self, save: bool) {
        let result = self.evidence_step(save);
        self.status_flash = Some(result.unwrap_or_else(|e| e));
        self.refresh_title();
    }
    fn evidence_step(&mut self, save: bool) -> Result<String, String> {
        let path = self.evidence_path()?;
        let dir = directory()?;
        if save {
            if self.selected_spans.is_empty() {
                return Err("先拖选原文，再按 Ctrl+E 留证".into());
            }
            let anchor = create_anchor(&path, &self.source, &self.selected_spans);
            let mut ex = TraceableExcerpt::new(anchor, DocRect::default(), None, false);
            save_excerpt(&dir, &mut ex, None)?;
            self.evidence_id = None;
            if let Err(err) = project::Project::find(Path::new(&path)) {
                return Err(format!("已留证 {}，索引刷新失败：{err}", ex.id));
            }
            return Ok(format!("已留证 {} · E 回看", ex.id));
        }
        let mut all = records(&dir)?;
        let current = Path::new(&path);
        let project = project::Project::find(current).map_err(|e| e.to_string())?;
        all.retain(|ex| {
            let v = &ex.anchor.doc_version;
            if let Some(p) = &project {
                p.locate(v).is_ok_and(|found| found == current)
            } else {
                v.path == path
            }
        });
        self.selected_rects.clear();
        self.selected_spans.clear();
        self.selected_text.clear();
        self.search_rects.clear();
        self.locating = None;
        self.sync_overlays();
        if let Some(g) = &self.gpu {
            g.window.request_redraw()
        }
        if all.is_empty() {
            return Err("本文件暂无证据 · 选文后 Ctrl+E".into());
        }
        let i = all
            .iter()
            .position(|e| Some(&e.id) == self.evidence_id.as_ref())
            .map_or(0, |i| (i + 1) % all.len());
        let ex = &all[i];
        self.evidence_id = Some(ex.id.clone());
        let (state, span, _) = check(ex, Some(&self.source));
        if let Some(s) = span {
            self.request_location(s, true)
        }
        Ok(format!(
            "证据 {}/{} · {} · {} · E 下一条",
            i + 1,
            all.len(),
            state,
            ex.id
        ))
    }
}
