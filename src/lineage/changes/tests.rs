use super::*;
use crate::lineage::store::test_catalog;
use std::fs;

fn compare(c: &Catalog, name: &str) -> Changes {
    let map = Overview::from_catalog(c, name).unwrap();
    Changes::compare(c, &map)
}

fn labels(changes: &Changes) -> Vec<&'static str> {
    let mut labels: Vec<_> = changes.items.iter().map(|row| row.label).collect();
    labels.sort_unstable();
    labels
}

#[test]
fn badges_point_to_the_first_row_and_count_nonadjacent_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("book.md"), "# 作品").unwrap();
    fs::write(root.join("water.md"), "# 水").unwrap();
    fs::write(root.join("other.md"), "# 其他").unwrap();
    let c = test_catalog(tmp.path(), &[root.display().to_string()]);
    let first = compare(&c, "Book");
    assert_eq!(first.badge(0), None);
    first.acknowledge().unwrap();

    fs::write(root.join("book.md"), "# 作品\n依据[水](water.md)").unwrap();
    fs::remove_file(root.join("other.md")).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let map = Overview::from_catalog(&c, "Book").unwrap();
    let changes = Changes::compare(&c, &map);
    // The project-wide removal row sits between the edit and the new relation.
    assert_eq!(changes.items.len(), 3);
    let book = changes.items[0].work.unwrap();
    assert_eq!(changes.items[1].work, None);
    assert_eq!(changes.items[2].work, Some(book));
    assert_eq!(changes.badge(book), Some((0, 2)));
    let water = map
        .works
        .iter()
        .position(|w| w.identity.path == "Book/water.md")
        .unwrap();
    assert_eq!(changes.badge(water), None);
    assert_eq!(changes.badge(usize::MAX), None);
    changes.acknowledge().unwrap();
    assert_eq!(compare(&c, "Book").badge(book), None);
}

#[test]
fn compare_is_read_only_private_and_scoped_to_the_observed_project() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("PrivateA");
    let b = tmp.path().join("PrivateB");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(
        a.join("prose.md"),
        "# 海边的石子\n采用[潮声](../PrivateB/tide.wav)",
    )
    .unwrap();
    fs::write(b.join("tide.wav"), "placeholder").unwrap();
    let c = test_catalog(
        tmp.path(),
        &[a.display().to_string(), b.display().to_string()],
    );
    let x = compare(&c, "PrivateA");
    let pos = c.position("PrivateA").unwrap().changes();
    assert!(x.first && x.items.is_empty() && x.can_acknowledge());
    assert!(pos.read().is_none());
    x.acknowledge().unwrap();
    x.acknowledge().unwrap();
    let bytes = String::from_utf8(pos.read().unwrap()).unwrap();
    for secret in [
        "PrivateA",
        "PrivateB",
        "prose.md",
        "tide.wav",
        "潮声",
        "海边",
        tmp.path().to_str().unwrap(),
    ] {
        assert!(!bytes.contains(secret));
    }
    let again = compare(&c, "PrivateA");
    assert!(!again.first && again.items.is_empty());
    assert!(compare(&c, "PrivateB").first);
    assert_eq!(fs::read_dir(a).unwrap().count(), 1);
    pos.acknowledge(b"broken", Some(blake3::hash(bytes.as_bytes())))
        .unwrap();
    assert!(again.acknowledge().is_err());
    let reset = compare(&c, "PrivateA");
    assert!(reset.first && reset.items.is_empty());
    reset.acknowledge().unwrap();
    assert!(!compare(&c, "PrivateA").first);
}

#[test]
fn moves_edits_attempts_editions_and_absent_files_are_distinct() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir_all(root.join("archive")).unwrap();
    for (name, text) in [
        ("water-v1.md", "# 水"),
        ("draft.md", "# 起点"),
        ("old.png", "img"),
        ("gone.md", "# 待查"),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    let c = test_catalog(tmp.path(), &[root.display().to_string()]);
    compare(&c, "Book").acknowledge().unwrap();
    fs::write(root.join("water-v2.md"), "# 水").unwrap();
    fs::write(root.join("try.md"), "# 色彩实验").unwrap();
    fs::write(root.join("poster.png"), "img").unwrap();
    fs::write(root.join("draft.new"), "# 起点\n新内容").unwrap();
    fs::rename(root.join("draft.new"), root.join("draft.md")).unwrap();
    fs::remove_file(root.join("gone.md")).unwrap();
    fs::rename(root.join("old.png"), root.join("archive/new.png")).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let changes = compare(&c, "Book");
    let mut expected = vec![
        "新版本",
        "新增尝试",
        "新增作品",
        "改稿",
        "移出范围",
        "移动改名",
    ];
    expected.sort_unstable();
    assert_eq!(labels(&changes), expected);
    for row in &changes.items {
        if row.label == "移出范围" {
            assert!(row.action.is_none() && row.work.is_none());
        } else {
            let Some(Request::Canvas(focus)) = &row.action else {
                panic!("missing file action")
            };
            assert!(focus.expected_file.is_some());
            if row.label == "移动改名" {
                assert_eq!(row.detail, "archive/new.png");
            }
            if row.label == "新版本" {
                assert!(row.detail.contains("V2"));
            }
        }
    }
    assert_eq!(labels(&compare(&c, "Book")), expected);
    changes.acknowledge().unwrap();
    assert!(compare(&c, "Book").items.is_empty());
}

#[test]
fn cross_project_witnesses_survive_unrelated_edits_and_offer_only_fresh_proofs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Film");
    let source = tmp.path().join("Source");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&source).unwrap();
    let doc = root.join("cut.md");
    fs::write(&doc, "# 作品").unwrap();
    fs::write(source.join("water.md"), "# 水").unwrap();
    fs::write(source.join("air.md"), "# 气").unwrap();
    let c = test_catalog(
        tmp.path(),
        &[root.display().to_string(), source.display().to_string()],
    );
    compare(&c, "Source").acknowledge().unwrap();
    let lines = "依据[水](../Source/water.md#甲)\n采用[气](../Source/air.md)";
    fs::write(&doc, format!("# 作品\n{lines}")).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let first = compare(&c, "Source");
    assert_eq!(labels(&first), ["新增关系", "新增关系"]);
    for (i, row) in first.items.iter().enumerate() {
        assert_eq!(first.badge(row.work.unwrap()), Some((i, 1)));
    }
    assert!(
        first
            .items
            .iter()
            .all(|row| row.detail.contains("Film") && row.work.is_some())
    );
    first.acknowledge().unwrap();

    // Rewrite via rename as editors commonly do. Both the file identity and
    // the proof keys change, the two actual statements do not.
    fs::write(root.join("temp"), format!("# 作品\n新写的序言\n{lines}")).unwrap();
    fs::rename(root.join("temp"), &doc).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    assert!(compare(&c, "Source").items.is_empty());
    fs::write(&doc, lines.replace("#甲", "#乙")).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let changed = compare(&c, "Source");
    assert_eq!(labels(&changed), ["证据变化"]);
    let Some(Request::Proof(key)) = &changed.items[0].action else {
        panic!("expected fresh proof")
    };
    assert_eq!(
        *key,
        graph::proof_id(
            "Film/cut.md",
            c.items["Film/cut.md"].hash.as_ref().unwrap(),
            1
        )
    );
    changed.acknowledge().unwrap();

    fs::write(
        &doc,
        "[普通链接](../Source/water.md)\n采用[气](../Source/air.md)",
    )
    .unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let lost = compare(&c, "Source");
    assert_eq!(labels(&lost), ["不再可核对"]);
    assert!(lost.items[0].action.is_none());
    assert!(lost.items[0].detail.contains("水"));
}

#[test]
fn a_new_declared_edition_differs_from_an_edit_to_that_edition() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Story");
    fs::create_dir(&root).unwrap();
    let draft = root.join("paper.md");
    fs::write(&draft, "# 剧本初稿").unwrap();
    let c = test_catalog(tmp.path(), &[root.display().to_string()]);
    compare(&c, "Story").acknowledge().unwrap();
    fs::write(&draft, "# 剧本第二稿").unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let revised = compare(&c, "Story");
    assert_eq!(labels(&revised), ["新版本"]);
    revised.acknowledge().unwrap();
    fs::write(&draft, "# 剧本第二稿\n开场").unwrap();
    assert_eq!(
        labels(&compare(&test_catalog(tmp.path(), &[]), "Story")),
        ["改稿"]
    );
}

#[test]
fn moved_targets_keep_the_relation_and_path_reuse_disables_the_proof() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Scenes");
    fs::create_dir(&root).unwrap();
    let clip = root.join("clip.mp4");
    fs::write(&clip, "clip").unwrap();
    fs::write(root.join("log.md"), "采用[片段](clip.mp4)").unwrap();
    let c = test_catalog(tmp.path(), &[root.display().to_string()]);
    compare(&c, "Scenes").acknowledge().unwrap();
    fs::rename(&clip, root.join("moved.mp4")).unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let changes = compare(&c, "Scenes");
    assert_eq!(labels(&changes), ["移动改名"]);
    changes.acknowledge().unwrap();
    fs::write(&clip, "different").unwrap();
    let c = test_catalog(tmp.path(), &[]);
    let changes = compare(&c, "Scenes");
    assert!(
        changes
            .items
            .iter()
            .any(|r| r.label == "不再可核对" && r.action.is_none())
    );
    assert!(
        !changes
            .items
            .iter()
            .any(|r| matches!(r.action, Some(Request::Proof(_) | Request::Proofs(_))))
    );
}
