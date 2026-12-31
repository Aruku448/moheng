use super::*;
use crate::lineage::test_overview;
use std::fs;

#[test]
fn an_adopted_earlier_version_keeps_its_cover_and_preview_action() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Book");
    fs::create_dir(&root).unwrap();
    for (name, body) in [
        ("light-v01.md", "# 光影尝试 V01\n\n月色。"),
        ("light-v02.md", "# 光影尝试 V02\n\n空镜。"),
        ("sound.md", "# 配乐设计"),
        (
            "cut.md",
            "# 终曲\n\n采用了[试拍](light-v01.md)。\n\n依据[配乐](sound.md)。",
        ),
    ] {
        fs::write(root.join(name), body).unwrap();
    }
    let m = test_overview(temp.path(), &[root.display().to_string()], "Book");
    let i = m
        .works
        .iter()
        .position(|w| w.identity.path.ends_with("cut.md"))
        .unwrap();
    let inputs = m.panorama.sources(i);
    assert_eq!(inputs.len(), 2);
    let light = inputs
        .iter()
        .find(|s| m.works[s.work].carriers.len() == 2)
        .unwrap();
    let files = &m.works[light.work].carriers;
    assert_eq!(files[0].version, "V02");
    let file = endpoint(&m, light.work, light.links.iter().copied());
    let cover = jacket(&m, light.work, file);
    assert_eq!(cover.version, "V01");
    assert!(!cover.excerpt.contains("空镜"));
    let (label, cmd) = feature::playing_carrier(&m, light.work, file, &Viewer::default());
    assert_eq!(label, "阅读原文");
    let Action::ReadMarkdown(original) = cmd else {
        panic!("missing Markdown reader for the adopted version");
    };
    let (path, text) = original.read().unwrap();
    assert_eq!(path, root.join("light-v01.md"));
    assert_eq!(&*text, "# 光影尝试 V01\n\n月色。");

    fs::write(
        root.join("cut.md"),
        "# 终曲\n\n采用了[试拍](light-v01.md)。\n\n依据[空镜](light-v02.md)。",
    )
    .unwrap();
    let revised = test_overview(temp.path(), &[], "Book");
    let i = revised
        .works
        .iter()
        .position(|w| w.identity.path.ends_with("cut.md"))
        .unwrap();
    let sources = revised.panorama.sources(i);
    assert_eq!(sources.len(), 1);
    assert!(needs_button(&revised, i));
    let Request::Proofs(lines) = revised.link_proof(&sources[0].links) else {
        panic!("missing version evidence")
    };
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().any(|(_, _, line)| *line == 3));
    assert!(lines.iter().any(|(_, _, line)| *line == 5));
}

#[test]
fn source_view_is_temporary_and_groups_by_work_not_proof_or_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    for (file, body) in [
        ("lit.md", "# 逆光试拍"),
        ("mist.md", "# 雾色排练"),
        ("other.md", "# 备忘"),
        ("dropped.md", "# 侧光"),
        (
            "cut.md",
            "# 合作\n\n依据[逆光](lit.md)剪辑。\n\n采用了[逆光](lit.md)的结尾。\n\n依据[雾色](mist.md)调色。\n\n参见[笔记](other.md)。\n\n未采用[侧光](dropped.md)。",
        ),
        ("poster.md", "# 海报\n\n采用了[成片](cut.md)。"),
    ] {
        fs::write(root.join(file), body).unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let id = |file: &str| {
        m.works
            .iter()
            .position(|w| w.identity.path.ends_with(file))
            .unwrap()
    };
    let i = id("cut.md");
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.studio.visible_work = Some(m.works[i].identity.work_id.clone());
    g.studio.overview = View {
        pan: [209., -456.],
        zoom: 1.28,
    };
    let before = g.bookmark(&m).unwrap();
    let layout = g.studio.editor.rows().to_vec();
    let mut viewer = Viewer::default();
    let input = |g: &mut Gallery, viewer: &mut Viewer, key| {
        let Some(Action::Gallery(cmd)) = g.board_key(&m, &key, false) else {
            panic!("expected a gallery action");
        };
        g.board_action(cmd, &m, viewer);
    };
    input(&mut g, &mut viewer, Key::Character("i".into()));
    assert_eq!(g.studio.directions(&m).0, Some(i));
    let sources = m.panorama.sources(i);
    assert_eq!(sources.len(), 2);
    assert!(sources.iter().any(|s| s.work == id("mist.md")));
    let source = sources.iter().find(|s| s.work == id("lit.md")).unwrap();
    let Request::Proofs(lines) = m.link_proof(&source.links) else {
        panic!("missing proofs")
    };
    let mut hits: Vec<_> = lines.iter().map(|line| line.2).collect();
    hits.sort();
    assert_eq!(hits, [3, 5]);
    input(&mut g, &mut viewer, Key::Character("-".into()));
    assert_eq!(g.bookmark(&m).unwrap(), before);
    input(&mut g, &mut viewer, Key::Named(NamedKey::Escape));
    assert_eq!(g.studio.directions(&m).0, None);
    assert_eq!(g.studio.editor.rows(), layout);
    assert_eq!(g.bookmark(&m).unwrap(), before);
}

#[test]
fn source_pages_follow_the_saved_order_even_with_a_distant_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    let mut body = String::from("# 合作");
    for k in 0..7 {
        fs::write(root.join(format!("arm-{k}.md")), format!("# 尝试 {k}")).unwrap();
        body.push_str(&format!("\n\n依据[尝试 {k}](arm-{k}.md)。"));
    }
    fs::write(root.join("cut.md"), body).unwrap();
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let i = m
        .works
        .iter()
        .position(|w| w.identity.path.ends_with("cut.md"))
        .unwrap();
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    let mut viewer = Viewer::default();
    let sources = m.panorama.sources(i);
    assert_eq!(sources.len(), 7);
    let (r, c) = g.studio.editor.location(sources[0].work).unwrap();
    for cmd in [
        Edit::Toggle,
        Edit::Cell(r, c),
        Edit::Place([4400, 10560]),
        Edit::Toggle,
    ] {
        g.board_action(Op::Arrange(cmd), &m, &mut viewer);
    }
    let before = g.bookmark(&m).unwrap();
    let mut order = sources
        .iter()
        .map(|src| {
            let (r, c) = g.studio.editor.location(src.work).unwrap();
            let [x, y] = g.studio.editor.rows()[r].items[c].at;
            (y, x, r)
        })
        .collect::<Vec<_>>();
    order.sort();
    let expected = order.into_iter().map(|(_, _, r)| r).collect::<Vec<_>>();
    assert_eq!(expected.last(), Some(&r));
    g.board_action(Op::Sources(i), &m, &mut viewer);
    for (key, page) in [
        (NamedKey::Home, 0),
        (NamedKey::PageDown, 1),
        (NamedKey::End, 2),
        (NamedKey::PageDown, 2),
        (NamedKey::PageUp, 1),
        (NamedKey::Home, 0),
    ] {
        if let Some(Action::Gallery(cmd)) = g.board_key(&m, &Key::Named(key), false) {
            g.board_action(cmd, &m, &mut viewer);
        }
        let (focus, rows) = g.studio.directions(&m);
        assert_eq!(focus, Some(i));
        assert_eq!(rows, expected.chunks(BATCH).nth(page).unwrap());
        assert_eq!(g.bookmark(&m).unwrap(), before);
    }
    g.board_action(Op::Locate(sources[0].work), &m, &mut viewer);
    assert!(g.studio.spotlight.is_none());
    assert_eq!(g.studio.overview.pan, [-4400., -10585.]);
}
