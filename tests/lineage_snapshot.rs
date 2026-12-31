//! Opt-in offline acceptance. Supply only the frozen v14 snapshot directory.
//! Every CLI call runs in the same temporary data home, never the desktop index.
use serde_json::Value;
use std::{env, fs, path::PathBuf, process::Command};

fn indexed_snapshot() -> (PathBuf, impl Fn(&[&str]) -> String) {
    let root = PathBuf::from(env::var_os("MOHENG_V14_SNAPSHOT").expect("set MOHENG_V14_SNAPSHOT"))
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let cwd = root.clone();
    let run = move |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(&cwd)
            .env("HOME", temp.path())
            .env("XDG_DATA_HOME", temp.path().join("data"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    println!(
        "{}",
        run(&["--lineage-index", "Kairo", "Arualis", "NextKDE"])
    );
    (root, run)
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT with the local v14 frozen corpus"]
fn frozen_lineage() {
    let (root, run) = indexed_snapshot();
    let query = |id: &str| -> Value {
        let r: Value =
            serde_json::from_str(&run(&["--lineage", id, "--depth", "2", "--json"])).unwrap();
        for direction in ["upstream", "downstream", "clues"] {
            for edge in r[direction].as_array().unwrap() {
                let facts = edge["evidence"].as_array().unwrap();
                assert!(!facts.is_empty());
                for evidence in facts {
                    let file = evidence["file"].as_str().unwrap();
                    let text = fs::read_to_string(root.join(file)).unwrap();
                    let line = evidence["line"].as_u64().unwrap() as usize;
                    assert_eq!(
                        evidence["version"],
                        blake3::hash(text.as_bytes()).to_hex().as_str()
                    );
                    let original = text.lines().nth(line - 1).unwrap();
                    let quote = evidence["quote"].as_str().unwrap();
                    assert_eq!(
                        quote,
                        original.chars().take(350).collect::<String>(),
                        "{file}:{line}"
                    );
                    assert_eq!(evidence["truncated"], original.len() > quote.len());
                }
            }
        }
        r
    };
    let film = query("整曲试映 V01");
    assert_eq!(film["subject"], "Kairo/finale-v01.md");
    let shot = query("第 20 镜 V04");
    let used = &shot["downstream"][0];
    assert_eq!(used["kind"], "adopted");
    assert_eq!(used["from"]["status"], "仅有记录");
    assert_eq!(used["to"]["id"], film["subject"]);
    assert_eq!(used, &film["upstream"][0]);
    let proof = &used["evidence"][0];
    assert_eq!(proof["line"], 20);
    let verified = run(&["--lineage-proof", proof["key"].as_str().unwrap()]);
    assert!(
        verified.contains("04:09.50 至 04:40") && verified.contains("这一段沿用已经合成的双语 V04")
    );
    assert!(
        query("Kairo/journey-v.md")["downstream"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let spectrum = query("Kairo/lite-alignment/probability/spectrum.rs");
    for (name, line) in [("resonator", 4), ("transfer", 6)] {
        let id = format!("Arualis/src/dsp/{name}.rs");
        let edge = spectrum["upstream"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["from"]["id"] == id)
            .unwrap();
        assert_eq!(edge["kind"], "read");
        assert_eq!(edge["evidence"][0]["line"], line);
        assert!(query(&id)["downstream"].as_array().unwrap().contains(edge));
    }
    let colors = query("Kairo/chapter_colors.py");
    let steps = &colors["downstream"];
    assert_eq!(steps[0]["kind"], "write");
    assert_eq!(steps[0]["evidence"][0]["line"], 31);
    assert_eq!(steps[0]["to"]["status"], "未收录");
    assert_eq!(
        steps[0]["to"]["id"],
        "Arualis/src/visual/chapter_colors.json"
    );
    assert_eq!(steps[1]["hop"], 2);
    assert_eq!(steps[1]["from"], steps[0]["to"]);
    assert_eq!(steps[1]["to"]["id"], "Arualis/src/visual/kairo.rs");
    assert_eq!(steps[1]["evidence"][0]["line"], 17);

    let templates = query("Arualis/src/streaming/lite/templates.rs");
    let source = "Kairo/lite-alignment/probability/export_lite.py";
    for kind in ["generated", "write"] {
        assert!(
            templates["upstream"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["from"]["id"] == source && s["kind"] == kind)
        );
    }
    assert!(
        templates["downstream"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |s| s["to"]["id"] == "Arualis/src/streaming/lite/features.rs"
                    && s["kind"] == "read"
            )
    );
    let next = query("NextKDE/GIT.md");
    assert!(next["clues"].as_array().unwrap().iter().any(|s| {
        s["kind"] == "mention"
            && s["from"]["id"] == "Arualis"
            && s["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["line"] == 7)
    }));
    assert!(next["upstream"].as_array().unwrap().is_empty());
}

#[test]
#[ignore = "requires MOHENG_V14_SNAPSHOT with the local v14 frozen corpus"]
fn frozen_identity() {
    let (root, run) = indexed_snapshot();
    let query =
        |id: &str| -> Value { serde_json::from_str(&run(&["--identity", id, "--json"])).unwrap() };
    let fourth = &query("Kairo/journey-iv.md")["identity"];
    let fifth = &query("Kairo/journey-v.md")["identity"];
    assert_eq!(fifth["work_title"], "你看，梅莉");
    assert_eq!(fourth["work_id"], fifth["work_id"]);
    assert_ne!(fourth["version_id"], fifth["version_id"]);
    assert_ne!(fourth["file_id"], fifth["file_id"]);
    let verses = &query("Kairo/verses-iv.md")["identity"];
    assert_eq!(verses["version_label"], fourth["version_label"]);
    assert_eq!(verses["versions"].as_array().unwrap().len(), 4);
    assert_ne!(fourth["work_id"], verses["work_id"]);
    assert_ne!(
        query("Kairo/archive-ii.md")["identity"]["work_id"],
        query("Kairo/archive-iii.md")["identity"]["work_id"]
    );
    let drafts = fifth["versions"].as_array().unwrap();
    assert_eq!(
        drafts
            .iter()
            .map(|v| v["label"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["初稿", "第二稿", "第三稿", "第四稿", "第五稿"]
    );
    assert_eq!(drafts[3]["id"], fourth["version_id"]);
    assert_eq!(drafts[4]["id"], fifth["version_id"]);
    assert_eq!(drafts[4]["files"][0], fifth["path"]);
    let first = run(&["--lineage-proof", drafts[0]["proof"].as_str().unwrap()]);
    assert!(first.contains("[初稿](journey.md)"));

    let path = "Kairo/finale-v01.md";
    let film = query("整曲试映 V01");
    let identity = &film["identity"];
    assert_eq!(identity["path"], path);
    assert_eq!(identity["version_label"], "V01");
    let board = &query("Kairo/finale.md")["identity"];
    assert_eq!(board["version_label"], "第一版");
    assert_ne!(board["work_id"], identity["work_id"]);
    let text = fs::read_to_string(root.join(path)).unwrap();
    let original = text.lines().nth(19).unwrap();
    assert_eq!(
        identity["revision"],
        blake3::hash(text.as_bytes()).to_hex().as_str()
    );
    let clip = film["fragments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "timed" && f["line"] == 20)
        .unwrap();
    for key in ["file_id", "version_id", "revision"] {
        assert_eq!(clip[key], identity[key]);
    }
    assert_eq!(clip["end_line"], 20);
    assert_eq!(clip["start_ms"], 249_500);
    assert_eq!(clip["end_ms"], 280_000);
    let start = clip["start"].as_u64().unwrap() as usize;
    let end = clip["end"].as_u64().unwrap() as usize;
    assert_eq!(&text[start..end], original);

    // Only the adoption at line 20 remains when focusing the timed fragment.
    assert!(
        film["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["evidence"][0]["line"] == 5)
    );
    let focused: Value = serde_json::from_str(&run(&[
        "--identity",
        path,
        "--fragment",
        clip["id"].as_str().unwrap(),
        "--json",
    ]))
    .unwrap();
    assert_eq!(focused["selected"], clip["id"]);
    let line_focus: Value =
        serde_json::from_str(&run(&["--identity", path, "--fragment", "L20", "--json"])).unwrap();
    assert_eq!(line_focus, focused);
    assert_eq!(focused["inputs"].as_array().unwrap().len(), 1);
    let input = &focused["inputs"][0];
    assert!(
        input["local_fragments"]
            .as_array()
            .unwrap()
            .contains(&clip["id"])
    );
    assert_eq!(input["relation"], "文档记录采用");
    let evidence = &input["evidence"][0];
    assert_eq!(evidence["file"], path);
    assert_eq!(evidence["line"], 20);
    assert_eq!(evidence["version"], clip["revision"]);
    assert_eq!(evidence["quote"], original);
    let proof = run(&["--lineage-proof", evidence["key"].as_str().unwrap()]);
    assert!(proof.contains(&format!("> 20  {original}")));

    // The external shot is a record. Its adoption points back to the text fragment.
    let shot = query("第 20 镜 V04");
    let record = &shot["identity"];
    assert_eq!(record["status"], "仅有记录");
    assert_eq!(record["work_title"], "第 20 镜");
    assert_eq!(record["version_label"], "V04");
    assert_eq!(record["file_id"], input["target"]["file_id"]);
    assert_eq!(record["version_id"], input["target"]["version_id"]);
    assert!(record["revision"].is_null());
    assert!(shot["fragments"].as_array().unwrap().is_empty());
    let log = &query("第 20 镜 V04 动作记录")["identity"];
    assert_eq!(log["work_id"], record["work_id"]);
    assert_eq!(log["version_id"], record["version_id"]);
    assert_ne!(log["file_id"], record["file_id"]);
    let versions = record["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 4);
    assert_eq!(versions[3]["id"], record["version_id"]);
    assert_eq!(versions[3]["files"].as_array().unwrap().len(), 2);
    let used = shot["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["target"]["path"] == path)
        .unwrap();
    assert_eq!(used["target"]["version_id"], identity["version_id"]);
    assert_eq!(used["target_fragment"], clip["id"]);
    assert_eq!(used["evidence"][0]["key"], evidence["key"]);
}
