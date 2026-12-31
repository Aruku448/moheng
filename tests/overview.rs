//! Project inventory and drill-down checks. The desktop index is never used.
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::PathBuf,
    process::Command,
};

struct Workspace {
    home: tempfile::TempDir,
    root: PathBuf,
}

impl Workspace {
    fn synthetic() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().to_owned();
        fs::create_dir_all(root.join("Notes/book")).unwrap();
        fs::create_dir(root.join("Film")).unwrap();
        Self { home, root }
    }

    fn run(&self, args: &[&str], success: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(&self.root)
            .env("HOME", self.home.path())
            .env("XDG_DATA_HOME", self.home.path().join("data"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.run(args, true)).unwrap()
    }

    fn identity(&self, id: &str) -> Value {
        self.json(&["--identity", id, "--json"])["identity"].take()
    }

    fn check_endpoints(&self, relation: &Value) {
        for (path, side) in [("from", "source"), ("to", "product")] {
            let id = self.identity(relation[path].as_str().unwrap());
            assert_eq!(id["path"], relation[path]);
            assert_eq!(id["work_id"], relation[side]["work_id"]);
            assert_eq!(id["file_id"], relation[side]["file_id"]);
            assert_eq!(id["version_label"], relation[side]["version"]);
        }
    }

    fn check_proof(&self, evidence: &Value, file: &str, line: usize) {
        assert_eq!(evidence["file"], file);
        assert_eq!(evidence["line"], line);
        let text = fs::read_to_string(self.root.join(file)).unwrap();
        let original = text.lines().nth(line - 1).unwrap();
        assert_eq!(
            evidence["version"],
            blake3::hash(text.as_bytes()).to_hex().as_str()
        );
        assert_eq!(evidence["quote"], original);
        let verified = self.run(
            &["--lineage-proof", evidence["key"].as_str().unwrap()],
            true,
        );
        assert!(verified.contains(&format!("> {line}  {original}")));
    }

    fn check_excerpt(&self, map: &Value, file: &str) {
        let card = studio_card(map, file);
        let key = card["proof"].as_str().unwrap();
        assert!(key.starts_with("view-"), "{card}");
        let line = index(&card["line"]);
        let original = fs::read_to_string(self.root.join(file)).unwrap();
        let selected = original.lines().nth(line - 1).unwrap();
        assert!(!selected.trim().is_empty());
        let proof = self.run(&["--lineage-proof", key], true);
        assert!(proof.starts_with(&format!(
            "{file}:{line}\nBLAKE3 {}",
            blake3::hash(original.as_bytes())
        )));
        assert!(proof.contains(&format!("> {line}  {selected}")));
    }
}

fn index(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

#[test]
fn panorama_exposes_version_studies_without_discarding_internal_links_or_misreading_comparisons() {
    let w = Workspace::synthetic();
    for (n, name) in [("一", "纸"), ("二", "竹"), ("三", "光"), ("四", "云")] {
        let dir = w.root.join(format!("Notes/云灯_第{n}版"));
        fs::create_dir_all(dir.join("预览")).unwrap();
        fs::write(dir.join("预览/试光.png"), "frame").unwrap();
        let note = match n {
            "二" => "![左一版，右二版](预览/试光.png)",
            "四" => {
                "第四版以[二版](../云灯_第二版/说明.md)为底，只把灯芯换成[三版](../云灯_第三版/说明.md)的灯芯。\n\n![点灯](预览/试光.png)"
            }
            _ => "![点灯](预览/试光.png)",
        };
        fs::write(dir.join("说明.md"), format!("# 云灯 · {name}\n\n{note}")).unwrap();
    }
    let dir = w.root.join("Notes/云灯_第四版");
    fs::create_dir_all(dir.join("RTest/2")).unwrap();
    fs::write(dir.join("RTest/2/p-1.png"), "old version rendered again").unwrap();
    fs::write(dir.join("生成材质.cjs"), "// do not run").unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    let map = w.json(&["--overview", "Notes", "--json"]);
    let book = &map["evolutions"][0];
    assert_eq!(book["work"], 0);
    assert_eq!(book["stages"].as_array().unwrap().len(), 4);
    let mut files = BTreeSet::new();
    for (k, stage) in book["stages"].as_array().unwrap().iter().enumerate() {
        let loc = &map["works"][0]["identity"]["versions"][k];
        let guide = &map["works"][0]["carriers"][index(&stage["guide"])]["path"];
        assert_eq!(guide, &loc["guide"]);
        let dir = guide.as_str().unwrap().strip_suffix("说明.md").unwrap();
        assert_eq!(
            map["media"][index(&stage["cover"])]["path"],
            format!("{dir}预览/试光.png")
        );
        for group in stage["groups"].as_array().unwrap() {
            for item in group["items"].as_array().unwrap() {
                let file = &map["works"][index(&item["work"])]["carriers"][index(&item["carrier"])];
                let path = file["path"].as_str().unwrap();
                assert!(path.starts_with(dir) && files.insert(path));
                if let Some(i) = item["media"].as_u64() {
                    assert_eq!(map["media"][i as usize]["file_id"], file["file_id"]);
                }
            }
        }
    }
    assert_eq!(files.len(), 6);
    assert_eq!(book["stages"][3]["name"], "云");
    let links = book["links"].as_array().unwrap();
    assert_eq!(links.len(), 3);
    for (a, b, part) in [(0, 1, "对照"), (1, 3, "底本"), (2, 3, "灯芯")] {
        let link = links
            .iter()
            .find(|l| l["from"] == a && l["to"] == b)
            .unwrap();
        assert_eq!(link["label"], part);
        assert_eq!(link["relation"].is_null(), part == "对照");
        assert!(
            w.run(&["--lineage-proof", link["proof"].as_str().unwrap()], true)
                .contains("> 3  ")
        );
    }
    fs::write(
        dir.join("说明.md"),
        "# 云灯 · 云\n\n[对照](../云灯_第二版/说明.md)",
    )
    .unwrap();
    let after = w.json(&["--overview", "Notes", "--json"]);
    assert_eq!(after["evolutions"][0]["links"].as_array().unwrap().len(), 1);
}

#[test]
fn a_merge_must_not_relabel_another_edition_as_the_current_one() {
    let w = Workspace::synthetic();
    for n in ["一", "二", "三"] {
        let dir = w.root.join(format!("Notes/青灯_第{n}版"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("说明.md"), "# 青灯").unwrap();
    }
    w.run(&["--lineage-index", "Notes"], true);
    let doc = "Notes/青灯_第三版/说明.md";
    for (subject, first, second, expected) in [
        ("第四版", "初版", "第二版", 0),
        ("第三版", "第二版", "初版", 0),
        ("第三版", "初版", "第二版", 2),
    ] {
        fs::write(w.root.join(doc),format!("# 青灯 · 青玉\n\n{subject}以[{first}](../青灯_第一版/说明.md)为底，只把灯罩换成[{second}](../青灯_第二版/说明.md)的纸。")).unwrap();
        let book = w.json(&["--overview", "Notes", "--json"]);
        assert_eq!(
            book["evolutions"][0]["links"].as_array().unwrap().len(),
            expected,
            "{subject} {first} {second}"
        );
        let local = w.json(&["--identity", doc, "--json"]);
        assert_eq!(local["inputs"].as_array().unwrap().len(), expected);
    }
}

#[test]
fn same_name_renders_compare_the_recorded_inputs_without_inventing_links() {
    let w = Workspace::synthetic();
    for n in ["一", "二", "三"] {
        let dir = w.root.join(format!("Notes/花灯_第{n}版"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("说明.md"), "# 花灯").unwrap();
    }
    let dir = w.root.join("Notes/花灯_第三版");
    fs::write(dir.join("说明.md"),"# 花灯\n\n本版以[初版](../花灯_第一版/说明.md)为底，只把纸面换成[二版](../花灯_第二版/说明.md)的纸面。").unwrap();
    for i in [1, 2, 3, 4] {
        let trial = dir.join(format!("重渲/{i}"));
        fs::create_dir_all(&trial).unwrap();
        for name in ["明.png", "暗.png", "残.png"] {
            if i == 1 && name == "残.png" {
                continue;
            }
            fs::write(trial.join(name), "render").unwrap();
        }
    }
    w.run(&["--lineage-index", "Notes"], true);
    let map = w.json(&["--overview", "Notes", "--json"]);
    let book = &map["evolutions"][0];
    let set = &book["stages"][2]["comparisons"][0];
    assert_eq!(set["editions"], serde_json::json!([0, 1, 2]));
    assert_eq!(set["source"], "重渲");
    assert_eq!(set["rows"].as_array().unwrap().len(), 2);
    for row in set["rows"].as_array().unwrap() {
        assert_eq!(row["media"].as_array().unwrap().len(), 3);
        for (col, k) in row["media"].as_array().unwrap().iter().enumerate() {
            let name = row["name"].as_str().unwrap();
            assert_eq!(
                map["media"][index(k)]["path"],
                format!("Notes/花灯_第三版/重渲/{}/{name}", col + 1)
            );
        }
    }
    assert_eq!(book["links"].as_array().unwrap().len(), 2);
    // Imaging settings come from a linked recording in the experiment
    // directory. Neither a filename nor a stray log provides those values.
    let log = dir.join("重渲/光照设置.txt");
    let notes = "每行依次列出图名、单幅尺寸、每像素采样、模式、灯位、曝光和附加选项。\n暗.png  396x576  1024  night  0  .55  --post game --emission 3 --bloom 0.75\n明.png  396x576  768  studio  65  .35  --parallax 1\n";
    fs::write(&log, notes).unwrap();
    let comparison = || {
        w.json(&["--overview","Notes","--json"])["evolutions"][0]["stages"][2]["comparisons"][0]["rows"].clone()
    };
    assert!(comparison()[0].get("record").is_none());
    let guide = dir.join("说明.md");
    fs::write(
        &guide,
        format!(
            "{}\n\n[出图设置](重渲/光照设置.txt)",
            fs::read_to_string(&guide).unwrap()
        ),
    )
    .unwrap();
    let rows = comparison();
    let record = &rows[0]["record"];
    assert_eq!(rows[0]["name"], "暗.png");
    assert_eq!(record["line"], 2);
    assert_eq!(record["caption"], "夜景 · 辉光 0.75 · 发光 3");
    let proof = record["proof"].as_str().unwrap();
    assert!(
        w.run(&["--lineage-proof", proof], true)
            .contains("> 2  暗.png")
    );
    fs::write(
        &log,
        format!("{notes}暗.png  396x576  1024  night  0  .55  --bloom 1\n"),
    )
    .unwrap();
    w.run(&["--lineage-proof", proof], false);
    let rows = comparison();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "暗.png")
            .unwrap()
            .get("record")
            .is_none()
    );
    fs::write(dir.join("说明.md"), "# 花灯\n\n三版同光，仅供对比").unwrap();
    let map = w.json(&["--overview", "Notes", "--json"]);
    let book = &map["evolutions"][0];
    assert!(book["stages"][2].get("comparisons").is_none());
    assert!(book["links"].as_array().unwrap().is_empty());
}

#[test]
fn edition_bundles_have_real_carriers_without_transferring_a_guides_proof() {
    let w = Workspace::synthetic();
    for (folder, nick) in [("流霞_第一版", "雾"), ("流霞_第二版", "晴")] {
        let dir = w.root.join("Notes").join(folder);
        fs::create_dir_all(dir.join("LabPBR")).unwrap();
        fs::write(
            dir.join("说明.md"),
            format!("# 流霞 · {nick}\n\n采用[试样](试样.png)"),
        )
        .unwrap();
        fs::write(dir.join(format!("流霞・{nick}.bbmodel")), "model").unwrap();
        fs::write(dir.join("试样.png"), "image").unwrap();
        for tail in [".obj", ".mtl", ".png", "_n.png", "_s.png"] {
            fs::write(dir.join(format!("LabPBR/light{tail}")), "asset").unwrap();
        }
    }
    w.run(&["--lineage-index", "Notes"], true);
    let guide = w.identity("Notes/流霞_第二版/说明.md");
    let files = guide["versions"][1]["files"].as_array().unwrap();
    assert_eq!(files.len(), 7);
    assert_eq!(files[0], "Notes/流霞_第二版/说明.md");
    for path in ["流霞・晴.bbmodel", "LabPBR/light.mtl", "LabPBR/light_n.png"] {
        let path = format!("Notes/流霞_第二版/{path}");
        let carrier = w.json(&["--identity", &path, "--json"]);
        assert_eq!(carrier["identity"]["work_id"], guide["work_id"]);
        assert_eq!(carrier["identity"]["version_id"], guide["version_id"]);
        assert_ne!(carrier["identity"]["file_id"], guide["file_id"]);
        assert!(carrier["inputs"].as_array().unwrap().is_empty());
    }
    let map = w.json(&["--overview", "Notes", "--json"]);
    assert_eq!(map["works"][0]["identity"], guide);
    assert_eq!(map["works"][0]["files"], 14);
    assert_eq!(map["media"].as_array().unwrap().len(), 8);
}

#[test]
fn an_unnumbered_directory_needs_a_resolvable_comparison_inside_the_same_work() {
    let w = Workspace::synthetic();
    let root = w.root.join("Notes");
    for folder in ["折扇", "折扇_第二版", "折扇_第三版"] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("说明.md"), "# 折扇").unwrap();
    }
    let original = "Notes/折扇/说明.md";
    let next = "Notes/折扇_第二版/说明.md";
    let claim = root.join("折扇_第二版/说明.md");
    fs::write(&claim, "# 折扇 · 青\n\n[初版与二版对照](同灯.png)").unwrap();
    fs::write(root.join("同灯.png"), "another work").unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    assert_ne!(w.identity(next)["work_id"], w.identity(original)["work_id"]);
    for note in [
        "[初版与二版对照](../同灯.png)",
        "[初版与二版尚未对照](同灯.png)",
    ] {
        fs::write(&claim, format!("# 折扇 · 青\n\n{note}")).unwrap();
        fs::write(root.join("折扇_第二版/同灯.png"), "preview").unwrap();
        assert_ne!(w.identity(next)["work_id"], w.identity(original)["work_id"]);
    }
    fs::write(&claim, "# 折扇 · 青\n\n[初版与二版对照](同灯.png)").unwrap();
    assert_eq!(w.identity(next)["work_id"], w.identity(original)["work_id"]);
    fs::write(w.root.join(original), "# 折扇 · 第六版").unwrap();
    assert_ne!(w.identity(next)["work_id"], w.identity(original)["work_id"]);
    fs::write(w.root.join(original), "# 折扇").unwrap();
    fs::write(root.join("折扇_第三版/说明.md"), "# 折扇 · 第四版 · 纸").unwrap();
    assert_eq!(w.identity(next)["versions"].as_array().unwrap().len(), 2);
    fs::create_dir(root.join("折扇_第2版")).unwrap();
    fs::write(root.join("折扇_第2版/说明.md"), "# 折扇 · 重复").unwrap();
    assert_ne!(w.identity(next)["work_id"], w.identity(original)["work_id"]);
}

#[test]
fn numbered_asset_directories_share_a_work_but_not_their_experiments_or_evidence() {
    let w = Workspace::synthetic();
    for (folder, suffix) in [
        ("纸鸢", ""),
        ("纸鸢_第二版", " · 竹骨"),
        ("纸鸢_第三版", " · 水纹"),
        ("纸鸢_第四版", " · 云纹"),
        ("纸鸢_第五版", " · 墨色"),
        ("纸鸢_第六版", " · 晴空"),
        ("纸鸢_第七版", "筝曲"),
    ] {
        let dir = w.root.join("Notes").join(folder);
        fs::create_dir_all(dir.join("预览")).unwrap();
        let note = if folder == "纸鸢_第二版" {
            "[初版与二版对照](预览/同光.png)"
        } else {
            "![同光](预览/同光.png)"
        };
        fs::write(dir.join("说明.md"), format!("# 纸鸢{suffix}\n\n{note}")).unwrap();
        fs::write(dir.join("预览/同光.png"), "frame").unwrap();
    }
    w.run(&["--lineage-index", "Notes", "Film"], true);
    let latest = w.identity("Notes/纸鸢_第六版/说明.md");
    assert_eq!(latest["work_title"], "纸鸢");
    assert_eq!(latest["version_label"], "第六版");
    let versions = latest["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 6);
    for (v, n) in versions.iter().zip(["一", "二", "三", "四", "五", "六"]) {
        assert_eq!(v["label"], format!("第{n}版"));
    }
    assert_eq!(versions[0]["files"][0], "Notes/纸鸢/说明.md");
    assert_eq!(
        w.identity("Notes/纸鸢/说明.md")["work_id"],
        latest["work_id"]
    );
    for separate in [
        "Notes/纸鸢_第七版/说明.md",
        "Notes/纸鸢_第三版/预览/同光.png",
    ] {
        assert_ne!(w.identity(separate)["work_id"], latest["work_id"]);
    }
    let map = w.json(&["--overview", "Notes", "--json"]);
    let item = &map["works"][0];
    assert_eq!(item["identity"], latest);
    assert_eq!(item["files"], 6);
    assert_eq!(map["media"].as_array().unwrap().len(), 7);
}

#[test]
fn a_renamed_guide_and_moved_trial_stay_on_the_same_edition() {
    let w = Workspace::synthetic();
    for i in 1..=3 {
        let name = format!("Notes/窗花_v{i}");
        let dir = w.root.join(&name);
        fs::create_dir_all(&dir).unwrap();
        let note = if i == 3 {
            "本版以[V1](../窗花_v1/README.md)为底，只把描边换成[V2](../窗花_v2/README.md)的描边。"
        } else {
            ""
        };
        fs::write(dir.join("README.md"), format!("# 窗花 · V{i}\n\n{note}")).unwrap();
    }
    let original = "Notes/窗花_v1/README.md";
    let new = "Notes/窗花_v1/初版说明.md";
    let study = "Notes/窗花_v1/铅笔.png";
    let moved = "Notes/铅笔移出.png";
    fs::write(w.root.join(study), "pencil").unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    let old = w.identity(original);
    let sketch = w.identity(study);
    fs::rename(w.root.join(original), w.root.join(new)).unwrap();
    fs::rename(w.root.join(study), w.root.join(moved)).unwrap();
    let overview = w.json(&["--overview", "Notes", "--json"]);
    let book = &overview["evolutions"][0];
    let work = &overview["works"][index(&book["work"])];
    assert_eq!(work["identity"]["work_id"], old["work_id"]);
    assert_eq!(work["identity"]["versions"][0]["guide"], new);
    assert_eq!(w.identity(new)["file_id"], old["file_id"]);
    let trial = &book["stages"][0]["groups"][0]["items"][0];
    let carrier = &overview["works"][index(&trial["work"])]["carriers"][index(&trial["carrier"])];
    assert_eq!(carrier["file_id"], sketch["file_id"]);
    assert_eq!(carrier["path"], moved);
    let basis = &book["links"][0];
    assert_eq!(basis["label"], "底本");
    assert_eq!(
        overview["relations"][index(&basis["relation"])]["from"],
        new
    );
    assert!(
        w.run(&["--lineage-proof", basis["proof"].as_str().unwrap()], true)
            .contains("V1 · 底本")
    );
}

fn studio_card<'a>(map: &'a Value, path: &str) -> &'a Value {
    let i = map["works"]
        .as_array()
        .unwrap()
        .iter()
        .position(|w| w["identity"]["path"] == path)
        .unwrap_or_else(|| panic!("missing work {path}"));
    &map["studio"]["cards"][i]
}

fn carrier<'a>(map: &'a Value, link: &Value, end: &str) -> &'a Value {
    let work = &map["works"][index(&link[end])];
    &work["carriers"][index(&link[format!("{end}_file")])]
}

fn studio_link<'a>(map: &'a Value, from: &str, to: &str) -> &'a Value {
    map["studio"]["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|link| {
            carrier(map, link, "from")["path"] == from && carrier(map, link, "to")["path"] == to
        })
        .unwrap_or_else(|| panic!("missing studio link {from} → {to}"))
}

fn check_studio(map: &Value) {
    let studio = &map["studio"];
    let works = map["works"].as_array().unwrap();
    let cards = studio["cards"].as_array().unwrap();
    assert_eq!(cards.len(), works.len());
    let mut placed = BTreeSet::new();
    for row in studio["rows"].as_array().unwrap() {
        let row = row.as_array().unwrap();
        assert!((1..=3).contains(&row.len()));
        for id in row {
            let i = index(id);
            assert!(placed.insert(i), "repeated work {i}");
            let work = &works[i];
            if work["identity"]["status"] != "文件" {
                assert!(index(&work["relations"]) > 0, "unsubstantiated record {i}");
            }
        }
    }
    for (i, work) in works.iter().enumerate() {
        if work["identity"]["status"] == "文件" {
            assert!(placed.contains(&i), "missing {}", work["identity"]["path"]);
        }
        for field in ["title", "role", "reason"] {
            assert!(
                !cards[i][field].as_str().unwrap().trim().is_empty(),
                "{field} missing on card {i}"
            );
        }
        assert!(cards[i]["attempt"].is_boolean());
    }
    for link in studio["links"].as_array().unwrap() {
        assert_ne!(link["from"], link["to"], "self loop {link}");
        assert!(!link["label"].as_str().unwrap().is_empty());
        assert!(!link["key"].as_str().unwrap().is_empty());
        let from = carrier(map, link, "from");
        let to = carrier(map, link, "to");
        assert!(from["path"].is_string() && to["path"].is_string(), "{link}");
        if !link.get("direct").unwrap().is_null() {
            let relation = &map["relations"][index(&link["direct"])];
            assert_eq!(from["path"], relation["from"]);
            assert_eq!(to["path"], relation["to"]);
            assert!(
                relation["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["key"] == link["key"])
            );
        }
    }
}

// Every file belongs to exactly one edition of one work. External records
// can be explored like files but must not inflate the local file count.
fn inventory<'a>(map: &'a Value, project: &str) -> BTreeMap<&'a str, &'a Value> {
    assert_eq!(map["project"], project);
    check_studio(map);
    let mut works = BTreeSet::new();
    let mut files = BTreeMap::new();
    let mut local = 0;
    for work in map["works"].as_array().unwrap() {
        let id = &work["identity"];
        assert!(
            works.insert(id["work_id"].as_str().unwrap()),
            "duplicate work {id}"
        );
        assert!(!work["category"].as_str().unwrap().trim().is_empty());
        let versions = id["versions"].as_array().unwrap();
        let latest = versions.last().unwrap();
        assert_eq!(id["version_id"], latest["id"]);
        assert!(latest["files"].as_array().unwrap().contains(&id["path"]));
        for version in versions {
            for entry in version["files"].as_array().unwrap() {
                let path = entry.as_str().unwrap();
                assert!(files.insert(path, id).is_none(), "duplicate file {path}");
                if id["status"] == "文件" {
                    assert_eq!(path.split('/').next(), Some(project));
                    local += 1;
                }
            }
        }
    }
    assert_eq!(map["files"], local);
    for edge in map["relations"].as_array().unwrap() {
        assert!(
            ["from", "to"]
                .iter()
                .any(|&end| { edge[end].as_str().unwrap().split('/').next() == Some(project) }),
            "{edge}"
        );
        assert!(!matches!(
            edge["relation"].as_str().unwrap(),
            "普通链接" | "项目提及"
        ));
        assert!(!edge["evidence"].as_array().unwrap().is_empty());
    }
    files
}

fn edge<'a>(map: &'a Value, from: &str, to: &str) -> &'a Value {
    map["relations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["from"] == from && e["to"] == to)
        .unwrap_or_else(|| panic!("missing {from} → {to}"))
}

#[test]
fn inventory_groups_carriers_and_editions_without_losing_unconnected_files() {
    let w = Workspace::synthetic();
    let paths = [
        "Notes/story-v2.md",
        "Notes/story-v2.pdf",
        "Notes/story-v10.md",
        "Notes/story-v2.mp4",
        "Notes/book/story-v2.md",
        "Notes/other-v1.md",
        "Notes/other-v01.md",
        "Notes/alone.md",
    ];
    for path in paths {
        fs::write(w.root.join(path), "# 雨\n\n同名同文").unwrap();
    }
    fs::write(w.root.join("Film/story-v2.md"), "# 雨").unwrap();
    w.run(&["--overview", "Notes", "--json"], false);
    w.run(&["--lineage-index", "Notes", "Film"], true);
    w.run(&["--overview", "--json"], false);
    w.run(&["--overview", "Other", "--json"], false);

    let notes = w.json(&["--overview", "Notes", "--json"]);
    let files = inventory(&notes, "Notes");
    assert_eq!(notes["files"], paths.len());
    assert_eq!(notes["works"].as_array().unwrap().len(), 6);
    for path in paths {
        assert_eq!(files[path]["work_id"], w.identity(path)["work_id"]);
    }
    let story = files["Notes/story-v2.md"];
    assert_eq!(story["path"], "Notes/story-v10.md");
    assert_eq!(story["versions"].as_array().unwrap().len(), 2);
    assert_eq!(story["versions"][0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(story, files["Notes/story-v2.pdf"]);
    for path in ["Notes/story-v2.mp4", "Notes/book/story-v2.md"] {
        assert_ne!(story["work_id"], files[path]["work_id"]);
    }
    assert_ne!(
        files["Notes/other-v1.md"]["work_id"],
        files["Notes/other-v01.md"]["work_id"]
    );
    assert_ne!(story["work_id"], w.identity("Film/story-v2.md")["work_id"]);
}

#[test]
fn adoption_between_editions_is_counted_once_on_the_work_card() {
    let w = Workspace::synthetic();
    let first = "Notes/story-v1.md";
    let second = "Notes/story-v2.md";
    fs::write(w.root.join(first), "# 雨\n").unwrap();
    fs::write(w.root.join(second), "# 雨\n\n采用[第一版](story-v1.md)。").unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    let map = w.json(&["--overview", "Notes", "--json"]);
    check_studio(&map);
    assert_eq!(map["works"].as_array().unwrap().len(), 1);
    let work = &map["works"][0];
    assert_eq!(work["carriers"].as_array().unwrap().len(), 2);
    assert_eq!(work["inputs"], 1);
    assert_eq!(work["outputs"], 1);
    assert_eq!(work["relations"], 1);
    w.check_endpoints(edge(&map, first, second));
}

#[test]
fn studio_keeps_edition_specific_links_and_verifies_unlinked_experiments() {
    let w = Workspace::synthetic();
    let draft = "Notes/sea-v1.md";
    let cut = "Notes/shell-v1.md";
    let notes = "Notes/notes.md";
    let study = "Notes/book/light.md";
    let sketch = "Notes/book/sketch.kra";
    let photo = "Notes/book/contest.jpg";
    let passage = "把一束橙光落在沙滩上。";
    for (path, text) in [
        (draft, "# 潮汐\n\n蓝色的潮声。"),
        ("Notes/sea-v1.pdf", "初稿排版"),
        ("Notes/sea-v2.md", "# 潮汐\n\n修订稿"),
        (cut, "# 贝壳\n\n采用[潮汐初稿](sea-v1.md)。"),
        ("Notes/shell-v2.md", "# 贝壳\n\n重排"),
        (notes, "# 随笔\n\n[前一版](shell-v1.md)"),
        (sketch, ""),
        (photo, ""),
    ] {
        fs::write(w.root.join(path), text).unwrap();
    }
    let text = format!("# 黄昏光影实验\n\n{passage}\n");
    fs::write(w.root.join(study), &text).unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    let map = w.json(&["--overview", "Notes", "--json"]);
    let files = inventory(&map, "Notes");
    assert_eq!(files[draft]["path"], "Notes/sea-v2.md");
    assert_eq!(files[cut]["path"], "Notes/shell-v2.md");
    w.check_excerpt(&map, "Notes/sea-v2.md");
    assert_eq!(map["relations"].as_array().unwrap().len(), 1);
    let adoption = studio_link(&map, draft, cut);
    let relation = &map["relations"][index(&adoption["direct"])];
    assert_eq!(relation["relation"], "文档记录采用");
    w.check_proof(&relation["evidence"][0], cut, 3);
    let reference = studio_link(&map, cut, notes);
    assert!(reference["direct"].is_null());
    assert_ne!(reference["label"], adoption["label"]);
    assert_eq!(reference["caption"], "前一版");
    assert_eq!(reference["occurrences"][0][1], 3);
    assert_eq!(reference["occurrences"][0][0], reference["key"]);
    let chain = serde_json::json!([adoption["from"], adoption["to"], reference["to"]]);
    assert!(map["studio"]["rows"].as_array().unwrap().contains(&chain));
    let key = reference["key"].as_str().unwrap();
    let proof = w.run(&["--lineage-proof", key], true);
    assert!(proof.starts_with(&format!("{notes}:3\n")));
    assert!(proof.contains("> 3  [前一版](shell-v1.md)"));

    let card = studio_card(&map, study);
    assert_eq!(card["attempt"], true);
    assert_eq!(card["preview"], passage);
    w.check_excerpt(&map, study);
    // Unlinked native assets have no prose. "contest" is not a test.
    assert_eq!(studio_card(&map, sketch)["role"], "图像");
    assert_eq!(studio_card(&map, sketch)["attempt"], true);
    assert_eq!(studio_card(&map, photo)["attempt"], false);
    assert_eq!(map["studio"]["links"].as_array().unwrap().len(), 2);

    // Even if the excerpt is untouched, a different file revision needs a fresh key.
    assert_eq!(
        map["studio"],
        w.json(&["--overview", "Notes", "--json"])["studio"]
    );
    let old = card["proof"].as_str().unwrap();
    fs::write(w.root.join(study), format!("{text}\n远处有一艘船。")).unwrap();
    w.run(&["--lineage-proof", old], false);
    let refreshed = w.json(&["--overview", "Notes", "--json"]);
    assert_ne!(studio_card(&refreshed, study)["proof"], old);
    w.check_excerpt(&refreshed, study);
}

#[test]
fn project_edges_follow_the_actual_file_even_when_a_newer_edition_exists() {
    let w = Workspace::synthetic();
    let source = "Notes/draft-v01.md";
    let cut = "Film/cut.md";
    for (path, text) in [
        (source, "# 原稿"),
        ("Notes/draft-v01.pdf", "另一载体"),
        ("Notes/draft-v02.md", "# 原稿"),
        (
            "Notes/end.md",
            "依据[底图](../Film/base.md)。\n\n采用[新稿](draft-v02.md)。\n\n[附录](../Film/extra.md)\n\nFilm",
        ),
        (cut, "采用了[旧稿](../Notes/draft-v01.md)。"),
        ("Film/base.md", "# 底图"),
        ("Film/extra.md", "# 附录"),
        // Neither endpoint is in Notes, even though Notes holds the proof.
        (
            "Notes/log.md",
            "[附录](../Film/extra.md)采用[底图](../Film/base.md)。",
        ),
    ] {
        fs::write(w.root.join(path), text).unwrap();
    }
    w.run(&["--lineage-index", "Notes", "Film"], true);
    let notes = w.json(&["--overview", "Notes", "--json"]);
    let files = inventory(&notes, "Notes");
    assert_eq!(files[source]["path"], "Notes/draft-v02.md");
    assert_eq!(notes["relations"].as_array().unwrap().len(), 3);
    assert!(notes["clues"].as_u64().unwrap() >= 2);
    let adoption = edge(&notes, source, cut);
    assert_eq!(adoption["relation"], "文档记录采用");
    w.check_endpoints(adoption);
    w.check_proof(&adoption["evidence"][0], cut, 1);
    let basis = edge(&notes, "Film/base.md", "Notes/end.md");
    assert_eq!(basis["relation"], "文档注明依据");
    w.check_proof(&basis["evidence"][0], "Notes/end.md", 1);
    let internal = edge(&notes, "Notes/draft-v02.md", "Notes/end.md");
    w.check_proof(&internal["evidence"][0], "Notes/end.md", 3);

    let film = w.json(&["--overview", "Film", "--json"]);
    inventory(&film, "Film");
    assert_eq!(edge(&film, source, cut)["evidence"], adoption["evidence"]);
    let elsewhere = edge(&film, "Film/base.md", "Film/extra.md");
    w.check_proof(&elsewhere["evidence"][0], "Notes/log.md", 1);
    if fs::metadata(w.root.join(source)).unwrap().created().is_ok() {
        let moved = "Notes/book/renamed.md";
        let before = w.identity(source);
        fs::rename(w.root.join(source), w.root.join(moved)).unwrap();
        let refresh = w.json(&["--overview", "Notes", "--json"]);
        let after = inventory(&refresh, "Notes");
        assert!(!after.contains_key(source));
        assert_eq!(after[moved]["work_id"], before["work_id"]);
        assert_eq!(w.identity(moved)["file_id"], before["file_id"]);
        let relocated = edge(&refresh, moved, cut);
        w.check_endpoints(relocated);
        assert_eq!(relocated["evidence"], adoption["evidence"]);
    }
}

#[test]
fn wall_separates_media_from_notes_and_tracks_from_playable_files() {
    let w = Workspace::synthetic();
    for path in ["1.flac", "cover-night.png", "2.mp4", "A.jpg", "10.flac"] {
        fs::write(w.root.join("Notes").join(path), path).unwrap();
    }
    fs::write(
        w.root.join("Notes/tracks.md"),
        "# 唱片\n\n## D1·01　序曲\n\n[手记](notes.md)  ·  曲长 1:02\n\n隐藏的结局\n",
    )
    .unwrap();
    fs::write(
        w.root.join("Notes/notes.md"),
        "采用[未公开的解说](1.flac)。\n\n[外部](/unregistered/song.mp3) [缺图](missing.jpg)\n",
    )
    .unwrap();
    w.run(&["--lineage-index", "Notes"], true);
    let map = w.json(&["--overview", "Notes", "--json"]);
    check_studio(&map);
    let media = map["media"].as_array().unwrap();
    assert_eq!(
        media
            .iter()
            .map(|m| m["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["cover-night", "1", "10", "2", "A"]
    );
    for m in media {
        let card = studio_card(&map, m["path"].as_str().unwrap());
        assert!(card["proof"].is_null());
        assert!(card["line"].is_null());
        assert_eq!(
            w.identity(m["path"].as_str().unwrap())["file_id"],
            m["file_id"]
        );
    }
    let tracks = map["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    let track = &tracks[0];
    assert_eq!(track["title"], "序曲");
    assert_eq!(track["duration"], "1:02");
    let wall = format!("{}{}", map["media"], map["tracks"]);
    for label in [
        "隐藏的结局",
        "手记",
        "未公开的解说",
        "unregistered",
        "missing.jpg",
    ] {
        assert!(!wall.contains(label));
    }
    let focus = track["fragment"].as_str().unwrap();
    let page = w.json(&[
        "--identity",
        "Notes/tracks.md",
        "--fragment",
        focus,
        "--json",
    ]);
    assert_eq!(page["selected"], focus);
    fs::write(
        w.root.join("Notes/tracks.md"),
        "## D1·01　换稿\n\n曲长 2:00\n",
    )
    .unwrap();
    w.run(
        &[
            "--identity",
            "Notes/tracks.md",
            "--fragment",
            focus,
            "--json",
        ],
        false,
    );
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT with the local v14 frozen corpus"]
fn frozen_kairo_overview() {
    let w = Workspace {
        home: tempfile::tempdir().unwrap(),
        root: PathBuf::from(env::var_os("MOHENG_V14_SNAPSHOT").expect("set MOHENG_V14_SNAPSHOT"))
            .canonicalize()
            .unwrap(),
    };
    w.run(&["--lineage-index", "Kairo", "Arualis", "NextKDE"], true);
    let map = w.json(&["--overview", "Kairo", "--json"]);
    let files = inventory(&map, "Kairo");
    assert_eq!(map["media"].as_array().unwrap().len(), 0);
    let tracks = map["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 25);
    assert_eq!(tracks[0]["title"], "from the East");
    assert_eq!(tracks[23]["disc"], 2);
    assert_eq!(tracks[23]["number"], 12);
    assert_eq!(tracks[23]["title"], "sleeping");
    assert_eq!(tracks[23]["duration"], "7:08");
    let notes = w.json(&["--identity", "Kairo/tracks.md", "--json"]);
    for track in tracks {
        let section = notes["fragments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == track["fragment"])
            .unwrap();
        assert_eq!(section["kind"], "section");
        assert!(
            section["title"]
                .as_str()
                .unwrap()
                .ends_with(track["title"].as_str().unwrap())
        );
    }
    assert_eq!(map["files"], 94);
    let works = map["works"].as_array().unwrap();
    for (status, count) in [("文件", 87), ("仅有记录", 86), ("未收录", 36)] {
        assert_eq!(
            works
                .iter()
                .filter(|w| w["identity"]["status"] == status)
                .count(),
            count
        );
    }
    let relations = map["relations"].as_array().unwrap();
    assert_eq!(relations.len(), 20);
    let project = |e: &Value| e.as_str().unwrap().starts_with("Kairo/");
    assert_eq!(
        relations
            .iter()
            .filter(|e| project(&e["from"]) != project(&e["to"]))
            .count(),
        5
    );
    let story = files["Kairo/journey.md"];
    assert_eq!(story["path"], "Kairo/journey-v.md");
    assert_eq!(story["versions"].as_array().unwrap().len(), 5);
    assert_eq!(story, files["Kairo/journey-iv.md"]);
    assert_ne!(story["work_id"], files["Kairo/verses-iv.md"]["work_id"]);
    assert_ne!(
        files["Kairo/archive-ii.md"]["work_id"],
        files["Kairo/archive-iii.md"]["work_id"]
    );
    let film = "Kairo/finale-v01.md";
    for (file, role, attempt) in [
        ("Kairo/journey-v.md", "演出本", false),
        ("Kairo/verses-iv.md", "诗译", false),
        ("Kairo/finale.md", "分镜", false),
        (film, "试映记录", true),
        ("Kairo/verses-iv-player/README.md", "试听记录", true),
        ("Kairo/lite-alignment/README.md", "实验", true),
    ] {
        let card = studio_card(&map, file);
        assert_eq!(card["role"], role, "{file}: {card}");
        assert_eq!(card["attempt"], attempt, "{file}: {card}");
        assert!(!card["preview"].as_str().unwrap().trim().is_empty());
        w.check_excerpt(&map, file);
    }
    for (from, to, line, label) in [
        (
            "Kairo/verses-iv.md",
            "Kairo/journey-v.md",
            7,
            "[第四稿诗译]",
        ),
        ("Kairo/finale.md", film, 3, "[分镜]"),
        (
            "Kairo/lite-alignment/probability/offset.md",
            "Kairo/lite-alignment/probability/motion.md",
            3,
            "[前一版]",
        ),
    ] {
        let link = studio_link(&map, from, to);
        assert!(link["direct"].is_null());
        let proof = w.run(&["--lineage-proof", link["key"].as_str().unwrap()], true);
        assert!(proof.starts_with(&format!("{to}:{line}\n")));
        assert!(
            proof
                .lines()
                .any(|s| s.starts_with("> ") && s.contains(label))
        );
    }
    let old = w.identity("旧终曲最终版");
    let old_work = files[old["path"].as_str().unwrap()];
    assert_eq!(old_work["status"], "仅有记录");
    let old_card = map["works"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["identity"]["work_id"] == old["work_id"])
        .unwrap();
    let reference = old_card["reference"].as_str().unwrap();
    let citation = w.run(&["--lineage-proof", reference], true);
    assert!(citation.contains("[旧终曲最终版]"));
    assert_ne!(old_work["work_id"], files[film]["work_id"]);
    assert_ne!(files["Kairo/finale.md"]["work_id"], files[film]["work_id"]);

    let shot = w.identity("第 20 镜 V04");
    let log = w.identity("第 20 镜 V04 动作记录");
    let source = shot["path"].as_str().unwrap();
    let work = files[source];
    assert_eq!(work, files[log["path"].as_str().unwrap()]);
    assert_eq!(work["versions"].as_array().unwrap().len(), 4);
    assert_eq!(work["version_id"], shot["version_id"]);
    assert_ne!(shot["file_id"], log["file_id"]);
    let adopted = edge(&map, source, film);
    assert_eq!(adopted["relation"], "文档记录采用");
    let link = studio_link(&map, source, film);
    assert_eq!(&map["relations"][index(&link["direct"])], adopted);
    assert_eq!(link["key"], adopted["evidence"][0]["key"]);
    let record = studio_card(&map, source);
    assert_eq!(record["preview"], "");
    assert!(record["proof"].is_null());
    assert_eq!(record["citation"]["key"], link["key"]);
    let cited = record["citation"]["note"].as_str().unwrap();
    assert!(cited.contains("04:09.50") && !cited.contains("/mnt/"));
    let withdrawn = studio_card(&map, "Kairo/sleeping.md");
    assert_eq!(withdrawn["attempt"], true);
    assert!(withdrawn["preview"].as_str().unwrap().contains("已撤回"));
    w.check_excerpt(&map, "Kairo/sleeping.md");
    w.check_endpoints(adopted);
    let proof = &adopted["evidence"][0];
    w.check_proof(proof, film, 20);
    let output = w.json(&["--identity", source, "--json"]);
    let target = output["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["target"]["path"] == film)
        .unwrap();
    let clip = target["target_fragment"].as_str().unwrap();
    let focus = w.json(&["--identity", film, "--fragment", clip, "--json"]);
    assert_eq!(focus["selected"], clip);
    let fragment = focus["fragments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == clip)
        .unwrap();
    assert_eq!(fragment["start_ms"], 249_500);
    assert_eq!(fragment["end_ms"], 280_000);
    assert_eq!(focus["inputs"][0]["target"]["file_id"], shot["file_id"]);
    assert_eq!(focus["inputs"][0]["evidence"][0]["key"], proof["key"]);

    let spectrum = "Kairo/lite-alignment/probability/spectrum.rs";
    let cross = edge(&map, "Arualis/src/dsp/resonator.rs", spectrum);
    w.check_endpoints(cross);
    w.check_proof(&cross["evidence"][0], spectrum, 4);
}
