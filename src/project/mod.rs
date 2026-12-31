//! Adapted from 墨衡索引实验/v5 (main, scan, blocks, graph).
mod blocks;
mod graph;
use moheng::index::{DocVersion, content_hash};
use pulldown_cmark::{Event, Parser, Tag};
use rusqlite::{Connection, params};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
type Fallible<T> = Result<T, Box<dyn Error>>;
pub struct Project {
    root: PathBuf,
    db: Connection,
}

fn database(root: &Path) -> Fallible<PathBuf> {
    let home = super::excerpts_dir().ok_or("找不到数据目录")?;
    Ok(home.with_file_name("projects").join(format!(
        "{}.sqlite",
        blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex()
    )))
}

fn destination(path: &str, raw: &str) -> Option<String> {
    let raw = raw.split(['#', '?']).next()?;
    if raw.is_empty() || raw.starts_with('/') || raw.contains(':') {
        return None;
    }
    let decoded = super::parse_arg_path(format!("file:///{}", raw));
    let mut out = Path::new(path).parent()?.to_owned();
    for part in decoded.strip_prefix("/").ok()?.components() {
        match part {
            std::path::Component::Normal(v) => out.push(v),
            std::path::Component::ParentDir if out.pop() => {}
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out.to_str()?.to_owned())
}

impl Project {
    pub fn find(path: &Path) -> Fallible<Option<Self>> {
        if !path.is_absolute() {
            return Ok(None);
        }
        for root in path.ancestors().skip(1) {
            if database(root)?.is_file() {
                if fs::canonicalize(root)? != root {
                    return Err("项目根目录已改变".into());
                }
                return Ok(Some(Self::refresh(root)?));
            }
        }
        Ok(None)
    }
    fn refresh(root: &Path) -> Fallible<Self> {
        let file = database(root)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(file.parent().unwrap())?;
        let mut db = Connection::open(file)?;
        init_schema(&db)?;
        blocks::init(&db)?;
        graph::init(&db)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("
        CREATE TABLE IF NOT EXISTS identity(doc INTEGER PRIMARY KEY,key TEXT,hash TEXT);
        CREATE TABLE IF NOT EXISTS history(path TEXT,hash TEXT,doc INTEGER,PRIMARY KEY(path,hash,doc));
        CREATE TABLE IF NOT EXISTS refs(doc INTEGER,raw TEXT,PRIMARY KEY(doc,raw));
        CREATE TABLE IF NOT EXISTS bindings(doc INTEGER,raw TEXT,target INTEGER,PRIMARY KEY(doc,raw));
        CREATE TEMP TABLE incoming(path TEXT PRIMARY KEY,key TEXT,mtime INTEGER,ctime INTEGER,size INTEGER,doc INTEGER UNIQUE);
        CREATE INDEX incoming_key ON incoming(key);
        CREATE INDEX IF NOT EXISTS id_key ON identity(key);
        CREATE INDEX IF NOT EXISTS id_hash ON identity(hash);")?;
        walk_markdown_stream(root, |full, path, m, c, size| {
            let meta = fs::symlink_metadata(full)?;
            // A recycled inode alone is insufficient evidence of a rename.
            let key = meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| format!("{}:{}:{}", meta.dev(), meta.ino(), t.as_nanos()));
            tx.execute(
                "INSERT INTO incoming VALUES(?,?,?,?,?,NULL)",
                params![path, key, m, c, size],
            )?;
            Ok(())
        })?;
        tx.execute_batch("
        UPDATE incoming SET doc=(SELECT doc FROM identity WHERE key=incoming.key)
          WHERE key IS NOT NULL AND (SELECT count(*) FROM identity WHERE key=incoming.key)=1
          AND (SELECT count(*) FROM incoming i WHERE i.key=incoming.key)=1;
        UPDATE OR IGNORE incoming SET doc=(SELECT id FROM docs WHERE path=incoming.path) WHERE doc IS NULL;
        UPDATE docs SET path=char(0)||id WHERE NOT EXISTS (SELECT 1 FROM incoming WHERE doc=docs.id AND path=docs.path);
        UPDATE docs SET path=(SELECT path FROM incoming WHERE doc=docs.id) WHERE substr(path,1,1)='' AND id IN (SELECT doc FROM incoming) ;
        ")?;
        let mut read=tx.prepare("SELECT i.path,i.key,i.mtime,i.ctime,i.size,d.id,d.size,d.digest,i.mtime=d.mtime_ns AND i.ctime=d.change_ns AND i.size=d.size FROM incoming i LEFT JOIN docs d ON d.id=i.doc")?;
        let mut rows = read.query([])?;
        let mut buf = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let key: Option<String> = row.get(1)?;
            let (m, c, size): (i64, i64, i64) = (row.get(2)?, row.get(3)?, row.get(4)?);
            let old: Option<i64> = row.get(5)?;
            if row.get::<_, Option<bool>>(8)? == Some(true) {
                continue;
            }
            read_file_into(&root.join(&path), &mut buf)?;
            let digest = *blake3::hash(&buf).as_bytes();
            let id = if let Some(id) = old {
                let changed = row.get::<_, Vec<u8>>(7)? != digest;
                tx.execute("UPDATE docs SET mtime_ns=?,change_ns=?,size=?,digest=?,version=version+? WHERE id=?",params![m,c,size,digest,changed,id])?;
                if changed {
                    replace(&tx, id, row.get(6)?, &buf)?
                }
                id
            } else {
                tx.execute(
                    "INSERT INTO docs(path,mtime_ns,change_ns,size,digest) VALUES(?,?,?,?,?)",
                    params![path, m, c, size, digest],
                )?;
                let id = tx.last_insert_rowid();
                add(
                    &tx,
                    &mut *tx.prepare_cached("INSERT INTO docs_fts(rowid,body) VALUES(?,?)")?,
                    id,
                    &buf,
                )?;
                id
            };
            tx.execute(
                "INSERT OR REPLACE INTO identity VALUES(?,?,?)",
                params![id, key, content_hash(&buf)],
            )?;
            tx.execute("DELETE FROM refs WHERE doc=?", [id])?;
            for event in Parser::new(&String::from_utf8_lossy(&buf)) {
                if let Event::Start(Tag::Link { dest_url, .. }) = event {
                    if destination(&path, &dest_url).is_some() {
                        tx.execute(
                            "INSERT OR IGNORE INTO refs VALUES(?,?)",
                            params![id, dest_url.as_ref()],
                        )?;
                    }
                }
            }
        }
        drop(rows);
        drop(read);
        // Cross-device moves lose inode identity. Carry history only for a
        // one-to-one digest match, never choose between duplicate copies.
        tx.execute_batch("CREATE INDEX IF NOT EXISTS doc_digest ON docs(digest);
        CREATE TEMP TABLE transfers AS SELECT a.id AS old,b.id AS new
        FROM docs a JOIN docs b ON a.digest=b.digest AND a.id<>b.id
        WHERE substr(a.path,1,1)='' AND substr(b.path,1,1)<>''
        AND (SELECT count(*) FROM docs WHERE digest=a.digest)=2;
        INSERT OR IGNORE INTO history SELECT h.path,h.hash,t.new FROM transfers t JOIN history h ON h.doc=t.old;")?;
        let removed = tx
            .prepare("SELECT id FROM docs WHERE path NOT IN (SELECT path FROM incoming)")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in removed {
            erase(&tx, id)?;
            tx.execute("DELETE FROM refs WHERE doc=?", [id])?;
            tx.execute("DELETE FROM identity WHERE doc=?", [id])?;
            tx.execute("DELETE FROM docs WHERE id=?", [id])?;
        }
        tx.execute_batch(
            "INSERT OR IGNORE INTO history SELECT path,hash,id FROM docs JOIN identity ON doc=id;
            CREATE TEMP TABLE prior AS SELECT coalesce(a.new,doc) AS doc,raw,coalesce(b.new,target) AS target
            FROM bindings LEFT JOIN transfers a ON doc=a.old LEFT JOIN transfers b ON target=b.old;
            CREATE INDEX prior_doc ON prior(doc,raw);
            DELETE FROM bindings;
            DELETE FROM deps;",
        )?;
        {
            let paths = tx
                .prepare("SELECT path,id FROM docs")?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?;
            let mut links = tx.prepare(
                "SELECT d.id,d.path,r.raw,t.id FROM docs d JOIN refs r ON r.doc=d.id
                LEFT JOIN prior p ON p.doc=d.id AND p.raw=r.raw LEFT JOIN docs t ON t.id=p.target",
            )?;
            let mut rows = links.query([])?;
            while let Some(row) = rows.next()? {
                let from: i64 = row.get(0)?;
                let Some(target) =
                    destination(row.get_ref(1)?.as_str()?, row.get_ref(2)?.as_str()?)
                else {
                    continue;
                };
                let previous: Option<i64> = row.get(3)?;
                let to = paths.get(&target).copied().or(previous);
                if let Some(to) = to.filter(|&to| to != from) {
                    tx.execute(
                        "INSERT INTO bindings VALUES(?,?,?)",
                        params![from, row.get_ref(2)?.as_str()?, to],
                    )?;
                    graph::link(&tx, to, from)?
                }
            }
        }
        tx.commit()?;
        Ok(Self {
            root: root.into(),
            db,
        })
    }
    pub fn follow(&self, from: &Path, raw: &str) -> Fallible<Option<PathBuf>> {
        let source = from.strip_prefix(&self.root)?.to_str().ok_or("路径无效")?;
        let found: Option<String> = self.db.query_row(
            "SELECT CASE WHEN count(DISTINCT b.id)=1 THEN min(b.path) END
             FROM docs a JOIN bindings e ON e.doc=a.id JOIN docs b ON e.target=b.id
             WHERE a.path=? AND substr(e.raw,1,instr(e.raw||'#','#')-1)=?",
            [source, raw],
            |r| r.get(0),
        )?;
        Ok(found.map(|rel| self.root.join(rel)))
    }
    pub fn locate(&self, v: &DocVersion) -> Fallible<PathBuf> {
        let rel = Path::new(&v.path)
            .strip_prefix(&self.root)?
            .to_str()
            .ok_or("非 UTF-8 路径")?;
        for sql in [
            "SELECT DISTINCT d.path FROM history h JOIN docs d ON d.id=h.doc WHERE h.path=?1 AND h.hash=?2 ORDER BY 1",
            "SELECT path FROM docs JOIN identity ON id=doc WHERE hash=?2 ORDER BY 1",
        ] {
            let paths = self
                .db
                .prepare(sql)?
                .query_map(params![rel, v.hash], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            match paths.as_slice() {
                [] => continue,
                [one] => return Ok(self.root.join(one)),
                _ => return Err(format!("来源有多个候选，未跳转：{paths:?}").into()),
            }
        }
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM docs WHERE path=?1) AND NOT EXISTS(SELECT 1 FROM history WHERE path=?1 AND hash=?2)",
            params![rel,v.hash],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(self.root.join(rel));
        }
        Err("索引内未找到原版本，请手动指定路径核对".into())
    }
    pub fn related(&self, path: &Path) -> Fallible<Vec<(String, String)>> {
        let mut q=self.db.prepare("SELECT CASE WHEN a.path=?1 THEN '引用' ELSE '被引用' END,CASE WHEN a.path=?1 THEN b.path ELSE a.path END FROM deps JOIN docs a ON a.id=dst JOIN docs b ON b.id=src WHERE a.path=?1 OR b.path=?1 ORDER BY 1,2")?;
        Ok(q.query_map(
            [path.strip_prefix(&self.root)?.to_str().ok_or("无效路径")?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<_>>()?)
    }
}

pub fn run(args: &[String]) -> Fallible<()> {
    match args {
        [op, root] if op == "--index" => {
            let root = fs::canonicalize(root)?;
            if !root.is_dir() {
                return Err("请指定项目目录".into());
            }
            let p = Project::refresh(&root)?;
            for table in ["docs", "deps"] {
                println!(
                    "{table} {}",
                    p.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))?
                )
            }
        }
        [op, file] if op == "--related" => {
            let path = fs::canonicalize(file)?;
            let p = Project::find(&path)?.ok_or("请先使用 --index 建立项目索引")?;
            for (kind, target) in p.related(&path)? {
                println!("{kind} {target:?}")
            }
        }
        [op, root, query] if op == "--search" => {
            let root = fs::canonicalize(root)?;
            if !database(&root)?.is_file() {
                return Err("请先使用 --index 建立项目索引".into());
            }
            let p = Project::refresh(&root)?;
            let query = build_fts_query(query);
            if query.is_empty() {
                return Err("请输入检索词".into());
            }
            let mut q=p.db.prepare("SELECT path FROM (SELECT d.path,docs_fts.rank AS score FROM docs_fts JOIN docs d ON d.id=docs_fts.rowid WHERE docs_fts MATCH ?1 UNION ALL SELECT d.path,blocks_fts.rank FROM blocks_fts JOIN blocks b ON b.id=blocks_fts.rowid JOIN docs d ON b.doc=d.id WHERE blocks_fts MATCH ?1) GROUP BY path ORDER BY min(score),path")?;
            for row in q.query_map([query], |r| r.get::<_, String>(0))? {
                println!("{:?}", row?)
            }
        }
        _ => return Err("用法：--index 目录 | --search 目录 关键词 | --related 文件".into()),
    }
    Ok(())
}
fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS docs (
             id INTEGER PRIMARY KEY AUTOINCREMENT,version INTEGER NOT NULL DEFAULT 1,digest BLOB NOT NULL,
             path TEXT NOT NULL UNIQUE,
             mtime_ns INTEGER NOT NULL,
             change_ns INTEGER NOT NULL,
             size INTEGER NOT NULL
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(
             body,
             content='',
             contentless_delete=1,
             tokenize='unicode61'
         );",
    )
}

fn to_rel_slash(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        parts.push(comp.as_os_str().to_str()?.to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn file_mtime_ns(meta: &fs::Metadata) -> i64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(dur) => dur.as_nanos().min(i64::MAX as u128) as i64,
        Err(err) => {
            let clamped = err.duration().as_nanos().min(i64::MAX as u128) as i64;
            clamped.saturating_neg()
        }
    }
}

fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3007
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2EBEF
            | 0x2F800..=0x2FA1F
            | 0x30000..=0x323AF
    )
}

fn normalize_han(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 2);
    let mut need_space = false;
    let mut prev_han = false;

    for ch in input.chars() {
        if is_han(ch) {
            if need_space && !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push(ch);
            prev_han = true;
            need_space = true;
        } else if ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            prev_han = false;
            need_space = false;
        } else {
            if prev_han && !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push(ch);
            prev_han = false;
            need_space = true;
        }
    }

    out.trim_end().to_owned()
}

fn quote_fts_phrase(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn build_fts_query(query: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut chars = query.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch.is_whitespace() {
            continue;
        }

        if ch == '"' {
            let mut phrase = String::new();
            while let Some(p) = chars.next() {
                if p == '"' {
                    if chars.peek() == Some(&'"') {
                        phrase.push('"');
                        let _ = chars.next();
                    } else {
                        break;
                    }
                } else {
                    phrase.push(p);
                }
            }
            let normalized = normalize_han(&phrase);
            if !normalized.is_empty() {
                parts.push(quote_fts_phrase(&normalized));
            }
            continue;
        }

        let mut token = String::new();
        token.push(ch);
        while let Some(&next) = chars.peek() {
            if next.is_whitespace() || next == '"' {
                break;
            }
            token.push(chars.next().unwrap());
        }

        push_unquoted_token(&token, &mut parts);
    }

    parts.join(" ")
}

fn push_unquoted_token(token: &str, parts: &mut Vec<String>) {
    let mut run = String::new();
    let mut run_is_han = false;

    for ch in token.chars() {
        let han = is_han(ch);
        if !run.is_empty() && han != run_is_han {
            emit_run(&run, run_is_han, parts);
            run.clear();
        }
        run.push(ch);
        run_is_han = han;
    }

    if !run.is_empty() {
        emit_run(&run, run_is_han, parts);
    }
}

fn emit_run(run: &str, is_han_run: bool, parts: &mut Vec<String>) {
    if is_han_run {
        let normalized = normalize_han(run);
        if !normalized.is_empty() {
            parts.push(quote_fts_phrase(&normalized));
        }
        return;
    }

    let safe_bare = !run.is_empty()
        && run.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !matches!(run, "AND" | "OR" | "NOT" | "NEAR");

    if safe_bare {
        parts.push(run.to_owned());
    } else if !run.is_empty() {
        parts.push(quote_fts_phrase(run));
    }
}

#[cfg(target_os = "linux")]
fn change_ns(meta: &fs::Metadata) -> i64 {
    use std::os::linux::fs::MetadataExt;
    meta.st_ctime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.st_ctime_nsec())
}
#[cfg(not(target_os = "linux"))]
fn change_ns(_: &fs::Metadata) -> i64 {
    0
}

const LARGE: usize = 65536;
fn add(
    c: &Connection,
    stmt: &mut rusqlite::Statement,
    id: i64,
    raw: &[u8],
) -> rusqlite::Result<()> {
    if raw.len() >= LARGE {
        blocks::update(c, id, raw)?;
    } else {
        stmt.execute(rusqlite::params![
            id,
            normalize_han(&String::from_utf8_lossy(raw))
        ])?;
    }
    Ok(())
}
fn erase(c: &Connection, id: i64) -> rusqlite::Result<()> {
    blocks::remove(c, id)?;
    c.prepare_cached("DELETE FROM docs_fts WHERE rowid=?1")?
        .execute([id])?;
    Ok(())
}
fn replace(c: &Connection, id: i64, old_size: i64, raw: &[u8]) -> rusqlite::Result<()> {
    if old_size < LARGE as i64 {
        c.prepare_cached("DELETE FROM docs_fts WHERE rowid=?1")?
            .execute([id])?;
    } else if raw.len() < LARGE {
        blocks::remove(c, id)?;
    }
    add(
        c,
        &mut *c.prepare_cached("INSERT INTO docs_fts(rowid,body) VALUES (?1,?2)")?,
        id,
        raw,
    )
}
fn walk_markdown_stream<F>(root: &Path, mut on_file: F) -> Result<(), Box<dyn Error>>
where
    F: FnMut(&Path, &str, i64, i64, i64) -> Result<(), Box<dyn Error>>,
{
    let mut stack: Vec<fs::ReadDir> = Vec::new();
    stack.push(fs::read_dir(root)?);

    while let Some(iter) = stack.last_mut() {
        let Some(entry_res) = iter.next() else {
            stack.pop();
            continue;
        };

        let entry = entry_res?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }

        let path = entry.path();
        if file_type.is_dir() {
            if entry.file_name().as_encoded_bytes().starts_with(b".")
                || matches!(entry.file_name().to_str(), Some("target" | "node_modules"))
            {
                continue;
            }
            stack.push(fs::read_dir(&path)?);
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        let is_md = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
            });
        if !is_md {
            continue;
        }

        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }

        let Some(rel_path) = to_rel_slash(root, &path) else {
            continue;
        };

        on_file(
            &path,
            &rel_path,
            file_mtime_ns(&meta),
            change_ns(&meta),
            meta.len().min(i64::MAX as u64) as i64,
        )?;
    }

    Ok(())
}

fn read_file_into(path: &Path, buf: &mut Vec<u8>) -> io::Result<()> {
    buf.clear();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.read_to_end(buf)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_link_uses_only_the_bound_reference() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = Connection::open_in_memory().unwrap();
        init_schema(&db).unwrap();
        db.execute_batch("CREATE TABLE bindings(doc INTEGER,raw TEXT,target INTEGER,PRIMARY KEY(doc,raw));
            INSERT INTO docs(id,path,mtime_ns,change_ns,size,digest) VALUES(1,'index.md',0,0,0,X'00'),(2,'new.md',0,0,0,X'01');
            INSERT INTO bindings VALUES(1,'before.md#章节',2);").unwrap();
        let project = Project {
            root: root.to_owned(),
            db,
        };
        assert_eq!(
            project.follow(&root.join("index.md"), "before.md").unwrap(),
            Some(root.join("new.md"))
        );
        assert_eq!(
            project
                .follow(&root.join("index.md"), "unrelated.md")
                .unwrap(),
            None
        );
    }
}
