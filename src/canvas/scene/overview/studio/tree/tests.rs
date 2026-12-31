use super::*;
use crate::lineage::test_overview;

fn small() -> Overview {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Test");
    std::fs::create_dir(&dir).unwrap();
    for (name, links) in [
        ("seed", "[a](east.md) [b](west.md)"),
        ("east", "[c](shared.md)"),
        ("west", "[d](shared.md)"),
        ("shared", "[e](seed.md) [f](leaf.md)"),
        ("leaf", ""),
    ] {
        std::fs::write(
            dir.join(format!("{name}.md")),
            format!("# {name}\n\n{links}\n"),
        )
        .unwrap();
    }
    test_overview(tmp.path(), &[dir.display().to_string()], "Test")
}
fn work(m: &Overview, name: &str) -> usize {
    m.works
        .iter()
        .position(|w| w.identity.path == format!("{}/{name}", m.project))
        .unwrap()
}
fn branch(t: &Tree, m: &Overview, parent: &str, i: usize) -> String {
    let nodes = t.layout(m);
    nodes
        .iter()
        .find(|n| matches!(n.edge, Branch::Local(_)) && n.i == i && nodes[n.parent].path == parent)
        .unwrap()
        .path
        .clone()
}
fn act(s: &mut State, m: &Overview, cmd: Op) {
    s.tree_action(m, cmd);
    s.tree
        .frame(m, Instant::now() + std::time::Duration::from_secs(1));
}

#[test]
fn repeated_clicks_before_a_new_frame_reverse_instead_of_loading_more() {
    let tmp = tempfile::tempdir().unwrap();
    let m = on_disk(
        tmp.path(),
        &[
            ("seed.md", "[a](a.md) [b](b.md) [c](c.md) [d](d.md)"),
            ("a.md", ""),
            ("b.md", ""),
            ("c.md", ""),
            ("d.md", ""),
        ],
    );
    let mut s = State::default();
    s.enter(&m, work(&m, "seed.md"));
    let root = s.tree.root.clone();
    act(&mut s, &m, Op::TreeFold(root.clone()));
    // A second mouse release can use the same hit list before the renderer
    // has supplied the next frame of the opening branch.
    let Some(Action::Gallery(click)) = s.tree.confirm(&m) else {
        panic!()
    };
    s.tree_action(&m, click.clone());
    act(&mut s, &m, click.clone());
    assert_eq!(s.tree.layout(&m).len(), 1);
    act(&mut s, &m, click);
    assert_eq!(s.tree.layout(&m).len(), 4);
    act(&mut s, &m, Op::TreeExpand(root));
    assert_eq!(s.tree.layout(&m).len(), 5);
}

#[test]
fn reversing_a_branch_continues_from_the_last_visible_tile() {
    let m = small();
    let mut s = State {
        span: [2400., 1200.],
        ..State::default()
    };
    s.enter(&m, work(&m, "seed.md"));
    let root = s.tree.root.clone();
    let tile = |layout: Layout| layout.nodes[1].pos[0].abs();
    let open = tile(s.tree.frame(&m, Instant::now()));
    s.tree_action(&m, Op::TreeFold(root.clone()));
    // Advance just the animation clock, not the test process.
    let midway = tile(
        s.tree
            .frame(&m, Instant::now() + std::time::Duration::from_millis(36)),
    );
    let start = Instant::now();
    assert!(midway < open - 1.);
    s.tree_action(&m, Op::TreeExpand(root.clone()));
    let back = tile(s.tree.frame(&m, start));
    assert!(
        (back - midway).abs() < 1.,
        "reopening jumped from {midway} to {back}"
    );
    s.tree_action(&m, Op::TreeFold(root));
    let again = tile(s.tree.frame(&m, start));
    assert!(
        (again - back).abs() < 1.,
        "closing jumped from {back} to {again}"
    );
}

#[test]
fn siblings_make_room_continuously_when_an_adjacent_branch_reverses() {
    let tmp = tempfile::tempdir().unwrap();
    let m = on_disk(
        tmp.path(),
        &[
            ("seed.md", "[a](a.md) [b](b.md)"),
            ("a.md", "[c](c.md) [d](d.md) [e](e.md)"),
            ("b.md", "[f](f.md) [g](g.md) [h](h.md)"),
            ("c.md", ""),
            ("d.md", ""),
            ("e.md", ""),
            ("f.md", ""),
            ("g.md", ""),
            ("h.md", ""),
        ],
    );
    let mut s = State {
        span: [2400., 1200.],
        ..State::default()
    };
    s.enter(&m, work(&m, "seed.md"));
    let roots = s.tree.layout(&m);
    let upper = Op::TreeToggle(roots[1].path.clone(), TreeControl::Cover);
    let lower = &roots[2].path;
    let y = |nodes: &[Node]| {
        nodes
            .iter()
            .find(|n| &nodes[n.parent].path == lower)
            .unwrap()
            .pos[1]
    };
    act(
        &mut s,
        &m,
        Op::TreeToggle(lower.clone(), TreeControl::Cover),
    );
    let compact = y(&s.tree.layout(&m));
    act(&mut s, &m, upper.clone());
    let spread = y(&s.tree.layout(&m));
    assert!(spread > compact);
    s.tree_action(&m, upper.clone());
    let midway = y(&s
        .tree
        .frame(&m, Instant::now() + std::time::Duration::from_millis(35))
        .nodes);
    assert!(
        compact < midway && midway < spread,
        "sibling jumped between {compact} and {spread} at {midway}"
    );
    let now = Instant::now();
    s.tree_action(&m, upper);
    assert_eq!(y(&s.tree.frame(&m, now).nodes), midway);
    assert_eq!(
        y(&s.tree
            .frame(&m, now + std::time::Duration::from_secs(1))
            .nodes),
        spread
    );
    // Folding both branches' common ancestor must not drive one set of
    // children through the other as they disappear together.
    s.tree_action(
        &m,
        Op::TreeToggle(roots[0].path.clone(), TreeControl::Cover),
    );
    let both = s
        .tree
        .frame(&m, Instant::now() + std::time::Duration::from_millis(20));
    assert_eq!(y(&both.nodes), spread);
}

#[test]
fn a_closing_tile_is_visible_but_no_longer_an_input_target() {
    let m = small();
    let mut s = State::default();
    s.enter(&m, work(&m, "seed.md"));
    let root = s.tree.root.clone();
    let child = branch(&s.tree, &m, &root, work(&m, "east.md"));
    s.tree_action(&m, Op::TreeFold(root.clone()));
    let frame = s
        .tree
        .frame(&m, Instant::now() + std::time::Duration::from_millis(20));
    assert!(frame.nodes.iter().any(|n| n.path == child));
    s.tree_action(&m, Op::TreePick(child));
    assert!(
        s.tree.locate() == Op::TreePick(root),
        "a closing tile took focus"
    );
}

#[test]
fn pointer_down_anchors_a_moving_tree_without_losing_the_inverse_click() {
    let m = small();
    let mut g = Gallery::default();
    g.studio.span = [1150., 678.];
    g.studio.fit = 1.;
    g.studio.enter(&m, work(&m, "seed.md"));
    let east = branch(&g.studio.tree, &m, &g.studio.tree.root, work(&m, "east.md"));
    let click = Op::TreeToggle(east, TreeControl::Cover);
    g.studio.tree_action(&m, click.clone());
    let at = |ms| Instant::now() + std::time::Duration::from_millis(ms);
    g.studio.tree.frame(&m, at(20));
    let anchor = g.origin([130., 200.]);
    g.studio.tree.frame(&m, at(90));
    assert_eq!(
        g.studio.tree.camera.pan, anchor,
        "camera slipped under the pointer"
    );
    g.drag_to(anchor, [3., 4.]);
    assert_eq!(
        g.studio.tree.camera.pan, anchor,
        "click tolerance moved the tree"
    );
    act(&mut g.studio, &m, click);
    assert_eq!(g.studio.tree.camera.pan, [0., 0.]);
}

#[test]
fn reversing_the_reveal_returns_the_camera_until_the_user_takes_control() {
    let m = small();
    let mut g = Gallery::default();
    g.studio.span = [1150., 678.];
    g.studio.fit = 1.;
    g.studio.enter(&m, work(&m, "seed.md"));
    let east = branch(&g.studio.tree, &m, &g.studio.tree.root, work(&m, "east.md"));
    let origin = g.studio.tree.camera.pan;
    let open = |g: &mut Gallery| {
        g.studio.tree_action(&m, Op::TreeExpand(east.clone()));
        g.studio
            .tree
            .frame(&m, Instant::now() + std::time::Duration::from_millis(45));
        assert!(g.studio.tree.camera.pan[0] > origin[0]);
    };
    open(&mut g);
    act(&mut g.studio, &m, Op::TreeFold(east.clone()));
    assert_eq!(g.studio.tree.camera.pan, origin);
    open(&mut g);
    let shown = g.studio.tree.camera.pan;
    g.drag_to(shown, [-42., 17.]);
    let manual = [shown[0] - 42., shown[1] + 17.];
    assert_eq!(g.studio.tree.camera.pan, manual);
    g.studio
        .tree
        .frame(&m, Instant::now() + std::time::Duration::from_secs(1));
    assert_eq!(
        g.studio.tree.camera.pan, manual,
        "auto pan resumed after drag"
    );
}

#[test]
fn diamond_keeps_both_occurrences_and_stops_only_ancestor_cycles() {
    let m = small();
    let mut s = State {
        span: [1800., 950.],
        ..State::default()
    };
    s.enter(&m, work(&m, "seed.md"));
    let a = branch(&s.tree, &m, &s.tree.root, work(&m, "east.md"));
    let b = branch(&s.tree, &m, &s.tree.root, work(&m, "west.md"));
    let shared = work(&m, "shared.md");
    for p in [&a, &b] {
        act(&mut s, &m, Op::TreeExpand(p.clone()));
        let child = branch(&s.tree, &m, p, shared);
        act(&mut s, &m, Op::TreeExpand(child));
    }
    let before = s.tree.layout(&m);
    assert_eq!(
        before
            .iter()
            .filter(|n| n.i == shared && n.expanded)
            .count(),
        2
    );
    assert_eq!(
        before
            .iter()
            .filter(|n| n.back == Some(0) && n.count == 0)
            .count(),
        2
    );
    assert_eq!(
        before.iter().filter(|n| n.i == work(&m, "leaf.md")).count(),
        2
    );
    for (j, n) in before.iter().enumerate() {
        assert!(
            !before[..j]
                .iter()
                .any(|p| p.pos == n.pos || p.path == n.path)
        );
    }
    act(&mut s, &m, Op::TreeFold(a.clone()));
    let remaining = s.tree.layout(&m);
    assert!(
        remaining
            .iter()
            .any(|n| n.path.starts_with(&b) && n.i == shared && n.expanded)
    );
    assert!(
        !remaining
            .iter()
            .any(|n| n.path.starts_with(&a) && n.i == shared)
    );
    act(&mut s, &m, Op::TreeExpand(a.clone()));
    let positions = |nodes: Vec<Node>| {
        nodes
            .into_iter()
            .map(|n| (n.path, n.pos))
            .collect::<Vec<_>>()
    };
    assert_eq!(positions(before), positions(s.tree.layout(&m)));
    assert!(s.tree.escape(&m) == Op::TreeFold(a));
}

#[test]
fn overview_fit_is_reversible_and_navigation_preserves_selected_occurrence() {
    let m = small();
    let mut g = Gallery::default();
    let mut viewer = Viewer::default();
    let root = work(&m, "seed.md");
    g.board_action(Op::Node(root), &m, &mut viewer);
    let s = &mut g.studio;
    s.span = [1150., 678.];
    let i = work(&m, "east.md");
    let p = branch(&s.tree, &m, &s.tree.root, i);
    let anchor = s
        .tree
        .layout(&m)
        .into_iter()
        .find(|n| n.path == p)
        .unwrap()
        .pos;
    act(s, &m, Op::TreeExpand(p.clone()));
    assert_eq!(s.tree.picked(&s.tree.layout(&m)).unwrap().pos, anchor);
    assert!(s.tree.camera.pan[0] > 0.);
    s.tree.camera.zoom = 1.2;
    let old = s.tree.camera.clone();
    s.tree.fit(&m, s.span);
    for n in s.tree.layout(&m) {
        for k in 0..2 {
            assert!((n.pos[k] * s.tree.camera.zoom + s.tree.camera.pan[k]).abs() < s.span[k] * 0.5);
        }
    }
    s.tree.fit(&m, s.span);
    g.resume_tree(&m, &m.works[i].identity.work_id);
    for cmd in [Op::Explore, Op::Explore, Op::Trails, Op::Trails] {
        g.board_action(cmd, &m, &mut viewer);
    }
    assert_eq!(g.studio.tree.pick, p);
    assert_eq!(g.studio.tree.camera.pan, old.pan);
    assert_eq!(g.studio.tree.camera.zoom, old.zoom);
    g.board_action(Op::Trails, &m, &mut viewer);
    g.board_action(Op::Node(root), &m, &mut viewer);
    assert_eq!(g.studio.selected(&m), Some(root));
    assert!(g.studio.tree.open.contains(&p));
    g.studio.enter(&m, i);
    g.studio.enter(&m, root);
    assert!(g.studio.tree.open.contains(&p));
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT"]
fn kairo_expansions_keep_version_proofs_and_each_external_verb() {
    let root = std::path::PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let m = test_overview(
        tmp.path(),
        &["Kairo", "Arualis", "NextKDE"].map(|p| root.join(p).display().to_string()),
        "Kairo",
    );
    let mut s = State {
        span: [1290., 678.],
        ..State::default()
    };
    s.enter(&m, work(&m, "finale-v01.md"));
    let initial = s.tree.layout(&m);
    let shot = initial
        .iter()
        .find(|n| m.works[n.i].identity.work_title == "第 20 镜")
        .unwrap();
    let Branch::Local(group) = &shot.edge else {
        panic!()
    };
    let adoption = &m.studio.links[group[0]];
    assert_eq!(m.works[shot.i].carriers[shot.carrier].version, "V04");
    assert_eq!(m.relations[adoption.direct.unwrap()].evidence[0].line, 20);
    let proof = m.link_proof(group);
    act(&mut s, &m, Op::TreeExpand(shot.path.clone()));
    let story = branch(&s.tree, &m, &s.tree.root, work(&m, "finale.md"));
    act(&mut s, &m, Op::TreeExpand(story.clone()));
    let count = s.tree.layout(&m).len();
    act(&mut s, &m, Op::TreeExpand(story.clone()));
    assert!(s.tree.layout(&m).len() > count);
    act(&mut s, &m, Op::TreeExpand(story.clone()));
    let after = s.tree.layout(&m);
    assert!(
        after
            .iter()
            .any(|n| matches!(n.edge, Branch::Editions(0)) && n.i == shot.i)
    );
    assert_eq!(m.works[shot.i].identity.versions.len(), 4);
    assert_eq!(
        after
            .iter()
            .filter(|n| matches!(&n.edge,Branch::Local(g) if m.link_proof(g)==proof))
            .count(),
        1
    );
    let notes = work(&m, "README.md");
    assert!(
        after
            .iter()
            .any(|n| n.i == notes && n.path.starts_with(&story))
    );
    let path = branch(&s.tree, &m, &s.tree.root, notes);
    act(&mut s, &m, Op::TreeExpand(path.clone()));
    act(&mut s, &m, Op::TreeFold(story));
    assert!(
        s.tree
            .layout(&m)
            .iter()
            .any(|n| n.path == path && n.expanded)
    );
    s.enter(&m, work(&m, "lite-alignment/probability/export_lite.py"));
    let verbs = s
        .tree
        .layout(&m)
        .into_iter()
        .filter_map(|n| {
            if let Branch::Cross(k) = n.edge {
                Some(m.relations[k].short_label())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert!(verbs.contains(&"生成") && verbs.contains(&"写入"));
}

fn on_disk(tmp: &std::path::Path, docs: &[(&str, &str)]) -> Overview {
    let dir = tmp.join("Test");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, body) in docs {
        std::fs::write(dir.join(name), format!("# {name}\n\n{body}\n")).unwrap();
    }
    test_overview(tmp, &[dir.display().to_string()], "Test")
}

fn store_bookmark(m: &Overview, g: &Gallery) {
    let bytes = g.bookmark(m).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(".md"));
    m.position.as_ref().unwrap().save(&bytes).unwrap();
}

#[test]
fn changing_roots_and_reopening_settle_the_same_in_flight_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let m = on_disk(
        tmp.path(),
        &[
            ("seed.md", "[a](east.md)"),
            ("east.md", "[c](leaf.md)"),
            ("leaf.md", ""),
        ],
    );
    let seed = work(&m, "seed.md");
    let east = work(&m, "east.md");
    for reverse in [false, true] {
        let mut g = Gallery::default();
        let s = &mut g.studio;
        s.span = [1150., 678.];
        s.enter(&m, seed);
        let click = Op::TreeToggle(branch(&s.tree, &m, &s.tree.root, east), TreeControl::Cover);
        s.tree_action(&m, click.clone());
        s.tree
            .frame(&m, Instant::now() + std::time::Duration::from_millis(24));
        if reverse {
            s.tree_action(&m, click);
        }
        let shown = s.tree.camera.pan;
        store_bookmark(&m, &g);
        let reopened = Gallery::reopen(&m).unwrap();
        let expected = reopened.studio.tree.camera.pan;
        assert_ne!(expected, shown);
        assert_eq!(expected == [0., 0.], reverse);
        assert!(!reopened.tree_moving());
        let s = &mut g.studio;
        s.enter(&m, east);
        s.enter(&m, seed);
        s.tree
            .frame(&m, Instant::now() + std::time::Duration::from_secs(1));
        assert_eq!(s.tree.camera.pan, expected);
        assert_eq!(s.tree.open, reopened.studio.tree.open);
    }
}

#[test]
fn restart_restores_the_exact_occurrence_folded_descendants_and_both_cameras() {
    let tmp = tempfile::tempdir().unwrap();
    let m = on_disk(
        tmp.path(),
        &[
            ("seed.md", "[a](east.md) [b](west.md)"),
            ("east.md", "[shared](shared.md)"),
            ("west.md", "[shared](shared.md)"),
            ("shared.md", "[seed](seed.md) [end](leaf.md)"),
            ("leaf.md", ""),
        ],
    );
    let mut g = Gallery::default();
    let s = &mut g.studio;
    s.span = [1400., 695.];
    s.enter(&m, work(&m, "seed.md"));
    let east = branch(&s.tree, &m, &s.tree.root, work(&m, "east.md"));
    let west = branch(&s.tree, &m, &s.tree.root, work(&m, "west.md"));
    for p in [&east, &west] {
        act(s, &m, Op::TreeExpand(p.clone()));
        let sub = branch(&s.tree, &m, p, work(&m, "shared.md"));
        act(s, &m, Op::TreeExpand(sub));
    }
    let sub = branch(&s.tree, &m, &west, work(&m, "shared.md"));
    act(s, &m, Op::TreeFold(east.clone()));
    act(s, &m, Op::TreePick(sub.clone()));
    s.tree.camera = View {
        pan: [240., -54.],
        zoom: 0.73,
    };
    s.overview = View {
        pan: [-32., 55.],
        zoom: 1.45,
    };
    s.tree.fit(&m, s.span);
    let frame = s.tree.camera.clone();
    let expected = s.tree.open.clone();
    store_bookmark(&m, &g);
    drop(g);
    let fresh = test_overview(tmp.path(), &[], "Test");
    let mut loaded = Gallery::reopen(&fresh).unwrap();
    let s = &mut loaded.studio;
    assert!(s.explore && s.in_tree && !s.away);
    assert_eq!(s.tree.pick, sub);
    assert_eq!(s.tree.open, expected);
    assert_eq!(s.tree.camera.pan, frame.pan);
    assert_eq!(s.tree.camera.zoom, frame.zoom);
    s.tree.fit(&fresh, [1400., 695.]);
    assert_eq!(s.tree.camera.pan, [240., -54.]);
    assert_eq!(s.tree.camera.zoom, 0.73);
    assert_eq!(s.overview.pan, [-32., 55.]);
    assert_eq!(s.overview.zoom, 1.45);
    assert!(
        !s.tree
            .layout(&fresh)
            .iter()
            .any(|n| n.path.starts_with(&east) && n.path != east)
    );
    act(s, &fresh, Op::TreeExpand(east.clone()));
    let again = branch(&s.tree, &fresh, &east, work(&fresh, "shared.md"));
    assert!(s.tree.open.contains(&again));
}

#[test]
fn reordered_branch_stays_reachable_and_deleted_edge_falls_back_to_its_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let mut m = on_disk(
        tmp.path(),
        &[
            ("seed.md", "[branch](branch.md)"),
            (
                "branch.md",
                "[a](a.md) [b](b.md) [c](c.md) [d](d.md) [e](e.md)",
            ),
            ("a.md", ""),
            ("b.md", ""),
            ("c.md", ""),
            ("d.md", ""),
            ("e.md", ""),
        ],
    );
    let mut g = Gallery::default();
    let s = &mut g.studio;
    s.span = [1360., 675.];
    s.enter(&m, work(&m, "seed.md"));
    let i = work(&m, "branch.md");
    let p = branch(&s.tree, &m, &s.tree.root, i);
    act(s, &m, Op::TreeExpand(p.clone()));
    let child = s
        .tree
        .layout(&m)
        .into_iter()
        .find(|n| n.path.starts_with(&p) && n.path != p)
        .unwrap();
    act(s, &m, Op::TreePick(child.path.clone()));
    store_bookmark(&m, &g);
    // Simulate a changed ranking without changing the actual relation.
    m.studio.incident[i].reverse();
    let loaded = Gallery::reopen(&m).unwrap();
    assert_eq!(loaded.studio.tree.pick, child.path);
    assert_eq!(loaded.studio.selected(&m), Some(child.i));
    assert!(loaded.studio.tree.limits[&p] >= 5);
    let cut: Vec<_> = m.studio.incident[i]
        .iter()
        .copied()
        .filter(|&k| m.studio.links[k].other(i) != child.i)
        .collect();
    m.studio.incident[i] = cut;
    let loaded = Gallery::reopen(&m).unwrap();
    assert_eq!(loaded.studio.tree.pick, p);
    assert_eq!(loaded.studio.selected(&m), Some(i));
}

#[test]
fn missing_root_and_invalid_bookmark_leave_the_project_usable() {
    let tmp = tempfile::tempdir().unwrap();
    let m = on_disk(
        tmp.path(),
        &[("first.md", "[second](other.md)"), ("other.md", "")],
    );
    let mut g = Gallery::default();
    let first = work(&m, "first.md");
    let other = work(&m, "other.md");
    g.studio.feature.focus(&m, other);
    g.studio.enter(&m, first);
    store_bookmark(&m, &g);
    std::fs::remove_file(tmp.path().join("Test/first.md")).unwrap();
    let m = test_overview(tmp.path(), &[], "Test");
    let g = Gallery::reopen(&m).unwrap();
    assert!(!g.studio.in_tree && !g.studio.explore);
    assert_eq!(g.studio.feature.selected(&m), Some(work(&m, "other.md")));
    for bad in [b"{".as_slice(), br#"{"schema":57}"#] {
        m.position.as_ref().unwrap().save(bad).unwrap();
        assert!(Gallery::reopen(&m).is_none());
    }
}
