use super::*;
use crate::lineage::test_overview;
use std::fs;
use tempfile::TempDir;

fn board() -> (TempDir, Overview, Gallery) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    for i in 0..12 {
        fs::write(root.join(format!("leaf-{i}.md")), format!("# 构思 {i}\n")).unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.remember_layout(&m);
    let s = &mut g.studio;
    s.rows = s.editor.rows().len();
    assert!(s.rows >= 4);
    s.center = [720., 494.];
    s.span = [1152., 680.];
    s.fit = 1.25;
    s.edit(&m, Edit::Toggle);
    (tmp, m, g)
}

#[test]
fn rename_and_transfer_across_pages_persist_with_holes_and_history() {
    let (tmp, m, mut g) = board();
    g.studio.edit(&m, Edit::Label(0));
    assert!(g.naming());
    g.preedit("jing");
    g.commit("镜头推演");
    g.studio.edit(&m, Edit::Commit);
    let s = &mut g.studio;
    assert_eq!(s.editor.rows()[0].title, "镜头推演");
    let n = s.rows;
    let work = s.editor.rows()[0].items[0].work;
    s.edit(&m, Edit::Cell(0, 0));
    s.edit(&m, Edit::New);
    s.edit(&m, Edit::Commit);
    assert!(s.editor.input.is_some());
    g.type_name("  光与影  ");
    let s = &mut g.studio;
    s.edit(&m, Edit::Commit);
    assert_eq!(s.editor.rows()[n].title, "光与影");
    assert!(!s.editor.rows()[0].items.iter().any(|p| p.work == work));
    assert_eq!(s.editor.row(work), Some(n));
    assert!(s.overview.pan[1] < 0.);
    s.edit(&m, Edit::Undo);
    assert_eq!(s.rows, n);
    assert_eq!(s.editor.row(work), Some(0));
    s.edit(&m, Edit::Redo);
    assert_eq!(s.editor.row(work), Some(n));
    assert!(s.overview.pan[1] < 0.);
    s.edit(&m, Edit::Pin(n, 0));
    let again = test_overview(tmp.path(), &[], "Book");
    let mut other = Gallery::panorama();
    other.mount_layout(&again);
    assert_eq!(other.studio.editor.rows(), s.editor.rows());
    s.edit(&m, Edit::Pin(n, 0));
    s.edit(&m, Edit::Cell(n, 0));
    s.step(-1);
    s.edit(&m, Edit::Label(0));
    s.edit(&m, Edit::Remove(n));
    assert_eq!(s.editor.row(work), Some(0));
    assert_eq!(s.rows, n);
}

#[test]
fn zoomed_drop_respects_pins_and_never_acts_on_a_removed_row() {
    let (_tmp, m, mut g) = board();
    let s = &mut g.studio;
    let first = s.editor.rows()[0].items[0].work;
    s.overview.zoom = 1.4;
    s.overview.pan = [13., 45.];
    let dest = [720. + 1.25 * (13. + 1.4 * (-92.)), 494. + 1.25 * 45.];
    let down = action(Edit::Cell(0, 0));
    s.edit(&m, Edit::Pin(1, 0));
    assert!(g.drag_edit(Some(&down), [588., 111.], dest));
    assert_eq!(g.studio.drop_target(), Some(Edit::Cell(1, 0)));
    g.studio.edit(&m, Edit::Drop);

    assert_eq!(g.studio.editor.row(first), Some(0));
    g.drag_edit(Some(&action(Edit::Label(1))), [284., 450.], dest);
    assert!(g.studio.editor.movable().is_none());
    g.studio.edit(&m, Edit::Drop);
    g.studio.edit(&m, Edit::Pin(1, 0));
    g.drag_edit(Some(&down), [588., 111.], dest);
    g.studio.edit(&m, Edit::Drop);
    assert_eq!(g.studio.editor.row(first), Some(1));
    g.drag_edit(Some(&down), dest, [0., 0.]);
    g.studio.edit(&m, Edit::Drop);
    assert_eq!(g.studio.editor.row(first), Some(1));
    let n = g.studio.rows;
    g.studio.edit(&m, Edit::Cell(1, 0));
    g.studio.edit(&m, Edit::New);
    g.type_name("撤销前的行");
    g.studio.edit(&m, Edit::Commit);
    g.studio.edit(&m, Edit::Undo);
    assert_eq!(g.studio.rows, n);
    g.drag_edit(Some(&action(Edit::Cell(n, 0))), [622., 700.], dest);
    assert!(!g.dragging_edit());
    for cmd in [
        Edit::Pin(n, 0),
        Edit::Cell(0, 3),
        Edit::Remove(n),
        Edit::Label(n),
        Edit::Drop,
    ] {
        g.studio.edit(&m, cmd);
    }
    assert_eq!(g.studio.editor.row(first), Some(1));
}

#[test]
fn stale_window_cannot_overwrite_a_newer_arrangement() {
    let (_tmp, m, mut g) = board();
    let mut stale = g.clone();
    let before = stale.studio.editor.rows().to_vec();

    g.studio.edit(&m, Edit::Pin(1, 0));
    stale.studio.edit(&m, Edit::Pin(0, 0));
    assert!(stale.studio.editor.problem().is_some());
    assert_eq!(stale.studio.editor.rows(), before);
    assert_eq!(Layout::load(&m).unwrap().rows, g.studio.editor.rows());
}

#[test]
fn direction_name_uses_whole_graphemes_and_can_be_cancelled() {
    let (_tmp, m, mut g) = board();
    let original = g.studio.editor.rows().to_vec();
    g.studio.edit(&m, Edit::Label(0));
    g.type_name(&format!("{}🌕\n", "蓝".repeat(23)));
    g.type_name("不应出现");
    g.edit_key(&Key::Named(NamedKey::Backspace), false);
    let name = &g.studio.editor.input.as_ref().unwrap().value;
    assert_eq!(name, &"蓝".repeat(23));
    g.studio.edit(&m, Edit::Cancel);
    assert!(!g.naming() && g.organizing());
    assert_eq!(g.studio.editor.rows(), original);
}

fn named(g: &mut Gallery, m: &Overview, cmd: Edit, title: &str) {
    g.studio.edit(m, cmd);
    assert!(g.naming());
    g.commit(title);
    g.studio.edit(m, Edit::Commit);
    assert!(!g.naming());
}

#[test]
fn extend_fork_twice_and_reopen_at_the_exact_free_coordinates() {
    let (_tmp, m, mut g) = board();
    let n = g.studio.rows;
    for _ in 0..2 {
        g.studio.edit(&m, Edit::Cell(1, 0));
        g.studio.edit(&m, Edit::Label(0));
    }
    let last = g.studio.editor.rows()[0].items[4];
    assert_eq!(last.at, [1164, -251]);
    g.studio.edit(&m, Edit::Pin(0, 4));
    g.studio.edit(&m, Edit::Cell(0, 4));
    named(&mut g, &m, Edit::Fork(0), "分镜");
    let first = g.studio.editor.rows()[n].clone();
    assert_eq!(first.parent, Some(0));
    assert_eq!(first.fork, Some(last.work));
    g.studio.edit(&m, Edit::Cell(1, 0));
    g.studio.edit(&m, Edit::Empty(n));
    let child = g.studio.editor.rows()[n].items[0];
    g.studio.edit(&m, Edit::Cell(n, 0));
    named(&mut g, &m, Edit::Fork(n), "配色");
    g.studio.edit(&m, Edit::Cell(0, 4));
    named(&mut g, &m, Edit::Fork(0), "另一条支线");
    assert_eq!(g.studio.editor.rows()[n + 2].fork, Some(last.work));
    let s = &mut g.studio;
    let at = [-1107, 934];
    s.edit(&m, Edit::Cell(n, 0));
    s.edit(&m, Edit::Place(at));
    assert_eq!(s.editor.rows()[n].items[0].at, at);
    assert_eq!(s.editor.rows()[n + 1].fork, Some(child.work));
    assert!(s.editor.rows()[0].items[4].pinned);
    assert!(m.studio.links.is_empty());
    let saved = Layout::load(&m).unwrap();
    assert_eq!(saved.rows, s.editor.rows());
    s.edit(&m, Edit::Undo);
    assert_eq!(s.editor.rows()[n].items[0], child);
    s.edit(&m, Edit::Redo);
    assert_eq!(s.editor.rows(), saved.rows);
    // Only ownership changes detach a child. The original direction survives.
    s.edit(&m, Edit::Cell(n, 0));
    s.edit(&m, Edit::Label(1));
    assert_eq!(s.editor.rows()[n + 1].fork, None);
    assert_eq!(s.editor.rows()[n + 1].parent, Some(n));
    s.edit(&m, Edit::Remove(n));
    assert_eq!(s.editor.rows()[n].parent, Some(0));
    assert_eq!(s.editor.rows()[n].fork, Some(last.work));
    assert_eq!(s.editor.rows(), Layout::load(&m).unwrap().rows);
}

#[test]
fn drag_preserves_pointer_offset_and_pinned_rows_block_group_moves() {
    let (_tmp, m, mut g) = board();
    let row = g.studio.editor.rows()[0].clone();
    let before = g.studio.editor.rows()[1].clone();
    let from = [610., 190.];
    let to = [285., 151.];
    g.drag_edit(Some(&action(Edit::Cell(0, 0))), from, to);
    assert_eq!(g.studio.drop_target(), Some(Edit::Place([-352, -282])));
    g.studio.edit(&m, Edit::Drop);
    // Dropping over both the project jacket and a direction label
    // cannot displace either one of them.
    assert_eq!(g.studio.editor.rows()[0], row);
    let to = [656.25, 196.25];
    g.drag_edit(Some(&action(Edit::Cell(0, 0))), from, to);
    g.studio.edit(&m, Edit::Drop);
    let pos = g.studio.editor.rows()[0].items[0];
    assert_eq!(pos.at, [-55, -246]);
    g.studio.edit(&m, Edit::Undo);
    assert_eq!(g.studio.editor.rows()[0], row);
    let label = action(Edit::Label(0));
    let next_label = [399., 465.];
    g.studio.edit(&m, Edit::Pin(1, 1));
    g.drag_edit(Some(&label), [399., 182.], next_label);
    g.studio.edit(&m, Edit::Drop);
    assert_eq!(g.studio.editor.rows()[0], row);
    g.studio.edit(&m, Edit::Pin(1, 1));
    g.drag_edit(Some(&label), [399., 182.], next_label);
    g.studio.edit(&m, Edit::Drop);
    assert_eq!(g.studio.editor.rows()[0].at, before.at);
    assert_eq!(g.studio.editor.rows()[1].at, row.at);
    for (p, q) in g.studio.editor.rows()[0].items.iter().zip(row.items) {
        assert_eq!(p.work, q.work);
        assert_eq!(p.at, plus(q.at, [0, 226]));
    }
}

#[test]
fn distant_work_remains_navigable_after_fit_and_reload() {
    let (_tmp, m, mut g) = board();
    let s = &mut g.studio;
    let i = s.editor.rows()[0].items[0].work;
    s.edit(&m, Edit::Cell(0, 0));
    s.edit(&m, Edit::Place([4423, -2104]));
    s.edit(&m, Edit::Toggle);
    s.overview = View::default();
    let (_, rows) = s.directions(&m);
    assert_ne!(s.on_screen(&m, &rows), Some(i));
    s.center_on_work(&m, i);
    assert_eq!(s.on_screen(&m, &rows), Some(i));
    let view = s.overview.clone();
    s.fit_space(&m);
    assert!(s.overview.zoom < 0.36);
    let mark = g.bookmark(&m).unwrap();
    m.position.as_ref().unwrap().save(&mark).unwrap();
    let mut restored = Gallery::reopen(&m).unwrap();
    restored.mount_layout(&m);
    restored.studio.fit_space(&m);
    assert_eq!(restored.studio.overview.pan, view.pan);
    assert_eq!(restored.studio.overview.zoom, view.zoom);
    assert_eq!(restored.studio.editor.rows()[0].items[0].at, [4423, -2104]);
}

#[test]
fn jump_to_a_new_branch_includes_its_origin_without_rearranging() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("seed.md"), "# 分镜").unwrap();
    for name in ["日光", "余晖"] {
        fs::write(
            root.join(format!("{name}.md")),
            format!("# {name}\n\n依据[分镜](seed.md)。"),
        )
        .unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    let s = &mut g.studio;
    s.span = [600., 490.];
    let before = s.editor.rows().to_vec();
    let branch = before.iter().find(|r| r.fork.is_some()).unwrap();
    let work = branch.items[0].work;
    let (r, c) = s.editor.location(branch.fork.unwrap()).unwrap();
    let source = before[r].items[c].at;
    s.frame_change(&m, work);
    assert_eq!(s.editor.rows(), before);
    assert_eq!(s.anchor.as_ref(), Some(&m.works[work].identity.work_id));
    for at in [branch.items[0].at, source] {
        for d in 0..2 {
            let pos = (at[d] as f32 + [0., 25.][d]) * s.overview.zoom + s.overview.pan[d];
            assert!(pos.abs() + 108. * s.overview.zoom < s.span[d] * 0.5);
        }
    }
}

#[test]
fn jump_to_a_merge_frames_all_nearby_attempts_without_moving_a_pin() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("seed.md"), "# 分镜").unwrap();
    let mut doc = String::from("# 终曲");
    for name in ["日光", "余晖", "夜幕"] {
        fs::write(
            root.join(format!("{name}.md")),
            format!("# {name}\n\n依据[分镜](seed.md)。"),
        )
        .unwrap();
        doc.push_str(&format!("\n\n依据[{name}]({name}.md)。"));
    }
    fs::write(root.join("final.md"), doc).unwrap();
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    let s = &mut g.studio;
    s.span = [790., 594.];
    let work = m
        .works
        .iter()
        .position(|w| w.identity.path.ends_with("final.md"))
        .unwrap();
    let sources = m.panorama.sources(work);
    assert_eq!(sources.len(), 3);
    let (r, c) = s.editor.location(sources[1].work).unwrap();
    s.edit(&m, Edit::Cell(r, c));
    s.edit(&m, Edit::Toggle);
    let before = s.editor.rows().to_vec();
    s.frame_change(&m, work);
    assert_eq!(s.editor.rows(), before);
    assert!(s.overview.zoom >= 0.70);
    for i in sources.iter().map(|src| src.work).chain([work]) {
        let (r, c) = s.editor.location(i).unwrap();
        let at = before[r].items[c].at;
        for d in 0..2 {
            let pos = (at[d] as f32 + [0., 25.][d]) * s.overview.zoom + s.overview.pan[d];
            assert!(
                pos.abs() + 108. * s.overview.zoom < s.span[d] * 0.5,
                "{i} at {at:?} outside on axis {d}"
            );
        }
    }
}

#[test]
fn changing_only_the_evidence_updates_a_pinned_merge_and_closes_an_empty_source_view() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    for (file, title) in [
        ("a.md", "# 逆光试拍"),
        ("b.md", "# 雾色排练"),
        ("cut.md", "# 终曲"),
    ] {
        fs::write(root.join(file), title).unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    let result = |m: &Overview| {
        m.works
            .iter()
            .position(|w| w.identity.path.ends_with("/cut.md"))
            .unwrap()
    };
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.remember_layout(&m);
    let s = &mut g.studio;
    let (r, c) = s.editor.location(result(&m)).unwrap();
    for cmd in [
        Edit::Toggle,
        Edit::Cell(r, c),
        Edit::Place([8011, -5093]),
        Edit::Pin(r, c),
        Edit::Toggle,
    ] {
        s.edit(&m, cmd);
    }
    let saved = s.editor.rows()[r].items[c];
    assert!(saved.pinned);
    assert_eq!(saved.at, [8011, -5093]);
    s.overview = View {
        pan: [-8312., 5154.],
        zoom: 1.05,
    };
    let mut rewrite = |body: &str| {
        fs::write(root.join("cut.md"), format!("# 终曲\n\n{body}")).unwrap();
        let m = test_overview(tmp.path(), &[], "Book");
        s.editor.load(&m);
        let i = result(&m);
        assert_eq!(s.editor.location(i), Some((r, c)));
        let now = s.editor.rows()[r].items[c];
        assert!(now.pinned && now.at == saved.at);
        if s.spotlight.is_none() {
            s.spotlight(&m, i, true);
        }
        let (focus, _) = s.directions(&m);
        (
            m.panorama.sources(i).len(),
            focus.is_some(),
            s.overview.clone(),
        )
    };
    let (n, open, _) = rewrite("依据[试拍](a.md)调整。\n\n采用了[排练](b.md)。");
    assert_eq!((n, open), (2, true));
    let (n, open, _) = rewrite("依据[试拍](a.md)调整。\n\n未采用[排练](b.md)。");
    assert_eq!((n, open), (1, true));
    let (n, open, view) = rewrite("参见[试拍](a.md)。\n\n未采用[排练](b.md)。");
    assert_eq!((n, open), (0, false));
    assert_eq!(view.pan, [-8312., 5154.]);
    assert_eq!(view.zoom, 1.05);
}
