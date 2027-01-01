//! 前端 IPC。请求/响应走 command，下载进度和游戏日志走 event。

pub mod accounts;
pub mod announce;
pub mod buttons;
pub mod crash;
pub mod game;
pub mod gamedir;
pub mod instance;
pub mod java;
pub mod loaders;
pub mod modpack;
pub mod multiplayer;
pub mod resources;
pub mod settings;
pub mod versions;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::{oneshot, Mutex, RwLock};

use crate::config::Settings;
use crate::engine::auth::microsoft::DeviceCode;
use crate::engine::auth::store::AccountStore;
use crate::engine::cancel::{self, CancelToken};
use crate::engine::crash::RuleSet;
use crate::engine::java::JavaInstall;
use crate::engine::meta::VersionManifest;
use crate::engine::mirror::{self, Source, SourcePref};

pub struct RunningGame {
    pub version_id: String,
    pub kill: Option<oneshot::Sender<()>>,
    pub game_dir: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Launch,
    Maintenance,
    Write,
    Exclusive,
}

#[derive(Default)]
struct DirectoryUses(std::sync::Mutex<HashMap<PathBuf, Vec<Use>>>);

struct DirectoryGuard {
    uses: Arc<DirectoryUses>,
    dir: PathBuf,
    kind: Use,
}

impl DirectoryUses {
    fn enter(self: &Arc<Self>, dir: &std::path::Path, kind: Use) -> Option<DirectoryGuard> {
        // 更新开始前临时目录还不存在，先规范父目录，建好后启动请求也能命中同一把锁。
        let dir = dir.canonicalize().unwrap_or_else(|_| match (dir.parent().and_then(|p| p.canonicalize().ok()), dir.file_name()) {
            (Some(parent), Some(name)) => parent.join(name),
            _ => dir.to_owned(),
        });
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let active = entries.entry(dir.clone()).or_default();
        if active.iter().any(|&other| other == Use::Exclusive || kind == Use::Exclusive
            || (other != kind && other != Use::Write && kind != Use::Write)) {
            return None;
        }
        active.push(kind);
        Some(DirectoryGuard { uses: self.clone(), dir, kind })
    }
}

impl DirectoryGuard {
    // 交换整个目录时，连其他维护任务也不能同时写入。
    fn exclusive(mut self, busy: crate::engine::Error) -> crate::engine::Result<Self> {
        {
            let mut entries = self.uses.0.lock().unwrap_or_else(|e| e.into_inner());
            let Some([kind]) = entries.get_mut(&self.dir).map(Vec::as_mut_slice) else { return Err(busy) };
            *kind = Use::Exclusive;
            self.kind = Use::Exclusive;
        }
        Ok(self)
    }
}

impl Drop for DirectoryGuard {
    fn drop(&mut self) {
        let mut entries = self.uses.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = entries.get_mut(&self.dir) {
            if let Some(i) = active.iter().position(|&k| k == self.kind) { active.swap_remove(i); }
            if active.is_empty() {
                entries.remove(&self.dir);
            }
        }
    }
}

pub struct AppState {
    pub settings: RwLock<Settings>,
    pub config_path: PathBuf,
    /// 启动器自己的数据目录（Java runtime、authlib-injector）
    pub data_dir: PathBuf,
    pub client: reqwest::Client,
    pub manifest: Mutex<Option<VersionManifest>>,
    /// 自动模式下测速选出的源，设置改动后清空重测
    pub auto_source: Mutex<Option<Source>>,
    pub installing: Mutex<HashSet<String>>,
    pub accounts: Mutex<AccountStore>,
    pub pending_login: Mutex<Option<DeviceCode>>,
    /// 当前这次微软登录的取消标志；每次重新开始都换一个新的，并把上一次的置位，免得旧的轮询还在跑
    pub login_cancel: Mutex<Arc<AtomicBool>>,
    pub java_cache: Mutex<Option<Vec<JavaInstall>>>,
    pub games: Mutex<HashMap<String, RunningGame>>,
    pub crash_rules: RwLock<Arc<RuleSet>>,
    /// 正在迁移游戏目录：这期间不能启动游戏、安装任何东西
    pub migrating: AtomicBool,
    pub migrate_cancel: AtomicBool,
    /// 正在进行、会写游戏目录的任务数（安装、导入、下载资源、启动前的准备……），见 `begin_task`
    pub busy: AtomicUsize,
    /// 正在进行、可以取消的任务：任务 id（界面上的 jobId）→ 取消标志，见 `cancellable`
    pub jobs: std::sync::Mutex<HashMap<String, CancelToken>>,
    /// 命令行 `--launch <版本>`（桌面快捷方式）要启动的版本，界面加载完后取走
    pub pending_launch: std::sync::Mutex<Option<String>>,
    /// 联机（陶瓦）进程和状态轮询，用到时才启动
    pub multiplayer: Mutex<Option<multiplayer::MpSession>>,
    /// 有任务时点了关闭，界面正在问用户要不要关，见 `settings::on_close_requested`
    pub closing: AtomicBool,
    directory_uses: Arc<DirectoryUses>,
    world_uses: Arc<DirectoryUses>,
}

/// 商店版（MSIX）往 AppData 写的文件会被重定向到应用私有目录：启动器自己读得到，
/// 但 java.exe 按真实路径找 jli.dll 等文件时找不到（报「由于找不到 jli.dll，无法继续执行代码」）。
/// 所以商店版和游戏目录一样放到用户主目录下
fn runtime_dir_for(store: bool, data_dir: &std::path::Path, home: Option<PathBuf>) -> PathBuf {
    match home {
        Some(home) if store => home.join("GodBBSLauncher").join("runtime"),
        _ => data_dir.join("runtime"),
    }
}

pub struct TaskGuard<'a>(&'a AppState);

impl Drop for TaskGuard<'_> {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 一个可取消的任务；守卫活着期间界面可以按 id 取消它
pub struct JobGuard<'a> {
    state: &'a AppState,
    id: String,
    token: CancelToken,
}

impl JobGuard<'_> {
    /// 在取消标志下运行任务。被取消后任务多半以「下载失败」之类的错误收尾，这里统一换成「已取消」；
    /// 已经成功的结果原样返回（比如游戏刚好启动了，不能当成失败）
    pub async fn run<T>(&self, fut: impl std::future::Future<Output = crate::engine::Result<T>>) -> crate::engine::Result<T> {
        let r = cancel::scope(self.token.clone(), fut).await;
        match r {
            // 已经进入换文件阶段，晚到的取消不能盖掉回滚结果和旧文件位置。
            Err(crate::engine::Error::Coded { key: "resource.swap" | "resource.rollback" | "install.renameStuck", .. }) => r,
            Err(_) if self.token.is_cancelled() => Err(cancel::error()),
            r => r,
        }
    }
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        let mut jobs = self.state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.get(&self.id).is_some_and(|t| t.same(&self.token)) {
            jobs.remove(&self.id);
        }
    }
}

impl AppState {
    /// 登记一个可取消的任务（同 id 的旧任务被顶掉，不会误取消新的）
    pub fn cancellable(&self, id: &str) -> JobGuard<'_> {
        let token = CancelToken::default();
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), token.clone());
        JobGuard { state: self, id: id.to_string(), token }
    }

    /// 取消任务；任务不存在（已经结束）时什么也不做
    pub fn cancel_job(&self, id: &str) {
        if let Some(t) = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            t.cancel();
        }
    }

    pub fn new(settings: Settings, config_path: PathBuf, data_dir: PathBuf, accounts: AccountStore) -> Self {
        let crash_rules = RwLock::new(Arc::new(crash::load_rules(&data_dir)));
        Self {
            settings: RwLock::new(settings),
            config_path,
            data_dir,
            client: crate::engine::http_client(),
            manifest: Mutex::new(None),
            auto_source: Mutex::new(None),
            installing: Mutex::new(HashSet::new()),
            accounts: Mutex::new(accounts),
            pending_login: Mutex::new(None),
            login_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            java_cache: Mutex::new(None),
            games: Mutex::new(HashMap::new()),
            crash_rules,
            migrating: AtomicBool::new(false),
            migrate_cancel: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
            jobs: std::sync::Mutex::new(HashMap::new()),
            pending_launch: std::sync::Mutex::new(None),
            multiplayer: Mutex::new(None),
            closing: AtomicBool::new(false),
            directory_uses: Arc::default(),
            world_uses: Arc::default(),
        }
    }

    fn writing(&self, dir: &std::path::Path) -> crate::engine::Result<DirectoryGuard> {
        self.directory_uses.enter(dir, Use::Write).ok_or_else(modpack::busy)
    }

    fn writing_instance(&self, game: &crate::engine::install::GameDir, id: &str, isolate: bool) -> crate::engine::Result<(PathBuf, DirectoryGuard)> {
        if !crate::engine::safepath::name_ok(id) { return Err(crate::engine::Error::VersionNotFound(id.into())); }
        // 两次改名之间配置暂时不存在，先挡住交换，避免误判为共享目录。
        let guard = self.writing(&game.versions().join(id))?;
        let dir = crate::engine::instance::game_dir(game, id, isolate);
        let guard = if dir == game.root { self.writing(&dir)? } else { guard };
        Ok((dir, guard))
    }

    fn launching(&self, dir: &std::path::Path) -> crate::engine::Result<DirectoryGuard> {
        self.directory_uses.enter(dir, Use::Launch).ok_or_else(|| {
            crate::engine::Error::coded("maintaining", &[], "正在处理存档、修改服务器列表或替换资源文件，请等操作完成再启动游戏")
        })
    }

    async fn maintain(&self, dir: &std::path::Path, busy: crate::engine::Error) -> crate::engine::Result<DirectoryGuard> {
        // 先挡住新启动，再查已经登记的游戏；启动方在登记进 games 后才放行维护。
        let Some(guard) = self.directory_uses.enter(dir, Use::Maintenance) else { return Err(busy) };
        if self.games.lock().await.values().any(|g| g.game_dir == guard.dir) {
            return Err(busy);
        }
        Ok(guard)
    }

    /// 备份、恢复、删备份：除了和游戏互斥，彼此也不能同时进行。两个守卫都要持有到后台线程收尾
    async fn maintain_worlds(&self, dir: &std::path::Path) -> crate::engine::Result<(DirectoryGuard, DirectoryGuard)> {
        use crate::engine::Error;
        let guard = self.maintain(dir, Error::coded("worldBusy", &[], "游戏正在启动或运行，请先退出游戏再处理存档备份")).await?;
        let worlds = self.world_uses.enter(dir, Use::Exclusive)
            .ok_or_else(|| Error::coded("worldTask", &[], "这个版本的存档正在备份或恢复，请等它完成"))?;
        Ok((guard, worlds))
    }

    /// 启动 / 安装类命令开头调用：迁移游戏目录时拒绝
    pub fn ensure_not_migrating(&self) -> crate::engine::Result<()> {
        if self.migrating.load(Ordering::SeqCst) {
            return Err(crate::engine::Error::coded("migrating", &[], "正在迁移游戏目录，等迁移完成再操作"));
        }
        Ok(())
    }

    /// 有没有正在下载 / 安装 / 导入 / 迁移的任务（这时关掉启动器会留下半成品）
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst) > 0
            || self.migrating.load(Ordering::SeqCst)
            || !self.jobs.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
            || self.installing.try_lock().map_or(true, |i| !i.is_empty())
    }

    /// 会往游戏目录写东西的长任务开头调用；返回的守卫活着期间，迁移不会开始。
    /// 这里先登记再看迁移标志，迁移那边先立标志再看登记数，两边不会同时放行。
    pub fn begin_task(&self) -> crate::engine::Result<TaskGuard<'_>> {
        self.busy.fetch_add(1, Ordering::SeqCst);
        let guard = TaskGuard(self);
        self.ensure_not_migrating()?;
        Ok(guard)
    }

    /// Java runtime 和 authlib-injector 放这里
    pub fn runtime_dir(&self) -> PathBuf {
        runtime_dir_for(crate::edition::STORE, &self.data_dir, dirs::home_dir())
    }

    pub async fn source(&self) -> Source {
        match self.settings.read().await.download_source {
            SourcePref::Official => Source::Official,
            SourcePref::Bmclapi => Source::Bmclapi,
            SourcePref::Auto => {
                let mut cached = self.auto_source.lock().await;
                match *cached {
                    Some(s) => s,
                    None => match mirror::first_reachable(&self.client).await {
                        Some(s) => *cached.insert(s),
                        // 都连不上（多半是断网）：不记住，网络恢复后重新测
                        None => Source::Bmclapi,
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn test_state(dir: &std::path::Path) -> AppState {
        let vault = crate::engine::auth::vault::Vault::from_key(&[0; 32]);
        let accounts = AccountStore::load(dir.join("accounts.json"), vault);
        AppState::new(Settings::default(), dir.join("settings.json"), dir.to_owned(), accounts)
    }

    #[tokio::test]
    async fn world_tasks_exclude_each_other_and_the_game() {
        use crate::engine::Error;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let state = test_state(dir);
        let other = || Error::Other("占用".into());
        let task = state.maintain_worlds(dir).await.unwrap();
        assert!(matches!(state.maintain_worlds(dir).await, Err(Error::Coded { key: "worldTask", .. })), "不能同时备份和恢复");
        assert!(state.launching(dir).is_err(), "处理存档时不能启动游戏");
        assert!(state.maintain_worlds(&dir.join("other")).await.is_ok(), "别的版本不受影响");
        assert!(state.maintain(dir, other()).await.is_ok(), "改服务器列表、复制按键不受影响");
        drop(task);
        let launch = state.launching(dir).unwrap();
        assert!(matches!(state.maintain_worlds(dir).await, Err(Error::Coded { key: "worldBusy", .. })), "启动途中不能处理存档");
        state.games.lock().await.insert("run".into(), RunningGame { game_dir: launch.dir.clone(), version_id: "a".into(), kill: None });
        drop(launch);
        assert!(matches!(state.maintain_worlds(dir).await, Err(Error::Coded { key: "worldBusy", .. })), "游戏运行时不能处理存档");
        state.games.lock().await.clear();
        assert!(state.maintain_worlds(dir).await.is_ok());
    }

    #[tokio::test]
    async fn directory_guards_cover_launch_and_running_game() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let state = test_state(dir);
        let busy = || crate::engine::Error::Other("游戏在运行".into());
        let a = state.launching(dir).unwrap();
        let b = state.launching(dir).unwrap();
        drop(a);
        assert!(state.maintain(dir, busy()).await.is_err());
        assert!(state.maintain(&dir.join("other"), busy()).await.is_ok());
        state.games.lock().await.insert("run".into(), RunningGame { game_dir: b.dir.clone(), version_id: "a".into(), kill: None });
        drop(b);
        assert!(state.maintain(dir, busy()).await.is_err());
        state.games.lock().await.clear();
        let a = state.maintain(dir, busy()).await.unwrap();
        let b = state.maintain(dir, busy()).await.unwrap();
        drop(a);
        assert!(state.launching(dir).is_err());
        drop(b);
        assert!(state.launching(dir).is_ok());
        let future = dir.join("new-pack");
        let exclusive = state.maintain(&future, busy()).await.unwrap().exclusive(busy()).unwrap();
        std::fs::create_dir(&future).unwrap();
        assert!(state.launching(&future).is_err());
        assert!(state.maintain(&future, busy()).await.is_err());
        drop(exclusive);
        assert!(state.launching(&future).is_ok());
    }

    #[tokio::test]
    async fn writers_share_launch_and_maintenance_but_block_exchange_both_ways() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let state = test_state(dir);
        let write = state.writing(dir).unwrap();
        let launch = state.launching(dir).unwrap();
        assert!(state.writing(dir).is_ok());
        assert!(state.maintain(dir, modpack::busy()).await.is_err());
        drop(launch);
        let maintenance = state.maintain(dir, modpack::busy()).await.unwrap();
        assert!(state.writing(dir).is_ok());
        assert!(maintenance.exclusive(modpack::busy()).is_err());
        drop(write);
        let _exclusive = state.maintain(dir, modpack::busy()).await.unwrap().exclusive(modpack::busy()).unwrap();
        assert!(state.writing(dir).is_err());
    }

    #[tokio::test]
    async fn export_and_resources_lock_the_actual_game_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let game = crate::engine::install::GameDir::new(tmp.path());
        let state = test_state(tmp.path());
        let dir = game.versions().join("Pack");
        std::fs::create_dir_all(&dir).unwrap();
        let (_, shared) = state.writing_instance(&game, "Pack", false).unwrap();
        assert!(state.maintain(&game.root, modpack::busy()).await.unwrap().exclusive(modpack::busy()).is_err());
        drop(shared);
        std::fs::write(dir.join("godbbs.json"), r#"{"isolated":true}"#).unwrap();
        let (_, isolated) = state.writing_instance(&game, "Pack", false).unwrap();
        assert!(state.maintain(&dir, modpack::busy()).await.unwrap().exclusive(modpack::busy()).is_err());
        drop(isolated);
        let _exclusive = state.maintain(&dir, modpack::busy()).await.unwrap().exclusive(modpack::busy()).unwrap();
        std::fs::rename(dir, game.versions().join("Backup")).unwrap();
        assert!(state.writing_instance(&game, "Pack", false).is_err());
    }

    #[tokio::test]
    async fn late_cancel_keeps_success_and_rollback_location() {
        let temp = tempfile::tempdir().unwrap();
        let state = test_state(temp.path());
        let job = state.cancellable("资源更新");
        let result = job.run(async {
            state.cancel_job("资源更新");
            Ok(crate::engine::download::DownloadReport { downloaded: 1, ..Default::default() })
        }).await.unwrap();
        assert_eq!(result.downloaded, 1);
        let error = crate::engine::Error::coded("resource.rollback", &[], "旧文件在 old");
        let result = job.run(async { Err::<(), _>(error) }).await;
        assert_eq!(result.unwrap_err().to_string(), "旧文件在 old");
        let error = crate::engine::Error::coded("install.renameStuck", &[], "旧实例在 Backup");
        assert_eq!(job.run(async { Err::<(), _>(error) }).await.unwrap_err().to_string(), "旧实例在 Backup");
    }

    #[test]
    fn store_edition_keeps_runtime_out_of_appdata() {
        let data = PathBuf::from("C:/Users/a/AppData/Roaming/co.mcbbs.godbbs");
        let home = Some(PathBuf::from("C:/Users/a"));
        assert_eq!(runtime_dir_for(false, &data, home.clone()), data.join("runtime"));
        assert_eq!(runtime_dir_for(true, &data, home), PathBuf::from("C:/Users/a").join("GodBBSLauncher").join("runtime"));
        assert_eq!(runtime_dir_for(true, &data, None), data.join("runtime"), "找不到主目录时退回数据目录");
    }
}
