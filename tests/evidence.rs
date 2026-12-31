use std::{fs, process::Command};

#[test]
fn trace_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |args: &[&str], success: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(tmp.path())
            .env("XDG_DATA_HOME", tmp.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    let old = tmp.path().join("old.md");
    let new = tmp.path().join("new.md");
    let quote = "同一段话在这里出现。";
    fs::write(&old, quote).unwrap();
    let id = run(&["--capture", "old.md", quote], true);
    let id = id.trim();
    assert!(run(&["--evidence"], true).contains(id));
    assert!(run(&["--trace", id], true).contains("版本一致"));
    fs::rename(&old, &new).unwrap();
    assert!(run(&["--trace", id], false).contains(quote));
    fs::write(&new, format!("# 标题\n\n{quote}")).unwrap();
    assert!(run(&["--trace", id, "new.md"], true).contains("第 3 行"));
    fs::write(&new, format!("{quote}\n\n{quote}\n")).unwrap();
    run(&["--capture", "new.md", quote], false);
    assert!(run(&["--trace", id, "new.md"], false).contains("2 个候选"));
    fs::write(&new, "").unwrap();
    assert!(run(&["--trace", id, "new.md"], false).contains("未找回"));
}
