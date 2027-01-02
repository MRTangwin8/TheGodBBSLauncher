//! 原版安装：版本 json → 资源索引 → client.jar / 库 / natives / 资源 / 日志配置。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::engine::download::{DownloadReport, DownloadTask, Downloader, Progress};
use crate::engine::meta::{AssetIndex, ManifestEntry, Platform, VersionJson, VersionManifest, MANIFEST_URL};
use crate::engine::mirror::{self, Source};
use crate::engine::{Error, Result};

const RESOURCES_URL: &str = "https://resources.download.minecraft.net";

/// 游戏根目录（.minecraft）里的各个路径
#[derive(Debug, Clone)]
pub struct GameDir {
    pub root: PathBuf,
}

impl GameDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }
    pub fn version_json(&self, id: &str) -> PathBuf {
        self.versions().join(id).join(format!("{id}.json"))
    }
    pub fn version_jar(&self, id: &str) -> PathBuf {
        self.versions().join(id).join(format!("{id}.jar"))
    }
    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }
    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
    pub fn asset_index(&self, id: &str) -> PathBuf {
        self.assets().join("indexes").join(format!("{id}.json"))
    }
}

/// 按源优先级依次尝试，拿到第一个成功的 JSON
pub async fn fetch_json<T: DeserializeOwned>(client: &reqwest::Client, url: &str, primary: Source) -> Result<T> {
    let mut last_err = None;
    for candidate in mirror::candidates(url, primary) {
        let r = async {
            let resp = client.get(&candidate).send().await?;
            let status = resp.status();
            if !status.is_success() {
                return Err(Error::BadStatus { url: candidate.clone(), status: status.as_u16() });
            }
            Ok(resp.json::<T>().await?)
        }
        .await;
        match r {
            Ok(v) => return Ok(v),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| Error::coded("fetch", &[("url", &url)], format!("无法获取 {url}"))))
}

pub async fn fetch_manifest(client: &reqwest::Client, primary: Source) -> Result<VersionManifest> {
    fetch_json(client, MANIFEST_URL, primary).await
}

/// 安装过程中报告给前端的阶段
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    VersionJson,
    AssetIndex,
    Files,
    Java,
    /// 下载加载器和它的库
    Loader,
    /// 运行 Forge 安装器 processors（totalFiles = 步骤数）
    Processor,
}

pub type ReportFn = Arc<dyn Fn(Stage, Progress) + Send + Sync>;

/// 安装 / 补全开始时在版本目录里放这个文件，全部文件到齐才删；还在就说明上次没装完（取消、断网、关了启动器）
const INCOMPLETE_MARK: &str = ".installing";

pub fn mark_incomplete(game: &GameDir, id: &str) {
    let dir = game.versions().join(id);
    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(INCOMPLETE_MARK), b""));
}

pub fn mark_complete(game: &GameDir, id: &str) {
    let _ = std::fs::remove_file(game.versions().join(id).join(INCOMPLETE_MARK));
}

pub fn is_marked_incomplete(game: &GameDir, id: &str) -> bool {
    game.versions().join(id).join(INCOMPLETE_MARK).exists()
}

/// 补全（修复）任意一个已安装的版本：沿 inheritsFrom 把整条链的文件都重新校验一遍，缺的、坏的重新下载，
/// 整合包没下完的模组也接着下。加载器安装时在本地生成的库没有下载地址，缺了只能重装加载器
pub async fn repair(downloader: &Downloader, game: &GameDir, id: &str, platform: &Platform, report: ReportFn) -> Result<DownloadReport> {
    let stage_fn = |stage: Stage| -> Arc<dyn Fn(Progress) + Send + Sync> {
        let report = report.clone();
        Arc::new(move |p| report(stage, p))
    };
    let version = VersionJson::resolve(&game.versions(), id).await?;
    if let Some(path) = missing_local_library(game, &version, platform) {
        return Err(Error::coded(
            "install.localLibs",
            &[("path", &path.display())],
            format!("缺少加载器安装时生成的文件，补全不了，请重新安装这个加载器：{}", path.display()),
        ));
    }
    let asset_index = match &version.asset_index {
        Some(idx) => {
            let path = game.asset_index(&idx.id);
            let task = DownloadTask { url: idx.url.clone(), path: path.clone(), sha1: idx.sha1.clone(), size: idx.size };
            ensure_ok(&downloader.download_all(vec![task], stage_fn(Stage::AssetIndex)).await)?;
            Some(serde_json::from_str::<AssetIndex>(&tokio::fs::read_to_string(&path).await?)?)
        }
        None => None,
    };
    let mut result = downloader.download_all(collect_tasks(game, &version, asset_index.as_ref(), platform), stage_fn(Stage::Files)).await;
    if !result.failed.is_empty() {
        return Ok(result);
    }
    let pack = crate::engine::modpack::pending::resume(downloader, &game.versions().join(id), stage_fn(Stage::Files)).await?;
    result.total += pack.total;
    result.downloaded += pack.downloaded;
    result.skipped += pack.skipped;
    mark_chain_complete(game, id).await;
    Ok(result)
}

/// 没有下载地址（安装加载器时在本地生成）的库里缺的第一个
fn missing_local_library(game: &GameDir, version: &VersionJson, platform: &Platform) -> Option<PathBuf> {
    version
        .libraries
        .iter()
        .filter(|l| l.is_allowed(platform) && l.artifact().is_none())
        .filter_map(|l| l.artifact_path())
        .map(|p| join_rel(&game.libraries(), &p))
        .find(|p| !p.is_file())
}

/// 整条继承链的文件都齐了：去掉每一级的「没装完」标记
pub async fn mark_chain_complete(game: &GameDir, id: &str) {
    let mut next = Some(id.to_string());
    for _ in 0..8 {
        let Some(cur) = next.filter(|c| crate::engine::safepath::name_ok(c)) else { return };
        mark_complete(game, &cur);
        let text = tokio::fs::read_to_string(game.version_json(&cur)).await.unwrap_or_default();
        next = serde_json::from_str::<VersionJson>(&text).ok().and_then(|v| v.inherits_from);
    }
}

/// 安装（或补全）一个原版版本。已存在且校验通过的文件会被跳过，所以重复调用就是"补全文件"。
pub async fn install_vanilla(
    downloader: &Downloader,
    game: &GameDir,
    entry: &ManifestEntry,
    platform: &Platform,
    report: ReportFn,
) -> Result<DownloadReport> {
    let stage_fn = |stage: Stage| -> Arc<dyn Fn(Progress) + Send + Sync> {
        let report = report.clone();
        Arc::new(move |p| report(stage, p))
    };

    check_vanilla(game, &entry.id)?;
    mark_incomplete(game, &entry.id);
    let json_path = game.version_json(&entry.id);
    let r = downloader
        .download_all(
            vec![DownloadTask { url: entry.url.clone(), path: json_path.clone(), sha1: entry.sha1.clone(), size: None }],
            stage_fn(Stage::VersionJson),
        )
        .await;
    ensure_ok(&r)?;
    let version: VersionJson = serde_json::from_str(&tokio::fs::read_to_string(&json_path).await?)?;

    let asset_index = match &version.asset_index {
        Some(idx) => {
            let path = game.asset_index(&idx.id);
            let r = downloader
                .download_all(
                    vec![DownloadTask { url: idx.url.clone(), path: path.clone(), sha1: idx.sha1.clone(), size: idx.size }],
                    stage_fn(Stage::AssetIndex),
                )
                .await;
            ensure_ok(&r)?;
            Some(serde_json::from_str::<AssetIndex>(&tokio::fs::read_to_string(&path).await?)?)
        }
        None => None,
    };

    let tasks = collect_tasks(game, &version, asset_index.as_ref(), platform);
    let report = downloader.download_all(tasks, stage_fn(Stage::Files)).await;
    if report.failed.is_empty() {
        mark_complete(game, &entry.id);
    }
    Ok(report)
}

// 不能用会备份损坏文件的读取接口：确认原版身份前不应改动目录。
fn check_vanilla(game: &GameDir, mc: &str) -> Result<()> {
    validate_version_name(mc)?;
    let read = |path: PathBuf| -> Result<Option<serde_json::Value>> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let custom = read(game.version_json(mc))?.is_some_and(|v| {
        !v["inheritsFrom"].is_null() || v["id"] != mc
            || serde_json::from_value::<VersionJson>(v.clone()).is_ok_and(|v| {
                crate::engine::loader::detect(&v).is_some() || crate::engine::loader::optifine::detect(&v).is_some()
            }) || v.get(crate::engine::meta::version::MC_VERSION_KEY).is_some_and(|id| id != mc)
    });
    if custom || read(game.versions().join(mc).join(crate::engine::instance::FILE_NAME))?.is_some_and(|v| !v["modpack"].is_null()) {
        return Err(not_vanilla(mc));
    }
    Ok(())
}

pub(crate) fn not_vanilla(mc: &str) -> Error {
    Error::coded("install.notVanilla", &[("mc", &mc)], format!("「{mc}」已被其他版本占用，请先给那个版本改名，再安装原版 {mc}"))
}

fn ensure_ok(r: &DownloadReport) -> Result<()> {
    match r.failed.first() {
        Some(f) => Err(Error::coded("install.download", &[("path", &f.path), ("reason", &f.reason)], format!("下载 {} 失败：{}", f.path, f.reason))),
        None => Ok(()),
    }
}

/// 根据（已合并继承的）版本信息列出所有需要下载的文件
pub fn collect_tasks(
    game: &GameDir,
    version: &VersionJson,
    asset_index: Option<&AssetIndex>,
    platform: &Platform,
) -> Vec<DownloadTask> {
    let mut tasks = Vec::new();

    if let Some(client) = version.downloads.get("client") {
        tasks.push(DownloadTask {
            url: client.url.clone(),
            path: game.version_jar(version.jar_id()),
            sha1: client.sha1.clone(),
            size: client.size,
        });
    }

    let libs = game.libraries();
    for lib in version.libraries.iter().filter(|l| l.is_allowed(platform)) {
        for file in [lib.artifact(), lib.native_artifact(platform)].into_iter().flatten() {
            tasks.push(DownloadTask {
                url: file.url,
                path: join_rel(&libs, &file.path),
                sha1: file.sha1,
                size: file.size,
            });
        }
    }

    if let Some(file) = version.logging.as_ref().and_then(|l| l.client.as_ref()).map(|c| &c.file) {
        tasks.push(DownloadTask {
            url: file.url.clone(),
            path: game.assets().join("log_configs").join(&file.id),
            sha1: file.sha1.clone(),
            size: file.size,
        });
    }

    if let Some(index) = asset_index {
        let objects = game.assets().join("objects");
        // hash 会被拼进路径，只接受 40 位十六进制
        let valid = |h: &str| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit());
        for obj in index.objects.values().filter(|o| valid(&o.hash)) {
            let prefix = &obj.hash[..2];
            tasks.push(DownloadTask {
                url: format!("{RESOURCES_URL}/{prefix}/{}", obj.hash),
                path: objects.join(prefix).join(&obj.hash),
                sha1: Some(obj.hash.clone()),
                size: Some(obj.size),
            });
        }
    }

    tasks
}

/// 把 `a/b/c.jar` 这种正斜杠相对路径拼到目录下（Windows 也能用）。路径来自版本 json 等外部数据，
/// 用 `safepath::join_lossy` 保证结果一定在 `base` 里、不会写到设备名上
pub fn join_rel(base: &Path, rel: &str) -> PathBuf {
    crate::engine::safepath::join_lossy(base, rel)
}

/// 版本名会成为文件夹名，不能有路径分隔符和 Windows 不允许的字符，也不能是 CON、NUL 这类设备名
pub fn validate_version_name(name: &str) -> Result<()> {
    if crate::engine::modpack::update::internal(&format!("{name}.json").to_ascii_lowercase()) {
        return Err(Error::coded("install.reserved", &[("name", &name)], format!("「{name}」是启动器保留的名称，请换个名字")));
    }
    validate_existing_name(name)
}

fn validate_existing_name(name: &str) -> Result<()> {
    let bad = name.is_empty() || name != name.trim() || !crate::engine::safepath::name_ok(name);
    if bad {
        return Err(Error::Other(format!("版本名「{name}」不合法：不能为空，不能包含 / \\ : * ? \" < > |，也不能是 CON、NUL 这类系统保留名")));
    }
    Ok(())
}

/// 重命名版本：整个文件夹一起改名（版本隔离下的存档、模组跟着走），再改 json 里的 id 和 jar 文件名
pub fn rename_version(game: &GameDir, old: &str, new: &str) -> Result<()> {
    rename_version_then(game, old, new, || Ok(()))
}

// 交换实例时要等第二次改名成功才丢弃旧 JSON，否则回滚会改变原始字节和未知字段。
pub(crate) fn rename_version_then(game: &GameDir, old: &str, new: &str, after: impl FnOnce() -> Result<()>) -> Result<()> {
    if old == new {
        return after();
    }
    validate_existing_name(old)?;
    validate_version_name(new)?;
    let src = game.versions().join(old);
    let dir = game.versions().join(new);
    if dir.try_exists()? || std::fs::symlink_metadata(&dir).is_ok() {
        return Err(Error::Other(format!("已经有名为「{new}」的版本了")));
    }
    // 被别的版本继承时改名会把它们弄坏
    if let Some(id) = dependents(game, old).first() {
        return Err(Error::Other(format!("版本「{id}」依赖「{old}」，不能改名")));
    }
    let old_json = game.version_json(old);
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&old_json).map_err(|_| Error::VersionNotFound(old.into()))?)?;
    remember_mc_version(game, old, &mut v);
    for ext in ["json", "jar"] {
        let target = src.join(format!("{new}.{ext}"));
        crate::engine::safepath::no_links(&game.versions(), &target)?;
        if target.try_exists()? { return Err(Error::Other(format!("改名会覆盖已有文件：{}", target.display()))); }
    }
    v["id"] = serde_json::Value::String(new.to_string());
    let text = serde_json::to_string_pretty(&v)?;
    let jar = game.version_jar(old).is_file();
    let rename = |from: &Path, to: &Path| crate::engine::fsutil::rename_retry(from, to, 12);
    rename(&src, &dir).map_err(|e| Error::coded("install.renameBusy", &[("id", &old), ("reason", &e)],
        format!("有程序正占用「{old}」里的文件（比如打开着的文件夹、解压软件或杀毒软件），关掉后再试。什么都没有改动（{e}）")))?;
    let old_jar = dir.join(format!("{old}.jar"));
    let mut moved = false;
    let mut written = false;
    let result = (|| {
        crate::engine::fsutil::write_atomic(&game.version_json(new), text)?;
        written = true;
        if jar {
            rename(&old_jar, &game.version_jar(new))?;
            moved = true;
        }
        after()
    })();
    if let Err(e) = result {
        let undo = (|| {
            if moved { rename(&game.version_jar(new), &old_jar)?; }
            if written { std::fs::remove_file(game.version_json(new))?; }
            rename(&dir, &src)
        })();
        return Err(match undo {
            Ok(()) => e,
            // 内容都还在，只是名字没改回来：说清现在叫什么，别让人以为存档没了
            Err(io) => Error::coded("install.renameStuck", &[("old", &old), ("new", &new), ("reason", &io)],
                format!("「{old}」的文件都还在，但名字没能改回来，现在叫「{new}」。请关掉占用它的程序，再手动改回原名：{io}")),
        });
    }
    let _ = std::fs::remove_file(dir.join(format!("{old}.json")));
    Ok(())
}

/// 原版改名 / 复制后，id 不再是 MC 版本号了：把真正的版本号记在 json 里（`base_minecraft_version` 优先读它），
/// 不然资源中心、进服参数、整合包导出都会把新名字当成 MC 版本
fn remember_mc_version(game: &GameDir, old: &str, v: &mut serde_json::Value) {
    use crate::engine::meta::version::{vanilla_mc_version, MC_VERSION_KEY};
    if v["inheritsFrom"].is_string() || v[MC_VERSION_KEY].is_string() {
        return;
    }
    v[MC_VERSION_KEY] = serde_json::Value::String(vanilla_mc_version(old, &game.version_jar(old)));
}

/// 直接继承 `id` 的版本
pub fn dependents(game: &GameDir, id: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(game.versions()) else { return Vec::new() };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|other| other != id)
        .filter(|other| {
            std::fs::read_to_string(game.version_json(other))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .is_some_and(|v| v["inheritsFrom"].as_str() == Some(id))
        })
        .collect();
    out.sort();
    out
}

/// 删除版本前给用户看的信息：里面有多少存档、多大、有没有别的版本依赖它
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteInfo {
    /// 版本文件夹里的存档数（没开版本隔离时存档在公共目录，不会被删，这里是 0）
    pub worlds: usize,
    pub backups: usize,
    pub bytes: u64,
    pub dependents: Vec<String>,
}

/// 版本文件夹；名字不合格或者不存在都报找不到
fn version_dir(game: &GameDir, id: &str) -> Result<PathBuf> {
    let dir = game.versions().join(id);
    if !crate::engine::safepath::name_ok(id) || !dir.is_dir() {
        return Err(Error::VersionNotFound(id.into()));
    }
    Ok(dir)
}

pub fn delete_info(game: &GameDir, id: &str) -> Result<DeleteInfo> {
    let dir = version_dir(game, id)?;
    Ok(DeleteInfo {
        worlds: crate::engine::saves::list(&dir).len(),
        backups: crate::engine::saves::backups(&dir).len(),
        bytes: crate::engine::migrate::stats(&dir).1,
        dependents: dependents(game, id),
    })
}

/// 删除整个版本文件夹。默认移到系统回收站；`permanent` 是回收站用不了、用户又确认过之后才用的彻底删除。
/// 公共的 libraries / assets 不动，别的版本还要用
pub fn delete_version(game: &GameDir, id: &str, permanent: bool) -> Result<()> {
    let dir = version_dir(game, id)?;
    let deps = dependents(game, id);
    if !deps.is_empty() {
        let list = deps.join("、");
        return Err(Error::coded("install.hasDependents", &[("id", &id), ("list", &list)], format!("还有版本要用到「{id}」：{list}。先删掉它们再删这个")));
    }
    if permanent {
        // 文件夹本身是链接 / junction 时只去掉链接，不进去删别处的文件
        if std::fs::symlink_metadata(&dir)?.file_type().is_symlink() {
            return std::fs::remove_dir(&dir).or_else(|_| std::fs::remove_file(&dir)).map_err(Into::into);
        }
        return std::fs::remove_dir_all(&dir).map_err(Into::into);
    }
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        // 默认方式要控制「访达」，会弹系统授权；这个不用
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx.delete(&dir).map_err(|e| Error::coded("install.trash", &[("detail", &e)], format!("没法移到回收站：{e}")))
}

/// 复制版本：整个版本文件夹（版本隔离时包括模组、配置、存档）复制一份，再改 json 里的 id 和 jar 文件名。
/// 复制品的游玩时长从零算；存档备份、旧日志不复制。符号链接不跟进去，直接跳过
pub fn copy_version(game: &GameDir, old: &str, new: &str) -> Result<()> {
    validate_version_name(new)?;
    if !crate::engine::safepath::name_ok(old) || !game.version_json(old).is_file() {
        return Err(Error::VersionNotFound(old.into()));
    }
    let dest = game.versions().join(new);
    if dest.exists() {
        return Err(Error::Other(format!("已经有名为「{new}」的版本了")));
    }
    let result = (|| {
        copy_dir(&game.versions().join(old), &dest, &[crate::engine::saves::BACKUP_DIR, "logs", "crash-reports"])?;
        let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dest.join(format!("{old}.json")))?)?;
        remember_mc_version(game, old, &mut v);
        v["id"] = serde_json::Value::String(new.to_string());
        std::fs::write(game.version_json(new), serde_json::to_string_pretty(&v)?)?;
        let _ = std::fs::remove_file(dest.join(format!("{old}.json")));
        let old_jar = dest.join(format!("{old}.jar"));
        if old_jar.is_file() {
            std::fs::rename(old_jar, game.version_jar(new))?;
        }
        let mut inst = crate::engine::instance::load(game, new);
        inst.play_time_secs = 0;
        inst.play_id.clear();
        inst.play_history.clear();
        inst.last_played = None;
        crate::engine::instance::save(game, new, &inst)
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dest);
    }
    result
}

/// `skip`：最外层不复制的文件夹
fn copy_dir(from: &Path, to: &Path, skip: &[&str]) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        crate::engine::cancel::check()?;
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_symlink() || skip.iter().any(|s| entry.file_name() == *s) {
            continue;
        } else if kind.is_dir() {
            copy_dir(&entry.path(), &target, &[])?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// 新建一个只继承原版的版本（没有加载器的整合包用，让它有自己的文件夹）
pub fn create_inheriting_version(game: &GameDir, name: &str, mc: &str) -> Result<()> {
    validate_version_name(name)?;
    if game.versions().join(name).exists() {
        return Err(Error::Other(format!("已经有名为「{name}」的版本了")));
    }
    let parent: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(game.version_json(mc))?)?;
    let json = serde_json::json!({
        "id": name,
        "inheritsFrom": mc,
        "type": parent["type"],
        "releaseTime": parent["releaseTime"],
        "time": parent["time"],
    });
    let text = serde_json::to_string_pretty(&json)?;
    let dir = game.versions().join(name);
    std::fs::create_dir(&dir)?;
    if let Err(e) = crate::engine::fsutil::write_atomic(&game.version_json(name), text) {
        let _ = std::fs::remove_dir(&dir);
        return Err(e.into());
    }
    Ok(())
}

/// 已安装版本（扫描 versions 目录）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledVersion {
    pub id: String,
    pub kind: Option<String>,
    pub inherits_from: Option<String>,
    pub release_time: Option<String>,
    pub has_jar: bool,
    pub loader: Option<crate::engine::loader::LoaderKind>,
    /// 实际的 Minecraft 版本（沿 inheritsFrom 找到底）
    pub mc_version: Option<String>,
    pub play_time_secs: u64,
    pub play_segments: Vec<crate::engine::instance::PlaySegment>,
    pub last_played: Option<u64>,
    /// 来自哪个整合包（名字）
    pub modpack: Option<String>,
    /// 上次安装 / 补全没有完成（见 `mark_incomplete`）
    pub incomplete: bool,
    /// 单独安装的 OptiFine 版本，如 `HD_U_J1`（作为模组装进 Forge 的认不出来）
    pub optifine: Option<String>,
}

pub async fn list_installed(game: &GameDir) -> Result<Vec<InstalledVersion>> {
    let mut out = Vec::new();
    let mut dir = match tokio::fs::read_dir(game.versions()).await {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    while let Some(entry) = dir.next_entry().await? {
        let id = entry.file_name().to_string_lossy().to_string();
        if crate::engine::modpack::update::unfinished(game, &id) { continue; }
        let Ok(text) = tokio::fs::read_to_string(game.version_json(&id)).await else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<VersionJson>(&text) else {
            continue;
        };
        let inst = crate::engine::instance::load(game, &id);
        out.push(InstalledVersion {
            has_jar: tokio::fs::try_exists(game.version_jar(v.jar.as_deref().unwrap_or(&id))).await.unwrap_or(false)
                || v.inherits_from.is_some(),
            mc_version: crate::engine::meta::version::base_minecraft_version(&game.versions(), &id).await.ok(),
            play_time_secs: inst.play_time_secs,
            play_segments: inst.play_segments(&id),
            last_played: inst.last_played,
            modpack: inst.modpack.map(|m| m.name),
            incomplete: is_marked_incomplete(game, &id) || crate::engine::modpack::pending::exists(&game.versions().join(&id)),
            id,
            loader: crate::engine::loader::detect(&v),
            optifine: crate::engine::loader::optifine::detect(&v),
            kind: v.kind,
            inherits_from: v.inherits_from,
            release_time: v.release_time,
        });
    }
    out.sort_by(|a, b| b.release_time.cmp(&a.release_time));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_all_file_kinds() {
        let version: VersionJson = serde_json::from_str(r#"{
            "id": "1.20.1",
            "downloads": {"client": {"sha1": "c1", "size": 10, "url": "https://piston-data.mojang.com/c.jar"}},
            "logging": {"client": {"argument": "-Dlog4j.configurationFile=${path}", "type": "log4j2-xml",
                "file": {"id": "client-1.12.xml", "sha1": "x1", "size": 3, "url": "https://piston-data.mojang.com/client-1.12.xml"}}},
            "libraries": [
                {"name": "a:b:1", "downloads": {"artifact": {"path": "a/b/1/b-1.jar", "sha1": "s", "size": 1, "url": "https://libraries.minecraft.net/a/b/1/b-1.jar"}}},
                {"name": "mac:only:1", "rules": [{"action": "allow", "os": {"name": "osx"}}],
                 "downloads": {"artifact": {"path": "mac/only/1/only-1.jar", "url": "https://libraries.minecraft.net/x.jar"}}}
            ]
        }"#).unwrap();
        let index: AssetIndex = serde_json::from_str(
            r#"{"objects": {"icons/icon.png": {"hash": "bdf48ef6b5d0d23bbb02e17d04865216179f510a", "size": 3665}}}"#,
        ).unwrap();
        let game = GameDir::new("/mc");
        let win = Platform { os: "windows", arch: "x86_64", os_version: String::new() };
        let tasks = collect_tasks(&game, &version, Some(&index), &win);
        assert_eq!(tasks.len(), 4);
        assert_eq!(tasks[0].path, game.version_jar("1.20.1"));
        assert_eq!(tasks[1].path, Path::new("/mc").join("libraries").join("a").join("b").join("1").join("b-1.jar"));
        assert_eq!(tasks[2].path, Path::new("/mc").join("assets").join("log_configs").join("client-1.12.xml"));
        let asset = &tasks[3];
        assert_eq!(asset.url, "https://resources.download.minecraft.net/bd/bdf48ef6b5d0d23bbb02e17d04865216179f510a");
        assert_eq!(asset.sha1.as_deref(), Some("bdf48ef6b5d0d23bbb02e17d04865216179f510a"));
    }

    #[test]
    fn renames_version_folder_json_and_jar() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        let old = game.versions().join("neoforge-21.11.48");
        std::fs::create_dir_all(old.join("saves").join("world")).unwrap();
        std::fs::write(old.join("neoforge-21.11.48.json"), r#"{"id":"neoforge-21.11.48","inheritsFrom":"1.21.11"}"#).unwrap();
        std::fs::write(old.join("neoforge-21.11.48.jar"), b"jar").unwrap();

        rename_version(&game, "neoforge-21.11.48", "1.21.11-NeoForge-21.11.48").unwrap();
        let new = game.versions().join("1.21.11-NeoForge-21.11.48");
        assert!(!old.exists());
        assert!(new.join("saves").join("world").is_dir(), "隔离目录里的存档要跟着走");
        assert!(game.version_jar("1.21.11-NeoForge-21.11.48").is_file());
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(game.version_json("1.21.11-NeoForge-21.11.48")).unwrap()).unwrap();
        assert_eq!(v["id"], "1.21.11-NeoForge-21.11.48");
        assert_eq!(v["inheritsFrom"], "1.21.11");
        assert!(!new.join("neoforge-21.11.48.json").exists());
    }

    #[test]
    fn merged_optifine_is_not_vanilla() {
        let tmp = tempfile::tempdir().unwrap();
        let game = GameDir::new(tmp.path());
        std::fs::create_dir_all(game.versions().join("1.21")).unwrap();
        std::fs::write(game.version_json("1.21"), r#"{"id":"1.21","libraries":[{"name":"optifine:OptiFine:1.21_HD_U_J1"}],"mainClass":"net.minecraft.launchwrapper.Launch"}"#).unwrap();
        assert!(matches!(check_vanilla(&game, "1.21"), Err(Error::Coded { key: "install.notVanilla", .. })));
    }

    #[tokio::test]
    async fn vanilla_install_refuses_custom_instances_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let game = GameDir::new(tmp.path());
        let dir = game.versions().join("1.21");
        std::fs::create_dir_all(&dir).unwrap();
        let entry: ManifestEntry = serde_json::from_str(r#"{"id":"1.21","type":"release","time":"","releaseTime":"","url":""}"#).unwrap();
        let mut downloader = Downloader::new(reqwest::Client::new(), Source::Official, 1);
        downloader.retries = 0;
        let platform = Platform::current();
        let install = || install_vanilla(&downloader, &game, &entry, &platform, Arc::new(|_, _| {}));
        for json in [r#"{"id":"1.21","inheritsFrom":"1.20"}"#, r#"{"id":"1.21","godbbsMcVersion":"1.20"}"#, r#"{"id":"other"}"#] {
            std::fs::write(game.version_json("1.21"), json).unwrap();
            assert!(matches!(install().await, Err(Error::Coded { key: "install.notVanilla", .. })));
            assert!(!is_marked_incomplete(&game, "1.21"));
            assert_eq!(std::fs::read(game.version_json("1.21")).unwrap(), json.as_bytes());
        }
        // 别的启动器会把加载器合并进同名文件夹，id 也还叫 1.21
        std::fs::write(game.version_json("1.21"), r#"{"id":"1.21","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.0"}],"mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}"#).unwrap();
        assert!(matches!(check_vanilla(&game, "1.21"), Err(Error::Coded { key: "install.notVanilla", .. })));
        std::fs::write(game.version_json("1.21"), r#"{"id":"1.21","inheritsFrom":null}"#).unwrap();
        check_vanilla(&game, "1.21").unwrap();
        std::fs::write(game.version_json("1.21"), "{").unwrap();
        check_vanilla(&game, "1.21").unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(game.version_json("1.21"), r#"{"id":"1.21"}"#).unwrap();
        std::fs::write(dir.join("godbbs.json"), r#"{"modpack":null}"#).unwrap();
        check_vanilla(&game, "1.21").unwrap();
        std::fs::write(dir.join("godbbs.json"), r#"{"modpack":{}}"#).unwrap();
        assert!(matches!(install().await, Err(Error::Coded { key: "install.notVanilla", .. })));
        assert!(!is_marked_incomplete(&game, "1.21"));
    }

    #[test]
    fn internal_names_are_only_allowed_as_rename_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let game = GameDir::new(tmp.path());
        let old = ".modpack-files";
        std::fs::create_dir_all(game.versions().join(old)).unwrap();
        std::fs::write(game.version_json(old), r#"{"id":".modpack-files","inheritsFrom":"1.20"}"#).unwrap();
        for name in ["GodBBS", ".ModPack-Pending", ".modpack-files"] {
            assert!(validate_version_name(name).is_err());
            assert!(copy_version(&game, old, name).is_err());
        }
        assert!(rename_version(&game, old, "GodBBS").is_err());
        rename_version(&game, old, "Pack").unwrap();
        assert!(game.version_json("Pack").is_file());
    }

    #[test]
    fn rename_rejects_conflicts_and_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        for (id, body) in [("1.21.11", r#"{"id":"1.21.11"}"#), ("child", r#"{"id":"child","inheritsFrom":"1.21.11"}"#), ("other", r#"{"id":"other"}"#)] {
            std::fs::create_dir_all(game.versions().join(id)).unwrap();
            std::fs::write(game.version_json(id), body).unwrap();
        }
        assert!(rename_version(&game, "1.21.11", "x").is_err(), "被继承的版本不能改名");
        assert!(rename_version(&game, "other", "child").is_err(), "不能和已有版本重名");
        assert!(rename_version(&game, "other", "a/b").is_err());
        assert!(rename_version(&game, "other", "con?").is_err());
        assert!(rename_version(&game, "other", " other2").is_err());
    }

    #[test]
    fn delete_refuses_dependents_and_only_removes_that_version() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        for (id, json) in [("1.21.1", r#"{"id":"1.21.1"}"#), ("Pack", r#"{"id":"Pack","inheritsFrom":"1.21.1"}"#)] {
            std::fs::create_dir_all(game.versions().join(id)).unwrap();
            std::fs::write(game.version_json(id), json).unwrap();
        }
        let world = game.versions().join("Pack/saves/World");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "x").unwrap();
        let info = delete_info(&game, "Pack").unwrap();
        assert_eq!((info.worlds, info.dependents.len()), (1, 0));
        assert_eq!(delete_info(&game, "1.21.1").unwrap().dependents, ["Pack"]);
        assert!(delete_version(&game, "1.21.1", true).is_err(), "Pack 还要用它");
        assert!(game.version_json("1.21.1").is_file());
        for bad in ["", "..", "../versions", "没有这个"] {
            assert!(delete_version(&game, bad, true).is_err(), "{bad:?}");
        }
        delete_version(&game, "Pack", true).unwrap();
        assert!(!game.versions().join("Pack").exists());
        delete_version(&game, "1.21.1", true).unwrap();
        assert!(game.versions().is_dir());
    }

    #[tokio::test]
    async fn renamed_and_copied_vanilla_keep_the_real_mc_version() {
        use crate::engine::meta::version::base_minecraft_version;
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        std::fs::create_dir_all(game.versions().join("1.21.1/logs")).unwrap();
        std::fs::write(game.version_json("1.21.1"), r#"{"id":"1.21.1"}"#).unwrap();
        copy_version(&game, "1.21.1", "1.21.1 (2)").unwrap();
        assert!(!game.versions().join("1.21.1 (2)/logs").exists(), "旧日志不复制");
        rename_version(&game, "1.21.1 (2)", "我的生存").unwrap();
        assert_eq!(base_minecraft_version(&game.versions(), "我的生存").await.unwrap(), "1.21.1");
        assert_eq!(base_minecraft_version(&game.versions(), "1.21.1").await.unwrap(), "1.21.1");
    }

    #[test]
    fn copies_version_with_new_id_and_fresh_play_time() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        let src = game.versions().join("pack");
        std::fs::create_dir_all(src.join("mods")).unwrap();
        std::fs::write(game.version_json("pack"), r#"{"id": "pack", "inheritsFrom": "1.21.1"}"#).unwrap();
        std::fs::write(src.join("pack.jar"), b"jar").unwrap();
        std::fs::write(src.join("mods").join("a.jar"), b"mod").unwrap();
        let mut inst = crate::engine::instance::load(&game, "pack");
        inst.play_time_secs = 99;
        inst.play_id = "current".into();
        inst.play_history.push(crate::engine::instance::PlaySegment { id: "old".into(), secs: 40 });
        crate::engine::instance::save(&game, "pack", &inst).unwrap();

        copy_version(&game, "pack", "pack 2").unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(game.version_json("pack 2")).unwrap()).unwrap();
        assert_eq!(v["id"], "pack 2");
        assert_eq!(v["inheritsFrom"], "1.21.1");
        assert!(game.version_jar("pack 2").is_file());
        assert!(!game.versions().join("pack 2").join("pack.json").exists());
        assert_eq!(std::fs::read(game.versions().join("pack 2").join("mods").join("a.jar")).unwrap(), b"mod");
        let copy = crate::engine::instance::load(&game, "pack 2");
        assert_eq!(copy.play_time_secs, 0);
        assert!(copy.play_history.is_empty() && copy.play_id.is_empty());
        assert_eq!(copy.play_segments("pack 2")[0].id, "pack 2");
        assert_eq!(crate::engine::instance::load(&game, "pack").play_time_secs, 99, "原版本不动");
        assert!(copy_version(&game, "pack", "pack 2").is_err(), "重名");
        assert!(copy_version(&game, "pack", "CON").is_err());
    }

    #[test]
    fn join_rel_strips_parent_segments() {
        assert_eq!(join_rel(Path::new("/l"), "../../etc/x"), Path::new("/l").join("etc").join("x"));
    }

    #[tokio::test]
    async fn unfinished_installs_are_listed_as_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        std::fs::create_dir_all(game.versions().join("26.2")).unwrap();
        std::fs::write(game.version_json("26.2"), r#"{"id": "26.2", "type": "release"}"#).unwrap();
        mark_incomplete(&game, "26.2");
        assert!(list_installed(&game).await.unwrap()[0].incomplete);
        mark_complete(&game, "26.2");
        assert!(!list_installed(&game).await.unwrap()[0].incomplete);
    }
}
