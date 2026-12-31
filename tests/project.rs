use std::{fs, os::unix::fs::symlink, process::Command};
struct Fixture(tempfile::TempDir);
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("project")).unwrap();
        Self(dir)
    }
    fn path(&self, p: &str) -> std::path::PathBuf {
        self.0.path().join("project").join(p)
    }
    fn run(&self, args: &[&str], success: bool) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_moheng"))
            .current_dir(self.path(""))
            .env("XDG_DATA_HOME", self.0.path().join("data"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{result:?}");
        String::from_utf8(if success {
            result.stdout
        } else {
            result.stderr
        })
        .unwrap()
        .trim()
        .to_string()
    }
}
#[test]
fn rename_edit_reuse_and_graph() {
    let f = Fixture::new();
    fs::write(f.path("a b.md"), "# 初稿\n\n保留原句").unwrap();
    fs::write(
        f.path("引用.md"),
        "[依据](a%20b.md#初稿)\n\n`[伪链接](c.md)`",
    )
    .unwrap();
    fs::write(f.path("c.md"), "普通").unwrap();
    fs::write(f.path("../private.md"), "私有内容").unwrap();
    symlink(f.path("../private.md"), f.path("private.md")).unwrap();
    assert_eq!(f.run(&["--index", "."], true), "docs 3\ndeps 1");
    let id = f.run(&["--capture", "a b.md", "保留原句"], true);
    fs::create_dir(f.path("归档")).unwrap();
    fs::rename(f.path("a b.md"), f.path("归档/新.markdown")).unwrap();
    fs::write(f.path("归档/新.markdown"), "增加正文\n# 初稿\n\n保留原句").unwrap();
    let trace = f.run(&["--trace", &id], true);
    assert!(
        trace.contains("归档/新.markdown") && trace.contains("第 4 行") && trace.contains("被引用"),
        "{trace}"
    );
    assert!(
        f.run(&["--related", "引用.md"], true)
            .contains("归档/新.markdown")
    );
    fs::write(f.path("a b.md"), "旧路径新文件").unwrap();
    assert!(f.run(&["--trace", &id], true).contains("归档/新.markdown"));
    assert_eq!(
        f.run(&["--search", ".", "保留原句"], true),
        "\"归档/新.markdown\""
    );
    assert!(f.run(&["--search", ".", "私有内容"], true).is_empty());
    fs::remove_file(f.path("归档/新.markdown")).unwrap();
    assert!(f.run(&["--search", ".", "保留原句"], true).is_empty());
}
#[test]
fn duplicate_candidates_and_copy_move() {
    let f = Fixture::new();
    let quote = "两个副本";
    fs::write(f.path("a.md"), quote).unwrap();
    f.run(&["--index", "."], true);
    let id = f.run(&["--capture", "a.md", quote], true);
    for name in ["b.md", "c.md"] {
        fs::copy(f.path("a.md"), f.path(name)).unwrap();
    }
    fs::remove_file(f.path("a.md")).unwrap();
    let err = f.run(&["--trace", &id], false);
    assert!(err.contains("b.md") && err.contains("c.md"), "{err}");
    fs::remove_file(f.path("b.md")).unwrap();
    assert!(f.run(&["--trace", &id], true).contains("c.md"));
}
#[test]
fn block_search_after_copy_and_edit() {
    let f = Fixture::new();
    fs::write(
        f.path("a.md"),
        format!("{}\n\n特有用语", "长段测试".repeat(9000)),
    )
    .unwrap();
    f.run(&["--index", "."], true);
    let id = f.run(&["--capture", "a.md", "特有用语"], true);
    fs::copy(f.path("a.md"), f.path("b.md")).unwrap();
    fs::remove_file(f.path("a.md")).unwrap();
    assert_eq!(f.run(&["--search", ".", "特有用语"], true), "\"b.md\"");
    fs::write(f.path("b.md"), "短段落\n特有用语").unwrap();
    assert!(f.run(&["--trace", &id], true).contains("b.md"));
    assert!(f.run(&["--search", ".", "长段测试"], true).is_empty());
}

#[test]
fn both_ends_moved_and_relation_removed() {
    let f = Fixture::new();
    fs::write(f.path("note.md"), "[来源](source.md#出处)").unwrap();
    fs::write(f.path("source.md"), "# 出处").unwrap();
    f.run(&["--index", "."], true);
    fs::create_dir(f.path("dir")).unwrap();
    fs::rename(f.path("note.md"), f.path("dir/n.md")).unwrap();
    fs::rename(f.path("source.md"), f.path("s.md")).unwrap();
    assert_eq!(f.run(&["--related", "dir/n.md"], true), "引用 \"s.md\"");
    fs::write(f.path("dir/n.md"), "移除引用").unwrap();
    assert!(f.run(&["--related", "s.md"], true).is_empty());
}
