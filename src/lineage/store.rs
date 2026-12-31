//! Explicitly scoped, replaceable cache. No implicit discovery of neighbouring projects.
pub(super) mod position;
use super::{
    Fallible, MediaKind,
    extract::{self, Fact},
};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{BufWriter, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

#[derive(Serialize, Deserialize)]
pub struct Root {
    pub name: String,
    pub dir: PathBuf,
    pub aliases: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Item {
    stamp: String,
    pub(super) identity: Option<String>,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub hash: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub facts: Vec<Fact>,
    pub previous: Vec<String>,
}

impl Item {
    // A rename changes ctime. For files without a text digest, compare
    // size and mtime only. This is a change hint, never a decoder capability.
    pub(super) fn change_marker(&self) -> &str {
        if let Some(hash) = &self.hash {
            return hash;
        }
        self.stamp
            .splitn(4, ':')
            .nth(3)
            .and_then(|s| s.rsplitn(3, ':').nth(2))
            .unwrap_or(&self.stamp)
    }
}
#[derive(Serialize, Deserialize)]
pub struct Catalog {
    pub roots: Vec<Root>,
    root_keys: Vec<String>,
    pub items: BTreeMap<String, Item>,
    pub skipped: usize,
    #[serde(default)]
    markdown_revision: u32,
    // Captured under the registration lock. Never persist media capabilities.
    #[serde(skip)]
    loaded: Option<Arc<CacheVersion>>,
    #[serde(skip)]
    pub(super) directories: super::identity::DirectoryIndex,
}

// A grammar change must also reach documents that have not been touched.
const MARKDOWN_REVISION: u32 = 3;

#[derive(PartialEq, Eq)]
struct CacheVersion {
    file: PathBuf,
    version: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Asset {
    cache: Arc<CacheVersion>,
    dir: PathBuf,
    root_key: String,
    relative: PathBuf,
    version: String,
}

/// Only an indexed Markdown carrier can issue this reader target. A citation's
/// display text or a project-relative label is never interpreted as a path.
#[derive(PartialEq, Eq)]
pub(crate) struct MarkdownFile {
    asset: Asset,
    digest: String,
}

impl MarkdownFile {
    pub(crate) fn read(&self) -> Fallible<(PathBuf, moheng::source::Source)> {
        let mut budget = MAX;
        let text = self
            .asset
            .read_verified(&self.digest, &mut budget)
            .map_err(|_| "无法核对文稿，文件或索引可能已变化，请按 R 刷新后重试")?;
        Ok((self.asset.dir.join(&self.asset.relative), text.into()))
    }
}

impl Asset {
    pub(super) fn read_verified(&self, digest: &str, remaining: &mut u64) -> Fallible<String> {
        let src = self.open()?;
        let len = src.metadata()?.len();
        if len > (*remaining).min(MAX) {
            return Err("超过原文预览上限".into());
        }
        *remaining -= len;
        let mut text = String::new();
        src.take(len + 1).read_to_string(&mut text)?;
        if blake3::hash(text.as_bytes()).to_hex().as_str() != digest {
            return Err("原文版本已变化，请重新查询".into());
        }
        Ok(text)
    }

    // A stable file ID spans edits, but a running decoder has exactly one
    // verified revision pinned. Do not project its clock onto a new cut.
    pub(super) fn same_version(&self, other: &Self) -> bool {
        self.root_key == other.root_key && self.version == other.version
    }

    // Match same_version across launches without storing filesystem metadata
    // or tying a recording to unrelated changes in the catalog.
    pub(super) fn revision_key(&self) -> String {
        let mut hash = blake3::Hasher::new();
        hash.update(b"moheng/playback/revision/v1\0");
        hash.update(self.root_key.as_bytes());
        hash.update(b"\0");
        hash.update(self.version.as_bytes());
        hash.finalize().to_hex().to_string()
    }

    pub(super) fn position(&self) -> position::Position {
        position::Position::new(&self.dir, &self.root_key, self.cache.clone())
    }

    pub(super) fn open(&self) -> Fallible<File> {
        // Changing the registered group, clearing it, or replacing the index
        // invalidates old wall entries. Do not rescan the projects per image.
        if !self.cache.file.try_exists()? {
            return Err("已取消登记".into());
        }
        let _guard = lock(&self.cache.file)?;
        if stamp(&fs::symlink_metadata(&self.cache.file)?) != self.cache.version {
            return Err("项目登记或索引已更新".into());
        }
        let root = File::from(openat2(
            CWD,
            &self.dir,
            OFlags::PATH | OFlags::CLOEXEC | OFlags::DIRECTORY,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?);
        if directory_key(&root.metadata()?) != self.root_key {
            return Err("项目根目录已更换".into());
        }
        // Pin the object without opening devices or pipes. The kernel checks
        // every path component beneath the verified directory in one lookup.
        let pinned = File::from(openat2(
            &root,
            &self.relative,
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )?);
        let meta = pinned.metadata()?;
        if !meta.is_file() || stamp(&meta) != self.version {
            return Err("媒体已更换".into());
        }
        // The proc link resolves to our own pinned descriptor, not a second
        // lookup of the project path, even if that path was just replaced.
        let file = File::open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))?;
        if stamp(&file.metadata()?) != self.version {
            return Err("媒体已更新".into());
        }
        Ok(file)
    }
}

fn aliases(name: &str, dir: &Path) -> Vec<String> {
    let mut names = vec![name.to_lowercase()];
    if let Some(base) = dir.file_name().and_then(|s| s.to_str()) {
        names.push(base.to_lowercase())
    }
    // Same aliases as the original v14 workspace.
    for pair in [["音频播放", "arualis"], ["墨衡", "moheng"]] {
        if pair.iter().any(|a| names.iter().any(|n| n == a)) {
            names.extend(pair.map(String::from));
        }
    }
    names.sort();
    names.dedup();
    names
}

pub fn cache() -> Fallible<PathBuf> {
    Ok(super::super::excerpts_dir()
        .ok_or("找不到墨衡数据目录")?
        .with_file_name("lineage")
        .join("v1.json"))
}
pub(super) fn readable(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "md" | "markdown"
            | "rs"
            | "py"
            | "go"
            | "sh"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "qml"
            | "toml"
            | "wgsl"
            | "txt"
            | "cpp"
            | "h"
            | "c"
    )
}
pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
fn asset(path: &Path) -> bool {
    let ext = extension(path);
    if MediaKind::of(&ext).is_some() {
        return true;
    }
    matches!(
        ext.as_str(),
        "svg"
            | "pdf"
            | "blend"
            | "ass"
            | "ttml"
            | "srt"
            | "json"
            | "html"
            | "csv"
            | "glb"
            | "obj"
            | "bbmodel"
            | "mtl"
            | "psd"
            | "kra"
            | "pptx"
            | "docx"
    )
}
fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || matches!(
            lower.as_str(),
            "target"
                | "node_modules"
                | "vendor"
                | "tmp"
                | "__pycache__"
                | "build"
                | "dist"
                | "logs"
                | "sessions"
                | "chats"
        )
        || matches!(
            lower.split('.').next(),
            Some(
                "secret"
                    | "secrets"
                    | "credentials"
                    | "password"
                    | "passwords"
                    | "token"
                    | "tokens"
                    | "id_rsa"
                    | "id_ed25519"
            )
        )
}

fn birth_key(m: &fs::Metadata) -> Option<String> {
    let birth = m.created().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}:{}:{}", m.dev(), m.ino(), birth.as_nanos()))
}

fn root_key(dir: &Path) -> Fallible<String> {
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || fs::canonicalize(dir)? != dir {
        return Err(format!("项目目录不可用 {dir:?}").into());
    }
    Ok(directory_key(&m))
}

fn directory_key(m: &fs::Metadata) -> String {
    birth_key(m).unwrap_or_else(|| format!("{}:{}", m.dev(), m.ino()))
}

fn stamp(m: &fs::Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}

pub(super) const MAX: u64 = 2 * 1024 * 1024;
pub fn read_text(path: &Path) -> Fallible<String> {
    if path.is_absolute() && fs::canonicalize(path)? != path {
        return Err("来源路径已改变".into());
    }
    let mut text = String::new();
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("文件类型已改变".into());
    }
    file.take(MAX + 1).read_to_string(&mut text)?;
    if text.len() > MAX as usize || text.contains('\0') {
        return Err("非受支持的文本".into());
    }
    Ok(text)
}

impl Catalog {
    fn new(specs: &[String]) -> Fallible<Self> {
        let mut roots: Vec<Root> = Vec::new();
        let mut root_keys = Vec::new();
        for spec in specs {
            let (label, path) = match spec.split_once('=') {
                Some((n, p)) => (Some(n), p),
                None => (None, spec.as_str()),
            };
            if path.is_empty() {
                return Err("项目目录不能为空".into());
            }
            if fs::symlink_metadata(path)?.is_symlink() {
                return Err("请直接指定项目根目录，不能使用符号链接".into());
            }
            let dir = fs::canonicalize(path)?;
            let name = label
                .or_else(|| dir.file_name()?.to_str())
                .ok_or("需要有效的项目名")?;
            if !dir.is_dir()
                || dir.parent().is_none()
                || name.trim().is_empty()
                || name.contains(['/', '\\', '\n', '\r', '\t'])
                || matches!(name, "." | "..")
            {
                return Err(format!("无效的项目名或目录 {spec:?}").into());
            }
            if roots.iter().any(|r| {
                r.name.to_lowercase() == name.to_lowercase()
                    || r.dir.starts_with(&dir)
                    || dir.starts_with(&r.dir)
            }) {
                return Err("项目名重复或根目录重叠，请指定互不重叠的目录与唯一名称".into());
            }
            root_keys.push(root_key(&dir)?);
            roots.push(Root {
                name: name.into(),
                aliases: aliases(name, &dir),
                dir,
            });
        }
        Ok(Self {
            roots,
            root_keys,
            items: BTreeMap::new(),
            skipped: 0,
            markdown_revision: MARKDOWN_REVISION,
            loaded: None,
            directories: Default::default(),
        })
    }
    pub(super) fn markdown(&self, id: &str) -> Option<Arc<MarkdownFile>> {
        if !matches!(extension(Path::new(id)).as_str(), "md" | "markdown") {
            return None;
        }
        Some(Arc::new(MarkdownFile {
            digest: self.items.get(id)?.hash.clone()?,
            asset: self.asset(id)?,
        }))
    }
    pub(super) fn asset(&self, id: &str) -> Option<Asset> {
        let (project, relative) = id.split_once('/')?;
        let index = self.roots.iter().position(|r| r.name == project)?;
        Some(Asset {
            cache: self.loaded.clone()?,
            dir: self.roots[index].dir.clone(),
            root_key: self.root_keys.get(index)?.clone(),
            relative: relative.into(),
            version: self.items.get(id)?.stamp.clone(),
        })
    }
    pub fn path(&self, id: &str) -> Option<PathBuf> {
        let (project, rel) = id.split_once('/')?;
        if rel.split('/').any(|s| matches!(s, "" | "." | "..")) {
            return None;
        }
        let root = self.roots.iter().find(|r| r.name == project)?;
        Some(root.dir.join(rel))
    }
    pub fn logical(&self, path: &Path) -> Option<String> {
        self.roots.iter().find_map(|r| {
            let rel = path.strip_prefix(&r.dir).ok()?.to_str()?;
            if rel.split('/').any(|s| s == "..") {
                return None;
            }
            Some(if rel.is_empty() {
                r.name.clone()
            } else {
                format!("{}/{rel}", r.name)
            })
        })
    }
    fn refresh(&mut self, private: &Path) -> Fallible<bool> {
        // If a mount vanished or a directory was replaced, don't silently
        // scan whatever now occupies its name, or serve old evidence.
        for (i, root) in self.roots.iter().enumerate() {
            if self.root_keys.get(i) != Some(&root_key(&root.dir)?) {
                return Err(format!("项目根目录已更换，请重新指定追踪范围 {:?}", root.dir).into());
            }
            if root.dir.starts_with(private) {
                return Err("无法索引墨衡私有数据目录".into());
            }
        }
        self.directories = Default::default();
        let mut old = std::mem::take(&mut self.items);
        let previous_skipped = self.skipped;
        self.skipped = 0;
        let reparse = self.markdown_revision != MARKDOWN_REVISION;
        self.markdown_revision = MARKDOWN_REVISION;
        let mut dirty = reparse;
        for root in &self.roots {
            let mut stack = vec![root.dir.clone()];
            while let Some(dir) = stack.pop() {
                if fs::canonicalize(&dir)? != dir {
                    return Err(format!("目录路径已改变 {dir:?}").into());
                }
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if excluded(name) || path == private {
                        continue;
                    }
                    let ty = entry.file_type()?;
                    if ty.is_dir() {
                        stack.push(path);
                        continue;
                    }
                    if !ty.is_file() || (!readable(&path) && !asset(&path)) {
                        continue;
                    }
                    let id = self.logical(&path).ok_or("无效的项目内路径")?;
                    let m = entry.metadata()?;
                    let version = stamp(&m);
                    if !(reparse && matches!(extension(&path).as_str(), "md" | "markdown"))
                        && old
                            .get(&id)
                            .is_some_and(|v| !v.origin.is_empty() && v.stamp == version)
                    {
                        let item = old.remove(&id).unwrap();
                        if readable(&path) && item.hash.is_none() {
                            self.skipped += 1
                        }
                        self.items.insert(id, item);
                        continue;
                    }
                    dirty = true;
                    // A multiply linked inode is not a unique file identity,
                    // even when some of its paths are outside this scope.
                    let identity = if m.nlink() == 1 { birth_key(&m) } else { None };
                    let text = if readable(&path) && m.len() <= MAX {
                        match read_text(&path) {
                            Ok(s) => Some(s),
                            Err(e)
                                if e.downcast_ref::<std::io::Error>().is_some_and(|io| {
                                    io.kind() != std::io::ErrorKind::InvalidData
                                }) =>
                            {
                                return Err(e);
                            }
                            Err(_) => None,
                        }
                    } else {
                        None
                    };
                    if stamp(&fs::symlink_metadata(&path)?) != version {
                        return Err(format!("扫描期间文件发生变化，请重试 {path:?}").into());
                    }
                    if readable(&path) && text.is_none() {
                        self.skipped += 1
                    }
                    let hash = text
                        .as_ref()
                        .map(|t| blake3::hash(t.as_bytes()).to_hex().to_string());
                    let title = text
                        .as_deref()
                        .filter(|_| matches!(extension(&path).as_str(), "md" | "markdown"))
                        .and_then(|s| s.trim_start().lines().next()?.strip_prefix("# "))
                        .map(|t| t.trim().chars().take(120).collect::<String>())
                        .filter(|s| !s.is_empty());
                    let subtitle = title.as_ref().and_then(|_| {
                        text.as_deref()?
                            .trim_start()
                            .lines()
                            .skip(1)
                            .map(str::trim)
                            .find(|s| !s.is_empty())
                            .filter(|s| s.chars().count() <= 160)
                            .map(str::to_owned)
                    });
                    let facts = text
                        .map(|s| extract::facts(&self.roots, &root.name, &path, &s))
                        .unwrap_or_default();
                    self.items.insert(
                        id.clone(),
                        Item {
                            stamp: version,
                            origin: id,
                            subtitle,
                            identity,
                            hash,
                            title,
                            facts,
                            previous: Vec::new(),
                        },
                    );
                }
            }
        }
        // Match changed entries *after* scanning. A new file at a reused
        // path must not steal the previous identities of the original.
        let mut identities = HashMap::new();
        for (id, item) in &self.items {
            if let Some(key) = &item.identity {
                identities
                    .entry(key.clone())
                    .and_modify(|id| *id = None)
                    .or_insert(Some(id.clone()));
            }
        }
        dirty |= !old.is_empty() || self.skipped != previous_skipped;
        for (id, item) in old {
            if let Some(key) = item.identity
                && let Some(Some(new)) = identities.get(&key)
                && new.split('/').next() == id.split('/').next()
            {
                let current = self.items.get_mut(new).unwrap();
                current.origin = if item.origin.is_empty() {
                    id.clone()
                } else {
                    item.origin
                };
                current.previous.extend(item.previous);
                if new != &id {
                    current.previous.push(id);
                }
                current.previous.retain(|p| p != new);
                current.previous.sort();
                current.previous.dedup();
            }
        }
        Ok(dirty)
    }
}

fn lock(file: &Path) -> Fallible<File> {
    let dir = file.parent().unwrap();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err("无效的追踪缓存目录".into());
    }
    let guard = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("lock"))?;
    guard.lock()?;
    Ok(guard)
}
pub fn clear() -> Fallible<()> {
    clear_at(&cache()?)
}
fn clear_at(file: &Path) -> Fallible<()> {
    if !file.parent().unwrap().try_exists()? {
        return Ok(());
    }
    let _guard = lock(file)?;
    position::clear_positions(file)?;
    if file.try_exists()? {
        fs::remove_file(file)?
    }
    Ok(())
}
pub fn load(specs: &[String]) -> Fallible<Catalog> {
    load_at(cache()?, specs)
}
fn load_at(file: PathBuf, specs: &[String]) -> Fallible<Catalog> {
    if specs.is_empty() && !file.is_file() {
        return Err("请先执行 moheng --lineage-index 项目目录… 选择追踪范围".into());
    }
    let _guard = lock(&file)?;
    let mut catalog: Catalog = if specs.is_empty() {
        let mut cached = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&file)?;
        if !cached.metadata()?.is_file() {
            return Err("无效的追踪缓存".into());
        }
        let mut bytes = Vec::new();
        cached.read_to_end(&mut bytes)?;
        serde_json::from_slice(&bytes)?
    } else {
        Catalog::new(specs)?
    };
    let private = fs::canonicalize(file.parent().unwrap().parent().unwrap())?;
    if catalog.refresh(&private)? || !specs.is_empty() {
        let mut temp = tempfile::NamedTempFile::new_in(file.parent().unwrap())?;
        {
            let mut out = BufWriter::new(&mut temp);
            serde_json::to_writer(&mut out, &catalog)?;
            out.flush()?;
        }
        temp.as_file().sync_all()?;
        temp.persist(&file)?;
    }
    catalog.loaded = Some(Arc::new(CacheVersion {
        version: stamp(&fs::symlink_metadata(&file)?),
        file,
    }));
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lineage::{Neighborhood, Overview, Request};
    use std::os::unix::fs::symlink;

    fn group(root: &Path) -> Catalog {
        Catalog::new(&[format!("Work={}", root.display())]).unwrap()
    }

    #[test]
    fn media_wall_only_lists_local_files_and_keeps_each_carrier() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("work");
        let other = temp.path().join("other");
        fs::create_dir_all(root.join("CD2")).unwrap();
        fs::create_dir(root.join("CD10")).unwrap();
        fs::create_dir(&other).unwrap();
        for name in [
            "CD10/1.flac",
            "CD2/10.ogg",
            "CD2/2.m4a",
            "CD2/1.OPUS",
            "cut-v02.avi",
            "cut-v01.m4v",
            "scan.GIF",
            "cover.JPG",
            ".hidden.jpg",
            "secret.png",
            "page.svg",
            "film.m3u8",
        ] {
            fs::write(root.join(name), name).unwrap();
        }
        fs::write(other.join("elsewhere.wav"), "other").unwrap();
        symlink(&other, root.join("external")).unwrap();
        symlink(other.join("elsewhere.wav"), root.join("alias.wav")).unwrap();
        fs::write(
            root.join("notes.md"),
            "[幕后别名](cut-v01.m4v) [缺图](missing.png) [片段](/unregistered/clip.mp4)",
        )
        .unwrap();
        let catalog = load_at(
            temp.path().join("cache/lineage/v1.json"),
            &[
                format!("Work={}", root.display()),
                format!("Other={}", other.display()),
            ],
        )
        .unwrap();
        let map = Overview::from_catalog(&catalog, "Work").unwrap();
        let names = map
            .media
            .iter()
            .map(|m| m.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["cover", "1", "2", "10", "1", "cut-v01", "cut-v02", "scan"]
        );
        assert_eq!(map.media[4].path, "Work/CD10/1.flac");
        let json = serde_json::to_string(&map.media).unwrap();
        assert!(!json.contains(temp.path().to_str().unwrap()));
        assert!(!json.contains("幕后别名"));
        for item in &map.media {
            let Request::Canvas(focus) = item.canvas() else {
                panic!("local canvas expected")
            };
            assert_eq!(focus.expected_file.as_ref(), Some(&item.file_id));
            let local = Neighborhood::from_catalog(&catalog, focus).unwrap();
            assert_eq!(local.identity.file_id, item.file_id);
            assert_eq!(local.identity.path, item.path);
            let local_media = local.art.media.as_ref().unwrap();
            assert_eq!(local_media.file_id, item.file_id);
            assert_eq!(local_media.path, item.path);
            assert_eq!(local_media.title, item.title);
            assert!(serde_json::to_value(&local).unwrap().get("art").is_none());
            let mut text = String::new();
            item.open().unwrap().read_to_string(&mut text).unwrap();
            assert_eq!(item.path, format!("Work/{text}"));
        }
    }

    #[test]
    fn only_verified_embeds_supply_a_page_image_and_selections_keep_their_own() {
        use crate::lineage::Focus;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("work");
        fs::create_dir(&root).unwrap();
        let cache = tmp.path().join("cache/lineage/v1.json");
        let doc = "# 日落\n\n![远程](https://example.invalid/s.jpg) [链接](other.png)\n\n![缺图](lost.png) ![未收录](link.png) ![非图片](film.mp4)\n\n![暮色](one%20two.png)\n\n## 返程\n\n只在山脚留下灯光。\n\n![灯光](other.png)\n";
        for name in ["one two.png", "other.png", "film.mp4"] {
            fs::write(root.join(name), name).unwrap();
        }
        symlink(root.join("other.png"), root.join("link.png")).unwrap();
        fs::write(root.join("scene.md"), doc).unwrap();
        let c = load_at(cache.clone(), &[format!("Work={}", root.display())]).unwrap();
        let map = Overview::from_catalog(&c, "Work").unwrap();
        let i = map
            .works
            .iter()
            .position(|w| w.identity.path == "Work/scene.md")
            .unwrap();
        let card = &map.studio.cards[i];
        assert_eq!(
            card.illustrations
                .iter()
                .map(|ill| (ill.media.path.as_str(), ill.line))
                .collect::<Vec<_>>(),
            [("Work/one two.png", 7), ("Work/other.png", 13)]
        );
        assert!(map.studio.media[i].is_none());
        assert!(
            serde_json::to_value(card)
                .unwrap()
                .get("illustrations")
                .is_none()
        );
        let focus = Focus::new("Work/scene.md".into());
        let local = Neighborhood::from_catalog(&c, focus.clone()).unwrap();
        assert!(local.art.media.is_none());
        assert_eq!(local.art.illustrations.len(), 2);
        let pick = |name: &str| {
            let index = local
                .fragments
                .iter()
                .position(|f| f.title == name && f.kind == "section")
                .unwrap();
            Neighborhood::from_catalog(&c, local.fragment_focus(index)).unwrap()
        };
        let section = pick("返程");
        assert_eq!(section.art.illustrations.len(), 1);
        assert_eq!(section.art.illustrations[0].media.path, "Work/other.png");
        let start = doc.find("只在").unwrap();
        let selected = Neighborhood::from_catalog(
            &c,
            Focus {
                selection: Some((
                    local.identity.revision.clone().unwrap(),
                    vec![moheng::span::Span::new(start, start + "只在".len())],
                )),
                ..focus.clone()
            },
        )
        .unwrap();
        assert!(selected.art.illustrations.is_empty());
        let old = &local.art.illustrations[0].media;
        assert!(old.open().is_ok());
        fs::rename(root.join("one two.png"), root.join("moved.png")).unwrap();
        assert!(old.open().is_err());
        let fresh = load_at(cache.clone(), &[]).unwrap();
        let moved = Neighborhood::from_catalog(&fresh, focus.clone()).unwrap();
        assert_eq!(moved.art.illustrations[0].media.path, "Work/moved.png");
        fs::write(root.join("one two.png"), "replacement").unwrap();
        let next = load_at(cache, &[]).unwrap();
        let after = Neighborhood::from_catalog(&next, focus).unwrap();
        assert_eq!(after.art.illustrations.len(), 1);
        assert_eq!(after.art.illustrations[0].media.path, "Work/other.png");
    }

    #[test]
    fn local_art_uses_the_specific_edition_and_does_not_promote_missing_artwork() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("work");
        fs::create_dir(&root).unwrap();
        for (number, word) in [("01", "旧稿"), ("02", "新稿")] {
            fs::write(
                root.join(format!("scene-v{number}.md")),
                format!("# 试映 V{number}\n\n我想在{word}里留住暮色。\n\n![草图](lost.jpg)\n"),
            )
            .unwrap();
        }
        let c = load_at(
            tmp.path().join("cache/lineage/v1.json"),
            &[format!("Work={}", root.display())],
        )
        .unwrap();
        let old =
            Neighborhood::from_catalog(&c, crate::lineage::Focus::new("Work/scene-v01.md".into()))
                .unwrap();
        let new =
            Neighborhood::from_catalog(&c, crate::lineage::Focus::new("Work/scene-v02.md".into()))
                .unwrap();
        assert_eq!(old.identity.work_id, new.identity.work_id);
        let focus = new.carrier_focus(&old.identity.path);
        assert_eq!(focus.expected_file.as_ref(), Some(&old.identity.file_id));
        assert!(old.art.preview.contains("旧稿"));
        assert!(new.art.preview.contains("新稿"));
        assert!(old.art.proof.is_some());
        assert_ne!(old.art.proof, new.art.proof);
        let missing = old
            .inputs
            .iter()
            .find(|b| b.short_label() == "嵌入")
            .unwrap();
        assert!(missing.art.media.is_none() && missing.art.proof.is_none());
        let branch = serde_json::to_value(missing).unwrap();
        assert!(branch.get("art").is_none() && branch.get("kind").is_none());
    }

    #[test]
    fn markdown_reader_uses_the_indexed_carrier_and_verifies_the_entire_file() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache/lineage/v1.json");
        let root = temp.path().join("work");
        fs::create_dir_all(root.join("手册")).unwrap();
        let path = root.join("手册/档案.MARKDOWN");
        let body = format!("# 档案\n{}\n![图](图.png)\n", "一段记录\n".repeat(800));
        fs::write(&path, &body).unwrap();
        fs::write(root.join("依据.txt"), &body).unwrap();
        let c = load_at(cache.clone(), &[format!("Work={}", root.display())]).unwrap();
        assert!(c.markdown("Work/依据.txt").is_none());
        assert!(c.markdown("Work/未收录.md").is_none());
        let file = c.markdown("Work/手册/档案.MARKDOWN").unwrap();
        let (location, source) = file.read().unwrap();
        assert_eq!(location, path);
        assert_eq!(&*source, body);
        fs::write(&path, "另一个版本").unwrap();
        assert!(file.read().is_err());
        assert_eq!(&*source, body);
        let next = load_at(cache.clone(), &[]).unwrap();
        let updated = next.markdown("Work/手册/档案.MARKDOWN").unwrap();
        assert_eq!(&*updated.read().unwrap().1, "另一个版本");
        fs::remove_file(cache).unwrap();
        assert!(updated.read().is_err());
    }

    #[test]
    fn media_open_pins_the_file_and_rechecks_the_registration_and_revision() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache/lineage/v1.json");
        let root = temp.path().join("work");
        let folder = root.join("images");
        let path = folder.join("view.png");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&path, "original").unwrap();
        let register = || {
            let catalog = load_at(cache.clone(), &[format!("Work={}", root.display())]).unwrap();
            Overview::from_catalog(&catalog, "Work")
                .unwrap()
                .media
                .remove(0)
        };
        let item = register();
        let mut pinned = item.open().unwrap();
        // Same original file and metadata, reached through a new symlink.
        let moved = temp.path().join("outside");
        fs::rename(&folder, &moved).unwrap();
        symlink(&moved, &folder).unwrap();
        assert!(item.open().is_err());
        fs::remove_file(&folder).unwrap();
        fs::rename(&moved, &folder).unwrap();
        assert!(item.open().is_ok());
        // Even moving the original subdirectory back under a different
        // directory bearing the registered root's name must be rejected.
        fs::rename(&root, &moved).unwrap();
        fs::create_dir(&root).unwrap();
        fs::rename(moved.join("images"), &folder).unwrap();
        assert!(item.open().is_err());
        let item = register();
        fs::rename(&path, temp.path().join("old.png")).unwrap();
        fs::write(&path, "replacement").unwrap();
        assert!(item.open().is_err());
        let mut text = String::new();
        pinned.read_to_string(&mut text).unwrap();
        assert_eq!(text, "original");
        let item = register();
        fs::write(&path, "edited").unwrap();
        assert!(item.open().is_err());
        let item = register();
        let next = register();
        assert!(item.open().is_err());
        assert!(next.open().is_ok());
        fs::remove_file(cache).unwrap();
        assert!(next.open().is_err());
    }

    #[test]
    #[ignore = "requires MOHENG_V14_SNAPSHOT with the local v14 frozen corpus"]
    fn frozen_media_keeps_external_originals_out_of_the_player() {
        let snapshot = PathBuf::from(std::env::var_os("MOHENG_V14_SNAPSHOT").unwrap());
        let temp = tempfile::tempdir().unwrap();
        let catalog = load_at(
            temp.path().join("cache/lineage/v1.json"),
            &["Kairo", "Arualis", "NextKDE"].map(|name| snapshot.join(name).display().to_string()),
        )
        .unwrap();
        let map = Overview::from_catalog(&catalog, "Kairo").unwrap();
        // The local view and the overview share the art for the same
        // concrete source, including label-based roles and missing records.
        for path in [
            "journey-v.md",
            "finale-v01.md",
            "verses-iv.md",
            "verses-iv-player/README.md",
            "sleeping.md",
        ] {
            let index = map
                .works
                .iter()
                .position(|w| w.identity.path == format!("Kairo/{path}"))
                .unwrap();
            let work = &map.works[index];
            let card = &map.studio.cards[index];
            let Request::Canvas(focus) = work.carriers[0].open() else {
                panic!()
            };
            let local = Neighborhood::from_catalog(&catalog, focus).unwrap();
            assert_eq!(local.art.role, card.role);
            assert_eq!(local.art.title, card.title);
            assert_eq!(local.art.preview, card.preview);
            assert_eq!(local.art.proof, card.proof);
            assert_eq!(local.art.caption, work.caption);
            if path == "finale-v01.md" {
                let shot = local
                    .inputs
                    .iter()
                    .find(|b| b.short_label() == "采用")
                    .unwrap();
                assert_eq!(shot.art.role, "工程");
                assert_eq!(shot.target.version_label, "V04");
                assert!(
                    shot.art.preview.is_empty()
                        && shot.art.media.is_none()
                        && shot.art.proof.is_none()
                );
            }
        }
        let visible = map
            .studio
            .rows
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        let pages = visible
            .iter()
            .filter(|&&i| {
                let card = &map.studio.cards[i];
                card.proof.is_some() && card.line.is_some() && !card.preview.is_empty()
            })
            .count();
        assert_eq!((pages, visible.len()), (87, 89));
        assert!(
            map.studio
                .cards
                .iter()
                .all(|card| card.illustrations.is_empty())
        );
        assert_eq!(map.files, 94);
        assert!(map.media.is_empty());
        assert_eq!(map.tracks.len(), 25);
        assert!(
            map.works
                .iter()
                .any(|w| w.identity.status == "仅有记录" && w.category == "影像")
        );
        assert!(
            map.works
                .iter()
                .any(|w| w.identity.status == "未收录" && w.category == "图像")
        );
    }

    #[test]
    fn scope_filters_private_paths_and_rejects_replaced_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let private = root.join("moheng");
        fs::create_dir_all(&private).unwrap();
        fs::write(private.join("copy.md"), "private").unwrap();
        fs::write(root.join("credentials.json"), "secret").unwrap();
        fs::write(root.join(".hidden.md"), "hidden").unwrap();
        fs::write(root.join("note.md"), "hello").unwrap();
        symlink(&private, root.join("link")).unwrap();
        symlink(root.join("note.md"), root.join("alias.md")).unwrap();

        let mut c = group(&root);
        assert!(c.refresh(&private).unwrap());
        assert!(!c.refresh(&private).unwrap());
        assert_eq!(c.items.len(), 1);
        assert!(c.items.contains_key("Work/note.md"));
        assert!(c.path("Work/../other.md").is_none());
        assert!(c.path("Work//absolute.md").is_none());
        assert!(c.logical(&root.join("../other.md")).is_none());
        fs::rename(&root, temp.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(c.refresh(&private).is_err());
    }

    #[test]
    fn independent_identity_survives_rename_edit_and_path_reuse() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let private = root.join("private");
        let a = root.join("a.md");
        let b = root.join("b.md");
        let c = root.join("c.md");
        fs::write(&a, "v1").unwrap();
        let mut catalog = group(root);
        catalog.refresh(&private).unwrap();
        let birth_available = catalog.items["Work/a.md"].identity.is_some();
        fs::rename(&a, &b).unwrap();
        catalog.refresh(&private).unwrap();
        fs::rename(&b, &c).unwrap();
        fs::write(&c, "v2").unwrap();
        fs::write(&b, "new").unwrap();
        catalog.refresh(&private).unwrap();
        assert!(catalog.items["Work/b.md"].previous.is_empty());
        if birth_available {
            assert_eq!(
                catalog.items["Work/c.md"].previous,
                ["Work/a.md", "Work/b.md"]
            );
        }
        fs::hard_link(&c, &a).unwrap();
        catalog.refresh(&private).unwrap();
        for id in ["Work/c.md", "Work/a.md"] {
            assert!(catalog.items[id].identity.is_none());
            assert!(catalog.items[id].previous.is_empty());
        }
    }
}

/// A UI test may request a complete projection without ever consulting the
/// desktop registration or changing process-wide environment variables.
#[cfg(test)]
pub(crate) fn test_overview(cache: &Path, roots: &[String], subject: &str) -> super::Overview {
    let catalog = load_at(cache.join("cache/lineage/v1.json"), roots).unwrap();
    super::Overview::for_canvas(&catalog, subject).unwrap()
}

#[cfg(test)]
pub(in crate::lineage) fn test_catalog(cache: &Path, roots: &[String]) -> Catalog {
    load_at(cache.join("cache/lineage/v1.json"), roots).unwrap()
}
