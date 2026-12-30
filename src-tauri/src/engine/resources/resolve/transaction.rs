use std::collections::{HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, SystemTime};

use tokio::sync::{Mutex, OwnedMutexGuard};

use super::{cache_path, local, InstallPlan, ResFile};
use crate::engine::download::{sha1_file, DownloadReport, DownloadTask, Downloader, ProgressFn};
use crate::engine::{cancel, safepath, Error, Result};

static SWAP: Mutex<()> = Mutex::const_new(());

// 下载器按目标名续传 .part，同一个缓存文件不能有两个写入者。
pub(crate) async fn cache_locks(mut paths: Vec<PathBuf>) -> Result<Vec<OwnedMutexGuard<()>>> {
    type Locks = HashMap<PathBuf, Weak<Mutex<()>>>;
    static LOCKS: LazyLock<std::sync::Mutex<Locks>> = LazyLock::new(Default::default);
    #[cfg(windows)]
    for path in &mut paths {
        *path = PathBuf::from(path.to_string_lossy().to_lowercase());
    }
    paths.sort();
    paths.dedup();
    let mut guards = vec![];
    LOCKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, v| v.strong_count() > 0);
    for path in paths {
        let lock = {
            let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
            let entry = locks.entry(path).or_default();
            let lock = entry.upgrade().unwrap_or_default();
            *entry = Arc::downgrade(&lock);
            lock
        };
        guards.push(match cancel::current() {
            Some(token) => tokio::select! {
                _ = token.cancelled() => return Err(cancel::error()),
                guard = lock.lock_owned() => guard,
            },
            None => lock.lock_owned().await,
        });
    }
    Ok(guards)
}

pub(crate) fn check_cache_path(cache: &Path, path: &Path) -> Result<()> {
    safepath::no_links(cache, path)?;
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    safepath::no_links(cache, Path::new(&part))
}

pub(in crate::engine::resources) struct Staging {
    pub(in crate::engine::resources) path: PathBuf,
    keep: bool,
}

fn clean_stale(parent: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.len() != 32 || !name.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if !meta.is_dir() || safepath::no_links(parent, &path.join("old")).is_err() {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        if !now.duration_since(modified).is_ok_and(|age| age > Duration::from_secs(86400)) {
            continue;
        }
        // 只用非递归删除试探 old，哪怕清理时刚好有旧文件移进来也不能删掉它。
        if let Err(e) = fs::remove_dir(path.join("old")) {
            if e.kind() != std::io::ErrorKind::NotFound {
                continue;
            }
        }
        let Ok(files) = fs::read_dir(&path) else { continue };
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name.strip_suffix(".part").unwrap_or(&name).parse::<usize>().is_ok() && file.file_type().is_ok_and(|t| t.is_file()) {
                let _ = fs::remove_file(file.path());
            }
        }
        let _ = fs::remove_dir(path);
    }
}

impl Staging {
    pub(in crate::engine::resources) fn create(root: &Path) -> Result<Self> {
        let parent = root.join(".godbbs-staging");
        let path = parent.join(uuid::Uuid::new_v4().simple().to_string());
        safepath::no_links(root, &path)?;
        fs::create_dir_all(&parent)?;
        clean_stale(&parent, SystemTime::now());
        // 上一批刚好清掉空的父目录时，再建一次；随机目录已存在则绝不接管。
        if let Err(e) = fs::create_dir(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.into());
            }
            fs::create_dir_all(&parent)?;
            fs::create_dir(&path)?;
        }
        let stage = Self { path, keep: false };
        fs::create_dir(stage.path.join("old"))?;
        Ok(stage)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
            if let Some(parent) = self.path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}

fn file_error(name: &str, reason: impl std::fmt::Display) -> Error {
    Error::coded("resource.swap", &[("name", &name), ("reason", &reason)], format!("无法替换「{name}」：{reason}。原文件没有改动，请重试"))
}

pub(super) fn validate(dir: &Path, plan: &InstallPlan) -> Result<()> {
    let mut names = HashSet::new();
    for item in &plan.items {
        let name = &item.file.filename;
        local::safe_path(dir, name)?;
        if !names.insert(name.to_lowercase()) {
            return Err(Error::coded("resource.duplicate", &[("name", name)], format!("安装计划中有重名文件「{name}」，请分开安装")));
        }
        for old in &item.replaces {
            local::safe_path(dir, old)?;
        }
    }
    Ok(())
}

async fn same(path: &Path, file: &ResFile) -> bool {
    let Some(hash) = &file.sha1 else { return false };
    sha1_file(path).await.is_ok_and(|h| h.eq_ignore_ascii_case(hash))
}

pub(in crate::engine::resources) struct Changes {
    pub(in crate::engine::resources) old: Vec<String>,
    pub(in crate::engine::resources) new: Vec<(String, PathBuf)>,
}

// 下载期间别的安装可能已经换过文件，拿到互斥锁后必须重新看一次。
async fn changes(dir: &Path, plan: &InstallPlan, stage: &Staging) -> Result<Changes> {
    let mut old = Vec::new();
    let mut new = Vec::new();
    let mut unchanged = HashSet::new();
    for (i, item) in plan.items.iter().enumerate() {
        cancel::check()?;
        let name = &item.file.filename;
        let dest = local::safe_path(dir, name)?;
        safepath::no_links(dir, &dest)?;
        if dest.is_file() && same(&dest, &item.file).await {
            unchanged.insert(dest.canonicalize().map_err(|e| file_error(name, e))?);
        } else {
            let ready = stage.path.join(i.to_string());
            safepath::no_links(&stage.path, &ready)?;
            if !ready.is_file() {
                return Err(file_error(name, "下载期间目标文件发生了变化"));
            }
            if dest.try_exists().map_err(|e| file_error(name, e))? {
                old.push(name.clone());
            }
            new.push((name.clone(), ready));
        }
    }
    for name in plan.items.iter().flat_map(|i| &i.replaces) {
        let dest = local::safe_path(dir, name)?;
        if !unchanged.is_empty() && dest.canonicalize().is_ok_and(|p| unchanged.contains(&p)) {
            continue;
        }
        old.push(name.clone());
    }
    old.sort();
    old.dedup();
    Ok(Changes { old, new })
}

#[derive(Debug)]
struct Undo {
    created: bool,
    moved: Vec<(PathBuf, PathBuf)>,
    placed: Vec<(PathBuf, PathBuf)>,
}

fn swap(dir: &Path, stage: &mut Staging, changes: Changes) -> Result<Undo> {
    let backup = stage.path.join("old");
    let mut created = false;
    let mut moved = Vec::new();
    let mut placed = Vec::new();
    // 即使换文件的线程意外中断，清理守卫也不能把旧文件一起删掉。
    stage.keep = true;
    let mut apply = || -> Result<()> {
        if !dir.exists() {
            fs::create_dir(dir).map_err(|e| file_error(&dir.display().to_string(), e))?;
            created = true;
        }
        for name in &changes.old {
            let dest = local::safe_path(dir, name)?;
            let saved = local::safe_path(&backup, name)?;
            let meta = match fs::symlink_metadata(&dest) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                r => r.map_err(|e| file_error(name, e))?,
            };
            if !meta.is_file() {
                return Err(file_error(name, "目标不是普通文件"));
            }
            fs::rename(&dest, &saved).map_err(|e| file_error(name, e))?;
            moved.push((dest, saved));
        }
        for (name, ready) in &changes.new {
            let dest = local::safe_path(dir, name)?;
            if dest.try_exists().map_err(|e| file_error(name, e))? {
                return Err(file_error(name, "目标已被占用"));
            }
            fs::rename(ready, &dest).map_err(|e| file_error(name, e))?;
            placed.push((dest, ready.clone()));
        }
        Ok(())
    };
    if let Err(error) = apply() {
        rollback(dir, stage, &placed, &moved, created)?;
        stage.keep = false;
        return Err(error);
    }
    Ok(Undo { created, moved, placed })
}

/// 混合拖入时各目录可能在不同的盘上。全部换入成功后才能清理任一目录的备份。
pub(in crate::engine::resources) fn swap_batch(batch: Vec<(PathBuf, Staging, Changes)>) -> Result<()> {
    let mut done = Vec::new();
    for (dir, mut stage, changes) in batch {
        match swap(&dir, &mut stage, changes) {
            Ok(undo) => done.push((dir, stage, undo)),
            Err(mut error) => {
                for (dir, mut stage, undo) in done.into_iter().rev() {
                    match rollback(&dir, &stage, &undo.placed, &undo.moved, undo.created) {
                        Ok(()) => stage.keep = false,
                        Err(e) => error = e,
                    }
                }
                return Err(error);
            }
        }
    }
    for (_, stage, _) in &mut done {
        stage.keep = false;
    }
    Ok(())
}

fn rollback(dir: &Path, stage: &Staging, placed: &[(PathBuf, PathBuf)], moved: &[(PathBuf, PathBuf)], created: bool) -> Result<()> {
    let mut failed = Vec::new();
    for (dest, ready) in placed.iter().rev() {
        if fs::rename(dest, ready).is_err() {
            failed.push(dest.display().to_string());
        }
    }
    for (dest, saved) in moved.iter().rev() {
        if dest.exists() || fs::rename(saved, dest).is_err() {
            failed.push(dest.display().to_string());
        }
    }
    if created {
        let _ = fs::remove_dir(dir);
    }
    if !failed.is_empty() {
        let names = failed.join("、");
        let backup = stage.path.join("old");
        let path = backup.display();
        return Err(Error::coded("resource.rollback", &[("name", &names), ("path", &path)],
            format!("「{names}」回滚失败，请先检查资源目录。未恢复的旧文件保留在 {path}")));
    }
    Ok(())
}

pub(in crate::engine::resources) async fn swap_lock() -> Result<tokio::sync::MutexGuard<'static, ()>> {
    Ok(match cancel::current() {
        Some(token) => tokio::select! {
            _ = token.cancelled() => return Err(cancel::error()),
            lock = SWAP.lock() => lock,
        },
        None => SWAP.lock().await,
    })
}

// 玩家可能用 junction 共享整个资源目录，暂存和换文件都固定在真实目标所在的盘。
pub(in crate::engine::resources) fn resolve_dir(dir: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(dir) {
        Ok(_) => Ok(dir.canonicalize()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(dir.to_owned()),
        Err(e) => Err(e.into()),
    }
}

pub async fn execute(
    downloader: &Downloader,
    dir: &Path,
    plan: &InstallPlan,
    cache_dir: Option<&Path>,
    on_progress: ProgressFn,
) -> Result<DownloadReport> {
    execute_guarded(downloader, dir, plan, cache_dir, on_progress, |_| async { Ok(()) }).await
}

pub async fn execute_guarded<G, F>(
    downloader: &Downloader,
    dir: &Path,
    plan: &InstallPlan,
    cache_dir: Option<&Path>,
    on_progress: ProgressFn,
    maintain: impl Fn(bool) -> F,
) -> Result<DownloadReport>
where
    G: Send + 'static,
    F: Future<Output = Result<G>>,
{
    validate(dir, plan)?;
    let resolved = resolve_dir(dir)?;
    let dir = resolved.as_path();
    let root = dir.parent().ok_or_else(|| Error::Other("找不到资源所在的游戏目录".into()))?;
    safepath::no_links(root, dir)?;
    if plan.items.is_empty() {
        cancel::check()?;
        return Ok(DownloadReport::default());
    }
    let stage = Staging::create(root)?;
    let mut tasks = Vec::new();
    let mut cached = Vec::new();
    let mut replacing = plan.items.iter().any(|i| !i.replaces.is_empty());
    for (i, item) in plan.items.iter().enumerate() {
        cancel::check()?;
        let file = &item.file;
        let dest = local::safe_path(dir, &file.filename)?;
        safepath::no_links(dir, &dest)?;
        if dest.try_exists().map_err(|e| file_error(&file.filename, e))? {
            if dest.is_file() && same(&dest, file).await {
                continue;
            }
            replacing = true;
        }
        let ready = stage.path.join(i.to_string());
        check_cache_path(&stage.path, &ready)?;
        let path = if let (Some(cache), Some(_)) = (cache_dir, &file.sha1) {
            let path = cache_path(cache, file);
            check_cache_path(cache, &path)?;
            cached.push((path.clone(), ready, file));
            path
        } else {
            ready
        };
        tasks.push(DownloadTask { path, url: file.url.clone(), sha1: file.sha1.clone(), size: (file.size > 0).then_some(file.size) });
    }
    if replacing {
        drop(maintain(false).await?);
    }
    let skipped = plan.items.len() - tasks.len();
    let locks = cache_locks(cached.iter().map(|(p, _, _)| p.clone()).collect()).await?;
    cancel::check()?;
    let mut report = downloader.download_all(tasks, on_progress).await;
    report.total += skipped;
    report.skipped += skipped;
    cancel::check()?;
    if !report.failed.is_empty() {
        return Ok(report);
    }
    for (path, ready, file) in cached {
        cancel::check()?;
        tokio::fs::copy(path, &ready).await.map_err(|e| file_error(&file.filename, e))?;
        if !same(&ready, file).await {
            return Err(file_error(&file.filename, "暂存文件校验失败"));
        }
    }
    drop(locks);
    let lock = swap_lock().await?;
    cancel::check()?;
    safepath::no_links(root, dir)?;
    safepath::no_links(root, &stage.path.join("old"))?;
    let changes = changes(dir, plan, &stage).await?;
    cancel::check()?;
    // 确认清单后可能又装了同名文件，补前置不能覆盖后来出现的文件。
    if plan.dependencies_only {
        if let Some(name) = changes.old.first() {
            return Err(Error::coded("resource.exists", &[("name", name)], format!("文件「{name}」已经存在，请先处理重名文件")));
        }
    }
    let guard = if plan.dependencies_only || replacing || !changes.old.is_empty() { Some(maintain(true).await?) } else { None };
    let token = cancel::current();
    let dir = dir.to_owned();
    let backup = stage.path.join("old");
    tokio::task::spawn_blocking(move || {
        if token.is_some_and(|t| t.is_cancelled()) {
            return Err(cancel::error());
        }
        let result = swap_batch(vec![(dir, stage, changes)]);
        drop(guard);
        drop(lock);
        result
    }).await.map_err(|e| {
        let path = backup.display();
        Error::coded("resource.rollback", &[("name", &e), ("path", &path)], format!("替换任务意外中断：{e}。请检查资源目录，未恢复的旧文件保留在 {path}"))
    })??;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{PlanItem, ResourceSource};
    use crate::engine::mirror::Source;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn downloader() -> Downloader {
        let mut d = Downloader::new(reqwest::Client::builder().no_proxy().build().unwrap(), Source::Official, 2);
        d.retries = 1;
        d
    }

    fn item(name: &str, old: &[&str]) -> PlanItem {
        PlanItem {
            source: ResourceSource::Modrinth, project_id: name.into(), title: name.into(), version_id: "v".into(), version_number: "1".into(),
            file: ResFile { filename: name.into(), sha1: Some("aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d".into()), size: 5, url: String::new() },
            required_by: None, replaces: old.iter().map(|s| s.to_string()).collect(), compat: None, note: None, alternative: None,
            roots: vec![], incompatible: vec![], unresolved: vec![],
        }
    }

    async fn serve_once() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            reader.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").await.unwrap();
        });
        url
    }

    fn checker(cache_dir: PathBuf) -> super::super::Checker {
        super::super::Checker {
            env: super::super::GameEnv { mc: "1.21".into(), loader: None, loader_version: None, runtime_jar: None },
            runtime: None, cache_dir, downloader: downloader(),
        }
    }

    #[tokio::test]
    async fn dependency_repair_cannot_overwrite_a_later_install() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        fs::create_dir(&dir).unwrap();
        let mut dep = item("lib.jar", &[]);
        dep.file.url = serve_once().await;
        let plan = InstallPlan { items: vec![dep], dependencies_only: true, ..Default::default() };
        fs::write(dir.join("lib.jar"), b"user version").unwrap();
        assert!(execute(&downloader(), &dir, &plan, None, Arc::new(|_| {})).await.is_err());
        assert_eq!(fs::read(dir.join("lib.jar")).unwrap(), b"user version");
    }

    #[tokio::test]
    async fn prefetch_reports_the_batch_and_does_not_check_failed_files() {
        let temp = tempfile::tempdir().unwrap();
        let c = checker(temp.path().to_owned());
        let mut good = item("good.jar", &[]).file;
        good.url = serve_once().await;
        let bad = item("bad.jar", &[]).file;
        fs::write(cache_path(&c.cache_dir, &bad), b"stale").unwrap();
        let last = Arc::new(std::sync::Mutex::new(crate::engine::download::Progress::default()));
        let progress: ProgressFn = Arc::new({
            let last = last.clone();
            move |p| *last.lock().unwrap() = p
        });
        let checks = super::super::check_files(&c, &[&good, &bad], progress, false).await.unwrap();
        let p = last.lock().unwrap();
        assert_eq!((p.total_files, p.finished_files, p.failed_files), (2, 1, 1));
        assert_eq!(fs::read(cache_path(&c.cache_dir, &good)).unwrap(), b"hello");
        assert_eq!(checks[1].0.status, super::super::CompatStatus::Unknown);
        assert!(checks[1].0.notes[0].contains("下载失败"));
    }

    #[tokio::test]
    async fn cancelling_prefetch_stops_planning_before_resolution() {
        use super::super::{update_plan, ResourceApi, ResourceKind, ResourceVersion, Target, UpdateRoot};
        let temp = tempfile::tempdir().unwrap();
        let c = checker(temp.path().join("cache"));
        let target = Target { dir: temp.path().join("mods"), kind: ResourceKind::Mod, game_version: None, loader: None };
        fs::create_dir(&target.dir).unwrap();
        fs::write(target.dir.join("old.jar"), b"old").unwrap();
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let resource = ResourceVersion {
            source: ResourceSource::Modrinth, project_id: "a".into(), id: "2".into(), version_number: "2".into(), name: "a".into(),
            game_versions: vec![], loaders: vec![], published: String::new(), release_type: "release".into(), dependencies: vec![],
            file: Some(ResFile { filename: "new.jar".into(), sha1: None, size: 5, url: serve_once().await }),
        };
        let updates = vec![UpdateRoot { resource, filename: "old.jar".into(), enabled: true }];
        let token = cancel::CancelToken::default();
        let progress: ProgressFn = Arc::new({
            let token = token.clone();
            move |p: crate::engine::download::Progress| if p.finished_files == 1 { token.cancel(); }
        });
        let result = cancel::scope(token, update_plan(&api, &target, updates, &c, progress)).await;
        assert!(matches!(result, Err(Error::Coded { key: "cancelled", .. })));
        assert_eq!(fs::read_dir(&c.cache_dir).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&target.dir).unwrap().count(), 1);
        assert_eq!(fs::read(target.dir.join("old.jar")).unwrap(), b"old");
    }

    #[tokio::test]
    async fn linked_resource_directory_stages_beside_the_real_target() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("game");
        let shared = temp.path().join("shared");
        let target = shared.join("mods");
        let link = game.join("mods");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir(&game).unwrap();
        #[cfg(windows)]
        if !std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&target).output().is_ok_and(|o| o.status.success()) {
            return;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        fs::write(target.join("old.jar"), b"old").unwrap();
        let mut a = item("new.jar", &["old.jar"]);
        a.file.url = serve_once().await;
        let plan = InstallPlan { items: vec![a], ..Default::default() };
        let check = |_| {
            assert!(shared.join(".godbbs-staging").is_dir());
            assert!(!game.join(".godbbs-staging").exists());
            std::future::ready(Ok(()))
        };
        let r = execute_guarded(&downloader(), &link, &plan, None, Arc::new(|_| {}), check).await.unwrap();
        assert!(r.failed.is_empty());
        assert_eq!(fs::read(link.join("new.jar")).unwrap(), b"hello");
        assert!(!target.join("old.jar").exists());
        assert!(!shared.join(".godbbs-staging").exists());
    }

    #[test]
    fn stale_cleanup_keeps_backups_and_recent_downloads() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join(".godbbs-staging");
        let make = || {
            let path = parent.join(uuid::Uuid::new_v4().simple().to_string());
            fs::create_dir_all(path.join("old")).unwrap();
            fs::write(path.join("0.part"), b"partial").unwrap();
            path
        };
        let empty = make();
        let missing = make();
        fs::remove_dir(missing.join("old")).unwrap();
        let saved = make();
        fs::write(saved.join("old/a.jar"), b"original").unwrap();
        clean_stale(&parent, SystemTime::now());
        assert!(empty.join("0.part").exists() && missing.exists());
        clean_stale(&parent, SystemTime::now() + Duration::from_secs(90000));
        assert!(!empty.exists() && !missing.exists());
        assert_eq!(fs::read(saved.join("old/a.jar")).unwrap(), b"original");
        assert!(saved.join("0.part").exists());
    }

    #[tokio::test]
    async fn partial_failure_leaves_mods_untouched_and_retry_reuses_cache() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, cache) = (temp.path().join("mods"), temp.path().join("cache"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("old.jar"), b"old").unwrap();
        let mut a = item("new.jar", &["old.jar"]);
        a.file.url = serve_once().await;
        let mut b = item("other.jar", &[]);
        b.file.sha1 = None;
        let mut plan = InstallPlan { items: vec![a, b], ..Default::default() };
        let d = downloader();
        let r = execute(&d, &dir, &plan, Some(&cache), Arc::new(|_| {})).await.unwrap();
        assert_eq!((r.downloaded, r.failed.len()), (1, 1));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read(dir.join("old.jar")).unwrap(), b"old");
        assert!(!temp.path().join(".godbbs-staging").exists());
        plan.items[1].file.url = serve_once().await;
        let r = execute(&d, &dir, &plan, Some(&cache), Arc::new(|_| {})).await.unwrap();
        assert_eq!((r.skipped, r.downloaded, r.failed.len()), (1, 1, 0));
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        assert!(!dir.join("old.jar").exists());
        assert_eq!(fs::read(dir.join("other.jar")).unwrap(), b"hello");
    }

    #[test]
    fn failed_second_move_restores_every_old_file() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("same.jar"), b"original").unwrap();
        fs::write(dir.join("old.jar"), b"old").unwrap();
        let mut stage = Staging::create(temp.path()).unwrap();
        fs::write(stage.path.join("0"), b"new").unwrap();
        let changes = Changes {
            old: vec!["same.jar".into(), "old.jar".into()],
            new: vec![("same.jar".into(), stage.path.join("0")), ("second.jar".into(), stage.path.join("missing"))],
        };
        let error = swap(&dir, &mut stage, changes).unwrap_err();
        assert!(error.to_string().contains("second.jar"));
        assert_eq!(fs::read(dir.join("same.jar")).unwrap(), b"original");
        assert_eq!(fs::read(dir.join("old.jar")).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn failure_in_another_folder_rolls_back_the_whole_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mods = root.join("mods");
        fs::create_dir(&mods).unwrap();
        fs::write(mods.join("old.jar"), b"original").unwrap();
        let first = Staging::create(root).unwrap();
        let second = Staging::create(root).unwrap();
        let ready = first.path.join("0");
        fs::write(&ready, b"new").unwrap();
        let missing = second.path.join("1");
        let result = swap_batch(vec![
            (mods.clone(), first, Changes { old: vec!["old.jar".into()], new: vec![("new.jar".into(), ready)] }),
            (root.join("shaderpacks"), second, Changes { old: vec![], new: vec![("s.zip".into(), missing)] }),
        ]);
        assert!(result.is_err());
        assert_eq!(fs::read(mods.join("old.jar")).unwrap(), b"original");
        assert!(!mods.join("new.jar").exists() && !root.join("shaderpacks").exists());
    }

    #[test]
    fn failed_rollback_preserves_backups_and_other_staging_directories() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("old.jar"), b"old").unwrap();
        let other = Staging::create(temp.path()).unwrap();
        let mut stage = Staging::create(temp.path()).unwrap();
        let backup = stage.path.join("old");
        let dest = dir.join("old.jar");
        let saved = backup.join("old.jar");
        fs::rename(&dest, &saved).unwrap();
        fs::create_dir(&dest).unwrap();
        stage.keep = true;
        let error = rollback(&dir, &stage, &[], &[(dest, saved)], false).unwrap_err();
        drop(stage);
        assert!(other.path.is_dir());
        assert!(error.to_string().contains(&backup.display().to_string()));
        assert_eq!(fs::read(backup.join("old.jar")).unwrap(), b"old");
    }

    #[tokio::test]
    async fn same_name_and_disabled_update_are_swapped_together() {
        let temp = tempfile::tempdir().unwrap();
        let (dir, cache) = (temp.path().join("mods"), temp.path().join("cache"));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&cache).unwrap();
        fs::write(dir.join("a.jar"), b"older").unwrap();
        fs::write(dir.join("b1.jar.disabled"), b"old").unwrap();
        let a = item("a.jar", &[]);
        let b = item("b2.jar.disabled", &["b1.jar.disabled", "gone.jar"]);
        fs::write(cache_path(&cache, &a.file), b"hello").unwrap();
        fs::write(cache_path(&cache, &item("b2.jar", &[]).file), b"hello").unwrap();
        let plan = InstallPlan { items: vec![a, b], ..Default::default() };
        let result = execute(&downloader(), &dir, &plan, Some(&cache), Arc::new(|_| {})).await.unwrap();
        assert!(result.failed.is_empty());
        assert_eq!(fs::read(dir.join("a.jar")).unwrap(), b"hello");
        assert_eq!(fs::read(dir.join("b2.jar.disabled")).unwrap(), b"hello");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        assert!(!temp.path().join(".godbbs-staging").exists());
    }

    #[tokio::test]
    async fn cancellation_before_swap_keeps_old_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.jar"), b"old").unwrap();
        let mut a = item("a.jar", &[]);
        a.file.url = serve_once().await;
        let plan = InstallPlan { items: vec![a], ..Default::default() };
        let token = cancel::CancelToken::default();
        let progress: ProgressFn = Arc::new({
            let token = token.clone();
            move |p: crate::engine::download::Progress| if p.finished_files == 1 { token.cancel(); }
        });
        let r = cancel::scope(token, execute(&downloader(), &dir, &plan, None, progress)).await;
        assert!(matches!(r, Err(Error::Coded { key: "cancelled", .. })));
        assert_eq!(fs::read(dir.join("a.jar")).unwrap(), b"old");
    }

    #[tokio::test]
    async fn cancel_on_guard_release_does_not_undo_a_completed_swap() {
        struct CancelOnDrop(Option<cancel::CancelToken>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                if let Some(token) = &self.0 {
                    token.cancel();
                }
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.jar"), b"old").unwrap();
        let mut a = item("a.jar", &[]);
        a.file.url = serve_once().await;
        let plan = InstallPlan { items: vec![a], ..Default::default() };
        let token = cancel::CancelToken::default();
        let guard = |ready: bool| std::future::ready(Ok(CancelOnDrop(ready.then(|| token.clone()))));
        let d = downloader();
        let result = cancel::scope(token.clone(), execute_guarded(&d, &dir, &plan, None, Arc::new(|_| {}), guard)).await.unwrap();
        assert!(token.is_cancelled());
        assert_eq!(result.downloaded, 1);
        assert_eq!(fs::read(dir.join("a.jar")).unwrap(), b"hello");
    }

    #[tokio::test]
    async fn replacement_rechecks_after_download_but_new_files_do_not_block_play() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("mods");
        let cache = temp.path().join("cache");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("same.jar"), b"older").unwrap();
        let mut a = item("same.jar", &[]);
        a.file.url = serve_once().await;
        let mut plan = InstallPlan { items: vec![a], ..Default::default() };
        let checks = std::sync::Mutex::new(Vec::new());
        let check = |ready: bool| {
            checks.lock().unwrap().push(ready);
            async move {
                if ready { Err(Error::Other("游戏已启动".into())) } else { Ok(()) }
            }
        };
        let result = execute_guarded(&downloader(), &dir, &plan, Some(&cache), Arc::new(|_| {}), check).await;
        assert_eq!(result.unwrap_err().to_string(), "游戏已启动");
        assert_eq!(*checks.lock().unwrap(), [false, true]);
        assert_eq!(fs::read(dir.join("same.jar")).unwrap(), b"older");
        assert_eq!(fs::read(cache_path(&cache, &plan.items[0].file)).unwrap(), b"hello");
        plan.items[0].file.filename = "added.jar".into();
        plan.items[0].file.url = serve_once().await;
        for _ in 0..2 {
            let result = execute_guarded(&downloader(), &dir, &plan, None, Arc::new(|_| {}), |_| async {
                Err::<(), _>(Error::Other("新增和跳过不应占用游戏目录".into()))
            }).await.unwrap();
            assert!(result.failed.is_empty());
            assert_eq!(fs::read(dir.join("added.jar")).unwrap(), b"hello");
        }
    }

    #[test]
    fn rejects_duplicate_names_and_unsafe_replacements() {
        let temp = tempfile::tempdir().unwrap();
        let mut plan = InstallPlan { items: vec![item("A.jar", &[]), item("a.jar", &[])], ..Default::default() };
        assert!(matches!(validate(temp.path(), &plan), Err(Error::Coded { key: "resource.duplicate", .. })));
        plan.items = vec![item("a.jar", &["../old.jar"])];
        assert!(validate(temp.path(), &plan).is_err());
    }
}
