//! Only temporary, explicitly selected roots are visible to the CLI.
use serde_json::Value;
use std::{fs, os::unix::fs::symlink, path::PathBuf, process::Command};

struct Group(tempfile::TempDir);
impl Group {
    fn new() -> Self {
        let g = Self(tempfile::tempdir().unwrap());
        for dir in ["Study", "Film"] {
            fs::create_dir(g.path(dir)).unwrap();
        }
        g
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }
    fn write(&self, name: &str, body: &str) {
        fs::write(self.path(name), body).unwrap();
    }
    fn run(&self, args: &[&str], ok: bool) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(self.0.path())
            .env("HOME", self.0.path())
            .env("XDG_DATA_HOME", self.path("data"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), ok, "{args:?} {result:?}");
        String::from_utf8(if ok { result.stdout } else { result.stderr })
            .unwrap()
            .trim()
            .to_owned()
    }
    fn index(&self) {
        self.run(&["--lineage-index", "Study", "Film"], true);
    }
    fn query(&self, subject: &str) -> Value {
        serde_json::from_str(&self.run(&["--lineage", subject, "--depth", "2", "--json"], true))
            .unwrap()
    }
}

#[test]
fn one_sentence_can_name_a_base_and_one_imported_channel() {
    let g = Group::new();
    g.write("Film/base.md", "# 朱漆");
    g.write("Film/ink.md", "# 浓墨");
    let statement = "第六版以[第四版朱漆](base.md)为底，只把法线图的 Alpha 高度通道换成[第五版浓墨](ink.md)的高度。灯纸发光保留。";
    g.write(
        "Film/result.md",
        &format!("# 灯火\n\n## 取舍\n\n{statement}"),
    );
    g.index();
    let result = g.query("Film/result.md");
    let edges = result["upstream"].as_array().unwrap();
    assert_eq!(edges.len(), 2);
    let mut keys = Vec::new();
    for (path, verb, part, label) in [
        ("Film/base.md", "basis", "底本", "第四版朱漆"),
        (
            "Film/ink.md",
            "adopted",
            "法线图的 Alpha 高度通道",
            "第五版浓墨",
        ),
    ] {
        let e = edges.iter().find(|r| r["from"]["id"] == path).unwrap();
        assert_eq!(e["kind"], verb);
        let ev = &e["evidence"][0];
        assert_eq!(ev["line"], 5);
        assert_eq!(ev["quote"], statement);
        assert_eq!(ev["contribution"], part);
        let k = ev["key"].as_str().unwrap();
        keys.push(k);
        let proof = g.run(&["--lineage-proof", k], true);
        assert!(proof.contains(&format!("{label} · {part}")));
        assert!(proof.contains(&format!("> 5  {statement}")));
        assert_eq!(g.query(path)["downstream"][0]["evidence"][0], *ev);
    }
    assert_ne!(keys[0], keys[1]);
    for text in [
        "计划以[四](base.md)为底，只把高度换成[五](ink.md)的高度。",
        "没有以[四](base.md)为底，只把高度换成[五](ink.md)的高度。",
        "以[四](base.md)为底，只把高度换成[五](ink.md)的高度吗？",
        "参考图 [四](base.md) 和 [五](ink.md) 的高度。",
        "以[四](base.md)为底，考虑把高度换成[五](ink.md)的高度。",
    ] {
        g.write("Film/result.md", text);
        assert_eq!(
            g.query("Film/result.md")["upstream"],
            serde_json::json!([]),
            "{text}"
        );
    }
    for key in keys {
        g.run(&["--lineage-proof", key], false);
    }
}

#[test]
fn trace_both_ways_and_reopen_only_matching_proof() {
    let g = Group::new();
    g.write("Study/idea.md", "原始分镜");
    let statement = "采用了[分镜原稿](../Study/idea.md)。";
    let version = format!("# 整曲试映\n\n{statement}\n\n时长说明");
    g.write("Film/final.md", &version);
    g.write("Film/show.md", "基于[试映](final.md)。");
    g.index();

    let chain = g.query("分镜原稿");
    assert_eq!(chain["subject"], "Study/idea.md");
    let steps = chain["downstream"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["kind"], "adopted");
    assert_eq!(steps[0]["to"]["id"], "Film/final.md");
    assert_eq!(steps[1]["hop"], 2);
    assert_eq!(steps[1]["from"]["id"], "Film/final.md");
    assert_eq!(steps[1]["to"]["id"], "Film/show.md");
    let reverse = g.query("Film/final.md");
    assert_eq!(reverse["upstream"][0], steps[0]);
    let proof = &steps[0]["evidence"][0];
    assert_eq!(proof["file"], "Film/final.md");
    assert_eq!(proof["line"], 3);
    assert_eq!(proof["quote"], statement);
    assert_eq!(
        proof["version"],
        blake3::hash(version.as_bytes()).to_hex().as_str()
    );
    let key = proof["key"].as_str().unwrap();
    let raw = g.run(&["--lineage-proof", key], true);
    assert!(raw.contains(statement) && raw.contains("时长说明"));
    g.write("Film/final.md", "未采用[分镜原稿](../Study/idea.md)。");
    g.run(&["--lineage-proof", key], false);
    assert_eq!(
        g.query("Study/idea.md")["downstream"],
        serde_json::json!([])
    );
}

#[test]
fn mentions_and_ambiguous_labels_do_not_prove_adoption() {
    let g = Group::new();
    g.write("Study/a.md", "甲");
    g.write("Study/b.md", "乙");
    g.write(
        "Film/notes.md",
        "提到 Study。\n\n[草图](../Study/a.md)\n\n[草图](../Study/b.md)",
    );
    g.index();
    let r = g.query("Film/notes.md");
    assert!(r["upstream"].as_array().unwrap().is_empty());
    assert!(r["downstream"].as_array().unwrap().is_empty());
    let clues = r["clues"].as_array().unwrap();
    assert!(
        clues
            .iter()
            .any(|s| s["kind"] == "mention" && s["from"]["id"] == "Study")
    );
    assert_eq!(clues.iter().filter(|s| s["kind"] == "reference").count(), 2);
    let error = g.run(&["--lineage", "草图"], false);
    assert!(error.contains("Study/a.md") && error.contains("Study/b.md"));
}

#[test]
fn rename_relocates_excerpt_and_deleted_witness_disappears() {
    let g = Group::new();
    let old = g.path("Study/a.md");
    g.write("Study/a.md", "原始分镜");
    g.write("Film/b.md", "采用[底稿](../Study/a.md)");
    let id = g.run(&["--capture", "Study/a.md", "原始分镜"], true);
    g.index();
    let name = format!("@{id}");
    assert_eq!(g.query(&name)["subject"], "Study/a.md");
    let supports_birth = fs::metadata(&old).unwrap().created().is_ok();
    fs::rename(&old, g.path("Study/moved.md")).unwrap();
    if supports_birth {
        let r = g.query(&name);
        assert_eq!(r["subject"], "Study/moved.md");
        assert_eq!(r["downstream"][0]["to"]["id"], "Film/b.md");
    }
    fs::remove_file(g.path("Film/b.md")).unwrap();
    assert!(
        g.query("Study/moved.md")["downstream"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn scope_is_explicit_replaceable_and_clearable() {
    let g = Group::new();
    g.write("Study/a.md", "保留原文");
    g.write("Film/b.md", "普通文本");
    g.write("Film/.hidden.md", "私有");
    g.write("private.md", "私有");
    symlink(g.path("private.md"), g.path("Film/link.md")).unwrap();
    g.run(&["--lineage", "Study/a.md"], false);
    g.index();
    for invalid in ["Film/.hidden.md", "Film/link.md", "private.md"] {
        g.run(&["--lineage", invalid], false);
    }
    g.run(&["--lineage-index", "Study", "Duplicate=Study"], false);
    g.run(&["--lineage-index", "A=Study", "A=Film"], false);
    assert_eq!(g.query("Film/b.md")["subject"], "Film/b.md");
    g.run(&["--lineage-index", "Study"], true);
    g.run(&["--lineage", "Film/b.md"], false);
    g.run(&["--lineage-clear"], true);
    g.run(&["--lineage", "Study/a.md"], false);
    assert_eq!(
        fs::read_to_string(g.path("Study/a.md")).unwrap(),
        "保留原文"
    );
}

#[test]
fn long_evidence_is_recoverable_and_cycles_stop() {
    let g = Group::new();
    let row = format!("{}采用了[试映](../Film/b.md)。", "说明。".repeat(180));
    g.write("Study/a.md", &row);
    g.write("Film/b.md", "基于[草案](../Study/a.md)。");
    g.index();
    let r: Value =
        serde_json::from_str(&g.run(&["--lineage", "Film/b.md", "--depth", "4", "--json"], true))
            .unwrap();
    assert_eq!(r["upstream"].as_array().unwrap().len(), 1);
    assert_eq!(r["downstream"].as_array().unwrap().len(), 1);
    let evidence = &r["downstream"][0]["evidence"][0];
    assert_eq!(evidence["truncated"], true);
    let proof = g.run(
        &["--lineage-proof", evidence["key"].as_str().unwrap()],
        true,
    );
    assert!(proof.contains(&row));
}
