//! Opt-in acceptance against the unmodified six-edition art sample. Only
//! the temporary test home receives an index. No project scripts are run.
use serde_json::Value;
use std::{collections::BTreeSet, env, fs, path::PathBuf, process::Command};

fn index(v: &Value) -> usize {
    v.as_u64().unwrap() as usize
}

#[test]
#[ignore = "requires MOHENG_ART_SAMPLE pointing to the six-edition 美术小样 corpus"]
fn lantern_editions_studies_and_both_sides_of_the_merge() {
    let tmp = tempfile::tempdir().unwrap();
    let art = PathBuf::from(env::var_os("MOHENG_ART_SAMPLE").expect("set MOHENG_ART_SAMPLE"));
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .env("HOME", tmp.path())
            .env("XDG_DATA_HOME", tmp.path().join("data"))
            .env("XDG_CACHE_HOME", tmp.path().join("cache"))
            .current_dir(tmp.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let json = |args: &[&str]| serde_json::from_str::<Value>(&run(args)).unwrap();
    run(&["--lineage-index", &format!("Art={}", art.display())]);
    let m = json(&["--overview", "Art", "--json"]);
    let works = m["works"].as_array().unwrap();
    let books: Vec<_> = m["evolutions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| works[index(&b["work"])]["identity"]["work_title"] == "山印提灯")
        .collect();
    let [book] = books.as_slice() else {
        panic!("expected one family")
    };
    let work = &works[index(&book["work"])];
    let versions = work["identity"]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 6);
    assert_eq!(work["files"], 42);
    let stages = book["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 6);
    let mut files = BTreeSet::new();
    for (i, name) in ["山印提灯", "檐下", "墨染", "朱漆", "浓墨", "灯火"]
        .into_iter()
        .enumerate()
    {
        let s = &stages[i];
        assert_eq!(s["name"], name);
        let v = &versions[i];
        assert_eq!(v["files"].as_array().unwrap().len(), 7);
        let guide = work["carriers"][index(&s["guide"])]["path"]
            .as_str()
            .unwrap();
        assert_eq!(guide, v["guide"]);
        assert!(files.insert(guide));
        let prefix = guide.strip_suffix("说明.md").unwrap();
        let picture = &m["media"][index(&s["cover"])];
        assert!(picture["path"].as_str().unwrap().starts_with(prefix));
        assert_eq!(picture["kind"], "image");
        let before = files.len() - 1;
        for group in s["groups"].as_array().unwrap() {
            for t in group["items"].as_array().unwrap() {
                let file = &works[index(&t["work"])]["carriers"][index(&t["carrier"])];
                let path = file["path"].as_str().unwrap();
                assert!(path.starts_with(prefix) && files.insert(path), "{path}");
                if !t["media"].is_null() {
                    assert_eq!(m["media"][index(&t["media"])]["path"], path);
                }
            }
        }
        assert_eq!(files.len() - before, [12, 27, 25, 25, 54, 116][i]);
    }
    assert_eq!(files.len(), 259);
    let last = &stages[5];
    let cmp = &last["comparisons"][0];
    assert_eq!(cmp["editions"], serde_json::json!([3, 4, 5]));
    let frames = cmp["rows"].as_array().unwrap();
    assert_eq!(frames.len(), 30);
    let mut renders = BTreeSet::new();
    let mut settings = BTreeSet::new();
    for row in frames {
        assert!(settings.insert(index(&row["record"]["line"])));
        assert!(row["record"]["caption"].is_string());
        if row["name"] == "b-3.01.png" {
            let record = &row["record"];
            assert_eq!(record["caption"], "夜景 · 辉光 3.01 · 发光 3");
            let proof = run(&["--lineage-proof", record["proof"].as_str().unwrap()]);
            assert!(proof.contains("RTest/出图记录.txt:26") && proof.contains("--bloom 3.01"));
        }
        for (i, k) in row["media"].as_array().unwrap().iter().enumerate() {
            let path = m["media"][index(k)]["path"].as_str().unwrap();
            assert!(files.contains(path) && renders.insert(path));
            assert_eq!(
                path,
                format!(
                    "Art/山印提灯_第六版/RTest/{}/{}",
                    i + 4,
                    row["name"].as_str().unwrap()
                )
            );
        }
    }
    assert_eq!(renders.len(), 90);
    let edges = book["links"].as_array().unwrap();
    assert_eq!(edges.len(), 8);
    assert_eq!(
        edges
            .iter()
            .filter(|e| e["relation"].is_null() && e["label"] == "对照")
            .count(),
        3
    );
    let doc = "Art/山印提灯_第六版/说明.md";
    let source = fs::read_to_string(art.join("山印提灯_第六版/说明.md")).unwrap();
    let local = json(&["--identity", doc, "--fragment", "L5", "--json"]);
    let inputs = local["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 2);
    let mut proofs = BTreeSet::new();
    for (from, part, title) in [
        (3, "底本", "第四版朱漆"),
        (4, "法线图的 Alpha 高度通道", "第五版浓墨"),
    ] {
        let link = edges
            .iter()
            .find(|e| e["from"] == from && e["to"] == 5)
            .unwrap();
        assert_eq!(link["label"], part);
        let rel = &m["relations"][index(&link["relation"])];
        assert_eq!(rel["from"], versions[from]["guide"]);
        assert_eq!(rel["to"], doc);
        let ev = &rel["evidence"][0];
        assert_eq!(ev["line"], 5);
        assert_eq!(ev["quote"], source.lines().nth(4).unwrap());
        let span = &ev["evidence_span"];
        assert!(source[index(&span[0])..index(&span[1])].contains(title));
        let proof = link["proof"].as_str().unwrap();
        assert!(proofs.insert(proof));
        assert!(inputs.iter().any(|e| e["evidence"][0]["key"] == proof));
        let text = run(&["--lineage-proof", proof]);
        assert!(text.contains(&format!("{title} · {part}")) && text.contains("> 5  "));
    }
    let audit = json(&["--identity", doc, "--materials", "--json"]);
    let maps = &audit["maps"];
    assert_eq!(maps[0]["base"]["identical"], true);
    assert_eq!(maps[0]["component"]["identical"], true);
    assert_eq!(maps[1]["size"], serde_json::json!([128, 128]));
    assert_eq!(maps[1]["base"]["rgb"], 0);
    assert_eq!(maps[1]["base"]["alpha"], 12001);
    assert_eq!(maps[1]["component"]["identical"], true);
    assert_eq!(maps[2]["base"]["identical"], true);
    assert_eq!(maps[2]["component"]["alpha"], 7793);
}
