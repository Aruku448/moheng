//! Exercise the same local neighborhood the native canvas uses. Every command
//! runs under a new, private test home with only these synthetic projects.
use serde_json::Value;
use std::{fs, path::PathBuf, process::Command};

struct Workspace(tempfile::TempDir);

impl Workspace {
    fn new() -> Self {
        let w = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(w.path("Notes/book")).unwrap();
        fs::create_dir(w.path("Film")).unwrap();
        w
    }
    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }
    fn write(&self, path: &str, text: &str) {
        fs::write(self.path(path), text).unwrap();
    }
    fn run(&self, args: &[&str], ok: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(self.0.path())
            .env("HOME", self.0.path())
            .env("XDG_DATA_HOME", self.path("data"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?} {out:?}");
        String::from_utf8(if ok { out.stdout } else { out.stderr })
            .unwrap()
            .trim()
            .into()
    }
    fn index(&self) {
        self.run(&["--lineage-index", "Notes", "Film"], true);
    }
    fn map(&self, subject: &str) -> Value {
        serde_json::from_str(&self.run(&["--identity", subject, "--json"], true)).unwrap()
    }
    fn select(&self, subject: &str, fragment: &str) -> Value {
        serde_json::from_str(&self.run(
            &["--identity", subject, "--fragment", fragment, "--json"],
            true,
        ))
        .unwrap()
    }
}

#[test]
fn materials_are_checked_on_demand_and_never_create_an_adoption() {
    let w = Workspace::new();
    for (i, n) in ["一", "二", "三"].into_iter().enumerate() {
        let dir = w.path(&format!("Notes/流光_第{n}版"));
        let bundle = dir.join("LabPBR");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(dir.join("说明.md"), "# 流光").unwrap();
        fs::write(dir.join("流光.bbmodel"), "model").unwrap();
        fs::write(bundle.join("part.obj"), "mesh").unwrap();
        fs::write(bundle.join("part.mtl"), "material").unwrap();
        for suffix in ["", "_n", "_s"] {
            let mut image = image::RgbaImage::from_pixel(2, 1, image::Rgba([20, 30, 40, 255]));
            if suffix == "_n" && i > 0 {
                image.get_pixel_mut(0, 0)[3] = 77;
            }
            if suffix == "_s" && i == 1 {
                image.get_pixel_mut(0, 0)[0] = 30;
            }
            image
                .save(bundle.join(format!("part{suffix}.png")))
                .unwrap();
        }
    }
    let subject = "Notes/流光_第三版/说明.md";
    w.index();
    let args = ["--identity", subject, "--materials", "--json"];
    w.run(&args, false);
    assert!(w.map(subject)["inputs"].as_array().unwrap().is_empty());
    w.write(subject,"# 流光\n\n本版以[一版](../流光_第一版/说明.md)为底，只把法线图的 Alpha 通道换成[二版](../流光_第二版/说明.md)的高度。");
    let check: Value = serde_json::from_str(&w.run(&args, true)).unwrap();
    let normal = &check["maps"][1];
    assert_eq!(normal["size"], serde_json::json!([2, 1]));
    assert_eq!(normal["base"]["rgb"], 0);
    assert_eq!(normal["base"]["alpha"], 1);
    assert_eq!(normal["component"]["identical"], true);
    assert_eq!(check["maps"][2]["base"]["identical"], true);
    assert_eq!(check["maps"][2]["component"]["rgb"], 1);
    assert_eq!(check["maps"][0]["component"]["identical"], true);
    assert_ne!(check["set"]["proofs"][0], check["set"]["proofs"][1]);
    let path = "Notes/流光_第三版/LabPBR/part_n.png";
    w.write(path, "broken");
    assert_eq!(w.map(subject)["inputs"].as_array().unwrap().len(), 2);
    w.run(&args, false);
    image::RgbaImage::new(3, 1).save(w.path(path)).unwrap();
    assert!(w.run(&args, false).contains("尺寸"));
    fs::remove_file(w.path(path)).unwrap();
    w.run(&args, false);
}

#[test]
fn an_independent_trial_can_return_to_its_edition_even_after_a_move() {
    let w = Workspace::new();
    for version in ["一", "二"] {
        let dir = format!("Notes/群山_第{version}版");
        fs::create_dir_all(w.path(&format!("{dir}/对照/1"))).unwrap();
        w.write(&format!("{dir}/说明.md"), "# 群山");
    }
    let pic = "Notes/群山_第二版/对照/1/晨光.png";
    let guide = "Notes/群山_第二版/说明.md";
    w.write(pic, "render");
    w.write("Notes/book/晨光.png", "different render");
    w.index();
    let m = w.map(guide);
    let trial = w.map(pic);
    let edition = &m["edition"];
    assert_eq!(edition["work_id"], m["identity"]["work_id"]);
    assert_eq!(edition["version_id"], m["identity"]["version_id"]);
    assert_eq!(trial["edition"], *edition);
    assert_ne!(trial["identity"]["work_id"], edition["work_id"]);
    assert!(trial["inputs"].as_array().unwrap().is_empty());
    assert!(w.map("Notes/book/晨光.png").get("edition").is_none());
    let moved = "Notes/book/移出的尝试.png";
    fs::rename(w.path(pic), w.path(moved)).unwrap();
    assert_eq!(&w.map(moved)["edition"], edition);
    w.write(guide, "# 另一件作品");
    assert!(w.map(moved).get("edition").is_none());
}

#[test]
fn earlier_editions_are_sources_only_for_attributed_parts_in_the_same_work() {
    let w = Workspace::new();
    for n in ["一", "二", "三", "四"] {
        let dir = format!("Notes/风铃_第{n}版");
        fs::create_dir_all(w.path(&dir)).unwrap();
        w.write(&format!("{dir}/说明.md"), "# 风铃");
    }
    let text = "# 风铃 · 芦叶\n\n- **造型**沿用二版的网格。\n- **纹样**逐格恢复初版的图案。\n- **试验**　另换一张图。外沿弧光、内槽哑光沿用第二版。\n\n一版、二版与三版同光对照。\n\n- **轮廓**未沿用第二版。\n- **摆法**沿用第九版。\n- **比例**计划沿用二版。\n- **尺寸**沿用第二版吗？\n\n```\n- **颜料**沿用二版。\n```\n";
    let third = "Notes/风铃_第三版/说明.md";
    w.write(third, text);
    w.write("Notes/book/说明.md", text);
    w.index();
    let m = w.map(third);
    let edges = m["inputs"].as_array().unwrap();
    assert_eq!(edges.len(), 2);
    let mut parts = vec![];
    for b in edges {
        assert_eq!(b["target"]["work_id"], m["identity"]["work_id"]);
        for e in b["evidence"].as_array().unwrap() {
            parts.push((
                e["line"].as_u64().unwrap(),
                e["contribution"].as_str().unwrap(),
                b["target"]["version_label"].as_str().unwrap(),
            ));
            assert!(
                w.run(&["--lineage-proof", e["key"].as_str().unwrap()], true)
                    .contains(e["quote"].as_str().unwrap())
            );
        }
    }
    parts.sort();
    assert_eq!(
        parts,
        vec![
            (3, "造型", "第二版"),
            (4, "纹样", "第一版"),
            (5, "外沿弧光、内槽哑光", "第二版")
        ]
    );
    assert!(
        w.map("Notes/book/说明.md")["inputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        w.map("Notes/风铃_第一版/说明.md")["outputs"][0]["target"]["path"],
        third
    );
}

#[test]
fn shared_work_and_version_do_not_transfer_file_evidence() {
    let w = Workspace::new();
    for p in [
        "Notes/draft-v01.md",
        "Notes/draft-v02.md",
        "Notes/book/draft-v01.md",
        "Film/draft-v01.md",
        "Notes/other-v1.md",
        "Notes/other-v01.md",
    ] {
        w.write(p, "# 雨\n\n同名、同文");
    }
    w.write("Notes/draft-v01.pdf", "载体");
    w.write("Film/cut.md", "采用了[第一份](../Notes/draft-v01.md)。");
    w.index();
    let md = w.map("Notes/draft-v01.md");
    let pdf = w.map("Notes/draft-v01.pdf");
    let next = w.map("Notes/draft-v02.md");
    let id = &md["identity"];
    assert_eq!(id["versions"].as_array().unwrap().len(), 2);
    assert_eq!(id["versions"][0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(id["version_id"], pdf["identity"]["version_id"]);
    assert_eq!(id["work_title"], pdf["identity"]["work_title"]);
    assert_ne!(id["file_id"], pdf["identity"]["file_id"]);
    assert_eq!(
        pdf["identity"]["versions"][0]["files"][0],
        "Notes/draft-v01.pdf"
    );
    assert!(pdf["fragments"].as_array().unwrap().is_empty());
    assert_eq!(id["work_id"], next["identity"]["work_id"]);
    assert_ne!(id["version_id"], next["identity"]["version_id"]);
    assert_eq!(md["outputs"][0]["target"]["path"], "Film/cut.md");
    for other in [&pdf, &next] {
        assert!(other["outputs"].as_array().unwrap().is_empty());
    }
    for path in ["Notes/book/draft-v01.md", "Film/draft-v01.md"] {
        assert_ne!(id["work_id"], w.map(path)["identity"]["work_id"]);
    }
    let duplicate = w.map("Notes/other-v1.md");
    assert_ne!(
        duplicate["identity"]["version_id"],
        w.map("Notes/other-v01.md")["identity"]["version_id"]
    );
    assert_eq!(
        duplicate["identity"]["versions"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn moves_preserve_named_editions_but_edits_invalidate_fragment_ids() {
    let w = Workspace::new();
    let mut path = "Notes/draft-v02.md";
    w.write(path, "# 雨\n\n## 回家\n\n街灯");
    w.index();
    let old = w.select(path, "回家");
    let fragment = old["selected"].as_str().unwrap();
    if fs::metadata(w.path(path)).unwrap().created().is_ok() {
        let moved = "Notes/book/moved.md";
        fs::rename(w.path(path), w.path(moved)).unwrap();
        let relocated = w.select(path, fragment);
        assert_eq!(relocated["identity"]["path"], moved);
        assert_eq!(relocated["selected"], fragment);
        path = moved;
    }
    w.write(path, "# 雨\n\n## 回家\n\n熄灭的街灯");
    w.run(
        &["--identity", path, "--fragment", fragment, "--json"],
        false,
    );
    let edited = w.select(path, "回家");
    for key in ["work_id", "version_id", "file_id"] {
        assert_eq!(old["identity"][key], edited["identity"][key]);
    }
    assert_ne!(old["identity"]["revision"], edited["identity"]["revision"]);
    assert_ne!(old["selected"], edited["selected"]);

    let plain = "Notes/unmarked.md";
    w.write(plain, "# 未编号\n\n甲");
    let before = w.map(plain);
    w.write(plain, "# 未编号\n\n乙丙");
    let after = w.map(plain);
    assert_eq!(before["identity"]["work_id"], after["identity"]["work_id"]);
    assert_eq!(before["identity"]["file_id"], after["identity"]["file_id"]);
    assert_ne!(
        before["identity"]["version_id"],
        after["identity"]["version_id"]
    );
}

#[test]
fn section_anchors_connect_both_ends_without_inheriting_whole_file_claims() {
    let w = Workspace::new();
    let source = "Notes/story.md";
    let product = "Film/cut.md";
    w.write(source, "# 故事\n\n## 引子\n\n雨\n\n## 正文\n\n风");
    w.write(product, "# 试映\n\n## 过渡\n\n灯光\n\n## 收尾\n\n暗场");
    let claim = "[转场](cut.md#过渡)采用了[场景](../Notes/story.md#引子)。";
    w.write(
        "Film/log.md",
        &format!("{claim}\n\n[成片](cut.md)采用[底稿](../Notes/story.md)。"),
    );
    w.index();
    let all = w.map(source);
    assert_eq!(all["outputs"][0]["evidence"].as_array().unwrap().len(), 2);
    assert!(all["outputs"][0]["target_fragment"].is_null());
    let forward = w.select(source, "引子");
    let edge = &forward["outputs"][0];
    assert_eq!(edge["target"]["path"], product);
    assert_eq!(edge["evidence"].as_array().unwrap().len(), 1);
    let proof = &edge["evidence"][0];
    assert_eq!(proof["file"], "Film/log.md");
    assert_eq!(proof["quote"], claim);
    assert_eq!(proof["from_anchor"], "引子");
    assert_eq!(proof["to_anchor"], "过渡");
    let back = w.select(product, edge["target_fragment"].as_str().unwrap());
    assert_eq!(back["selected"], w.select(product, "过渡")["selected"]);
    assert_eq!(back["inputs"][0]["target_fragment"], forward["selected"]);
    assert_eq!(back["inputs"][0]["evidence"], edge["evidence"]);
    assert!(
        w.select(source, "正文")["outputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        w.select(product, "收尾")["inputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    w.write(source, "## 引子\n\n甲\n\n## 引子\n\n乙");
    w.run(&["--identity", source, "--fragment", "引子"], false);
    assert!(
        w.select(source, "L1")["outputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn saved_excerpt_must_still_resolve_exactly_inside_the_selected_scope() {
    let w = Workspace::new();
    let product = "Film/cut.md";
    let quote = "采用了[原稿](../Notes/a.md)。";
    let body = format!("{quote}\n\n采用了[后记](../Notes/b.md)。");
    w.write("Notes/a.md", "# 原稿");
    w.write("Notes/b.md", "# 后记");
    w.write(product, &body);
    let subject = format!("@{}", w.run(&["--capture", product, quote], true));
    w.run(&["--identity", &subject], false);
    w.index();
    let map = w.map(&subject);
    let excerpt = &map["fragments"][0];
    assert_eq!(excerpt["kind"], "excerpt");
    assert_eq!(map["selected"], excerpt["id"]);
    assert_eq!(excerpt["preview"], quote);
    assert_eq!(map["inputs"].as_array().unwrap().len(), 1);
    assert_eq!(map["inputs"][0]["target"]["path"], "Notes/a.md");
    w.write(product, &format!("# 新标题\n\n{body}"));
    let moved = w.map(&subject);
    assert_eq!(moved["fragments"][0]["line"], 3);
    assert_ne!(map["selected"], moved["selected"]);
    w.write(product, "# 新标题\n\n原文已删除");
    let err = w.run(&["--identity", &subject, "--json"], false);
    assert!(err.contains("--trace"), "{err}");

    w.write(product, &body);
    w.run(&["--lineage-index", "Notes"], true);
    w.run(&["--identity", &subject, "--json"], false);
}

#[test]
fn excerpt_does_not_inherit_neighboring_links_on_the_same_line() {
    let w = Workspace::new();
    let path = "Film/log.md";
    w.write(path, "# 双图\n\n![甲](a.png) 普通文字 ![乙](b.png)\n");
    w.index();
    let capture = |excerpt| w.map(&format!("@{}", w.run(&["--capture", path, excerpt], true)));
    let selected = capture("乙");
    let inputs = selected["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["target"]["path"], "Film/b.png");
    assert_eq!(w.map(path)["inputs"].as_array().unwrap().len(), 2);
    assert!(capture("普通文字")["inputs"].as_array().unwrap().is_empty());
}

#[test]
fn external_record_aliases_share_adoptions_only_for_the_same_project_and_path() {
    let w = Workspace::new();
    w.write("Notes/a.md", "采用[动作册](/outside/20-v04/README.md)。");
    w.index();
    let old = w.map("动作册");
    w.write(
        "Notes/b.md",
        "采用[第 20 镜 V04 动作记录](/outside/20-v04/README.md)。",
    );
    w.write(
        "Notes/log.md",
        "| 第 20 镜 [V04](/outside/20-v04/README.md) |",
    );
    w.write(
        "Notes/cut.md",
        "采用[第 20 镜 V04](/outside/20-v04.blend)。",
    );
    w.write(
        "Film/a.md",
        "采用[另一项目的记录](/outside/20-v04/README.md)。",
    );
    let log = w.map("第 20 镜 V04 动作记录");
    for alias in ["动作册", "V04", old["identity"]["path"].as_str().unwrap()] {
        assert_eq!(w.map(alias), log);
    }
    let id = &log["identity"];
    assert_eq!(id["status"], "仅有记录");
    assert_eq!(id["file_id"], old["identity"]["file_id"]);
    assert!(
        id["path"]
            .as_str()
            .unwrap()
            .contains("第 20 镜 V04 动作记录")
    );
    assert_eq!(log["outputs"].as_array().unwrap().len(), 2);
    assert_eq!(log["outputs"][0]["target"]["path"], "Notes/a.md");
    assert_eq!(log["outputs"][1]["target"]["path"], "Notes/b.md");
    assert_eq!(log["clues"], 1);
    let shot = w.map("第 20 镜 V04");
    assert_eq!(shot["identity"]["version_id"], id["version_id"]);
    assert_ne!(shot["identity"]["file_id"], id["file_id"]);
    assert_eq!(shot["outputs"].as_array().unwrap().len(), 1);
    assert_eq!(shot["outputs"][0]["target"]["path"], "Notes/cut.md");
    assert_ne!(
        w.map("另一项目的记录")["identity"]["file_id"],
        id["file_id"]
    );
}

#[test]
fn external_relative_paths_are_scoped_to_the_reporting_directory() {
    let w = Workspace::new();
    w.write("Notes/a.md", "采用[参考图](../assets/a.png)。");
    w.write("Notes/book/b.md", "采用[封面参考图](../../assets/a.png)。");
    w.index();
    let map = w.map("参考图");
    assert_eq!(map, w.map("封面参考图"));
    assert_eq!(map["outputs"].as_array().unwrap().len(), 2);
}

#[test]
fn an_anchor_must_be_unique_even_beyond_the_display_limit() {
    let w = Workspace::new();
    let path = "Notes/story.md";
    let mut text = "## 开头\n\n正文\n".to_owned();
    for n in 1..=150 {
        text.push_str(&format!("## 段落 {n}\n\n内容\n"));
    }
    w.write(path, &text);
    w.write(
        "Film/cut.md",
        "基于[旧段落](../Notes/story.md#%E5%BC%80%E5%A4%B4)",
    );
    w.index();
    assert_eq!(w.select(path, "L1")["outputs"].as_array().unwrap().len(), 1);
    text.push_str("## 开头\n\n另一处\n");
    w.write(path, &text);
    assert!(
        w.select(path, "L1")["outputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(w.map(path)["outputs"].as_array().unwrap().len(), 1);
}
