const BASE: &str = "temp";

use super::BASE_DATA_DIR;
use crate::abi::message::file::FileUrl;
use crate::api::storage::file::{FileBackend, FileStorage};
use crate::config::ensure_dir;
use anyhow::Result;
use async_trait::async_trait;
use const_format::concatcp;
use dashmap::DashSet;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::time::{Duration, SystemTime};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tracing::{debug, error, info, trace, warn};
use url::Url;

pub static TEMP_DATA_DIR: LazyLock<&'static str> = LazyLock::new(|| {
    let path = concatcp!(BASE_DATA_DIR, "/", BASE);
    info!(path = path, "初始化临时文件存储目录");
    ensure_dir(path);
    path
});

static MANAGER: LazyLock<TempFileManager> = LazyLock::new(TempFileManager::new);

/// Start orphan reclamation even when no new temporary download occurs.
/// Must be called within a Tokio runtime.
pub fn initialize_temp_cleanup() {
    LazyLock::force(&MANAGER);
}

// --- 临时文件管理器 ---
pub struct TempFileManager {
    dir: PathBuf,
    cache: Arc<DashSet<String>>,
    counter: AtomicUsize,
    tx: mpsc::UnboundedSender<(Instant, PathBuf)>,
    grace: Duration,
}

impl TempFileManager {
    pub fn new() -> Self {
        Self::with_dir(
            Path::new(*TEMP_DATA_DIR).to_path_buf(),
            Duration::from_secs(60),
        )
    }

    fn with_dir(dir: PathBuf, grace: Duration) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let cache = Arc::new(DashSet::new());
        let now = SystemTime::now();
        info!(path = ?dir, "初始化临时文件管理器");
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    // Reserve every existing name, including directories and symlinks.
                    cache.insert(name);
                }
                // Never follow symlinks or remove directories during startup cleanup.
                let old_regular_file = entry.file_type().is_ok_and(|kind| kind.is_file())
                    && entry
                        .metadata()
                        .ok()
                        .filter(|metadata| metadata.is_file())
                        .and_then(|metadata| metadata.modified().ok())
                        .and_then(|modified| now.duration_since(modified).ok())
                        .is_some_and(|age| age > Duration::from_secs(24 * 60 * 60));
                if old_regular_file {
                    let _ = tx.send((Instant::now(), entry.path()));
                }
            }
            if !cache.is_empty() {
                warn!(
                    count = cache.len(),
                    "检测到未清理的临时文件，可能上次异常退出"
                );
            }
        } else {
            error!(path = ?dir, "读取临时文件存储目录失败");
        }

        tokio::spawn(Self::cleanup(rx, Arc::clone(&cache)));
        Self {
            dir,
            cache,
            counter: AtomicUsize::new(0),
            tx,
            grace,
        }
    }

    async fn cleanup(
        mut rx: mpsc::UnboundedReceiver<(Instant, PathBuf)>,
        cache: Arc<DashSet<String>>,
    ) {
        let mut deadlines = BinaryHeap::<Reverse<(Instant, PathBuf)>>::new();
        let mut pending = HashSet::new();
        let mut closed = false;
        loop {
            // Bound each synchronous I/O batch so a large backlog yields to other tasks.
            for _ in 0..64 {
                if !deadlines
                    .peek()
                    .is_some_and(|Reverse((at, _))| *at <= Instant::now())
                {
                    break;
                }
                let Reverse((_, path)) = deadlines.pop().unwrap();
                pending.remove(&path);
                match fs::remove_file(&path) {
                    Ok(()) => {
                        if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                            cache.remove(name);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                            cache.remove(name);
                        }
                    }
                    Err(e) => {
                        // A failed deletion must not make this name available for reuse.
                        error!(path = ?path, error = ?e, "删除临时文件失败");
                    }
                }
            }
            if deadlines
                .peek()
                .is_some_and(|Reverse((at, _))| *at <= Instant::now())
            {
                tokio::task::yield_now().await;
                continue;
            }
            if closed && deadlines.is_empty() {
                break;
            }
            let next = deadlines.peek().map(|Reverse((at, _))| *at);
            tokio::select! {
                biased;
                _ = async {
                    match next {
                        Some(at) => sleep_until(at).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {},
                request = rx.recv(), if !closed => {
                    match request {
                        Some((at, path)) => {
                            if pending.insert(path.clone()) {
                                deadlines.push(Reverse((at, path)));
                            }
                        }
                        None => closed = true,
                    }
                }
            }
        }
    }

    pub fn alloc_path(&self, filename: &str) -> PathBuf {
        // The API returns a path (not a Result); strip any supplied directory
        // components rather than allowing an absolute path or traversal to escape.
        let filename = Path::new(filename)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty() && *name != "." && *name != "..")
            .unwrap_or("t");
        let stem = Path::new(filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("t");
        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e))
            .unwrap_or_default();

        if self.cache.insert(filename.to_string()) {
            debug!(filename = filename, "分配临时文件路径成功 (无冲突)");
            return self.dir.join(filename);
        }
        // 文件名冲突，需要重试
        debug!(filename = filename, "临时文件路径冲突，开始重试分配");
        loop {
            let id = self.counter.fetch_add(1, Ordering::Relaxed);
            let new_name = format!("{}_{}{}", stem, id, ext);
            if self.cache.insert(new_name.clone()) {
                debug!(
                    original_name = filename,
                    new_name = new_name,
                    "分配临时文件路径成功 (重试)"
                );
                return self.dir.join(new_name);
            }
            trace!(new_name = new_name, "路径冲突，继续重试");
        }
    }

    pub fn release(&self, path: PathBuf, remove_disk: bool) {
        if path.parent() != Some(self.dir.as_path())
            || !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| self.cache.contains(name))
        {
            warn!(path = ?path, "拒绝清理未管理的临时文件路径");
            return;
        }
        if remove_disk {
            debug!(path = ?path, "临时文件标记为待删除");
            if let Err(e) = self.tx.send((Instant::now() + self.grace, path)) {
                error!(error = ?e, "发送临时文件到清理队列失败");
            }
        } else {
            debug!(path = ?path, "临时文件被标记为不自动删除，跳过清理");
        }
    }
}

// --- TempFile 结构重构 ---
#[derive(Debug)]
pub struct TempFile {
    pub path: PathBuf,
    pub remove_on_drop: bool,
}

impl TempFile {
    /// 仅内部使用的物理占坑构造
    fn prepare_internal(filename: &str, remove: bool) -> Self {
        let path = MANAGER.alloc_path(filename);

        Self {
            path,
            remove_on_drop: remove,
        }
    }
}

/// RAII: 当作用域结束时，TempFile 会自动从管理器中释放并删除磁盘文件
impl Drop for TempFile {
    fn drop(&mut self) {
        trace!(path = ?self.path, "TempFile 结构体被销毁 (Drop)");
        MANAGER.release(self.path.clone(), self.remove_on_drop);
    }
}

// --- 实现协议，支持 from_url 自动路由 ---

#[async_trait]
impl FileStorage for TempFile {
    fn get_path(&self) -> &PathBuf {
        &self.path
    }
    fn is_temp(&self) -> bool {
        true
    }
}

#[async_trait]
impl FileBackend for TempFile {
    /// 统一构造器：由 FileFromUrl 调用
    fn prepare(filename: &str) -> Self {
        // 默认 TempFile 在 from_url 场景下开启自动删除
        Self::prepare_internal(filename, true)
    }

    /// 下载完成钩子
    async fn on_complete(&mut self) -> Result<()> {
        Ok(())
    }
}

impl TempFile {
    pub async fn get_url(&self) -> String {
        let path_for_blocking = self.path.clone();
        debug!(path = ?path_for_blocking, "开始获取临时文件的 File URL");

        let absolute_path = tokio::task::spawn_blocking(move || {
            // 阻塞 I/O 运行在单独的线程上
            std::fs::canonicalize(&path_for_blocking).unwrap_or_else(|e| {
                error!(path = ?path_for_blocking, error = ?e, "获取文件规范路径失败");
                path_for_blocking
            })
        })
        .await
        .unwrap_or_else(|e| {
            error!(error = ?e, "文件规范路径获取任务执行失败");
            // 任务失败时，返回原始路径的克隆
            self.path.clone()
        });

        Url::from_file_path(absolute_path.clone())
            .map(|url| {
                debug!(path = ?absolute_path, url = url.as_str(), "成功将文件路径转换为 URL");
                url.into()
            })
            .unwrap_or_else(|_| {
                error!(path = ?absolute_path, "无法将文件路径转换为 URL");
                String::new()
            })
    }

    pub async fn to_fileurl(self) -> FileUrl {
        let url = self.get_url().await;
        debug!(url = url, "临时文件获取 FileUrl 成功");
        FileUrl::Raw(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, FileTimes};
    use tokio::time::{sleep, timeout};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("temp-manager-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn manager(&self, grace: Duration) -> TempFileManager {
            TempFileManager::with_dir(self.0.clone(), grace)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn wait_until(mut ready: impl FnMut() -> bool) {
        timeout(Duration::from_secs(1), async {
            while !ready() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cleanup did not finish within one second");
    }

    fn write_old(path: &Path) {
        fs::write(path, b"old").unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(
                FileTimes::new()
                    .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
            )
            .unwrap();
    }

    #[tokio::test]
    async fn burst_uses_independent_deadlines_and_keeps_grace() {
        let dir = TestDir::new();
        let manager = dir.manager(Duration::from_millis(80));
        let paths: Vec<_> = (0..32)
            .map(|i| {
                let path = manager.alloc_path(&format!("burst-{i}"));
                fs::write(&path, b"data").unwrap();
                path
            })
            .collect();
        for path in &paths {
            manager.release(path.clone(), true);
        }
        sleep(Duration::from_millis(20)).await;
        assert!(paths.iter().all(|path| path.exists()));
        assert_eq!(manager.cache.len(), paths.len());
        // Serial sleeps would take at least 2.56 seconds, not under one second.
        wait_until(|| manager.cache.is_empty()).await;
        assert!(paths.iter().all(|path| !path.exists()));
    }

    #[tokio::test]
    async fn later_release_has_its_own_grace() {
        let dir = TestDir::new();
        let manager = dir.manager(Duration::from_millis(200));
        let first = manager.alloc_path("first");
        let second = manager.alloc_path("second");
        fs::write(&first, b"data").unwrap();
        fs::write(&second, b"data").unwrap();
        manager.release(first.clone(), true);
        sleep(Duration::from_millis(100)).await;
        manager.release(second.clone(), true);
        wait_until(|| !manager.cache.contains("first")).await;
        assert!(second.exists());
        wait_until(|| !manager.cache.contains("second")).await;
    }

    #[tokio::test]
    async fn startup_only_cleans_old_regular_files() {
        let dir = TestDir::new();
        let old = dir.0.join("old");
        let recent = dir.0.join("recent");
        let future = dir.0.join("future");
        let folder = dir.0.join("folder");
        write_old(&old);
        fs::write(&recent, b"recent").unwrap();
        fs::write(&future, b"future").unwrap();
        File::options()
            .write(true)
            .open(&future)
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(3600)))
            .unwrap();
        fs::create_dir(&folder).unwrap();
        write_old(&folder.join("nested-old"));
        let manager = dir.manager(Duration::from_millis(20));
        wait_until(|| !manager.cache.contains("old")).await;
        assert!(!old.exists());
        for name in ["recent", "future", "folder"] {
            assert!(dir.0.join(name).exists());
            assert!(manager.cache.contains(name));
            assert_ne!(manager.alloc_path(name), dir.0.join(name));
        }
        assert!(folder.join("nested-old").exists());
    }

    #[tokio::test]
    async fn startup_does_not_follow_symlinks() {
        let dir = TestDir::new();
        let outside = TestDir::new();
        let target = outside.0.join("target");
        write_old(&target);
        let link = dir.0.join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&target, &link).is_err() {
            // Windows may require Developer Mode or elevated symlink privileges.
            return;
        }
        let manager = dir.manager(Duration::from_millis(10));
        sleep(Duration::from_millis(50)).await;
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(target.exists());
        assert!(manager.cache.contains("link"));
    }

    #[tokio::test]
    async fn missing_files_free_names_but_delete_failures_keep_reservations() {
        let dir = TestDir::new();
        let manager = dir.manager(Duration::from_millis(10));
        let missing = manager.alloc_path("missing");
        let failure = manager.alloc_path("failure");
        // remove_file must fail on a directory, even with elevated permissions.
        fs::create_dir(&failure).unwrap();
        fs::write(failure.join("child"), b"data").unwrap();
        manager.release(failure.clone(), true);
        manager.release(missing.clone(), true);
        wait_until(|| !manager.cache.contains("missing")).await;
        assert_eq!(manager.alloc_path("missing"), missing);
        assert!(manager.cache.contains("failure"));
        assert_ne!(manager.alloc_path("failure"), failure);
        assert!(failure.join("child").exists());
    }

    #[tokio::test]
    async fn preserved_files_keep_their_allocation() {
        let dir = TestDir::new();
        let manager = dir.manager(Duration::from_millis(10));
        let path = manager.alloc_path("preserved");
        fs::write(&path, b"data").unwrap();
        manager.release(path.clone(), false);
        sleep(Duration::from_millis(50)).await;
        assert!(path.exists());
        assert!(manager.cache.contains("preserved"));
        assert_ne!(manager.alloc_path("preserved"), path);
    }

    #[tokio::test]
    async fn paths_cannot_escape_managed_directory() {
        let dir = TestDir::new();
        let outside = TestDir::new();
        let manager = dir.manager(Duration::from_millis(10));
        let external = outside.0.join("external");
        fs::write(&external, b"keep").unwrap();
        for name in ["../escape", "..", ".", "", external.to_str().unwrap()] {
            let path = manager.alloc_path(name);
            assert_eq!(path.parent(), Some(dir.0.as_path()));
            assert!(path.file_name().is_some());
        }
        manager.release(external.clone(), true);
        manager.release(dir.0.join("..").join("external"), true);
        sleep(Duration::from_millis(50)).await;
        assert!(external.exists());
    }

    #[tokio::test]
    async fn queued_cleanup_survives_manager_drop() {
        let dir = TestDir::new();
        let manager = dir.manager(Duration::from_millis(10));
        let path = manager.alloc_path("queued");
        fs::write(&path, b"data").unwrap();
        manager.release(path.clone(), true);
        drop(manager);
        wait_until(|| !path.exists()).await;
    }
}
