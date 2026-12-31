use super::*;
use crate::lineage::test_overview;
use std::{fs, path::Path};
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> (TempDir, Overview) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Book");
    fs::create_dir(&root).unwrap();
    for (name, body) in files {
        fs::write(root.join(name), body).unwrap();
    }
    let m = test_overview(tmp.path(), &[root.display().to_string()], "Book");
    (tmp, m)
}

type Position = (usize, [i32; 2], bool);

fn find(m: &Overview, l: &Layout, name: &str) -> (usize, usize) {
    let path = format!("{}/{name}", m.project);
    for (r, row) in l.rows.iter().enumerate() {
        for (c, item) in row.items.iter().enumerate() {
            if m.works[item.work]
                .carriers
                .iter()
                .any(|file| file.path == path)
            {
                return (r, c);
            }
        }
    }
    panic!("missing {path}");
}

fn locate(m: &Overview, l: &Layout, name: &str) -> Position {
    let (r, c) = find(m, l, name);
    let item = &l.rows[r].items[c];
    (r, item.at, item.pinned)
}

fn positions(m: &Overview, l: &Layout) -> BTreeMap<String, Position> {
    let mut positions = BTreeMap::new();
    for (r, row) in l.rows.iter().enumerate() {
        for item in &row.items {
            assert!(m.panorama.row(item.work).is_some());
            let id = m.works[item.work].identity.work_id.clone();
            assert!(positions.insert(id, (r, item.at, item.pinned)).is_none());
        }
    }
    assert_eq!(positions.len(), m.panorama.count);
    positions
}

#[test]
fn custom_rows_pins_and_holes_survive_insertions_and_reopen() {
    let (tmp, m) = project(&[
        ("pebble.md", "# 小石子\n\n私人内容"),
        ("other.md", "# 蓝色"),
    ]);
    let slot = m.position.as_ref().unwrap().layout();
    let mut l = Layout::load(&m).unwrap();
    assert!(l.dirty() && slot.read().is_none());
    let (r, c) = find(&m, &l, "pebble.md");
    let mut row = Row::empty("开场与光".into(), [-982, 422]);
    let mut moved = l.rows[r].items.remove(c);
    moved.pinned = true;
    moved.at = [925, 824];
    row.items.push(moved);
    l.rows.insert(0, row);
    l.rows.insert(1, Row::empty("未定".into(), [-982, 1098]));
    l.save(&m).unwrap();
    assert!(!l.dirty());
    let bytes = String::from_utf8(slot.read().unwrap()).unwrap();
    for raw in [
        "Book",
        "pebble.md",
        "私人内容",
        "小石子",
        tmp.path().to_str().unwrap(),
    ] {
        assert!(!bytes.contains(raw));
    }
    assert_eq!(Layout::load(&m).unwrap(), l);
    let before = positions(&m, &l);
    fs::write(
        tmp.path().join("Book/a.md"),
        "# 调色实验\n\n采用[原稿](pebble.md)",
    )
    .unwrap();
    let fresh = test_overview(tmp.path(), &[], "Book");
    let mut next = Layout::load(&fresh).unwrap();
    assert!(next.dirty());
    let after = positions(&fresh, &next);
    for (id, place) in before {
        assert_eq!(after[&id], place);
    }
    assert_eq!(next.rows[1], l.rows[1]);
    assert_eq!(locate(&fresh, &next, "a.md"), (0, [1239, 824], false));
    next.save(&fresh).unwrap();
    assert_eq!(next, Layout::load(&fresh).unwrap());
}

#[test]
fn unique_move_beats_reuse_and_an_atomic_edit_requires_a_matching_heading() {
    let (tmp, m) = project(&[
        ("one.md", "# 小石子"),
        ("two.md", "# 潮汐"),
        ("three.md", "# 黄昏"),
    ]);
    let mut l = Layout::load(&m).unwrap();
    for row in &mut l.rows {
        for item in &mut row.items {
            item.pinned = true;
        }
    }
    l.save(&m).unwrap();
    let root = tmp.path().join("Book");
    let has_birth = fs::metadata(root.join("one.md")).unwrap().created().is_ok();
    fs::rename(root.join("one.md"), root.join("new.md")).unwrap();
    fs::write(root.join("one.md"), "# 小石子\n另一份").unwrap();
    fs::write(root.join("next.tmp"), "# 潮汐\n再写一段").unwrap();
    fs::rename(root.join("next.tmp"), root.join("two.md")).unwrap();
    fs::write(root.join("next.tmp"), "# 不同的内容").unwrap();
    fs::rename(root.join("next.tmp"), root.join("three.md")).unwrap();
    let now = test_overview(tmp.path(), &[], "Book");
    let mut next = Layout::load(&now).unwrap();
    if has_birth {
        assert_eq!(locate(&now, &next, "new.md"), locate(&m, &l, "one.md"));
        assert!(!locate(&now, &next, "one.md").2);
        assert!(!locate(&now, &next, "three.md").2);
    }
    assert_eq!(locate(&now, &next, "two.md"), locate(&m, &l, "two.md"));
    next.save(&now).unwrap();
    assert_eq!(next, Layout::load(&now).unwrap());
}

#[test]
fn an_edition_key_reused_after_a_move_cannot_steal_the_pin() {
    let (tmp, m) = project(&[("scene.md", "# 海岸 V01")]);
    let root = tmp.path().join("Book");
    let mut l = Layout::initial(&m);
    l.rows[0].items[0].pinned = true;
    let mut branch = Row::empty("色彩试验".into(), [1200, -800]);
    branch.parent = Some(0);
    branch.fork = Some(0);
    l.rows.push(branch);
    l.save(&m).unwrap();
    let original = &m.works[0].identity;

    // The edition was declared only in the heading. Removing it changes
    // the work identity, while the renamed carrier retains its file ID.
    fs::rename(root.join("scene.md"), root.join("ocean.md")).unwrap();
    fs::write(root.join("ocean.md"), "# 海岸").unwrap();
    fs::write(root.join("scene.md"), "# 冬雪 V01").unwrap();
    let now = test_overview(tmp.path(), &[], "Book");
    let find = |path| {
        &now.works
            .iter()
            .find(|w| w.identity.path == path)
            .unwrap()
            .identity
    };
    let moved = find("Book/ocean.md");
    let replacement = find("Book/scene.md");
    assert_eq!(replacement.work_id, original.work_id);
    assert_ne!(moved.work_id, original.work_id);
    if fs::metadata(root.join("ocean.md"))
        .unwrap()
        .created()
        .is_ok()
    {
        assert_eq!(moved.file_id, original.file_id);
        assert_ne!(replacement.file_id, original.file_id);
        let mut next = Layout::load(&now).unwrap();
        assert!(next.dirty());
        assert_eq!(locate(&now, &next, "ocean.md"), (0, [-92, -251], true));
        assert_eq!(locate(&now, &next, "scene.md"), (2, [-92, -25], false));
        assert_eq!(next.rows[1].fork, Some(next.rows[0].items[0].work));
        next.save(&now).unwrap();
        assert_eq!(next, Layout::load(&now).unwrap());
    }
}

#[test]
fn an_edition_key_alone_cannot_recover_a_missing_carrier() {
    let (tmp, m) = project(&[("scene-v01.md", "# 海岸 V01")]);
    let root = tmp.path().join("Book");
    let mut l = Layout::initial(&m);
    l.rows[0].items[0].pinned = true;
    l.save(&m).unwrap();
    fs::write(root.join("scene-v01.markdown"), "# 冬雪 V01").unwrap();
    fs::remove_file(root.join("scene-v01.md")).unwrap();
    let now = test_overview(tmp.path(), &[], "Book");
    assert_eq!(now.works[0].identity.work_id, m.works[0].identity.work_id);
    assert_ne!(now.works[0].identity.file_id, m.works[0].identity.file_id);
    let next = Layout::load(&now).unwrap();
    assert!(next.dirty());
    assert!(next.rows[0].items.is_empty());
    assert_eq!(
        locate(&now, &next, "scene-v01.markdown"),
        (1, [-92, -25], false)
    );
}

#[test]
fn an_inferred_edition_title_is_not_a_heading_for_an_atomic_save() {
    let (tmp, m) = project(&[
        ("shadow-v01.md", "旧稿"),
        ("明暗-v01.md", "# 明暗 V01\n旧稿"),
    ]);
    let root = tmp.path().join("Book");
    let mut l = Layout::initial(&m);
    for row in &mut l.rows {
        for item in &mut row.items {
            item.pinned = true;
        }
    }
    l.save(&m).unwrap();
    for (name, text) in [
        ("shadow-v01.md", "无关内容"),
        ("明暗-v01.md", "# 明暗 V01\n续写"),
    ] {
        fs::write(root.join("next.tmp"), text).unwrap();
        fs::rename(root.join("next.tmp"), root.join(name)).unwrap();
    }
    let now = test_overview(tmp.path(), &[], "Book");
    let next = Layout::load(&now).unwrap();
    assert_eq!(
        locate(&now, &next, "明暗-v01.md"),
        locate(&m, &l, "明暗-v01.md")
    );
    if fs::metadata(root.join("shadow-v01.md"))
        .unwrap()
        .created()
        .is_ok()
    {
        let (r, at, _) = locate(&m, &l, "shadow-v01.md");
        assert!(next.rows[r].items.iter().all(|item| item.at != at));
        assert!(!locate(&now, &next, "shadow-v01.md").2);
    }
}

#[test]
fn combining_edition_directories_keeps_a_unique_pin_or_the_latest_guides_slot() {
    for pins in [0, 1, 2] {
        let (tmp, _) = project(&[("other.md", "# 保留位置")]);
        let root = tmp.path().join("Book");
        let a = "青山_第一版/说明.md";
        let b = "青山_第二版/说明.md";
        for path in [a, b] {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), format!("# 独立的{path}")).unwrap();
        }
        let old = test_overview(tmp.path(), &[], "Book");
        let mut board = Layout::load(&old).unwrap();
        for (i, name) in [a, b].into_iter().enumerate() {
            let (row, col) = find(&old, &board, name);
            let item = &mut board.rows[row].items[col];
            item.at = [1350 + i as i32 * 470, 650];
            item.pinned = i < pins;
        }
        let keep = locate(&old, &board, "other.md");
        let selected = locate(&old, &board, if pins == 1 { a } else { b });
        board.save(&old).unwrap();
        for path in [a, b] {
            fs::write(root.join(path), "# 青山").unwrap();
        }
        let fresh = test_overview(tmp.path(), &[], "Book");
        let combined = Layout::load(&fresh).unwrap();
        assert_eq!(fresh.evolutions.len(), 1);
        assert_eq!(locate(&fresh, &combined, "other.md"), keep);
        assert_eq!(locate(&fresh, &combined, a), locate(&fresh, &combined, b));
        let position = locate(&fresh, &combined, b);
        if pins == 2 {
            assert!(!position.2)
        } else {
            assert_eq!(position, selected);
        }
    }
}

#[test]
fn a_newly_declared_edition_can_inherit_a_slot_but_a_split_cannot_copy_a_pin() {
    let (tmp, m) = project(&[("scene.md", "# 海岸")]);
    let root = tmp.path().join("Book");
    let mut l = Layout::initial(&m);
    l.rows[0].items[0].pinned = true;
    l.save(&m).unwrap();
    fs::write(root.join("scene.md"), "# 海岸 V01").unwrap();
    fs::write(root.join("scene-v02.md"), "# 海岸 V02").unwrap();
    let now = test_overview(tmp.path(), &[], "Book");
    let mut grouped = Layout::load(&now).unwrap();
    assert_eq!(now.panorama.count, 1);
    assert_ne!(now.works[0].identity.work_id, m.works[0].identity.work_id);
    assert_eq!(
        locate(&now, &grouped, "scene-v02.md"),
        (0, [-92, -251], true)
    );
    grouped.save(&now).unwrap();

    // A split is ambiguous even when one carrier keeps the edition key.
    for (first, second, keeps_key) in [
        ("# 海岸", "# 海岸 V02", true),
        ("# 海岸 V01", "# 另一片海 V02", false),
    ] {
        fs::write(root.join("scene.md"), first).unwrap();
        fs::write(root.join("scene-v02.md"), second).unwrap();
        let fresh = test_overview(tmp.path(), &[], "Book");
        assert_eq!(
            fresh
                .works
                .iter()
                .any(|w| w.identity.work_id == now.works[0].identity.work_id),
            keeps_key
        );
        let split = Layout::load(&fresh).unwrap();
        assert_eq!(positions(&fresh, &split).len(), 2);
        assert!(split.rows[0].items.is_empty());
        assert!(
            split
                .rows
                .iter()
                .flat_map(|r| &r.items)
                .all(|item| !item.pinned)
        );
    }
}

#[test]
fn malformed_input_and_invalid_edits_cannot_replace_another_layout() {
    let (_tmp, m) = project(&[("one.md", "# 序曲")]);
    let mut l = Layout::load(&m).unwrap();
    l.save(&m).unwrap();
    let slot = m.position.as_ref().unwrap().layout();
    let good = slot.read().unwrap();
    let mut bad = l.clone();
    bad.rows[0].items.push(Placement {
        work: 0,
        at: [125, 275],
        pinned: true,
    });
    assert!(bad.save(&m).is_err());
    bad.rows[0].items[1].work = usize::MAX;
    assert!(bad.save(&m).is_err());
    bad.rows[0].items.pop();
    bad.rows[0].at = bad.rows[0].items[0].at;
    assert!(bad.save(&m).is_err());
    bad.rows[0].at = [i32::MIN, i32::MAX];
    assert!(bad.save(&m).is_err());
    bad.rows[0].at = l.rows[0].at;
    bad.rows[0].title = "故".repeat(25);
    assert!(bad.save(&m).is_err());
    bad.rows.clear();
    assert!(bad.save(&m).is_err());
    assert_eq!(slot.read().unwrap(), good);

    let mut corrupt: serde_json::Value = serde_json::from_slice(&good).unwrap();
    let mut duplicate = corrupt["rows"][0]["items"][0].clone();
    duplicate["at"] = serde_json::json!([450, 600]);
    corrupt["rows"][0]["items"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    let bytes = serde_json::to_vec(&corrupt).unwrap();
    slot.save_layout(&bytes, Some(blake3::hash(&good))).unwrap();
    assert!(Layout::load(&m).is_err());
    assert!(Layout::initial(&m).save(&m).is_err());
    assert_eq!(slot.read().unwrap(), bytes);
}

#[test]
fn an_empty_direction_survives_the_loss_of_its_last_work() {
    let (tmp, m) = project(&[("one.md", "# 序曲")]);
    let mut l = Layout::load(&m).unwrap();
    l.rows[0].title = "试验田".into();
    l.rows[0].items[0].pinned = true;
    l.save(&m).unwrap();
    fs::remove_file(tmp.path().join("Book/one.md")).unwrap();
    let empty = test_overview(tmp.path(), &[], "Book");
    let mut next = Layout::load(&empty).unwrap();
    assert_eq!(next.rows, [Row::empty("试验田".into(), [-257, -249])]);
    assert!(next.dirty());
    next.save(&empty).unwrap();
    assert_eq!(next, Layout::load(&empty).unwrap());
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT"]
fn frozen_kairo_new_experiments_do_not_displace_any_previous_work() {
    fn copy_project(from: &Path, to: &Path) {
        fs::create_dir(to).unwrap();
        for item in fs::read_dir(from).unwrap() {
            let item = item.unwrap();
            let dest = to.join(item.file_name());
            let ty = item.file_type().unwrap();
            if ty.is_dir() {
                copy_project(&item.path(), &dest);
            } else if ty.is_file() {
                fs::copy(item.path(), dest).unwrap();
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = std::path::PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
    let copy = tmp.path().join("Kairo");
    copy_project(&root.join("Kairo"), &copy);
    let m = test_overview(
        tmp.path(),
        &[copy.clone(), root.join("Arualis"), root.join("NextKDE")]
            .map(|p| p.display().to_string()),
        "Kairo",
    );
    let mut l = Layout::load(&m).unwrap();
    l.rows[0].at = [-1201, -502];
    let (r, c) = find(&m, &l, "finale-v01.md");
    l.rows[r].items[c].pinned = true;
    l.rows[r].items[c].at = [1267, 12991];
    let mut child = Row::empty("镜头试验".into(), [1599, 13270]);
    child.parent = Some(r);
    child.fork = Some(l.rows[r].items[c].work);
    l.rows.push(child);
    l.rows[r].title = "片末试排".into();
    l.save(&m).unwrap();
    let old = positions(&m, &l);
    assert_eq!(old.len(), 89);
    fs::write(
        copy.join("潮汐试验.md"),
        "# 光影实验\n\n依据[试映](finale-v01.md)调整明暗。",
    )
    .unwrap();
    fs::write(
        copy.join("试排.md"),
        "# 终场试映\n\n采用[试验](潮汐试验.md)重新制作。",
    )
    .unwrap();
    let now = test_overview(tmp.path(), &[], "Kairo");
    let mut next = Layout::load(&now).unwrap();
    let fresh = positions(&now, &next);
    for (id, old) in old {
        assert_eq!(fresh[&id], old);
    }
    assert_eq!(next.rows[r].title, "片末试排");
    let anchor = find(&now, &next, "finale-v01.md");
    let child = &next.rows[l.rows.len() - 1];
    assert_eq!(child.at, [1599, 13270]);
    assert_eq!(child.parent, Some(r));
    assert_eq!(child.fork, Some(next.rows[anchor.0].items[anchor.1].work));
    let (branch, first, pinned) = locate(&now, &next, "潮汐试验.md");
    assert!(branch >= l.rows.len() && !pinned);
    assert_eq!(next.rows[branch].parent, Some(r));
    assert_eq!(next.rows[branch].fork, child.fork);
    assert_eq!(first, [1267 + 409, 12991 - STEP]);
    assert_eq!(
        locate(&now, &next, "试排.md"),
        (branch, [first[0] + 314, first[1]], false)
    );
    assert_eq!(fresh.len(), 91);
    next.save(&now).unwrap();
    assert_eq!(Layout::load(&now).unwrap(), next);
}

#[test]
fn legacy_slots_migrate_without_packing_holes_or_writing_on_read() {
    let (_tmp, m) = project(&[("one.md", "# 序曲"), ("two.md", "# 变奏")]);
    let slot = m.position.as_ref().unwrap().layout();
    let raw = serde_json::to_vec(&serde_json::json!({
        "project":slot.key,
        "schema":1,
        "rows":[
            {"title":"保留空行", "cells":[null,null,null]},
            {"title":"变奏", "cells":[Card::of(&m.works[1], false), null, Card::of(&m.works[0], true)]}
        ]
    })).unwrap();
    slot.save_layout(&raw, None).unwrap();
    let mut l = Layout::load(&m).unwrap();
    assert_eq!(l.rows[0], Row::empty("保留空行".into(), [-257, -249]));
    assert_eq!(l.rows[1].at, [-257, -23]);
    assert_eq!(
        l.rows[1].items,
        [
            Placement {
                work: 1,
                at: [-92, -25],
                pinned: false
            },
            Placement {
                work: 0,
                at: [536, -25],
                pinned: true
            }
        ]
    );
    assert!(!l.dirty());
    assert_eq!(slot.read().unwrap(), raw);
    let mut stale = l.clone();
    l.rows[1].items[0].at = [-1377, 730];
    l.save(&m).unwrap();
    assert_eq!(
        serde_json::from_slice::<Saved>(&slot.read().unwrap())
            .unwrap()
            .schema,
        2
    );
    assert!(stale.save(&m).is_err());
    assert_eq!(Layout::load(&m).unwrap(), l);
}

#[test]
fn long_direction_accepts_offsets_nested_forks_and_multiple_children() {
    let (tmp, mut m) = project(&[
        ("first.md", "# 海岸"),
        ("next.md", "# 潮汐"),
        ("third.md", "# 晨光"),
        ("fourth.md", "# 雨声"),
        ("fifth.md", "# 秋天"),
        ("sixth.md", "# 落叶"),
        ("seventh.md", "# 秋分"),
    ]);
    // Simulate a single long recommendation regardless of the heuristic.
    m.panorama.lanes.truncate(1);
    m.panorama.lanes[0].works = (0..7).collect();
    let mut l = Layout::initial(&m);
    assert_eq!(l.rows[0].items.len(), 7);
    assert_eq!(l.rows[0].items[6].at, [1792, -251]);
    let mut a = Row::empty("朝".into(), [1617, -725]);
    let mut b = Row::empty("暮".into(), [1242, 397]);
    let mut c = Row::empty("夜".into(), [2353, 745]);
    let anchor = l.rows[0].items[3].work;
    a.parent = Some(0);
    a.fork = Some(anchor);
    b.parent = Some(0);
    b.fork = Some(anchor);
    c.parent = Some(2);
    a.items.push(l.rows[0].items.pop().unwrap());
    b.items.push(l.rows[0].items.pop().unwrap());
    c.fork = Some(b.items[0].work);
    a.items[0].at = [2245, -985];
    a.items[0].pinned = true;
    b.items[0].at = [2100, 547];
    l.rows[0].items[4].at = [-2550, 1450];
    l.rows.extend([a, b, c]);
    l.save(&m).unwrap();
    assert_eq!(Layout::load(&m).unwrap(), l);

    let fresh = test_overview(tmp.path(), &[], "Book");
    assert_eq!(Layout::load(&fresh).unwrap().rows, l.rows);
    let moved = l.rows[0].items.remove(3);
    l.rows[1].items.push(moved);
    l.save(&m).unwrap();
    assert_eq!(l.rows[1].fork, None);
    assert_eq!(l.rows[2].fork, None);
    assert_eq!(l.rows[3].parent, Some(2));
    assert!(l.rows[3].fork.is_some());
    assert_eq!(Layout::load(&m).unwrap(), l);
}

#[test]
fn a_lost_fork_falls_back_to_its_direction_instead_of_an_unrelated_work() {
    let (tmp, m) = project(&[("one.md", "# 初稿"), ("two.md", "# 同日草图")]);
    let mut l = Layout::initial(&m);
    let (r, c) = find(&m, &l, "one.md");
    let mut branch = Row::empty("其他探索".into(), [1027, 1791]);
    branch.parent = Some(r);
    branch.fork = Some(l.rows[r].items[c].work);
    l.rows.push(branch);
    l.save(&m).unwrap();
    fs::remove_file(tmp.path().join("Book/one.md")).unwrap();
    let fresh = test_overview(tmp.path(), &[], "Book");
    let mut next = Layout::load(&fresh).unwrap();
    assert!(next.dirty());
    let child = next.rows.last().unwrap();
    assert_eq!(child.parent, Some(r));
    assert_eq!(child.fork, None);
    assert_eq!(child.at, [1027, 1791]);
    next.save(&fresh).unwrap();
    assert_eq!(Layout::load(&fresh).unwrap(), next);
}

#[test]
fn corrupt_branch_links_never_replace_the_saved_layout() {
    let (_tmp, m) = project(&[("one.md", "# 序曲")]);
    let slot = m.position.as_ref().unwrap().layout();
    let mut l = Layout::initial(&m);
    for i in 0..5 {
        let mut child = Row::empty("练习".into(), [763, 250 * i]);
        child.parent = Some(i as usize);
        l.rows.push(child);
    }
    l.save(&m).unwrap();
    let good = slot.read().unwrap();
    for invalid in [0, 4, 6, usize::MAX] {
        l.rows[0].parent = Some(invalid);
        assert!(l.save(&m).is_err());
    }
    l.rows[0].parent = None;
    l.rows[3].fork = Some(usize::MAX);
    assert!(l.save(&m).is_err());
    assert_eq!(slot.read().unwrap(), good);

    let mut hash = blake3::hash(&good);
    for key in ["schema", "parent", "fork", "at"] {
        let mut bad: serde_json::Value = serde_json::from_slice(&good).unwrap();
        match key {
            "schema" => bad["schema"] = 7.into(),
            "parent" => bad["rows"][0]["parent"] = 5.into(),
            "fork" => bad["rows"][2]["fork"] = bad["rows"][0]["items"][0]["card"]["work"].clone(),
            _ => bad["rows"][5]["at"] = serde_json::json!([0, i32::MIN]),
        }
        let raw = serde_json::to_vec(&bad).unwrap();
        slot.save_layout(&raw, Some(hash)).unwrap();
        assert!(Layout::load(&m).is_err());
        assert_eq!(slot.read().unwrap(), raw);
        hash = blake3::hash(&raw);
    }
}

fn anchor_for(m: &Overview, layout: &Layout, name: &str) -> Option<usize> {
    let (r, c) = find(m, layout, name);
    let row = &layout.rows[r];
    if c != 0 {
        return Some(row.items[c - 1].work);
    }
    if let Some(i) = row.fork {
        assert!(
            layout.rows[row.parent.unwrap()]
                .items
                .iter()
                .any(|p| p.work == i)
        );
    }
    row.fork
}

fn work(m: &Overview, name: &str) -> usize {
    let path = format!("{}/{name}", m.project);
    m.works
        .iter()
        .position(|w| w.identity.path == path)
        .unwrap()
}

fn clear_layout(layout: &Layout) {
    use spacing::Footprint::*;
    let mut seen = vec![(Project, [-550, -15])];
    for row in &layout.rows {
        for (shape, at) in
            std::iter::once((Label, row.at)).chain(row.items.iter().map(|p| (Cover, p.at)))
        {
            for &(other, pos) in &seen {
                assert!(!shape.overlaps(at, other, pos), "{at:?} vs {pos:?}");
            }
            seen.push((shape, at));
        }
    }
}

#[test]
fn first_open_grows_both_sides_of_a_fork_and_their_descendants() {
    let (_tmp, m) = project(&[
        ("idea.md", "# 初想"),
        ("a.md", "# 暖色\n\n依据[原案](idea.md)。"),
        ("b.md", "# 冷色\n\n采用[原案](idea.md)。"),
        ("aa.md", "# 日落\n\n依据[暖色](a.md)。"),
        ("ab.md", "# 晨曦\n\n依据[暖色](a.md)。"),
        ("ba.md", "# 海面\n\n依据[冷色](b.md)。"),
        ("bb.md", "# 天空\n\n依据[冷色](b.md)。"),
    ]);
    let mut l = Layout::initial(&m);
    assert_eq!(positions(&m, &l).len(), 7);
    for (src, children) in [
        ("idea.md", ["a.md", "b.md"]),
        ("a.md", ["aa.md", "ab.md"]),
        ("b.md", ["ba.md", "bb.md"]),
    ] {
        for child in children {
            assert_eq!(anchor_for(&m, &l, child), Some(work(&m, src)), "{child}");
        }
        assert_ne!(find(&m, &l, children[0]).0, find(&m, &l, children[1]).0);
    }
    assert!(
        l.rows
            .iter()
            .any(|r| r.parent.is_some_and(|p| l.rows[p].parent.is_some()))
    );
    clear_layout(&l);
    l.save(&m).unwrap();
    assert_eq!(l, Layout::load(&m).unwrap());
}

#[test]
fn refresh_starts_from_the_saved_placement_then_grows_in_two_waves() {
    let (tmp, m) = project(&[("base.md", "# 原案")]);
    let mut l = Layout::initial(&m);
    l.rows[0].title = "自己的方向".into();
    l.rows[0].items[0].at = [-1217, -783];
    l.rows[0].items[0].pinned = true;
    l.save(&m).unwrap();
    let add = |name: &str, body: &str| fs::write(tmp.path().join("Book").join(name), body).unwrap();
    add("z.md", "# 试排\n\n依据[前稿](base.md)。");
    let first = test_overview(tmp.path(), &[], "Book");
    let mut first_l = Layout::load(&first).unwrap();
    assert_eq!(locate(&first, &first_l, "z.md"), (0, [-903, -783], false));
    first_l.save(&first).unwrap();
    add("a.md", "# 试音\n\n采用了[前稿](base.md)。");
    add("out.md", "# 终稿\n\n依据[试音](a.md)。");
    add("record.md", "# 对照笔记\n\n参见[前稿](base.md)。");
    add("no.md", "# 侧光废稿\n\n未采用[前稿](base.md)。");
    let now = test_overview(tmp.path(), &[], "Book");
    let mut next = Layout::load(&now).unwrap();
    assert_eq!(next.rows[0].title, "自己的方向");
    assert_eq!(locate(&now, &next, "base.md"), (0, [-1217, -783], true));
    assert_eq!(locate(&now, &next, "z.md"), (0, [-903, -783], false));
    let fork = find(&now, &next, "a.md").0;
    assert_eq!(next.rows[fork].parent, Some(0));
    assert_eq!(next.rows[fork].fork, Some(work(&now, "base.md")));
    assert_eq!(find(&now, &next, "out.md"), (fork, 1));
    for item in ["record.md", "no.md"] {
        let row = find(&now, &next, item).0;
        assert_ne!(row, 0);
        assert!(next.rows[row].parent.is_none());
    }
    assert_eq!(positions(&now, &next).len(), 6);
    clear_layout(&next);
    next.save(&now).unwrap();
    assert_eq!(Layout::load(&now).unwrap(), next);
}

#[test]
fn pinned_obstacles_and_a_reserved_manual_fork_cannot_be_filled() {
    let (tmp, m) = project(&[("start.md", "# 起点"), ("pin.md", "# 空间")]);
    let mut l = Layout::initial(&m);
    let (r, c) = find(&m, &l, "pin.md");
    let mut pin = l.rows[r].items.remove(c);
    pin.at = [222, -251];
    pin.pinned = true;
    l.rows.retain(|r| !r.items.is_empty());
    l.rows[0].items[0].at = [-92, -251];
    let mut manual = Row::empty("留给手稿".into(), [152, -475]);
    manual.parent = Some(0);
    manual.fork = Some(work(&m, "start.md"));
    l.rows.push(manual);
    l.rows.push(Row::empty("钉在此处".into(), [735, -249]));
    l.rows[2].items.push(pin);
    l.save(&m).unwrap();
    fs::write(
        tmp.path().join("Book/new.md"),
        "# 寻路\n\n采用[最初](start.md)。",
    )
    .unwrap();
    let fresh = test_overview(tmp.path(), &[], "Book");
    let next = Layout::load(&fresh).unwrap();
    assert_eq!(locate(&fresh, &next, "pin.md"), (2, [222, -251], true));
    assert!(next.rows[1].items.is_empty());
    assert_eq!(next.rows[1].at, l.rows[1].at);
    assert_eq!(locate(&fresh, &next, "new.md"), (3, [317, -25], false));
    assert_eq!(next.rows[3].fork, Some(work(&fresh, "start.md")));
    clear_layout(&next);
}

#[test]
fn newly_found_source_keeps_the_preexisting_result_and_real_direction() {
    let (tmp, m) = project(&[("later.md", "# 定稿")]);
    let mut l = Layout::initial(&m);
    l.rows[0].items[0].pinned = true;
    l.save(&m).unwrap();
    fs::write(tmp.path().join("Book/basis.md"), "# 蓝图").unwrap();
    fs::write(
        tmp.path().join("Book/later.md"),
        "# 定稿\n\n依据[蓝图](basis.md)。",
    )
    .unwrap();
    let fresh = test_overview(tmp.path(), &[], "Book");
    let next = Layout::load(&fresh).unwrap();
    assert_eq!(locate(&fresh, &next, "later.md"), (0, [-92, -251], true));
    let origin = work(&fresh, "later.md");
    assert_eq!(anchor_for(&fresh, &next, "basis.md"), Some(origin));
    assert!(
        fresh.studio.links.iter().any(|l| l.guides_layout(&fresh)
            && l.to == origin
            && l.from == work(&fresh, "basis.md"))
    );
    clear_layout(&next);
}

#[test]
fn cycles_repeated_edges_and_multiple_sources_produce_a_stable_forest() {
    let (_tmp, m) = project(&[
        ("a.md", "# 发端\n\n采用[回看](c.md)。"),
        ("b.md", "# 分镜\n\n依据[起点](a.md)。\n\n采用[底本](a.md)。"),
        (
            "c.md",
            "# 回顾\n\n依据[分镜](b.md)。\n\n依据[来源](other.md)。",
        ),
        ("other.md", "# 另一份依据"),
        ("draft.md", "# 草稿\n\n采用[分镜](b.md)。"),
    ]);
    let mut l = Layout::initial(&m);
    assert_eq!(l, Layout::initial(&m));
    assert_eq!(positions(&m, &l).len(), 5);
    assert_eq!(l.rows.iter().filter(|r| r.parent.is_none()).count(), 1);
    assert!(
        m.studio
            .links
            .iter()
            .filter(|l| l.guides_layout(&m))
            .count()
            >= 6
    );
    clear_layout(&l);
    l.save(&m).unwrap();
    assert_eq!(l, Layout::load(&m).unwrap());
}

#[test]
fn a_crowded_branch_avoids_the_project_jacket_and_coordinate_limits() {
    let mut space = spacing::Space::new(&[], &[]);
    let root = [-960, -1800];
    for dx in [244, 558, 872] {
        for dy in [-1, 1, -2, 2, -3, 3] {
            space.occupy(
                spacing::Footprint::Label,
                [root[0] + dx, root[1] + dy * STEP],
            );
        }
    }
    let label = space.branch(root, false);
    assert!(label[1] > 260);
    space.occupy(spacing::Footprint::Cover, [COORD_LIMIT, COORD_LIMIT]);
    assert!(space.continuation([COORD_LIMIT, COORD_LIMIT]).is_none());
    let label = space.branch([COORD_LIMIT, COORD_LIMIT], false);
    for at in [label, spacing::first(label)] {
        assert!(at.iter().all(|n| n.abs() <= COORD_LIMIT));
    }
}

#[test]
fn two_saved_branches_converge_on_one_new_work_without_moving_either() {
    let (tmp, m) = project(&[
        ("seed.md", "# 终曲"),
        ("lit.md", "# 逆光试拍\n\n创作依据：[终曲](seed.md)。"),
        ("mist.md", "# 雾色排练\n\n采用了[终曲](seed.md)。"),
    ]);
    let mut saved = Layout::load(&m).unwrap();
    let (r, c) = find(&m, &saved, "mist.md");
    saved.rows[r].items[c].pinned = true;
    saved.rows[r].title = "舞台调度".into();
    saved.save(&m).unwrap();
    let old = positions(&m, &saved);
    let a = locate(&m, &saved, "lit.md").1;
    let b = locate(&m, &saved, "mist.md").1;
    fs::write(
        tmp.path().join("Book/end.md"),
        "# 影子定稿\n\n依据[试拍](lit.md)调整光线。\n\n采用了[排练](mist.md)的配色。",
    )
    .unwrap();

    let now = test_overview(tmp.path(), &[], "Book");
    let mut board = Layout::load(&now).unwrap();
    let placed = positions(&now, &board);
    assert_eq!(placed.len(), 4);
    for (id, position) in old {
        assert_eq!(placed[&id], position);
    }
    assert_eq!(board.rows[r].title, "舞台调度");
    let (row, [x, y], pinned) = locate(&now, &board, "end.md");
    assert!(!pinned);
    assert!(x > a[0].max(b[0]));
    assert!(
        a[1].min(b[1]) < y && y < a[1].max(b[1]),
        "sources {a:?}, {b:?}, result {:?}",
        [x, y]
    );
    assert!(
        ["lit.md", "mist.md"]
            .iter()
            .any(|name| locate(&now, &board, name).0 == row)
    );
    clear_layout(&board);
    board.save(&now).unwrap();
    assert_eq!(Layout::load(&now).unwrap(), board);
}

#[test]
fn first_open_lets_two_directions_branch_and_converge_in_the_same_import() {
    let (_tmp, m) = project(&[
        ("seed.md", "# 演出本"),
        ("left.md", "# 逆光试拍\n\n依据[演出本](seed.md)。"),
        ("right.md", "# 雾色排练\n\n采用了[演出本](seed.md)。"),
        (
            "cut.md",
            "# 终曲试映\n\n依据[试拍](left.md)。\n\n采用了[排练](right.md)。",
        ),
        ("post.md", "# 片尾\n\n依据[试映](cut.md)。"),
    ]);
    let mut l = Layout::load(&m).unwrap();
    let seed = work(&m, "seed.md");
    for name in ["left.md", "right.md"] {
        assert_eq!(anchor_for(&m, &l, name), Some(seed), "{name}");
    }
    let a = locate(&m, &l, "left.md").1;
    let b = locate(&m, &l, "right.md").1;
    let c = locate(&m, &l, "cut.md").1;
    assert!(
        a[1].min(b[1]) < c[1] && c[1] < a[1].max(b[1]) && a[0].max(b[0]) < c[0],
        "{a:?} {b:?} {c:?}"
    );
    assert_eq!(anchor_for(&m, &l, "post.md"), Some(work(&m, "cut.md")));
    assert_eq!(positions(&m, &l).len(), 5);
    clear_layout(&l);
    l.save(&m).unwrap();
    assert_eq!(Layout::load(&m).unwrap(), l);
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT"]
fn frozen_kairo_still_frame_and_shot_flow_to_one_screening() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::path::PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
    let m = test_overview(
        tmp.path(),
        &["Kairo", "Arualis", "NextKDE"].map(|p| root.join(p).display().to_string()),
        "Kairo",
    );
    let l = Layout::initial(&m);
    let result = work(&m, "finale-v01.md");
    let [x, y] = locate(&m, &l, "finale-v01.md").1;
    assert_eq!(positions(&m, &l).len(), 89);
    let inputs = m.panorama.sources(result);
    assert_eq!(inputs.len(), 2);
    let mut lines = Vec::new();
    let mut heights = Vec::new();
    for source in inputs {
        let pos = l
            .rows
            .iter()
            .flat_map(|r| &r.items)
            .find(|p| p.work == source.work)
            .unwrap()
            .at;
        assert!(
            pos[0] < x,
            "input {pos:?} must precede the new result at {:?}",
            [x, y]
        );
        heights.push(pos[1]);
        let link = &m.studio.links[source.links[0]];
        let proof = &m.relations[link.direct.unwrap()].evidence[0];
        assert_eq!(proof.file, "Kairo/finale-v01.md");
        lines.push((proof.line, link.label));
    }
    heights.sort();
    lines.sort();
    assert_eq!(lines, [(5, "嵌入"), (20, "采用")]);
    assert!(heights[0] < y && y < heights[1]);
    clear_layout(&l);
}

#[test]
fn two_separate_chains_grow_forward_into_one_result() {
    let (_tmp, m) = project(&[
        ("a.md", "# 旧书"),
        ("b.md", "# 老相片"),
        ("words.md", "# 编剧\n\n依据[旧书](a.md)改写。"),
        ("set.md", "# 布景\n\n依据[老相片](b.md)布光。"),
        (
            "show.md",
            "# 展演\n\n依据[剧本](words.md)排练。\n\n采用了[舞台](set.md)。",
        ),
    ]);
    let board = Layout::initial(&m);
    let [x, y] = locate(&m, &board, "show.md").1;
    for (a, b) in [("a.md", "words.md"), ("b.md", "set.md")] {
        let first = locate(&m, &board, a).1;
        let last = locate(&m, &board, b).1;
        assert!(
            first[0] < last[0] && last[0] < x,
            "{a} {first:?}, {b} {last:?} -> {x}"
        );
        assert!(last[1] != y && (last[1] - y).abs() <= STEP);
    }
    clear_layout(&board);
}

#[test]
fn a_late_independent_source_joins_a_pinned_work_next_to_its_first_source() {
    let (tmp, m) = project(&[
        ("words.md", "# 编剧"),
        ("show.md", "# 展演\n\n依据[剧本](words.md)排练。"),
    ]);
    let mut l = Layout::initial(&m);
    let (r, c) = find(&m, &l, "show.md");
    l.rows[r].items[c].pinned = true;
    l.rows.push(Row::empty("保留方向".into(), [-257, 4500]));
    let old = positions(&m, &l);
    l.save(&m).unwrap();
    fs::write(tmp.path().join("Book/set.md"), "# 布景").unwrap();
    fs::write(
        tmp.path().join("Book/show.md"),
        "# 展演\n\n依据[剧本](words.md)排练。\n\n采用了[舞台](set.md)。",
    )
    .unwrap();
    let fresh = test_overview(tmp.path(), &[], "Book");
    let next = Layout::load(&fresh).unwrap();
    let (r, at, pinned) = locate(&fresh, &next, "show.md");
    assert!(pinned);
    let input = locate(&fresh, &next, "set.md").1;
    assert!(
        input[0] < at[0] && (input[1] - at[1]).abs() <= STEP,
        "{input:?} -> {at:?}"
    );
    assert_eq!(next.rows[r].items.len(), 2);
    assert_eq!(next.rows[1].at, [-257, 4500]);
    assert!(next.rows[1].items.is_empty());
    let after = positions(&fresh, &next);
    for (id, pos) in old {
        assert_eq!(after[&id], pos)
    }
    clear_layout(&next);
}
