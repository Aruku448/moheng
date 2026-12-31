use super::*;
use crate::lineage::test_overview;
use std::{collections::BTreeSet, fs};

fn project(files: &[(&str, &str)]) -> Overview {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Drafts");
    fs::create_dir(&root).unwrap();
    for (file, body) in files {
        fs::write(root.join(file), body).unwrap();
    }
    test_overview(tmp.path(), &[root.display().to_string()], "Drafts")
}

fn check(m: &Overview) {
    let lanes = &m.panorama.lanes;
    assert_eq!(lanes, &Panorama::build(m).lanes);
    assert!(m.panorama.rows(false).eq(lanes));
    assert!(
        m.panorama.rows(true).eq(lanes
            .iter()
            .filter(|l| l.works.iter().any(|&i| m.studio.cards[i].attempt)))
    );
    let expected: BTreeSet<_> = m.studio.rows.iter().flatten().copied().collect();
    let mut seen = BTreeSet::new();
    for (row, lane) in lanes.iter().enumerate() {
        assert!(!lane.title.is_empty());
        assert!(!lane.works.is_empty());
        for &i in &lane.works {
            assert!(seen.insert(i), "duplicate work {i}");
            assert_eq!(m.panorama.row(i), Some(row));
        }
    }
    assert_eq!(seen, expected);
    assert_eq!(m.panorama.count, seen.len());
    assert_eq!(
        m.panorama.attempts,
        seen.iter().filter(|&&i| m.studio.cards[i].attempt).count()
    );
    assert_eq!(m.panorama.row(m.works.len()), None);
}

#[test]
fn a_documented_chain_keeps_its_direction() {
    let m = project(&[
        ("output.md", "# 成稿\n\n采用了[校样](draft.md)。"),
        ("source.md", "# 底本"),
        ("draft.md", "# 草案\n\n采用了[底本](source.md)。"),
    ]);
    check(&m);
    let route = &m.panorama.lanes[0].works;
    assert_eq!(route.len(), 3);
    for pair in route.windows(2) {
        assert!(
            m.studio
                .links
                .iter()
                .any(|l| { l.direct.is_some() && l.from == pair[0] && l.to == pair[1] })
        );
    }
}

#[test]
fn a_long_chain_grows_back_to_its_source_and_forward_to_its_output() {
    // Give the middle of the chain the strongest visual prominence.
    let m = project(&[
        ("seed.md", "# 起点"),
        ("outline.md", "# 初稿\n\n采用了[起点](seed.md)。"),
        ("story.md", "# 演出本\n\n依据[初稿](outline.md)。"),
        ("plan.md", "# 分镜设计\n\n采用了[演出本](story.md)。"),
        ("take.md", "# 试映记录\n\n采用了[分镜设计](plan.md)。"),
        ("revise.md", "# 重剪\n\n依据[试映](take.md)。"),
        ("output.md", "# 成片\n\n采用了[重剪](revise.md)。"),
    ]);
    check(&m);
    assert_eq!(m.panorama.lanes.len(), 1);
    let route = &m.panorama.lanes[0].works;
    assert_eq!(route.len(), 7);
    for pair in route.windows(2) {
        assert!(
            m.studio
                .links
                .iter()
                .any(|l| { l.direct.is_some() && l.from == pair[0] && l.to == pair[1] })
        );
    }
}

#[test]
fn directed_cycle_and_fork_do_not_duplicate_the_origin() {
    let m = project(&[
        ("a.md", "# 起点\n\n采用了[回环](d.md)。"),
        ("b.md", "# 故事\n\n采用了[起点](a.md)。"),
        ("c.md", "# 文稿\n\n采用了[故事](b.md)。"),
        ("d.md", "# 回环\n\n采用了[文稿](c.md)。"),
        ("branch.md", "# 另一尝试\n\n采用了[故事](b.md)。"),
    ]);
    check(&m);
    assert_eq!(m.panorama.count, 5);
    assert!(m.panorama.lanes[0].works.len() >= 4);
}

#[test]
fn unlinked_collections_use_both_axes_without_adding_edges() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Drafts");
    fs::create_dir(&root).unwrap();
    for i in 0..30 {
        fs::write(root.join(format!("leaf-{i}.md")), format!("# 随笔 {i}")).unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Drafts");
    check(&m);
    assert!(m.studio.links.is_empty());
    assert_eq!(m.panorama.count, 30);
    assert!(m.panorama.lanes.len() >= 5);
    assert!(m.panorama.lanes.iter().any(|l| l.works.len() > 3));
}

#[test]
fn cycles_and_repeated_references_cannot_duplicate_a_work() {
    let m = project(&[
        ("one.md", "# 设计\n\n[草图](two.md) [草图](two.md)"),
        ("two.md", "# 草图\n\n[设计](one.md) [实验](three.md)"),
        ("three.md", "# 实验\n\n[设计](one.md)"),
        ("notes.md", "# 笔记\n\n![缺图](missing.jpg)"),
    ]);
    check(&m);
    assert_eq!(m.panorama.lanes[0].works.len(), 3);
    assert!(m.works.iter().any(|w| w.identity.status == "未收录"));
}

#[test]
fn empty_and_unlinked_materials_need_no_synthetic_links() {
    let empty = project(&[]);
    check(&empty);
    assert!(empty.panorama.lanes.is_empty());
    let m = project(&[
        ("one.md", "# 随笔"),
        ("two.md", "# 夜色"),
        ("three.md", "# 早晨"),
        ("four.md", "# 风声"),
        ("map.png", ""),
    ]);
    check(&m);
    assert!(m.studio.links.is_empty());
    assert_eq!(m.panorama.lanes.len(), 3);
}

#[test]
fn trial_filter_keeps_the_lane_but_counts_only_visible_attempts() {
    let mut m = project(&[
        ("sketch.md", "# 草图\n\n[底本](book.md)"),
        ("book.md", "# 底本"),
        ("other.md", "# 随笔\n\n![缺图](missing.jpg)"),
    ]);
    let hidden = m
        .works
        .iter()
        .position(|w| w.identity.status == "未收录")
        .unwrap();
    m.studio.cards[hidden].attempt = true;
    m.panorama = Panorama::build(&m);
    check(&m);
    assert_eq!(m.panorama.row(hidden), None);
    assert_eq!((m.panorama.count, m.panorama.attempts), (3, 1));
    assert_eq!(m.panorama.rows(true).count(), 1);
    assert_eq!(m.panorama.rows(true).next().unwrap().works.len(), 2);
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT"]
fn kairo_opens_with_three_different_connected_creative_paths() {
    let root = std::path::PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let m = test_overview(
        tmp.path(),
        &["Kairo", "Arualis", "NextKDE"].map(|p| root.join(p).display().to_string()),
        "Kairo",
    );
    check(&m);
    assert_eq!((m.panorama.count, m.panorama.attempts), (89, 23));
    let first = &m.panorama.lanes[..3];
    let mut titles = BTreeSet::new();
    for lane in first {
        assert!(titles.insert(&lane.title));
        assert_eq!(lane.works.len(), 3);
        assert!(lane.works.iter().any(|&i| m.studio.cards[i].attempt));
        for pair in lane.works.windows(2) {
            assert!(
                m.studio.incident[pair[0]]
                    .iter()
                    .any(|&k| m.studio.links[k].other(pair[0]) == pair[1])
            );
        }
    }
    let has = |file: &str| {
        first
            .iter()
            .flat_map(|l| &l.works)
            .any(|&i| m.works[i].identity.path == file)
    };
    assert!(has("Kairo/finale-v01.md"));
    assert!(has("Kairo/verses-iv.md"));
    assert!(has("Kairo/journey-v.md"));
    assert!(first.iter().any(|lane| lane.works.windows(2).any(|p| {
        m.studio.links.iter().any(|l| {
            l.from == p[0]
                && l.to == p[1]
                && l.label == "采用"
                && m.works[l.from].carriers[l.from_file].version == "V04"
        })
    })));
}
