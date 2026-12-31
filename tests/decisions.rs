//! The same read-only request as the native "创作取舍" view. All tests, including
//! the opt-in art sample, own their HOME and never run anything in the project.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

struct Studio(tempfile::TempDir);
impl Studio {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("work")).unwrap();
        Self(tmp)
    }
    fn write(&self, path: &str, text: &str) {
        let p = self.0.path().join("work").join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn run(&self, args: &[&str]) -> Output {
        let d = self.0.path();
        Command::new(env!("CARGO_BIN_EXE_moheng"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env("HOME", d)
            .env("XDG_DATA_HOME", d.join("data"))
            .env("XDG_CACHE_HOME", d.join("cache"))
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
    fn index(&self, root: &Path) {
        self.ok(&["--lineage-index", &format!("Art={}", root.display())]);
    }
    fn inspect(&self, path: &str) -> Value {
        serde_json::from_str(&self.ok(&["--decisions", &format!("Art/{path}"), "--json"])).unwrap()
    }
    fn evidence(&self, src: &Value) -> String {
        self.ok(&["--lineage-proof", src["proof"].as_str().unwrap()])
    }
}

#[test]
fn an_image_leads_to_its_own_choice_and_cost_with_verifiable_originals() {
    let s = Studio::new();
    s.write("稿/雨.png", "preview");
    s.write(
        "稿/说明.md",
        "# 夜雨\n\n![灯下](雨.png)\n\n决定保留雨中的暖光。代价是路面偏暗。\n",
    );
    s.index(&s.0.path().join("work"));
    let r = s.inspect("稿/雨.png");
    assert_eq!(r["images"][0]["media"]["path"], "Art/稿/雨.png");
    let rows = r["statements"].as_array().unwrap();
    for (kind, text) in [
        ("choice", "决定保留雨中的暖光。"),
        ("cost", "代价是路面偏暗。"),
    ] {
        let row = rows
            .iter()
            .find(|r| r["kind"] == kind && r["text"] == text)
            .unwrap();
        assert_eq!(row["origin"], "author");
        let src = &row["source"];
        assert_eq!(src["line"], 5);
        assert_eq!(src["file"], "Art/稿/说明.md");
        assert!(
            s.evidence(src)
                .contains("> 5  决定保留雨中的暖光。代价是路面偏暗。")
        );
    }
    s.write("稿/说明.md", "# 夜雨\n\n![灯下](雨.png)\n\n旧稿已撤回。\n");
    assert!(
        !s.run(&[
            "--lineage-proof",
            rows[0]["source"]["proof"].as_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(s.inspect("稿/雨.png")["statements"], serde_json::json!([]));
}

#[test]
fn provenance_survives_sections_negation_and_code() {
    let s = Studio::new();
    s.write("说明.md", "# 云桥\n![桥](桥.png)\n\n## 作者判断\n保留石拱，让轮廓可辨。未找到实物用内衬的证据。\n\n## AI 推测\n保留木柱是为了兼顾重心。\n\n### 补充\n代价是材料用量增加。\n\n## 制作记录\n可能保留护栏。\n\nAI 建议：采用钢索。\n\n~~~md\n决定保留样例。\n~~~\n\n<!-- 代价是隐藏的注释。 -->\n\n~~决定保留弃稿。~~\n\n> 决定保留没有署名的引语。\n");
    s.write("桥.png", "x");
    s.index(&s.0.path().join("work"));
    let report = s.inspect("桥.png");
    let rows = report["statements"].as_array().unwrap();
    let has = |origin: &str, term: &str| {
        rows.iter()
            .any(|r| r["origin"] == origin && r["text"].as_str().unwrap().contains(term))
    };
    assert!(has("author", "石拱") && has("record", "未找到"));
    for term in ["木柱", "用量", "钢索"] {
        assert!(has("ai", term), "{rows:#?}");
    }
    assert!(has("uncertain", "可能保留"));
    assert_eq!(rows.iter().filter(|r| r["origin"] == "author").count(), 1);
    assert!(rows.iter().all(|r| r["origin"] != "file"));
}

#[test]
fn edition_preview_and_guide_share_the_right_illustrated_section_only() {
    let s = Studio::new();
    s.write("钟_第二版/说明.md", "# 钟 · 阴\n\n决定保留暗面。\n");
    s.write(
        "钟_第三版/说明.md",
        "# 钟 · 晴\n\n![晴天](预览/日.png)\n\n以第二版为底，只换铜色。代价是反射偏黄。\n",
    );
    s.write("钟_第三版/预览/日.png", "x");
    s.write("钟_第三版/灯下/试.png", "y");
    s.write("案例/复盘.md","# 复盘\n## 旧钟\n决定保留裂痕。\n## 新钟\n保留青铜是为了在远处认出它。\n![正面](../钟_第三版/预览/日.png)\n### 余地\n选它就接受黄光。\n## 鼓\n决定保留鼓面。\n");
    s.index(&s.0.path().join("work"));
    for path in [
        "钟_第三版/说明.md",
        "钟_第三版/预览/日.png",
        "钟_第三版/灯下/试.png",
    ] {
        let r = s.inspect(path);
        assert_eq!(r["guide"], "Art/钟_第三版/说明.md");
        let t = r["statements"].to_string();
        assert!(
            t.contains("只换铜色") && t.contains("认出它") && t.contains("就接受黄光"),
            "{t}"
        );
        assert!(!t.contains("鼓面") && !t.contains("裂痕") && !t.contains("暗面"));
    }
    let other = s.inspect("钟_第二版/说明.md");
    assert!(!other["statements"].to_string().contains("认出它"));
}

fn sample() -> Studio {
    let s = Studio::new();
    let path = std::env::var_os("MOHENG_ART_SAMPLE").expect("set MOHENG_ART_SAMPLE");
    s.index(Path::new(&path));
    s
}

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE"]
fn lantern_picture_remembers_both_losses_and_the_reason_for_the_light() {
    let s = sample();
    let r = s.inspect("山印提灯_第六版/预览/同光_点灯.png");
    assert_eq!(r["guide"], "Art/山印提灯_第六版/说明.md");
    let rows = r["statements"].as_array().unwrap();
    for (file, n, part) in [
        ("说明.md", 5, "Alpha"),
        ("说明.md", 13, "内槽"),
        ("C_案例档案.md", 234, "从纸里透出来"),
    ] {
        let row = rows
            .iter()
            .find(|r| {
                r["source"]["file"].as_str().unwrap().ends_with(file)
                    && r["source"]["line"] == n
                    && r["text"].as_str().unwrap().contains(part)
            })
            .unwrap_or_else(|| panic!("{file} {n} {part}"));
        assert_eq!(row["origin"], "author");
        assert!(s.evidence(&row["source"]).contains(part));
    }
    assert!(
        r["images"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["media"]["title"] == "同光_棚灯")
    );
    assert_eq!(r["images"][0]["label"], "同光点灯，左四版，中五版，右六版");
    let comparison = rows
        .iter()
        .find(|s| s["text"].as_str().unwrap().contains("五版字最深"))
        .expect("the visual comparison that explains the trade-off");
    assert_eq!(comparison["source"]["line"], 219);
    assert_eq!(comparison["kind"], "comparison");
    assert_eq!(comparison["origin"], "author");
    assert!(
        comparison["source"]["section"]
            .as_str()
            .unwrap()
            .starts_with("C07")
    );
    assert!(!r["statements"].to_string().contains("保留本次归档"));
    assert!(
        r["trail"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["label"].as_str().unwrap().contains("出图记录"))
    );
    assert!(
        !rows
            .iter()
            .any(|r| r["text"].as_str().unwrap().contains("六角雪见"))
    );
}

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE"]
fn a_comparison_keeps_the_version_shown_and_the_experiment_which_archived_it() {
    let s = sample();
    let row = s.inspect("山印提灯_第六版/RTest/5/combined.png");
    assert_eq!(row["edition"]["label"], "第六版");
    let photos = row["images"].as_array().unwrap();
    assert_eq!(
        photos[0]["media"]["path"],
        "Art/山印提灯_第六版/RTest/5/combined.png"
    );
    assert!(
        photos[0]["label"]
            .as_str()
            .unwrap()
            .contains("第五版 · 浓墨")
    );
    for (index, name) in [(4, "朱漆"), (5, "浓墨"), (6, "灯火")] {
        let photo = photos
            .iter()
            .find(|p| {
                p["media"]["path"] == format!("Art/山印提灯_第六版/RTest/{index}/combined.png")
            })
            .unwrap();
        assert!(photo["label"].as_str().unwrap().contains(name));
        assert_eq!(photo["source"]["line"], 33);
        assert!(
            s.evidence(&photo["source"])
                .contains("combined.png  396x576")
        );
    }
    assert!(
        !photos
            .iter()
            .any(|p| p["media"]["path"].as_str().unwrap().ends_with("/front.png"))
    );
}

const STONE: &str = "石灯续作_西ノ屋与三角雪見";
const STONE_PATHS: [&str; 8] = [
    "审阅/月窗对照.png",
    "审阅/单灯/13_灯火.png",
    "审阅/通窗对照/13_灯火.png",
    "工程/13_三角雪見/说明.md",
    "工程/13_三角雪見/stone.bbmodel",
    "对照/13_三角雪見/stone.bbmodel",
    "审阅/单灯/13_日光.png",
    "审阅/通窗对照/13_日光.png",
];

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE"]
fn the_unversioned_pair_keeps_both_options_and_the_prototype_caveat() {
    let s = sample();
    let dir = STONE;
    for path in STONE_PATHS {
        let r = s.inspect(&format!("{dir}/{path}"));
        assert_eq!(
            r["guide"],
            format!("Art/{dir}/工程/13_三角雪見/说明.md"),
            "{path}"
        );
        let rows = r["statements"].as_array().unwrap();
        for (kind, part) in [
            ("choice", "0.19 px"),
            ("cost", "白天损失了透景"),
            ("cost", "只能照亮月牙下部"),
            ("limit", "未找到该件实物装有衬片的证据"),
        ] {
            let row = rows
                .iter()
                .find(|r| r["kind"] == kind && r["text"].as_str().unwrap().contains(part))
                .unwrap_or_else(|| panic!("{path} missing {part}"));
            assert!(s.evidence(&row["source"]).contains(part));
        }
        assert!(!r["statements"].to_string().contains("西ノ屋的窗柱"));
        for (folder, label) in [("通窗对照", "通窗对照"), ("单灯", "内衬主稿")] {
            let shot = r["images"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["media"]["path"] == format!("Art/{dir}/审阅/{folder}/13_灯火.png"))
                .unwrap();
            assert_eq!(shot["label"], label);
            assert!(s.evidence(&shot["source"]).contains("stone.bbmodel"));
            let day = r["images"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["media"]["path"] == format!("Art/{dir}/审阅/{folder}/13_日光.png"))
                .expect("paired day shot");
            assert_eq!(day["label"], format!("{label} · 日光"));
            assert!(s.evidence(&day["source"]).contains("通窗对照/13_"));
        }
    }
    let other = s.inspect(&format!("{dir}/审阅/单灯/12_灯火.png"));
    assert!(!other["statements"].to_string().contains("柔光衬片"));
    let unrelated = s.inspect(&format!("{dir}/审阅/十三款同尺.png"));
    assert!(unrelated["guide"].is_null());
    let stone = s.inspect(&format!("{dir}/审阅/单灯/13_灯火.png"));
    let reference = stone["trail"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["label"].as_str().unwrap().contains("产品与原型说明"))
        .expect("original prototype reference");
    assert!(s.evidence(&reference["source"]).contains("itemDetail.html"));
    assert!(!stone["images"].to_string().contains("https://"));
}

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE"]
fn all_sample_citations_match_the_original_file_digest_and_physical_line() {
    let s = sample();
    let root = fs::canonicalize(std::env::var_os("MOHENG_ART_SAMPLE").unwrap()).unwrap();
    let mut entries = vec!["山印提灯_第六版/预览/同光_点灯.png".to_owned()];
    for suffix in ["", "_第二版", "_第三版", "_第四版", "_第五版", "_第六版"] {
        entries.push(format!("山印提灯{suffix}/说明.md"));
    }
    let rerenders = "山印提灯_第六版/RTest/5";
    for file in fs::read_dir(root.join(rerenders)).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".png") {
            entries.push(format!("{rerenders}/{name}"));
        }
    }
    entries.extend(STONE_PATHS.map(|path| format!("{STONE}/{path}")));
    assert!(entries.len() >= 45);
    let mut seen = std::collections::BTreeMap::new();
    for path in &entries {
        let page = s.inspect(path);
        assert_eq!(page["subject"], format!("Art/{path}"));
        if path.starts_with(rerenders) {
            let photo = &page["images"][0];
            assert!(photo["label"].as_str().unwrap().contains("第五版 · 浓墨"));
            assert_eq!(photo["media"]["path"], page["subject"]);
        }
        for key in ["statements", "images", "trail"] {
            for item in page[key].as_array().unwrap() {
                let src = &item["source"];
                if src.is_null() && key == "images" {
                    continue;
                }
                let proof = src["proof"].as_str().unwrap().to_owned();
                let file = src["file"].as_str().unwrap();
                let n = src["line"].as_u64().unwrap() as usize;
                let version = src["version"].as_str().unwrap();
                let target = (file.to_owned(), n, version.to_owned());
                if let Some(previous) = seen.get(&proof) {
                    assert_eq!(previous, &target, "{proof}");
                    continue;
                }
                let original = root
                    .join(file.strip_prefix("Art/").unwrap())
                    .canonicalize()
                    .unwrap();
                assert!(original.starts_with(&root));
                let text = fs::read_to_string(original).unwrap();
                assert_eq!(
                    blake3::hash(text.as_bytes()).to_hex().as_str(),
                    version,
                    "{file}"
                );
                let line = text.lines().nth(n - 1).unwrap();
                let output = s.evidence(src);
                assert!(output.starts_with(&format!("{file}:{n}\nBLAKE3 {version}\n")));
                let expected = format!("> {n}  {line}");
                assert!(output.lines().any(|l| l == expected), "{proof} {file}:{n}");
                seen.insert(proof, target);
            }
        }
    }
    assert!(seen.len() >= 125);
    eprintln!("{} views, {} unique citations", entries.len(), seen.len());
}

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE"]
fn facts_come_from_real_texture_bytes_and_the_model_specific_audit() {
    let s = sample();
    let lamp = s.inspect("山印提灯_第六版/预览/同光_点灯.png");
    let normal = &lamp["materials"]["maps"][1];
    assert_eq!(normal["base"]["rgb"], 0);
    assert_eq!(normal["base"]["alpha"], 12001);
    assert_eq!(normal["component"]["identical"], true);
    assert_eq!(lamp["comparisons"], 30);
    let stone = s.inspect("石灯续作_西ノ屋与三角雪見/审阅/月窗对照.png");
    let facts: Vec<_> = stone["statements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["origin"] == "file")
        .collect();
    assert_eq!(facts.len(), 2);
    for (r, label, has_screen) in [
        (&facts[0], "通窗对照", false),
        (&facts[1], "内衬主稿", true),
    ] {
        assert_eq!(r["kind"], "observed");
        let body = r["text"].as_str().unwrap();
        assert!(body.contains(label) && body.contains("灯芯"));
        assert_eq!(body.contains("月窗内衬"), has_screen);
        let src = &r["source"];
        assert!(src["file"].as_str().unwrap().ends_with("核验/校稿.json"));
        let quote = s.evidence(src);
        assert_eq!(quote.contains("月窗内衬"), has_screen);
        assert!(quote.contains("灯芯"));
    }
    assert!(
        !stone["statements"]
            .to_string()
            .contains("主稿 · 通窗对照 · 原稿")
    );
}

#[test]
fn no_match_no_claim_and_a_moved_record_keeps_its_proof() {
    let s = Studio::new();
    s.write("甲/逐光.png", "sample");
    s.write("甲/说明.md", "# 甲\n\n![光](逐光.png)\n\n决定留下光斑。\n");
    s.write("乙/逐光.png", "sample");
    s.write("乙/说明.md", "# 乙\n\n决定留下云层。\n");
    let root = s.0.path().join("work");
    s.index(&root);
    assert!(
        s.inspect("乙/逐光.png")["statements"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let r = s.inspect("甲/逐光.png");
    let src = &r["statements"][0]["source"];
    fs::rename(root.join("甲/说明.md"), root.join("甲/决定.md")).unwrap();
    assert!(s.evidence(src).contains("Art/甲/决定.md:5"));
    fs::rename(root.join("甲/逐光.png"), root.join("甲/改名.png")).unwrap();
    assert_eq!(
        s.inspect("甲/改名.png")["statements"][0]["source"]["proof"],
        src["proof"]
    );
    s.write("甲/逐光.png", "new");
    assert!(
        s.inspect("甲/逐光.png")["statements"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.ok(&["--lineage-clear"]);
    assert!(
        !s.run(&["--lineage-proof", src["proof"].as_str().unwrap()])
            .status
            .success()
    );
}

#[test]
fn unnumbered_picture_cannot_inherit_other_works_in_a_shared_article() {
    let s = Studio::new();
    s.write("库存/甲.png", "one");
    s.write("库存/乙.png", "two");
    s.write("作品.md","# 作品集\n\n## 甲\n\n![甲](库存/甲.png)\n\n保留白底。\n\n## 乙\n\n![乙](库存/乙.png)\n\n保留红底。\n\n**AI 推测**\n\n之所以保留红底，是为了赢得注意。\n\n## 附录\n\n决定保留计数表。\n");
    s.index(&s.0.path().join("work"));
    let r = s.inspect("库存/乙.png");
    let rows = r["statements"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|v| v["text"] == "保留红底。" && v["origin"] == "author")
    );
    assert!(
        rows.iter()
            .any(|v| v["text"].as_str().unwrap().contains("赢得注意") && v["origin"] == "ai")
    );
    assert!(!r["statements"].to_string().contains("白底"));
    assert!(!r["statements"].to_string().contains("计数表"));
    assert_eq!(r["images"].as_array().unwrap().len(), 1);
}

#[test]
fn proposals_ai_comments_and_claimed_measurements_do_not_become_decisions() {
    let s = Studio::new();
    s.write("桥/说明.md","# 桥\n\n## 作者判断\n为了让人看清桥墩，决定保留暖光。\n\n## 尚未确认\n决定采用船形桥墩。\n\n## AI 辅助分析\n选择了金色作为主题。\n\n### 假说\n过去决定保留竹索。\n\n## 制作记录\n还没决定采用钢架。\n\n**AI 推测**　保留石拱可能是为了纪念旧城。\n\n## 文件事实\n底稿沿用旧纹理。\n\n## 作者判断\n保留无灯方案。\n");
    s.index(&s.0.path().join("work"));
    let r = s.inspect("桥/说明.md");
    let rows = r["statements"].as_array().unwrap();
    let by = |s: &str| {
        rows.iter()
            .find(|r| r["text"].as_str().unwrap().contains(s))
            .map(|r| r["origin"].as_str().unwrap())
    };
    for term in ["暖光", "无灯"] {
        assert_eq!(by(term), Some("author"));
    }
    for term in ["金色", "竹索", "纪念"] {
        assert_eq!(by(term), Some("ai"), "{term}");
    }
    for term in ["船形", "钢架"] {
        assert_eq!(by(term), Some("uncertain"), "{term}");
    }
    assert_eq!(by("旧纹理"), Some("record"));
    assert!(rows.iter().all(|r| r["origin"] != "file"));
}

#[test]
fn a_single_illustration_does_not_import_other_chapters_or_deleted_references() {
    let s = Studio::new();
    s.write("模型/屋顶.png", "roof");
    s.write("模型/正门.png", "door");
    s.write("模型/后门.png", "back");
    s.write("日记.md","# 施工笔记\n\n## 屋顶\n为了采光，保留天窗。\n\n![测试](模型/屋顶.png)\n\n## 房门\n决定保留青铜把手。\n\n## 门框\n代价是通道变窄。\n");
    s.write("作废.md","# 临时说明\n\n> ![已弃](模型/后门.png)\n\n~~![旧版](模型/正门.png)~~\n\n决定采用彩色门把手。\n");
    s.index(&s.0.path().join("work"));
    let roof = s.inspect("模型/屋顶.png");
    assert!(roof["statements"].to_string().contains("保留天窗"));
    assert!(!roof["statements"].to_string().contains("门把手"));
    assert!(!roof["statements"].to_string().contains("青铜把手"));
    assert!(!roof["statements"].to_string().contains("通道"));
    for doc in ["模型/正门.png", "模型/后门.png"] {
        let r = s.inspect(doc);
        assert!(r["statements"].as_array().unwrap().is_empty(), "{doc}");
        assert!(r["guide"].is_null(), "{doc}");
    }
}

#[test]
fn long_ledgers_are_bounded_after_finding_the_relevant_chapter() {
    let s = Studio::new();
    s.write("星.png", "a");
    let many = (0..600)
        .map(|i| format!("决定保留第{i}种旧设计。\n"))
        .collect::<String>();
    s.write(
        "图册.md",
        &format!("# 图册\n## 旧稿\n{many}\n## 星\n![星空](星.png)\n\n决定保留银色星芒。\n"),
    );
    s.index(&s.0.path().join("work"));
    let whole = s.inspect("图册.md");
    assert!(whole["statements"].as_array().unwrap().len() <= 256);
    assert_eq!(whole["truncated"], true);
    let single = s.inspect("星.png");
    assert_eq!(single["statements"].as_array().unwrap().len(), 1);
    assert_eq!(single["statements"][0]["text"], "决定保留银色星芒。");
    assert_eq!(single["truncated"], false);
}
