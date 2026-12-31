//! Project-local UI state. Reading a Markdown file may check membership in
//! the existing registration, but never scans a project or updates its index.
use super::*;
use std::os::unix::ffi::OsStrExt;

const TREE: &str = "tree-v1-";
const PLAYBACK: &str = "playback-v1-";
const CHANGES: &str = "changes-v1-";
const LAYOUT: &str = "layout-v1-";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_PLAYBACK_BYTES: usize = 8 * 1024;
const MAX_CHANGES_BYTES: usize = 16 * 1024 * 1024;
const MAX_LAYOUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Slot {
    Tree,
    Playback,
    Changes,
    Layout,
}

#[derive(Clone)]
pub(crate) struct Position {
    pub(crate) key: String,
    cache: Arc<CacheVersion>,
    slot: Slot,
}

fn project_key(dir: &Path, root_key: &str) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"moheng/creation-tree/v1\0");
    hash.update(dir.as_os_str().as_bytes());
    hash.update(b"\0");
    hash.update(root_key.as_bytes());
    hash.finalize().to_hex().to_string()
}

impl Catalog {
    pub(in crate::lineage) fn position(&self, project: &str) -> Option<Position> {
        let i = self.roots.iter().position(|r| r.name == project)?;
        Some(Position::new(
            &self.roots[i].dir,
            self.root_keys.get(i)?,
            self.loaded.clone()?,
        ))
    }
}

#[derive(Deserialize)]
struct Registration {
    roots: Vec<Root>,
    root_keys: Vec<String>,
}

fn open(path: &Path) -> std::io::Result<File> {
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("文件类型不符"));
    }
    Ok(f)
}
fn registration(file: &Path) -> Option<Registration> {
    let mut bytes = Vec::new();
    open(file).ok()?.read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn registered_project(path: &Path) -> Option<(String, bool)> {
    registered_in(&cache().ok()?, path)
}

fn registered_in(file: &Path, path: &Path) -> Option<(String, bool)> {
    if !super::readable(path) {
        return None;
    }
    let registry = registration(file)?;
    let absolute = crate::lineage::graph::normalize(&std::path::absolute(path).ok()?)?;
    let i = registry
        .roots
        .iter()
        .position(|r| absolute.starts_with(&r.dir))?;
    let dir = &registry.roots[i].dir;
    let key = registry.root_keys.get(i)?;
    let relative = absolute.strip_prefix(dir).ok()?;
    if relative
        .iter()
        .any(|name| name.to_str().is_none_or(super::excluded))
        || root_key(dir).ok()? != *key
        || fs::canonicalize(path).ok()? != absolute
    {
        return None;
    }
    let scope = project_key(dir, key);
    let found = file.with_file_name(format!("{TREE}{scope}.json")).is_file();
    Some((scope, found))
}

impl Position {
    pub(super) fn new(dir: &Path, root_key: &str, cache: Arc<CacheVersion>) -> Self {
        Self {
            key: project_key(dir, root_key),
            cache,
            slot: Slot::Tree,
        }
    }
    pub(crate) fn playback(&self) -> Self {
        Self {
            slot: Slot::Playback,
            ..self.clone()
        }
    }
    pub(in crate::lineage) fn changes(&self) -> Self {
        Self {
            slot: Slot::Changes,
            ..self.clone()
        }
    }
    pub(crate) fn layout(&self) -> Self {
        Self {
            slot: Slot::Layout,
            ..self.clone()
        }
    }
    fn limit(&self) -> usize {
        match self.slot {
            Slot::Tree => MAX_BYTES,
            Slot::Playback => MAX_PLAYBACK_BYTES,
            Slot::Changes => MAX_CHANGES_BYTES,
            Slot::Layout => MAX_LAYOUT_BYTES,
        }
    }
    fn path(&self) -> PathBuf {
        let prefix = match self.slot {
            Slot::Tree => TREE,
            Slot::Playback => PLAYBACK,
            Slot::Changes => CHANGES,
            Slot::Layout => LAYOUT,
        };
        self.cache
            .file
            .with_file_name(format!("{prefix}{}.json", self.key))
    }
    pub(crate) fn read(&self) -> Option<Vec<u8>> {
        self.read_checked().ok().flatten()
    }
    pub(in crate::lineage) fn read_checked(&self) -> Fallible<Option<Vec<u8>>> {
        let file = match open(&self.path()) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(self.limit() as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > self.limit() {
            return Err("项目记录过大".into());
        }
        Ok(Some(bytes))
    }
    fn lock_registered(&self) -> Fallible<Option<File>> {
        let file = &self.cache.file;
        if !file.try_exists()? {
            return Ok(None);
        }
        let guard = lock(file)?;
        // Another window might have refreshed, replaced or cleared the
        // registration while this view was open. Never resurrect a cleared one.
        if !file.try_exists()? {
            return Ok(None);
        }
        if stamp(&fs::symlink_metadata(file)?) != self.cache.version
            && !registration(file).is_some_and(|r| {
                r.roots
                    .iter()
                    .zip(&r.root_keys)
                    .any(|(root, key)| project_key(&root.dir, key) == self.key)
            })
        {
            return Ok(None);
        }
        Ok(Some(guard))
    }
    pub(crate) fn save(&self, bytes: &[u8]) -> Fallible<()> {
        match self.slot {
            Slot::Changes => return Err("项目变化记录需要核对上次查看版本".into()),
            Slot::Layout => return Err("项目布局需要核对上次保存版本".into()),
            Slot::Playback if !self.fits(bytes) => return Err("播放记录过大".into()),
            Slot::Tree if !self.fits(bytes) => return Err("创作树记录过大".into()),
            _ => {}
        }
        let Some(_guard) = self.lock_registered()? else {
            return Ok(());
        };
        self.write(bytes)
    }
    pub(in crate::lineage) fn fits(&self, bytes: &[u8]) -> bool {
        bytes.len() <= self.limit()
    }
    pub(in crate::lineage) fn acknowledge(
        &self,
        bytes: &[u8],
        previous: Option<blake3::Hash>,
    ) -> Fallible<()> {
        if !matches!(self.slot, Slot::Changes) || !self.fits(bytes) {
            return Err("无效的项目变化记录".into());
        }
        self.save_versioned(bytes, previous)
    }
    pub(crate) fn save_layout(&self, bytes: &[u8], previous: Option<blake3::Hash>) -> Fallible<()> {
        if !matches!(self.slot, Slot::Layout) || !self.fits(bytes) {
            return Err("无效或过大的项目布局".into());
        }
        self.save_versioned(bytes, previous)
    }
    // A historical page can outlive an index refresh or another window's
    // edit. Check both versions under the same lock as the atomic write.
    fn save_versioned(&self, bytes: &[u8], previous: Option<blake3::Hash>) -> Fallible<()> {
        let _guard = self.lock_registered()?.ok_or("项目已取消登记")?;
        if stamp(&fs::symlink_metadata(&self.cache.file)?) != self.cache.version {
            return Err("项目索引已更新，请刷新后再试".into());
        }
        let current = self.read_checked()?;
        if current.as_deref() == Some(bytes) {
            return Ok(());
        }
        if current.as_deref().map(blake3::hash) != previous {
            return Err("本机项目记录已更新，请刷新后再试".into());
        }
        self.write(bytes)
    }
    fn write(&self, bytes: &[u8]) -> Fallible<()> {
        let mut temp = tempfile::NamedTempFile::new_in(self.cache.file.parent().unwrap())?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(self.path())?;
        Ok(())
    }
    pub(crate) fn forget(&self, expected: blake3::Hash) -> Fallible<()> {
        let Some(_guard) = self.lock_registered()? else {
            return Ok(());
        };
        // Check under the same lock as save. Stopping in one window must
        // not erase a newer bookmark written from another window.
        if self.read().is_none_or(|b| blake3::hash(&b) != expected) {
            return Ok(());
        }
        // Unlink this slot only. remove_file never follows a final symlink.
        match fs::remove_file(self.path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

pub(super) fn clear_positions(file: &Path) -> Fallible<()> {
    for entry in fs::read_dir(file.parent().unwrap())? {
        let entry = entry?;
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|s| {
                [TREE, PLAYBACK, CHANGES, LAYOUT]
                    .iter()
                    .find_map(|p| s.strip_prefix(p))
            })
            .and_then(|s| s.strip_suffix(".json"))
            .is_some_and(|k| k.len() == 64 && k.bytes().all(|c| c.is_ascii_hexdigit()))
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn layout_is_private_and_only_one_edit_of_the_same_revision_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let root = tmp.path().join("Drafts");
        fs::create_dir(&root).unwrap();
        let catalog = load_at(index.clone(), &[root.display().to_string()]).unwrap();
        let tree = catalog.position("Drafts").unwrap();
        let layout = tree.layout();
        for other in [tree.clone(), tree.playback(), tree.changes()] {
            assert_ne!(layout.path(), other.path());
            assert!(other.save_layout(b"wrong slot", None).is_err());
        }
        assert!(layout.save(b"unconditional").is_err());
        assert!(layout.read_checked().unwrap().is_none());
        let original = fs::read(&index).unwrap();
        layout.save_layout(b"start", None).unwrap();
        assert_eq!(
            fs::metadata(layout.path()).unwrap().permissions().mode() & 0o077,
            0
        );
        let previous = Some(blake3::hash(b"start"));
        let left_won = std::thread::scope(|scope| {
            let left = scope.spawn(|| layout.save_layout(b"left", previous).is_ok());
            let right = scope.spawn(|| layout.save_layout(b"right", previous).is_ok());
            let win = left.join().unwrap();
            assert_ne!(win, right.join().unwrap());
            win
        });
        let winner: &[u8] = if left_won { b"left" } else { b"right" };
        assert_eq!(layout.read().unwrap(), winner);
        layout.save_layout(winner, previous).unwrap();
        assert!(layout.save_layout(b"stale", previous).is_err());
        assert!(layout.save_layout(b"reset", None).is_err());
        assert!(
            layout
                .save_layout(&vec![0; MAX_LAYOUT_BYTES + 1], Some(blake3::hash(winner)))
                .is_err()
        );
        assert_eq!(layout.read().unwrap(), winner);
        assert_eq!(fs::read(index).unwrap(), original);
    }

    #[test]
    fn layout_cannot_survive_clear_or_be_recreated_by_an_old_index() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let root = tmp.path().join("Drafts");
        fs::create_dir(&root).unwrap();
        let roots = [root.display().to_string()];
        let slot = |c: Catalog| c.position("Drafts").unwrap().layout();
        let first = slot(load_at(index.clone(), &roots).unwrap());
        first.save_layout(b"old", None).unwrap();
        fs::write(root.join("trial.md"), "idea").unwrap();
        let next = slot(load_at(index.clone(), &[]).unwrap());
        let previous = Some(blake3::hash(b"old"));
        assert!(first.save_layout(b"overwrite", previous).is_err());
        assert_eq!(next.read().unwrap(), b"old");
        next.save_layout(b"updated", previous).unwrap();
        let unrelated = index.with_file_name("layout-v1-other.json");
        fs::write(&unrelated, "leave").unwrap();
        clear_at(&index).unwrap();
        assert!(!next.path().exists());
        assert!(next.save_layout(b"recreate", None).is_err());
        let fresh = slot(load_at(index, &roots).unwrap());
        assert!(next.save_layout(b"recreate", None).is_err());
        assert!(fresh.read_checked().unwrap().is_none());
        symlink(&unrelated, fresh.path()).unwrap();
        assert!(fresh.read_checked().is_err());
        assert!(fresh.save_layout(b"bad", None).is_err());
        assert_eq!(fs::read(unrelated).unwrap(), b"leave");
    }

    #[test]
    fn changes_are_guarded_by_the_index_and_previous_baseline_and_cleared() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let root = tmp.path().join("Drafts");
        fs::create_dir(&root).unwrap();
        let roots = [root.display().to_string()];
        let catalog = load_at(index.clone(), &roots).unwrap();
        let tree = catalog.position("Drafts").unwrap();
        let a = tree.changes();
        assert_ne!(a.path(), tree.path());
        assert_ne!(a.path(), tree.playback().path());
        a.acknowledge(b"first", None).unwrap();
        assert_eq!(
            fs::metadata(a.path()).unwrap().permissions().mode() & 0o077,
            0
        );
        assert!(a.acknowledge(b"other", None).is_err());
        let previous = Some(blake3::hash(b"first"));
        fs::write(root.join("draft.md"), "poem").unwrap();
        let updated = load_at(index.clone(), &[]).unwrap();
        let b = updated.position("Drafts").unwrap().changes();
        assert!(a.acknowledge(b"stale", previous).is_err());
        b.acknowledge(b"second", previous).unwrap();
        assert!(a.acknowledge(b"first", None).is_err());
        assert_eq!(b.read().unwrap(), b"second");
        let unrelated = index.with_file_name("changes-v1-not-a-key.json");
        fs::write(&unrelated, "leave").unwrap();
        clear_at(&index).unwrap();
        assert!(!b.path().exists());
        assert!(b.acknowledge(b"stale", None).is_err());
        load_at(index.clone(), &roots).unwrap();
        assert!(b.acknowledge(b"stale", None).is_err());
        symlink(&unrelated, b.path()).unwrap();
        let current = load_at(index, &[])
            .unwrap()
            .position("Drafts")
            .unwrap()
            .changes();
        assert!(current.read_checked().is_err());
        assert!(current.acknowledge(b"ignored", None).is_err());
        assert_eq!(fs::read(unrelated).unwrap(), b"leave");
    }

    #[test]
    fn playback_and_tree_are_independent_and_cleared_together() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let root = tmp.path().join("Edit");
        fs::create_dir(&root).unwrap();
        let doc = root.join("notes.md");
        fs::write(&doc, "# Notes").unwrap();
        fs::write(root.join("clip.mp4"), "cut").unwrap();
        let catalog = load_at(index.clone(), &[root.display().to_string()]).unwrap();
        let tree = catalog.position("Edit").unwrap();
        let play = catalog
            .asset("Edit/clip.mp4")
            .unwrap()
            .position()
            .playback();
        assert_eq!(play.key, tree.key);
        assert_eq!(play.path(), tree.playback().path());
        assert_eq!(play.path(), play.playback().path());
        assert_ne!(play.path(), tree.path());
        let mark = fs::read(&index).unwrap();
        play.save(&[1; MAX_PLAYBACK_BYTES]).unwrap();
        assert_eq!(play.read().unwrap().len(), MAX_PLAYBACK_BYTES);
        assert_eq!(registered_in(&index, &doc), Some((tree.key.clone(), false)));
        assert_eq!(
            fs::metadata(play.path()).unwrap().permissions().mode() & 0o077,
            0
        );
        assert!(play.save(&[0; MAX_PLAYBACK_BYTES + 1]).is_err());
        assert_eq!(play.read().unwrap().len(), MAX_PLAYBACK_BYTES);
        fs::write(play.path(), [0; MAX_PLAYBACK_BYTES + 1]).unwrap();
        assert!(play.read().is_none());
        tree.save(b"tree").unwrap();
        play.save(b"paused").unwrap();
        play.forget(blake3::hash(b"old")).unwrap();
        assert_eq!(play.read().unwrap(), b"paused");
        play.forget(blake3::hash(b"paused")).unwrap();
        play.forget(blake3::hash(b"paused")).unwrap();
        assert!(play.read().is_none());
        assert_eq!(tree.read().unwrap(), b"tree");
        assert_eq!(fs::read(&index).unwrap(), mark);

        let unrelated = index.with_file_name("playback-v1-unrelated.json");
        fs::write(&unrelated, "leave").unwrap();
        symlink(&unrelated, play.path()).unwrap();
        assert!(play.read().is_none());
        play.forget(blake3::hash(b"leave")).unwrap();
        assert_eq!(fs::read(&unrelated).unwrap(), b"leave");
        play.save(b"paused").unwrap();
        clear_at(&index).unwrap();
        play.save(b"stale").unwrap();
        assert!(!index.exists() && !tree.path().exists() && !play.path().exists());
        assert!(unrelated.is_file());
    }

    #[test]
    fn recording_revision_ignores_unrelated_refreshes_but_detects_a_recut() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let root = tmp.path().join("Edit");
        fs::create_dir(&root).unwrap();
        let clip = root.join("clip.mp4");
        fs::write(&clip, "cut").unwrap();
        let first = load_at(index.clone(), &[root.display().to_string()]).unwrap();
        let asset = first.asset("Edit/clip.mp4").unwrap();
        let play = asset.position().playback();
        fs::write(root.join("notes.md"), "# Notes").unwrap();
        let second = load_at(index.clone(), &[]).unwrap();
        let same = second.asset("Edit/clip.mp4").unwrap();
        assert_eq!(asset.revision_key(), same.revision_key());
        assert_eq!(asset.revision_key().len(), 64);
        play.save(b"paused").unwrap();
        assert_eq!(same.position().playback().read().unwrap(), b"paused");
        fs::write(&clip, "new cut").unwrap();
        let third = load_at(index, &[]).unwrap();
        let recut = third.asset("Edit/clip.mp4").unwrap();
        assert_ne!(asset.revision_key(), recut.revision_key());
        assert_eq!(asset.position().key, recut.position().key);
    }

    #[test]
    fn bookmark_is_private_atomic_and_scoped_even_after_a_directory_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("private/lineage/v1.json");
        let project = tmp.path().join("Same");
        fs::create_dir(&project).unwrap();
        let doc = project.join("work.md");
        fs::write(&doc, "# Title").unwrap();
        assert_eq!(registered_in(&index, &doc), None);
        assert!(!index.exists());
        let catalog = load_at(index.clone(), &[project.display().to_string()]).unwrap();
        let a = catalog.position("Same").unwrap();
        assert_eq!(registered_in(&index, &doc), Some((a.key.clone(), false)));
        let mark = fs::read(&index).unwrap();
        a.save(b"safe").unwrap();
        assert_eq!(a.read().unwrap(), b"safe");
        assert_eq!(
            fs::metadata(a.path()).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(fs::read(&index).unwrap(), mark);
        assert_eq!(registered_in(&index, &doc), Some((a.key.clone(), true)));
        assert!(a.save(&vec![0; MAX_BYTES + 1]).is_err());
        assert_eq!(a.read().unwrap(), b"safe");
        let hidden = project.join(".private.md");
        fs::write(&hidden, "# Private").unwrap();
        assert_eq!(registered_in(&index, &hidden), None);
        let indirect = project.join("shortcut.md");
        symlink(&doc, &indirect).unwrap();
        assert_eq!(registered_in(&index, &indirect), None);
        fs::rename(&project, tmp.path().join("Old")).unwrap();
        fs::create_dir(&project).unwrap();
        fs::write(&doc, "# Title").unwrap();
        assert_eq!(registered_in(&index, &doc), None);
        let b = load_at(index.clone(), &[project.display().to_string()])
            .unwrap()
            .position("Same")
            .unwrap();
        assert_ne!(a.key, b.key);
        assert!(b.read().is_none());
        b.save(b"new").unwrap();
        a.save(b"stale").unwrap();
        b.playback().save(b"current").unwrap();
        a.playback().save(b"stale").unwrap();
        a.forget(blake3::hash(b"safe")).unwrap();
        assert!(a.playback().read().is_none());
        assert_eq!(b.playback().read().unwrap(), b"current");
        assert_eq!(a.read().unwrap(), b"safe");
        assert_eq!(b.read().unwrap(), b"new");
        let unrelated = index.with_file_name("tree-v1-unrelated.json");
        fs::write(&unrelated, "leave").unwrap();
        clear_positions(&index).unwrap();
        fs::remove_file(&index).unwrap();
        b.save(b"stale").unwrap();
        assert!(a.read().is_none() && b.read().is_none() && unrelated.is_file());
    }
}
