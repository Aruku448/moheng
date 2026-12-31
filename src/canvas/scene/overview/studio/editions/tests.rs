use super::*;
use crate::lineage::test_overview;
use std::fs;

fn project() -> (tempfile::TempDir, Overview) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Test");
    for n in ["一", "二", "三"] {
        let stage = root.join(format!("流光_第{n}版"));
        fs::create_dir_all(stage.join("预览")).unwrap();
        let body = if n == "三" {
            "本版以[一版](../流光_第一版/说明.md)为底，只把灯纸换成[二版](../流光_第二版/说明.md)的灯纸。"
        } else {
            ""
        };
        fs::write(
            stage.join("说明.md"),
            format!("# 流光\n\n{body}\n\n![预览](预览/日.png)"),
        )
        .unwrap();
        fs::write(stage.join("预览/日.png"), "pic").unwrap();
    }
    for i in 1..=3 {
        let dir = root.join(format!("流光_第三版/光照/{i}"));
        fs::create_dir_all(&dir).unwrap();
        for file in ["窗.png", "门.png"] {
            fs::write(dir.join(file), "pic").unwrap();
        }
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Test");
    (tmp, m)
}

fn press(g: &mut Gallery, m: &Overview, k: &str) {
    let Some(Action::Gallery(op)) = g.board_key(m, &Key::Character(k.into()), false) else {
        panic!("unhandled {k}")
    };
    g.board_action(op, m, &mut Viewer::default());
}

#[test]
fn collapsing_a_focused_edition_respects_the_previous_or_manually_changed_view() {
    let (_tmp, m) = project();
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.studio.span = [1500., 830.];
    g.studio.fit = 1.;
    press(&mut g, &m, "v");
    let original = [88., 124.];
    g.studio.editions.camera = View {
        pan: original,
        zoom: 0.75,
    };
    press(&mut g, &m, "1");
    press(&mut g, &m, "1");
    assert_eq!(g.studio.editions.camera.pan, original);
    assert_eq!(g.studio.editions.camera.zoom, 0.75);
    press(&mut g, &m, "2");
    g.scroll_plane(1.);
    let manual = g.studio.editions.camera.clone();
    press(&mut g, &m, "2");
    assert_eq!(g.studio.editions.camera.pan, manual.pan);
    assert_eq!(g.studio.editions.camera.zoom, manual.zoom);
}

#[test]
fn comparisons_return_to_the_right_camera_after_reopening_or_free_panning() {
    let (tmp, m) = project();
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.studio.span = [1500., 830.];
    g.studio.fit = 1.;
    press(&mut g, &m, "v");
    g.studio.editions.camera = View {
        pan: [77., -24.],
        zoom: 0.77,
    };
    press(&mut g, &m, "3");
    let shelf = g.studio.editions.camera.clone();
    press(&mut g, &m, "x");
    m.position
        .as_ref()
        .unwrap()
        .save(&g.bookmark(&m).unwrap())
        .unwrap();
    let fresh = test_overview(tmp.path(), &[], "Test");
    let mut g = Gallery::reopen(&fresh).unwrap();
    press(&mut g, &fresh, "x");
    assert!(g.studio.editions.camera == shelf);
    press(&mut g, &fresh, "3");
    assert_eq!(g.studio.editions.camera.pan, [77., -24.]);
    press(&mut g, &fresh, "x");
    assert!(g.scroll_plane(1.));
    let panned = g.studio.editions.camera.clone();
    press(&mut g, &fresh, "x");
    assert!(g.studio.editions.camera == panned);
}

#[test]
fn a_missing_or_replaced_middle_render_cannot_inherit_the_active_comparison() {
    let (_tmp, mut m) = project();
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    for k in ["v", "x", "]"] {
        press(&mut g, &m, k);
    }
    let k = m.evolutions[0].stages[2].comparisons[0].rows[1].media[1];
    m.media[k].file_id = "replacement".to_owned();
    let b = &m.evolutions[0];
    let c = &b.stages[2].comparisons[0];
    assert_eq!(g.studio.editions.row(&m, version(&m, b, 2), c), None);
}

#[test]
fn exploring_editions_never_moves_the_panorama_and_reopens_the_same_trial() {
    let (tmp, m) = project();
    let mut g = Gallery::panorama();
    g.mount_layout(&m);
    g.studio.span = [1500., 830.];
    g.studio.fit = 1.;
    g.studio.overview = View {
        zoom: 0.81,
        pan: [-213., 141.],
    };
    for k in ["v", "1", "2", "3", "x", "]"] {
        press(&mut g, &m, k);
    }
    assert!(g.scroll_plane(0.6));
    assert_eq!(g.studio.overview.pan, [-213., 141.]);
    let camera = g.studio.editions.camera.clone();
    let bytes = g.bookmark(&m).unwrap();
    for forbidden in ["说明.md", "流光", "光照", ".png"] {
        assert!(!String::from_utf8_lossy(&bytes).contains(forbidden));
    }
    m.position.as_ref().unwrap().save(&bytes).unwrap();
    let fresh = test_overview(tmp.path(), &[], "Test");
    let mut reopened = Gallery::reopen(&fresh).unwrap();
    let s = &reopened.studio.editions;
    assert!(s.showing);
    assert_eq!(s.camera.pan, camera.pan);
    assert_eq!(s.camera.zoom, camera.zoom);
    assert_eq!(s.expanded.len(), 3);
    let b = &fresh.evolutions[0];
    assert_eq!(
        s.row(&fresh, version(&fresh, b, 2), &b.stages[2].comparisons[0]),
        Some(1)
    );
    press(&mut reopened, &fresh, "1");
    assert_eq!(reopened.studio.editions.expanded.len(), 2);
    press(&mut reopened, &fresh, "v");
    assert!(!reopened.studio.editions.showing);
    assert_eq!(reopened.studio.overview.pan, [-213., 141.]);
    assert_eq!(reopened.studio.overview.zoom, 0.81);
}
