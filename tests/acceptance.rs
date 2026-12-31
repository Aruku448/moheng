//! End-to-end acceptance tests for Moheng's bidirectional source↔layout mapping,
//! post-edit anchor relocation, traceable offscreen screenshot prototype, and
//! rendering performance impact on real Kairo & Moheng documents.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use moheng::atlas::Atlas;
use moheng::excerpt::{
    CropRenderOptions, TraceableExcerpt, agent_read_excerpt, render_crop_to_png, save_excerpt,
};
use moheng::fonts::FontSet;
use moheng::index::{RelocateStatus, SemanticChange, content_hash, create_anchor, relocate_anchor};
use moheng::layout::LayoutElement;
use moheng::mapping::{
    collect_elements_in_rect, rect_to_source, source_to_rects, source_to_scroll_y,
};
use moheng::markdown::{Block, Inline};
use moheng::math::MathEngine;
use moheng::scene;
use moheng::span::{DocRect, Span};
use moheng::viewport::Viewport;

const MOHENG_ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/assets.md");
const MOHENG_README: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/README.md");

fn find_span(src: &str, needle: &str) -> Span {
    let start = src
        .find(needle)
        .unwrap_or_else(|| panic!("needle not found: {needle:?}"));
    Span::new(start, start + needle.len())
}

fn union_rects(rects: &[DocRect]) -> DocRect {
    rects
        .iter()
        .copied()
        .fold(DocRect::default(), |a, b| a.union(b))
}

fn png_has_text_metadata(png: &[u8]) -> bool {
    if png.len() < 8 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return true;
    }
    let mut i = 8;
    while i + 8 <= png.len() {
        let len = u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]) as usize;
        let kind = &png[i + 4..i + 8];
        if kind == b"tEXt" || kind == b"iTXt" || kind == b"zTXt" {
            return true;
        }
        i = i.saturating_add(12 + len);
    }
    false
}

fn png_dimensions(png: &[u8]) -> (u32, u32) {
    assert!(png.len() >= 24 && &png[..8] == b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (w, h)
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT with the local Kairo corpus"]
fn acceptance_kairo_end_to_end() {
    let root = std::env::var_os("MOHENG_V14_SNAPSHOT").expect("set MOHENG_V14_SNAPSHOT");
    let kairo = PathBuf::from(root).join("Kairo");
    let invitation = kairo.join("invitation.md");
    let archive = kairo.join("archive-iii.md");
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let tmp = tempfile::tempdir().unwrap();
    let out_dir = tmp.path();

    // -------------------------------------------------------------------------
    // 1. Kairo: invitation.md — bidirectional round-trip + traceable screenshot
    // -------------------------------------------------------------------------
    let inv_src = fs::read_to_string(&invitation).expect("read kairo/invitation.md");
    let inv_hash_before = content_hash(inv_src.as_bytes());
    let mut vp_inv = Viewport::new(inv_src.clone(), 1280, 1.0);

    let inv_quote = "而你还有一次我们已经无法拥有的机会。";
    let inv_span = find_span(&inv_src, inv_quote);
    let inv_rects = source_to_rects(&mut vp_inv, inv_span, &fonts, &mut math);
    assert!(!inv_rects.is_empty(), "kairo invitation source_to_rects empty");
    let inv_crop = union_rects(&inv_rects);
    let inv_back = rect_to_source(&mut vp_inv, inv_crop, &fonts, &mut math);
    assert!(
        inv_back.text.contains(inv_quote),
        "kairo invitation round-trip mismatch: got {:?}",
        inv_back.text
    );

    let inv_anchor = create_anchor(invitation.to_str().unwrap(), &inv_src, &inv_back.spans);
    let inv_elems = collect_elements_in_rect(&mut vp_inv, inv_crop.expand(24.0), &fonts, &mut math);
    let t_png = Instant::now();
    let inv_png = render_crop_to_png(&inv_elems, inv_crop, &fonts, &CropRenderOptions::default())
        .expect("render kairo invitation png");
    let inv_png_ms = t_png.elapsed().as_secs_f64() * 1000.0;
    assert!(!png_has_text_metadata(&inv_png), "PNG leaked metadata chunk!");
    let (iw, ih) = png_dimensions(&inv_png);

    let mut inv_excerpt = TraceableExcerpt::new(
        inv_anchor,
        inv_crop,
        Some("Kairo 邀请函结尾".to_string()),
        false, // privacy: disallow context expand
    );
    let inv_json_path =
        save_excerpt(out_dir, &mut inv_excerpt, Some(&inv_png)).expect("save invitation excerpt");
    let reloaded = TraceableExcerpt::from_json(&fs::read_to_string(&inv_json_path).unwrap())
        .expect("reload invitation excerpt json");
    assert_eq!(reloaded.anchor.quote, inv_excerpt.anchor.quote);

    // Privacy gate check: allow_context_expand == false must NOT leak context
    let priv_read = agent_read_excerpt(&reloaded, Some(&inv_src), 120);
    assert!(matches!(priv_read.status, Some(RelocateStatus::Unchanged { .. })));
    assert!(priv_read.context_before.is_none());
    assert!(priv_read.context_after.is_none());

    // Offline / unavailable source check
    let offline_read = agent_read_excerpt(&reloaded, None, 120);
    assert!(offline_read.status.is_none());
    assert!(offline_read.verified_text.is_none());
    assert!(offline_read.has_frozen_snapshot);

    println!(
        "[ACCEPT 1] Kairo invitation.md: round-trip OK | PNG {}x{} ({} B, {:.2} ms, 0 metadata) | privacy gate OK",
        iw,
        ih,
        inv_png.len(),
        inv_png_ms
    );

    // -------------------------------------------------------------------------
    // 2. Kairo: archive-iii.md — mixed prose + LaTeX display math + edits
    // -------------------------------------------------------------------------
    let arch_src = fs::read_to_string(&archive).expect("read kairo/archive-iii.md");
    let mut vp_arch = Viewport::new(arch_src.clone(), 1280, 1.0);

    let arch_quote = "两次的每个词都在同一时刻开始、结束。我们这趟走了很远，最后只改动了两个时刻之间，那一小截光怎么走。";
    let arch_span = find_span(&arch_src, arch_quote);
    let arch_rects = source_to_rects(&mut vp_arch, arch_span, &fonts, &mut math);
    assert!(!arch_rects.is_empty(), "archive-iii prose rects empty");
    let arch_scroll_before = source_to_scroll_y(&mut vp_arch, arch_span, &fonts, &mut math).unwrap();
    let arch_crop = union_rects(&arch_rects);
    let arch_back = rect_to_source(&mut vp_arch, arch_crop, &fonts, &mut math);
    assert!(
        arch_back.text.contains("那一小截光怎么走"),
        "archive-iii prose round-trip failed: {:?}",
        arch_back.text
    );

    // Also test display math block in archive-iii.md!
    let math_needle = "c(t)=1-\\frac{x(t)\\cdot x(t-\\tau)}{\\|x(t)\\|\\,\\|x(t-\\tau)\\|},";
    let math_span = find_span(&arch_src, math_needle);
    let math_rects = source_to_rects(&mut vp_arch, math_span, &fonts, &mut math);
    assert!(!math_rects.is_empty(), "archive-iii display math rects empty");
    let math_crop = union_rects(&math_rects).expand(12.0);
    let math_elems = collect_elements_in_rect(&mut vp_arch, math_crop, &fonts, &mut math);
    let math_png = render_crop_to_png(&math_elems, math_crop, &fonts, &CropRenderOptions::default())
        .expect("render archive-iii math png");
    let (mw, mh) = png_dimensions(&math_png);
    fs::write(out_dir.join("kairo_archive_iii_math.png"), &math_png).unwrap();

    // Post-edit relocation battery on archive-iii.md
    let arch_anchor = create_anchor(archive.to_str().unwrap(), &arch_src, &[arch_span]);

    // Case A: Insert a long preface above (offset shift) -> RelocatedExact + shifted scroll Y
    let edited_shift = format!(
        "## 新增前言\n\n这是后来补写的一段很长的前言，用来测试原文下移后的重定位与排版跳转。\n\n{}\n\n{}",
        "补充说明段落。".repeat(20),
        arch_src
    );
    let res_shift = relocate_anchor(&arch_anchor, &edited_shift);
    match &res_shift {
        RelocateStatus::RelocatedExact { spans, heading_changed } => {
            assert_eq!(&edited_shift[spans[0].as_range()], arch_quote);
            let mut vp_shifted = Viewport::new(edited_shift.clone(), 1280, 1.0);
            let y_after = source_to_scroll_y(&mut vp_shifted, spans[0], &fonts, &mut math).unwrap();
            assert!(
                y_after > arch_scroll_before + 50.0,
                "expected shifted scroll Y ({y_after}) > original ({arch_scroll_before})"
            );
            println!(
                "[ACCEPT 2A] Kairo archive-iii offset shift: RelocatedExact (heading_changed={heading_changed}) | scroll_y {:.1} -> {:.1}",
                arch_scroll_before, y_after
            );
        }
        other => panic!("Case A expected RelocatedExact, got {other:?}"),
    }

    // Case B: Minor wording tweak inside quote -> RelocatedModified
    let edited_wording = arch_src.replace(
        "最后只改动了两个时刻之间，那一小截光怎么走。",
        "最后只调整了两个时刻之间，那一小截光怎样移动。",
    );
    let res_wording = relocate_anchor(&arch_anchor, &edited_wording);
    match &res_wording {
        RelocateStatus::RelocatedModified { spans, new_quote, semantic, confidence } => {
            assert!(new_quote.contains("那一小截光怎样移动"));
            assert!(!spans.is_empty());
            println!(
                "[ACCEPT 2B] Kairo archive-iii wording tweak: RelocatedModified (conf={:.2}, semantic={:?})",
                confidence, semantic
            );
        }
        other => panic!("Case B expected RelocatedModified, got {other:?}"),
    }

    // Case C: Duplicate exact quote elsewhere with similar context -> Ambiguous
    let edited_dup = format!("{arch_src}\n\n## 附录重复\n\n{arch_src}");
    let res_dup = relocate_anchor(&arch_anchor, &edited_dup);
    match &res_dup {
        RelocateStatus::Ambiguous { candidates } => {
            assert!(candidates.len() >= 2);
            println!(
                "[ACCEPT 2C] Kairo archive-iii duplicate: Ambiguous ({} candidates, refused to guess)",
                candidates.len()
            );
        }
        other => panic!("Case C expected Ambiguous, got {other:?}"),
    }

    // Case D: Delete the quote completely -> Lost
    let edited_del = arch_src.replace(arch_quote, "");
    let res_del = relocate_anchor(&arch_anchor, &edited_del);
    assert!(
        matches!(res_del, RelocateStatus::Lost { .. }),
        "Case D expected Lost, got {res_del:?}"
    );
    println!("[ACCEPT 2D] Kairo archive-iii deletion: Lost (OK) | Math PNG {}x{}", mw, mh);

    // Zero-write check on original Kairo file
    let inv_hash_after = content_hash(&fs::read(invitation).unwrap());
    assert_eq!(inv_hash_before, inv_hash_after, "source file must never be modified!");
}

#[test]
fn acceptance_moheng_end_to_end() {
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let tmp = tempfile::tempdir().unwrap();
    let out_dir = tmp.path();

    // -------------------------------------------------------------------------
    // 3. Moheng: docs/assets.md & README.md — critical semantic warnings!
    // -------------------------------------------------------------------------
    let assets_src = fs::read_to_string(MOHENG_ASSETS).expect("read docs/assets.md");
    let mut vp_assets = Viewport::new(assets_src.clone(), 1280, 1.0);

    let assets_quote = "若 Agent 接到“以后是否固定注入 2048 token”的问题，可以沿同一入口取回判分标准、实际首轮差分 1958 和 1953，以及同项目两轮的限制。";
    let assets_span = find_span(&assets_src, assets_quote);
    let assets_rects = source_to_rects(&mut vp_assets, assets_span, &fonts, &mut math);
    assert!(!assets_rects.is_empty(), "docs/assets.md source_to_rects empty");
    let assets_crop = union_rects(&assets_rects);
    let assets_elems = collect_elements_in_rect(&mut vp_assets, assets_crop, &fonts, &mut math);
    let assets_png =
        render_crop_to_png(&assets_elems, assets_crop, &fonts, &CropRenderOptions::default())
            .expect("render moheng assets png");
    let (aw, ah) = png_dimensions(&assets_png);
    fs::write(out_dir.join("moheng_assets_2048.png"), &assets_png).unwrap();

    let assets_anchor = create_anchor(MOHENG_ASSETS, &assets_src, &[assets_span]);

    // Case E: Number changed (2048 -> 4096) -> CriticalWarning!
    let edited_num = assets_src.replace("2048 token", "4096 token");
    let res_num = relocate_anchor(&assets_anchor, &edited_num);
    match &res_num {
        RelocateStatus::RelocatedModified {
            semantic: SemanticChange::CriticalWarning(warnings),
            confidence,
            ..
        } => {
            assert!(!warnings.is_empty());
            println!(
                "[ACCEPT 3A] Moheng assets.md number change (2048->4096): CriticalWarning {:?} (conf={:.2})",
                warnings, confidence
            );
        }
        other => panic!("Case E expected RelocatedModified(CriticalWarning), got {other:?}"),
    }

    // Case F: Appended qualifying restriction right after the unchanged quote -> CriticalWarning!
    let edited_qual = assets_src.replace(
        assets_quote,
        &format!("{assets_quote}但仅限本次实验环境有效，该条结论不适用于后续模型。"),
    );
    let res_qual = relocate_anchor(&assets_anchor, &edited_qual);
    match &res_qual {
        RelocateStatus::RelocatedModified {
            semantic: SemanticChange::CriticalWarning(warnings),
            ..
        } => {
            assert!(!warnings.is_empty());
            println!(
                "[ACCEPT 3B] Moheng assets.md added suffix restriction: CriticalWarning {:?}",
                warnings
            );
        }
        other => panic!("Case F expected RelocatedModified(CriticalWarning), got {other:?}"),
    }

    // Case G: Rename heading in README.md -> RelocatedExact { heading_changed: true }
    let readme_src = fs::read_to_string(MOHENG_README).expect("read README.md");
    let readme_quote = "当前版首屏降至 **367 ms**（提速 5.1×）";
    let readme_span = find_span(&readme_src, readme_quote);
    let readme_anchor = create_anchor(MOHENG_README, &readme_src, &[readme_span]);
    let readme_renamed = readme_src.replace(
        "## 按需排版实测（v3 vs 当前异步直出字形版）",
        "## 性能基准历史记录",
    );
    let res_heading = relocate_anchor(&readme_anchor, &readme_renamed);
    match &res_heading {
        RelocateStatus::RelocatedExact {
            heading_changed: true,
            spans,
        } => {
            assert_eq!(&readme_renamed[spans[0].as_range()], readme_quote);
            println!(
                "[ACCEPT 3C] Moheng README.md heading rename: RelocatedExact (heading_changed=true) | Assets PNG {}x{}",
                aw, ah
            );
        }
        other => panic!("Case G expected RelocatedExact(heading_changed=true), got {other:?}"),
    }
}

#[test]
fn acceptance_performance_impact() {
    println!("\n=== STRUCT MEMORY FOOTPRINT ===");
    println!("size_of::<Span>()          = {} bytes", std::mem::size_of::<Span>());
    println!("size_of::<DocRect>()       = {} bytes", std::mem::size_of::<DocRect>());
    println!("size_of::<LayoutElement>() = {} bytes", std::mem::size_of::<LayoutElement>());
    println!("size_of::<Block>()         = {} bytes", std::mem::size_of::<Block>());
    println!("size_of::<Inline>()        = {} bytes", std::mem::size_of::<Inline>());

    let bench_dir = std::env::var_os("MOHENG_BENCH_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/bench_corpus"));
    let f_1m = bench_dir.join("1000000.md");
    let f_single = bench_dir.join("single.md");

    let fonts = FontSet::load();

    for (label, path) in [("1000000.md", &f_1m), ("single.md", &f_single)] {
        if !path.exists() {
            println!("[PERF] skipping {label} (not generated at {})", path.display());
            continue;
        }
        let text = fs::read_to_string(path).expect("read bench file");
        let mut math = MathEngine::new();
        let mut atlas = Atlas::new();

        // 1. Cold start: Viewport::new + first resolve_window_range + scene build
        let t0 = Instant::now();
        let mut vp = Viewport::new(text.clone(), 1440, 1.0);
        let t_split = t0.elapsed();

        let mut scroll = 0.0_f32;
        let vh = 960.0_f32;
        let win = vp.resolve_window_range(&mut scroll, vh, &fonts, &mut math);
        let mut total_elems = 0usize;
        let mut total_quads = 0usize;
        for idx in win.first..win.last {
            if let Some((elems, _)) = vp.chunk_elements(idx) {
                total_elems += elems.len();
                let (bg, fg) = scene::build_chunk(elems, &fonts, &mut atlas);
                total_quads += bg.len() + fg.len();
            }
        }
        let t_first_screen = t0.elapsed();

        // 2. 400 PageDown simulation
        let t_scroll = Instant::now();
        let mut page_downs = 0usize;
        for _ in 0..400 {
            scroll += vh * 0.9;
            let w = vp.resolve_window_range(&mut scroll, vh, &fonts, &mut math);
            for idx in w.first..w.last {
                if let Some((elems, _)) = vp.chunk_elements(idx) {
                    let (bg, fg) = scene::build_chunk(elems, &fonts, &mut atlas);
                    std::hint::black_box(bg.len() + fg.len());
                }
            }
            page_downs += 1;
        }
        let scroll_ms = t_scroll.elapsed().as_secs_f64() * 1000.0;

        // 3. Bidirectional mapping latency on a mid-document span
        let mid = text.len() / 2;
        let safe_mid = text.ceil_char_boundary(mid);
        let end = text.ceil_char_boundary((safe_mid + 60).min(text.len()));
        let target_span = Span::new(safe_mid, end);

        let t_fwd = Instant::now();
        let rects = source_to_rects(&mut vp, target_span, &fonts, &mut math);
        let fwd_ms = t_fwd.elapsed().as_secs_f64() * 1000.0;

        let crop = union_rects(&rects);
        let t_rev = Instant::now();
        let mapped = rect_to_source(&mut vp, crop, &fonts, &mut math);
        let rev_ms = t_rev.elapsed().as_secs_f64() * 1000.0;

        // 4. Anchor relocation latency on 1M-char doc (modified near start)
        let anchor = create_anchor(label, &text, &[target_span]);
        let mutated = format!("# 新增顶部标题\n\n{}", text);
        let t_reloc = Instant::now();
        let reloc = relocate_anchor(&anchor, &mutated);
        let reloc_ms = t_reloc.elapsed().as_secs_f64() * 1000.0;

        println!(
            "[PERF {label}] chunks={} | split={:.2}ms | cold_first_screen={:.2}ms (elems={}, quads={}) | 400x PageDown={:.1}ms ({:.3}ms/step) | source_to_rects={:.3}ms | rect_to_source={:.3}ms (spans={}) | relocate_1M={:.2}ms ({:?})",
            vp.chunk_count(),
            t_split.as_secs_f64() * 1000.0,
            t_first_screen.as_secs_f64() * 1000.0,
            total_elems,
            total_quads,
            scroll_ms,
            scroll_ms / page_downs as f64,
            fwd_ms,
            rev_ms,
            mapped.spans.len(),
            reloc_ms,
            matches!(reloc, RelocateStatus::RelocatedExact { .. } | RelocateStatus::RelocatedModified { .. })
        );
    }
}
