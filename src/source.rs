use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

/// 克隆廉价的只读 UTF-8 文本源。
///
/// 所有变体内部均通过 [`Arc`] 共享底层存储，因此 [`Clone`] 仅增加引用计数，
/// 不会复制文本内容或重复创建内存映射。
#[derive(Clone)]
pub enum Source {
    /// 堆上持有的 UTF-8 字符串（例如由 `String` 构造、空文件或非普通文件读取）。
    Owned(Arc<str>),
    /// 通过内存映射持有的只读 UTF-8 文件内容。
    ///
    /// 只映射独占快照，原文件被截断不会影响阅读。
    Mmap(Arc<Snapshot>),
}

pub struct Snapshot(Mmap);
impl Deref for Snapshot {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owned(text) => f
                .debug_struct("Source::Owned")
                .field("len", &text.len())
                .finish(),
            Self::Mmap(mmap) => f
                .debug_struct("Source::Mmap")
                .field("len", &mmap.len())
                .finish(),
        }
    }
}

impl From<String> for Source {
    fn from(value: String) -> Self {
        Self::Owned(Arc::from(value))
    }
}

impl From<&str> for Source {
    fn from(value: &str) -> Self {
        Self::Owned(Arc::from(value))
    }
}

impl Deref for Source {
    type Target = str;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(text) => text,
            // SAFETY: `Source::Mmap` 仅在 `Source::open` 中通过 `std::str::from_utf8(&mmap)`
            // 校验成功后构造，且映射权限为只读（`PROT_READ`）。
            Self::Mmap(mmap) => unsafe { std::str::from_utf8_unchecked(mmap) },
        }
    }
}

impl Source {
    /// 打开指定路径并校验其内容为合法 UTF-8。
    ///
    /// - 在 Linux 上，对非空普通文件优先通过 `FICLONE` ioctl 克隆到同目录下的匿名临时文件
    ///   再进行只读私有映射（`PROT_READ | MAP_PRIVATE`），从而获得与原文件解耦的快照。
    /// - 不支持克隆时先复制到独占匿名临时文件，避免原地写入导致 SIGBUS 或破坏 UTF-8。
    /// - 空文件和非普通文件使用普通读取。
    /// # 错误
    ///
    /// - 底层文件打开、元数据查询、读取或映射失败时返回对应的 [`io::Error`]。
    /// - 文件内容不是合法 UTF-8 时返回 [`io::ErrorKind::InvalidData`]。
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;

        #[cfg(target_os = "linux")]
        if metadata.file_type().is_file() {
            if metadata.len() == 0 {
                // 既避免对真正空文件调用 mmap(len = 0) 触发 EINVAL，
                // 也兼容 /proc、/sys 等 st_size == 0 但实际可读的虚拟文件。
                return read_file_to_owned(&mut file);
            }
            return open_linux_regular_file(path, file);
        }

        #[cfg(not(target_os = "linux"))]
        let _ = metadata;

        read_file_to_owned(&mut file)
    }
}

fn read_file_to_owned(file: &mut File) -> io::Result<Source> {
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Source::from(text))
}

#[cfg(target_os = "linux")]
fn open_linux_regular_file(path: &Path, file: File) -> io::Result<Source> {
    use memmap2::MmapOptions;

    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    let mmap = match try_ficlone_snapshot(&file, parent) {
        Ok(snapshot) => {
            if snapshot.metadata()?.len() == 0 {
                return Ok(Source::Owned(Arc::from("")));
            }
            // SAFETY: `snapshot` 为当前函数独占的匿名临时文件，无其他句柄可修改或截断它；
            // 映射成功后文件描述符随 `snapshot` 一并关闭，内容作为不可变快照持有。
            unsafe { MmapOptions::new().map_copy_read_only(&snapshot)? }
        }
        Err(_) => {
            let mut snapshot = tempfile::tempfile()?;
            if io::copy(&mut &file, &mut snapshot)? == 0 {
                return Ok(Source::from(String::new()));
            }
            // SAFETY: only this scope owns the anonymous copy and no writer survives.
            unsafe { MmapOptions::new().map_copy_read_only(&snapshot)? }
        }
    };

    if let Err(err) = std::str::from_utf8(&mmap) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, err));
    }

    Ok(Source::Mmap(Arc::new(Snapshot(mmap))))
}

/// 尝试通过 Linux `FICLONE` ioctl 将 `src` 克隆到 `dir` 下的匿名临时文件。
#[cfg(target_os = "linux")]
fn try_ficlone_snapshot(src: &File, dir: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;

    // Linux <linux/fs.h>: #define FICLONE _IOW(0x94, 9, int)
    // 仅在已知使用标准 _IOW 编码的架构上直接发起 ioctl。
    #[cfg(any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "riscv32",
        target_arch = "loongarch64",
    ))]
    {
        const FICLONE: libc::Ioctl = 0x4004_9409 as libc::Ioctl;

        let snapshot = tempfile::tempfile_in(dir)?;
        // SAFETY: `snapshot` 与 `src` 均为有效且打开的文件描述符；
        // `FICLONE` 仅将 `src` 的数据块 reflink 克隆到 `snapshot`。
        let ret = unsafe { libc::ioctl(snapshot.as_raw_fd(), FICLONE, src.as_raw_fd()) };
        if ret == 0 {
            return Ok(snapshot);
        }
        Err(io::Error::last_os_error())
    }

    #[cfg(not(any(
        target_arch = "x86_64",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "arm",
        target_arch = "riscv64",
        target_arch = "riscv32",
        target_arch = "loongarch64",
    )))]
    {
        let _ = (src, dir);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "FICLONE ioctl number is not defined for this target architecture",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn from_string_derefs_and_clones_cheaply() {
        let original = Source::from(String::from("墨衡 v4\nHello"));
        let cloned = original.clone();

        assert_eq!(&*original, "墨衡 v4\nHello");
        assert_eq!(&*cloned, &*original);
        assert_eq!(original.as_ptr(), cloned.as_ptr());
        assert!(format!("{original:?}").contains("len"));
    }

    #[test]
    fn open_empty_file() {
        let tmp = tempfile::NamedTempFile::new().expect("create temp file");
        let source = Source::open(tmp.path()).expect("open empty file");

        assert!(source.is_empty());
        assert_eq!(&*source, "");
        assert!(matches!(source, Source::Owned(_)));
    }

    #[test]
    fn open_regular_file_utf8_and_clone() {
        let content = "第一行\nsecond line\n🚀\n";
        let mut tmp = tempfile::NamedTempFile::new().expect("create temp file");
        tmp.write_all(content.as_bytes()).expect("write temp file");
        tmp.flush().expect("flush temp file");

        let source = Source::open(tmp.path()).expect("open regular file");
        let cloned = source.clone();

        assert_eq!(&*source, content);
        assert_eq!(source.as_ptr(), cloned.as_ptr());
        #[cfg(target_os = "linux")]
        assert!(matches!(source, Source::Mmap(_)));
    }

    #[test]
    fn open_invalid_utf8_returns_invalid_data() {
        let mut tmp = tempfile::NamedTempFile::new().expect("create temp file");
        tmp.write_all(&[0xFF, 0xFE, 0xFD])
            .expect("write invalid utf8");
        tmp.flush().expect("flush temp file");

        let err = Source::open(tmp.path()).expect_err("invalid utf8 must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn open_missing_file_returns_not_found() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let missing = dir.path().join("does-not-exist.txt");

        let err = Source::open(&missing).expect_err("missing file must fail");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn open_directory_returns_error() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let err = Source::open(dir.path()).expect_err("opening directory must fail");
        assert!(err.kind() != io::ErrorKind::InvalidData);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn open_proc_virtual_file_with_zero_len_metadata() {
        let path = Path::new("/proc/self/stat");
        if path.exists() {
            let source = Source::open(path).expect("open /proc/self/stat");
            assert!(!source.is_empty());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ficlone_snapshot_survives_source_truncation_when_supported() {
        let mut tmp = tempfile::NamedTempFile::new().expect("create temp file");
        let initial = "snapshot content before truncation";
        tmp.write_all(initial.as_bytes()).expect("write initial");
        tmp.flush().expect("flush initial");

        let src_file = File::open(tmp.path()).expect("open source");
        let parent = tmp.path().parent().expect("parent dir");
        let Ok(snapshot) = try_ficlone_snapshot(&src_file, parent) else {
            // 当前文件系统不支持 FICLONE（如 ext4/tmpfs），跳过快照隔离断言。
            return;
        };

        let mmap = unsafe { memmap2::MmapOptions::new().map_copy_read_only(&snapshot) }
            .expect("mmap snapshot");
        tmp.as_file().set_len(0).expect("truncate original");

        assert_eq!(&mmap[..], initial.as_bytes());
    }
}
