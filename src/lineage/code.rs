//! Static declarations only. Never import a module, read the environment or execute a script.
use super::extract::{Fact, Kind, Target};
use super::store::Root;
use regex::Regex;
use std::{collections::HashMap, path::Path, sync::LazyLock};

macro_rules! pattern {
    ($literal:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($literal).unwrap());
        &*RE
    }};
}

// The v14 exports use workspace-relative generator comments, even in nested files.
fn generator(roots: &[Root], raw: &str) -> Target {
    let relative = raw.trim_start_matches("../").trim_start_matches("./");
    if let Some((project, _)) = relative.split_once('/')
        && roots
            .iter()
            .any(|r| r.aliases.contains(&project.to_lowercase()))
    {
        return Target::Named(relative.to_owned());
    }
    Target::Local(raw.to_owned())
}

fn rust(code: &str, mut read: impl FnMut(String)) {
    if let Some(c) = pattern!(r#"^#\s*\[\s*path\s*=\s*"([^"\\]+)"\s*\]"#).captures(code) {
        read(c[1].to_owned());
    }
    if let Some(c) = pattern!(r"^(?:pub(?:\(\w+\))?\s+)?use\s+super::([a-z_]\w*)::").captures(code)
        && !matches!(&c[1], "super" | "self")
    {
        read(format!("{}.rs", &c[1]));
    }
    if code.contains("include") {
        // Skip ordinary strings and trailing comments before looking for a literal include.
        let macros = pattern!(
            r#""(?:\\.|[^"\\])*"|//.*|\binclude(?:_bytes|_str)?!\s*\(\s*"([^"\\]+)"\s*,?\s*\)"#
        );
        for c in macros.captures_iter(code) {
            if let Some(file) = c.get(1) {
                read(file.as_str().to_owned());
            }
        }
    }
}

type Vars<'a> = HashMap<&'a str, (Target, usize)>;

// Resolve the small, literal pathlib subset used by the offline generators.
// Unknown expressions invalidate prior values; no guessing dynamic filenames.
fn expression(expr: &str, vars: &Vars) -> Option<Target> {
    let expr = expr.trim();
    if matches!(
        expr,
        "Path(__file__).resolve().parent" | "Path(__file__).parent"
    ) {
        return Some(Target::Local(".".into()));
    }
    if let Some(c) = pattern!(r#"^Path\(\s*os\.environ\.get\(\s*['"][\w]+['"]\s*,\s*\w+\.parent(?:s\[\d+\])?\s*/\s*['"]([^'"\\]+)['"]\s*\)\s*\)$"#).captures(expr) {
        return Some(Target::Named(c[1].to_owned()));
    }
    let c = pattern!(
        r#"^(?:(?:Path\(\s*)?['"]([^'"\\]+)['"]\s*\)?|(\w+))((?:\s*/\s*['"][^'"\\]+['"])*)$"#
    )
    .captures(expr)?;
    let mut value = match c.get(1) {
        Some(path) => Target::Local(path.as_str().to_owned()),
        None => vars.get(&c[2])?.0.clone(),
    };
    for segment in pattern!(r#"['"]([^'"\\]+)['"]"#).captures_iter(&c[3]) {
        if segment[1].starts_with('/') {
            return None;
        }
        match &mut value {
            Target::Named(p) | Target::Local(p) => {
                if p == "." {
                    p.clear()
                } else {
                    p.push('/')
                }
                p.push_str(&segment[1]);
            }
            _ => return None,
        }
    }
    Some(value)
}

fn python<'a>(
    code: &'a str,
    index: usize,
    vars: &mut Vars<'a>,
    mut record: impl FnMut(Target, bool, usize),
) {
    if let Some(c) = pattern!(r"^(\w+)\s*=\s*([^=].*)$").captures(code) {
        let name = c.get(1).unwrap().as_str();
        if let Some(path) = expression(&c[2], vars) {
            vars.insert(name, (path, index));
        } else {
            vars.remove(name);
        }
    }
    if !code.contains("open(") && !code.contains(".write_") && !code.contains(".read_") {
        return;
    }
    let call = pattern!(
        r#"^(?:with\s+|\w+\s*=\s*)?(?:open\(\s*([^,)]+)\s*,\s*|(.+?)\.(write_text|write_bytes|read_text|read_bytes|open)\(\s*)(.*)$"#
    );
    let Some(c) = call.captures(code) else { return };
    let write = match c.get(3).map(|m| m.as_str()) {
        Some("write_text" | "write_bytes") => true,
        Some("read_text" | "read_bytes") => false,
        _ => {
            let Some(mode) =
                pattern!(r#"^(?:mode\s*=\s*)?['"]([waxr])(?:b|t)?['"]\s*[,)]"#).captures(&c[4])
            else {
                return;
            };
            &mode[1] != "r"
        }
    };
    let raw = c.get(1).or_else(|| c.get(2)).unwrap().as_str().trim();
    let expr = raw
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(raw)
        .trim();
    if let Some(path) = expression(expr, vars) {
        if let Some((_, definition)) = vars.get(expr) {
            record(path.clone(), write, *definition);
        }
        record(path, write, index);
    }
}

pub(super) fn facts(roots: &[Root], path: &Path, text: &str) -> Vec<Fact> {
    let ext = super::store::extension(path);
    let mut out = Vec::new();
    let lines: Vec<_> = text.lines().collect();
    let mut vars = Vars::new();
    let mut block_end = None;
    for (index, &line) in lines.iter().enumerate() {
        let code = line.trim();
        if let Some(end) = block_end {
            if code.contains(end) {
                block_end = None
            }
            continue;
        }
        if code.is_empty() {
            continue;
        }
        let start = match ext.as_str() {
            "py" => ["\"\"\"", "'''"]
                .into_iter()
                .find(|q| code.starts_with(q))
                .map(|q| (q, q)),
            "rs" if code.starts_with("/*") => Some(("/*", "*/")),
            _ => None,
        };
        if let Some((start, end)) = start {
            if !code[start.len()..].contains(end) {
                block_end = Some(end)
            }
            continue;
        }
        if let Some(c) = pattern!(
            r#"(?i)^(?://[!/]*|#)\s*generated by\s+[`'"]?([^\s`'"]+\.[a-z0-9_]+)(?:[\s`'"]|$)"#
        )
        .captures(code)
        {
            out.push(Fact::new(
                generator(roots, &c[1]),
                Target::Here,
                Kind::Generated,
                index + 1,
                line,
            ));
            continue;
        }
        match ext.as_str() {
            "rs" if !code.starts_with("//") => rust(code, |raw| {
                out.push(Fact::new(
                    Target::Local(raw),
                    Target::Here,
                    Kind::Read,
                    index + 1,
                    line,
                ))
            }),
            "py" if !code.starts_with('#') => python(code, index, &mut vars, |target, write, n| {
                let (source, product, kind) = if write {
                    (Target::Here, target, Kind::Write)
                } else {
                    (target, Target::Here, Kind::Read)
                };
                out.push(Fact::new(source, product, kind, n + 1, lines[n]))
            }),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_rust_inputs_only() {
        let source = r##"// include!("example.rs")
/*
include!("ignored.rs")
*/
#[path = "../../sibling/src/core.rs"]
use super::measurements::{SCALE, OFFSET};
fn f() { parse(include_str!("palette.json")); } // include!("fake.rs")
"##;
        let found = facts(&[], Path::new("app.rs"), source);
        let inputs: Vec<_> = found
            .iter()
            .map(|f| {
                assert_eq!(f.to, Target::Here);
                assert_eq!(f.kind, Kind::Read);
                (&f.from, f.line)
            })
            .collect();
        assert_eq!(
            inputs,
            [
                (&Target::Local("../../sibling/src/core.rs".into()), 5),
                (&Target::Local("measurements.rs".into()), 6),
                (&Target::Local("palette.json".into()), 7)
            ]
        );
    }

    #[test]
    fn generator_header_points_back_to_source() {
        let roots = [Root {
            name: "Study".into(),
            dir: "/lab".into(),
            aliases: vec!["lab".into()],
        }];
        let source = "// Generated by ../Lab/tools/render.py";
        let found = facts(&roots, Path::new("src/tables.rs"), source);
        assert_eq!(
            found,
            [Fact::new(
                Target::Named("Lab/tools/render.py".into()),
                Target::Here,
                Kind::Generated,
                1,
                source
            )]
        );
    }

    #[test]
    fn reject_dynamic_writes_after_reassignment() {
        let code = "dst = Path('a.txt')\ndst = choose()\ndst.write_text(value)\n# Path('fake').write_text(value)";
        assert!(facts(&[], Path::new("build.py"), code).is_empty());
    }

    #[test]
    fn track_literal_destinations_and_write_sites() {
        let text = r#"root = Path(os.environ.get('TARGET', HERE.parents[2]/'播放器'))
out = root / 'src/tables.rs'
with out.open('w') as f:
    print('code',file=f)
(root/'src/colors.json').write_text(data)"#;
        let found = facts(&[], Path::new("build.py"), text);
        let seen: Vec<_> = found
            .iter()
            .map(|f| {
                assert_eq!(f.from, Target::Here);
                assert_eq!(f.kind, Kind::Write);
                assert_eq!(f.quote, text.lines().nth(f.line - 1).unwrap());
                (&f.to, f.line)
            })
            .collect();
        assert_eq!(
            seen,
            [
                (&Target::Named("播放器/src/tables.rs".into()), 2),
                (&Target::Named("播放器/src/tables.rs".into()), 3),
                (&Target::Named("播放器/src/colors.json".into()), 5)
            ]
        );
    }
}
