//! Reader acceptance at the Markdown → visible page boundary.
//! Fixtures are generated locally. These tests do not require a public image server.
use moheng::{fonts::FontSet, layout::LayoutElement, math::MathEngine, viewport::Viewport};

#[test]
fn pictures_in_parallel_cells_survive_wrapping_and_keep_their_own_source_spans() {
    let dir = tempfile::tempdir().unwrap();
    for (name, width, height) in [("旧桥", 920, 600), ("门前", 160, 200)] {
        image::RgbImage::from_pixel(width, height, image::Rgb([155, 71, 53]))
            .save(dir.path().join(format!("{name}.png")))
            .unwrap();
    }
    let source = "| 祖谷山中 | 赞岐门前 |\n|---|---|\n| ![桥](旧桥.png) | ![琴平全景](门前.png) |\n| 桥下的河流 | 门前的街市 |";
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    for width in [1120, 410] {
        let mut reader =
            Viewport::new_with_base_dir(source.to_owned(), Some(dir.path().into()), width, 1.);
        let (page, ..) = reader.window(&mut 0., 960., &fonts, &mut math);
        let pictures: Vec<_> = page
            .elements
            .iter()
            .filter_map(|item| match item {
                LayoutElement::Image {
                    x, y, w, h, span, ..
                } => Some((*x, *y, *w, *h, &source[span.start..span.end])),
                _ => None,
            })
            .collect();
        assert_eq!(pictures.len(), 2, "both table photos must reach the reader");
        let (x, y, w, h, first) = pictures[0];
        let (x2, y2, w2, h2, second) = pictures[1];
        assert_eq!(
            (first, second),
            ("![桥](旧桥.png)", "![琴平全景](门前.png)")
        );
        assert!((w / h - 920. / 600.).abs() < 0.001 && (w2 / h2 - 0.8).abs() < 0.001);
        assert!(x >= 0. && x + w < x2 && x2 + w2 <= width as f32);
        assert!((y - y2).abs() < 1., "picture cells must share a top edge");
        let caption = page
            .elements
            .iter()
            .find_map(|item| match item {
                LayoutElement::Text {
                    text, baseline_y, ..
                } if text.contains("桥下") => Some(*baseline_y),
                _ => None,
            })
            .expect("caption following the pictures");
        assert!(
            caption > (y + h).max(y2 + h2),
            "the tallest picture sets the row height"
        );
    }
}

// Keep the simulated network and the XDG cache private to a child process.
// The real remote image policy, async notification and subsequent layouts all run.
#[cfg(unix)]
#[test]
fn a_table_photo_recovers_from_a_reset_and_obeys_offline_policy_on_reopen() {
    use moheng::{config::RemoteImagePolicy, layout::LayoutOptions};
    use std::{
        env, fs,
        os::unix::fs::PermissionsExt,
        process::Command,
        sync::{Arc, mpsc},
        time::Duration,
    };
    const WORKER: &str = "MOHENG_TEST_READER_IMAGE_WORKER";
    if env::var_os(WORKER).is_none() {
        let tmp = tempfile::tempdir().unwrap();
        image::RgbImage::from_pixel(80, 42, image::Rgb([60, 95, 112]))
            .save(tmp.path().join("delivered.png"))
            .unwrap();
        let curl = tmp.path().join("curl");
        fs::write(
            &curl,
            r#"#!/bin/sh
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) target=$2; shift ;;
        https://example.invalid/river.jpg) found=1 ;;
    esac
    shift
done
[ "$found" = 1 ] || exit 22
if [ ! -e reset ]; then
    : >reset
    exit 35
fi
/bin/cat delivered.png >"$target"
"#,
        )
        .unwrap();
        fs::set_permissions(&curl, fs::Permissions::from_mode(0o700)).unwrap();
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "a_table_photo_recovers_from_a_reset_and_obeys_offline_policy_on_reopen",
            ])
            .current_dir(tmp.path())
            .env("PATH", tmp.path())
            .env("XDG_CACHE_HOME", tmp.path())
            .env(WORKER, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let source = "| 湿原 | 河流 |\n|---|---|\n| ![岸](https://example.invalid/river.jpg) | ![水](https://example.invalid/river.jpg) |";
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let open = |policy, notify| {
        Viewport::new_configured(
            source.to_owned(),
            None,
            policy,
            LayoutOptions::default(),
            notify,
            900,
            1.,
        )
    };
    let mut page = |reader: &mut Viewport| {
        let (layout, ..) = reader.window(&mut 0., 720., &fonts, &mut math);
        let count = layout
            .elements
            .iter()
            .filter(|el| matches!(el, LayoutElement::Image { .. }))
            .count();
        let status: String = layout
            .elements
            .iter()
            .filter_map(|el| match el {
                LayoutElement::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        (count, status)
    };
    let (send, recv) = mpsc::channel();
    let mut live = open(
        RemoteImagePolicy::Allow,
        Some(Arc::new(move || {
            let _ = send.send(());
        })),
    );
    let (count, text) = page(&mut live);
    assert_eq!(count, 0);
    assert!(text.contains("正在加载图片"));
    recv.recv_timeout(Duration::from_secs(5))
        .expect("the reader should get an image-ready event");
    assert!(live.poll_images());
    assert_eq!(
        page(&mut live).0,
        2,
        "a transient reset must not leave both cells blank"
    );
    assert_eq!(page(&mut open(RemoteImagePolicy::CacheOnly, None)).0, 2);
    let (count, text) = page(&mut open(RemoteImagePolicy::Deny, None));
    assert_eq!(count, 0);
    assert!(text.contains("远程图片已禁用") && text.contains("水"));
}

#[test]
fn selecting_one_picture_finds_its_use_in_the_table_even_when_the_file_is_reused() {
    use moheng::{
        mapping::{rect_to_source, source_to_rects},
        span::{DocRect, Span},
    };

    let dir = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(225, 120, image::Rgb([21, 39, 33]))
        .save(dir.path().join("岸.png"))
        .unwrap();
    let token = "![同一张照片](岸.png)";
    let source = format!(
        "{}| 地形 | 对照 |\n|---|---|\n| {token} | {token} |\n",
        "另一页的资料。\n\n".repeat(380)
    );
    let start = source.rfind(token).unwrap();
    let wanted = Span::new(start, start + token.len());
    let mut reader = Viewport::new_with_base_dir(source, Some(dir.path().into()), 1000, 1.);
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let rects = source_to_rects(&mut reader, wanted, &fonts, &mut math);
    assert_eq!(
        rects.len(),
        1,
        "the Markdown picture must have a visible target"
    );
    let r = rects[0];
    assert!(r.x > 490. && r.h > 80.);
    let crop = DocRect::new(r.x + r.w * 0.5, r.y + r.h * 0.5, 9., 9.);
    let selected = rect_to_source(&mut reader, crop, &fonts, &mut math);
    assert_eq!(selected.spans, vec![wanted]);
    assert_eq!(selected.text, token);
}

#[test]
fn photo_and_caption_resolve_references_defined_on_a_later_page() {
    let dir = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(172, 94, image::Rgb([46, 96, 145]))
        .save(dir.path().join("湿原.png"))
        .unwrap();
    let token = "[图·环境省][Park]";
    let url = "https://example.invalid/park/#shore";
    let source = format!(
        "| 河与台地 |\n|---|\n| ![湿原][photo] |\n| {token} [未查][unknown] |\n\n\
         ```text\n[park]: https://example.invalid/not-this\n```\n\n{}\
         图录末尾\n\n[park]: {url}\n[photo]: 湿原.png\n",
        "正文。\n\n".repeat(750)
    );
    let mut reader = Viewport::new_with_base_dir(source.clone(), Some(dir.path().into()), 920, 1.);
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let (page, ..) = reader.window(&mut 0., 500., &fonts, &mut math);
    assert!(reader.chunk_count() > 1);
    let (links, _) = reader.chunk_links(0).unwrap();
    let link = links
        .iter()
        .find(|link| link.url == url)
        .expect("caption links to its source");
    assert_eq!(&source[link.span.as_range()], token);
    assert!(page.elements.iter().any(|el| matches!(el, LayoutElement::Image{span,..} if &source[span.as_range()]=="![湿原][photo]")));
    let text = visible_text(&page.elements);
    assert!(text.contains("图·环境省") && !text.contains("[Park]"));
    assert!(text.contains("[未查][unknown]"));
    assert!(
        text.contains("not-this"),
        "a definition inside code stays visible"
    );
    let mut end_scroll = f32::MAX;
    let (tail, ..) = reader.window(&mut end_scroll, 500., &fonts, &mut math);
    let end = visible_text(&tail.elements);
    assert!(
        end.contains("图录末尾")
            && !end.contains("example.invalid/park")
            && !end.contains("湿原.png")
    );
}

fn visible_text(elements: &[LayoutElement]) -> String {
    elements
        .iter()
        .filter_map(|el| match el {
            LayoutElement::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn line_breaks_in_a_photo_caption_are_spacing_and_code_stays_literal() {
    let source = "| 图说 |\n|---|\n| **昆布**<br><br>北前船<br />海港 |\n\n`<br>`";
    let mut reader = Viewport::new(source.to_owned(), 900, 1.);
    let (page, ..) = reader.window(&mut 0., 600., &FontSet::load(), &mut MathEngine::new());
    let text = visible_text(&page.elements);
    assert_eq!(
        text.matches("<br>").count(),
        1,
        "only the code sample contains a tag"
    );
    assert!(!text.contains("<br/>") && !text.contains("<br />"));
    let y = |c| {
        page.elements
            .iter()
            .find_map(|el| match el {
                LayoutElement::Text {
                    text, baseline_y, ..
                } if text.contains(c) => Some(*baseline_y),
                _ => None,
            })
            .unwrap()
    };
    let gap = y('海') - y('北');
    assert!(gap > 14. && y('北') - y('昆') > gap * 1.8);
}

#[test]
fn photo_caption_anchor_lands_on_the_visible_section_and_skips_code_examples() {
    use moheng::{index::find_heading_span, mapping::source_to_rects};

    let anchor = r#"<a id="p02"></a>"#;
    let source = format!(
        "[见第二章](#p02)\n\n~~~html\n{anchor}\n~~~\n\n\
         <a id=\"area\"></a>\n{anchor}\n\n### 台地与河岸\n\n第二段。\n"
    );
    let mut reader = Viewport::new(source.clone(), 900, 1.);
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let (page, ..) = reader.window(&mut 0., 700., &fonts, &mut math);
    let (links, _) = reader.chunk_links(0).unwrap();
    let span = find_heading_span(&source, &links[0].url).expect("caption's explicit destination");
    assert_eq!(span, find_heading_span(&source, "area").unwrap());
    assert!(source[span.as_range()].contains("台地与河岸"));
    let rects = source_to_rects(&mut reader, span, &fonts, &mut math);
    assert!(!rects.is_empty());
    let text = visible_text(&page.elements);
    assert_eq!(
        text.matches("p02").count(),
        1,
        "the fenced example alone remains literal"
    );
    assert!(!text.contains("area"));
    assert!(find_heading_span(&source, "台地与河岸").is_some());
}

#[test]
fn a_long_source_list_must_not_append_blank_screens_to_a_short_article() {
    let mut source = String::from("# 岛屿\n\n[看照片][island-900]\n\n");
    for n in 0..1000 {
        source.push_str(&format!(
            "[island-{n}]: https://example.invalid/archives/assorted/view/{n}/page/2\n"
        ));
    }
    let mut reader = Viewport::new(source, 1000, 1.);
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    let mut scroll = 0.;
    let (first, ..) = reader.window(&mut scroll, 640., &fonts, &mut math);
    assert!(
        first.total_height < 640.,
        "hidden references added {}px to a two-line page",
        first.total_height
    );
    scroll = 10_000.;
    let (last, ..) = reader.window(&mut scroll, 640., &fonts, &mut math);
    assert_eq!(scroll, 0.);
    assert!(visible_text(&last.elements).ends_with("看照片"));
}

#[test]
fn blocked_and_uncached_photos_are_distinct_from_a_missing_local_file() {
    use moheng::{config::RemoteImagePolicy, layout::LayoutOptions};
    let dir = tempfile::tempdir().unwrap();
    let source = "| 风景 | 近景 |\n|---|---|\n| ![海](https://example.invalid/inlet) | ![岸](absent.png) |\n\n![渔港](https://example.invalid/pier)";
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    for (policy, message) in [
        (RemoteImagePolicy::Deny, "远程图片已禁用"),
        (RemoteImagePolicy::CacheOnly, "图片未缓存"),
    ] {
        let mut reader = Viewport::new_configured(
            source.to_owned(),
            Some(dir.path().into()),
            policy,
            LayoutOptions::default(),
            None,
            1180,
            1.,
        );
        let (page, ..) = reader.window(&mut 0., 720., &fonts, &mut math);
        let text = visible_text(&page.elements);
        assert_eq!(text.matches(message).count(), 2, "{text}");
        assert!(text.contains("本地图片不可用") && text.contains("渔港"));
        assert!(!text.contains("重试") && !text.contains("加载中"));
    }
}

#[test]
fn a_long_description_cannot_squeeze_the_adjacent_photograph_to_a_sliver() {
    let dir = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(800, 560, image::Rgb([101, 126, 74]))
        .save(dir.path().join("岸.png"))
        .unwrap();
    let source = format!(
        "| 岸上晾晒 | 商船转运 |\n|---|---|\n| ![昆布](岸.png) | **港口**<br><br>{} |\n\n下一节",
        "沿岸各港装卸货物。".repeat(30)
    );
    let fonts = FontSet::load();
    let mut math = MathEngine::new();
    for width in [1110, 515] {
        let mut reader =
            Viewport::new_with_base_dir(source.clone(), Some(dir.path().into()), width, 1.);
        let (page, ..) = reader.window(&mut 0., 1100., &fonts, &mut math);
        let (x, w) = page
            .elements
            .iter()
            .find_map(|e| match e {
                LayoutElement::Image { x, w, .. } => Some((*x, *w)),
                _ => None,
            })
            .unwrap();
        assert!(w > page.paper_w * 0.26, "usable photograph width: {w}");
        let caption_x = page
            .elements
            .iter()
            .find_map(|e| match e {
                LayoutElement::Text { x, text, .. } if text.contains('港') => Some(*x),
                _ => None,
            })
            .unwrap();
        assert!(x + w < caption_x && caption_x < width as f32 * 0.55);
    }
}
