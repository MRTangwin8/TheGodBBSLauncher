use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::loaders::{install_game, job_reporter, loader_id_for};
use super::AppState;
use crate::engine::download::{DownloadTask, Downloader};
use crate::engine::install::{validate_version_name, GameDir, Stage};
use crate::engine::instance::{self, InstanceConfig};
use crate::engine::modpack::update::{self, blocking, discard_import, sanitize_name, Baseline, Platform};
use crate::engine::modpack::export::{self, ExportEntry, ExportEnv, ExportOptions, ExportSummary};
use crate::engine::modpack::{pending, Modpack, ModpackInfo};
use crate::engine::resources::compat::GameEnv;
use crate::engine::resources::{local, ResourceApi, ResourceKind, ResourceSource, ResourceVersion};
use crate::engine::{cancel, http, Error, Result};

async fn api(state: &AppState) -> ResourceApi {
    let key = state.settings.read().await.curseforge_api_key.trim().to_string();
    ResourceApi { client: state.client.clone(), curseforge_key: (!key.is_empty()).then_some(key) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub info: ModpackInfo,
    /// 建议的版本名
    pub suggested_name: String,
}

async fn open_pack(path: PathBuf) -> Result<Modpack> {
    blocking(move || Modpack::open(&path)).await
}

#[tauri::command]
pub async fn modpack_preview(state: State<'_, AppState>, path: String) -> Result<Preview> {
    let pack = open_pack(path.into()).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    let base = sanitize_name(&format!("{}{}", pack.info.name, if pack.info.version.is_empty() { String::new() } else { format!("-{}", pack.info.version) }));
    let base = if base.is_empty() { "整合包".to_string() } else { base };
    // 重名就加序号
    let mut suggested = base.clone();
    let mut n = 2;
    while game.versions().join(&suggested).exists() {
        suggested = format!("{base} ({n})");
        n += 1;
    }
    Ok(Preview { info: pack.info, suggested_name: suggested })
}

/// 导入整合包：装好游戏和加载器后立即写隔离配置，避免后续下载期间误用共享目录。
#[tauri::command]
pub async fn modpack_import(app: AppHandle, state: State<'_, AppState>, job_id: String, path: String, name: String, origin: Option<Platform>) -> Result<String> {
    let state: &AppState = &state;
    let _task = state.begin_task()?;
    let name = name.trim().to_string();
    validate_version_name(&name)?;
    let _reservation = ImportReservation::building(state, &name).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    if game.versions().join(&name).exists() {
        return Err(Error::Other(format!("已经有名为「{name}」的版本了")));
    }
    let job = state.cancellable(&job_id);
    job.run(import_into(&app, state, &job_id, &game, path.into(), &name, origin)).await
}

// 任务 ID 是可翻译的界面文字；按实际版本名互斥，并在取消或提前返回时自动释放。
pub(super) struct ImportReservation(String);
#[derive(Clone, Copy, PartialEq)]
enum Occupation { Building, Reserved }
static IMPORTS: std::sync::Mutex<BTreeMap<String, Occupation>> = std::sync::Mutex::new(BTreeMap::new());

impl ImportReservation {
    async fn acquire(state: &AppState, name: &str, kind: Occupation) -> Result<Self> {
        let installing = state.installing.lock().await;
        let key = update::fold(name);
        if installing.iter().any(|id| update::fold(id) == key) { return Err(busy()); }
        let mut names = IMPORTS.lock().unwrap_or_else(|e| e.into_inner());
        if names.contains_key(&key) { return Err(busy()); }
        names.insert(key.clone(), kind);
        Ok(Self(key))
    }

    pub(super) async fn building(state: &AppState, name: &str) -> Result<Self> {
        Self::acquire(state, name, Occupation::Building).await
    }

    pub(super) fn check_write(name: &str) -> Result<bool> {
        match IMPORTS.lock().unwrap_or_else(|e| e.into_inner()).get(&update::fold(name)) {
            Some(Occupation::Building) => Err(install_busy(name)),
            Some(Occupation::Reserved) => Ok(true),
            None => Ok(false),
        }
    }

    // 检查和登记都持有 installing，启动与补全不能同时通过检查。
    pub(super) fn check(installing: &std::collections::HashSet<String>, name: &str, launch: bool) -> Result<()> {
        let key = update::fold(name);
        if installing.iter().any(|id| update::fold(id) == key) { return Err(install_busy(name)); }
        if Self::check_write(name)? && !launch { return Err(busy()); }
        Ok(())
    }
}

fn install_busy(name: &str) -> Error {
    Error::coded("install.busy", &[("id", &name)], format!("{name} 正在安装，请稍后再试"))
}

async fn reserve_existing<'a>(state: &'a AppState, id: &str) -> Result<(super::TaskGuard<'a>, ImportReservation, GameDir)> {
    let task = state.begin_task()?;
    let name = ImportReservation::acquire(state, id, Occupation::Reserved).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    Ok((task, name, game))
}

impl Drop for ImportReservation {
    fn drop(&mut self) {
        IMPORTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// 上次更新途中被关掉留下的临时实例，启动时删掉；原来的实例没有动过。
/// 放在后台：游戏目录可能在断开的网络盘上，不能卡住启动
pub fn clean_unfinished(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let game = GameDir::new(state.settings.blocking_read().game_dir.clone());
        let Ok(entries) = std::fs::read_dir(game.versions()) else { return };
        for entry in entries.flatten() {
            let Ok(id) = entry.file_name().into_string() else { continue };
            if !update::unfinished(&game, &id) { continue; }
            let Ok(_name) = tauri::async_runtime::block_on(ImportReservation::building(&state, &id)) else { continue };
            let Ok(_task) = state.begin_task() else { continue };
            update::remove_unfinished(&game, &id);
        }
    });
}

async fn install_pack(state: &AppState, game: &GameDir, report: super::loaders::ReportFn, info: &ModpackInfo, name: &str) -> Result<String> {
    validate_version_name(&info.mc)?;
    let loader_id = match (info.loader, &info.loader_version) {
        (Some(kind), Some(v)) => Some((kind, loader_id_for(state, kind, &info.mc, v).await)),
        _ => None,
    };
    cancel::check()?;
    install_game(state, game, report, &info.mc, loader_id.as_ref().map(|(k, v)| (*k, v.as_str())), Some(name)).await
}

async fn import_into(app: &AppHandle, state: &AppState, job_id: &str, game: &GameDir, p: PathBuf, name: &str, origin: Option<Platform>) -> Result<String> {
    let pack = open_pack(p).await?;
    let info = &pack.info;
    if name.eq_ignore_ascii_case(&info.mc) {
        return Err(Error::coded("install.nameTaken", &[("name", &name)], format!("整合包不能占用原版目录「{name}」")));
    }
    let report = job_reporter(app, job_id);

    // 1. 游戏 + 加载器
    let origin = update::origin(&state.client, &pack, origin).await;
    let id = install_pack(state, game, report.clone(), info, name).await?;

    // 只有 install_game 成功创建了独立实例，才有权清理它。安装前失败或重名时不能删目录。
    let dir = game.versions().join(&id);
    let marker = update::mark_instance(&dir)?;
    if let Err(e) = prepare_instance(state, game, &id, pack, origin).await {
        discard_import(&dir, &marker);
        return Err(e);
    }
    // 下载模组：有文件失败时版本留着（已经下好的不白费），清单也留着，之后可以「继续安装」；
    // 用户自己点的取消才整个删掉
    let result = download_pack_files(state, &dir, report).await;
    if cancel::check().is_err() {
        discard_import(&dir, &marker);
        return Err(cancel::error());
    }
    let _ = std::fs::remove_dir(marker);
    result.map(|_| id)
}

#[test]
fn failed_marker_removes_new_instance() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("New");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("New.json"), "{}").unwrap();
    let marker = dir.join(".modpack-import-test");
    std::fs::write(&marker, "collision").unwrap();
    assert!(update::mark_created(&dir, &marker).is_err());
    assert!(!dir.exists());
}

async fn downloader(state: &AppState) -> Downloader {
    let settings = state.settings.read().await.clone();
    Downloader::new(state.client.clone(), state.source().await, settings.concurrency)
        .with_curseforge_key(Some(&settings.curseforge_api_key))
}

async fn download_pack_files(state: &AppState, dir: &std::path::Path, report: super::loaders::ReportFn) -> Result<()> {
    let downloader = downloader(state).await;
    pending::resume(&downloader, dir, Arc::new(move |p| report(Stage::Files, p))).await.map(drop)
}

/// 写实例设置、解压包内文件、记下要下载的模组清单
async fn prepare_instance(state: &AppState, game: &GameDir, id: &str, pack: Modpack, origin: instance::ModpackOrigin) -> Result<()> {
    let info = &pack.info;
    // 2. 实例设置：整合包必须隔离
    instance::save(
        game,
        id,
        &InstanceConfig {
            isolated: true,
            min_memory_mb: info.min_memory_mb,
            jvm_args: info.jvm_args.clone(),
            game_args: info.game_args.clone(),
            modpack: Some(origin),
            ..Default::default()
        },
    )?;
    let dir = game.versions().join(id);

    let (mut files, warnings) = pack.files(&api(state).await).await?;

    // 3. 包内自带的文件（配置、脚本等）
    let (d, cancel) = (dir.clone(), crate::engine::cancel::current());
    let mut files = blocking(move || {
        let mut base = Baseline::from_pack(&pack, &mut files, Some(&d), cancel.as_ref())?;
        if files.is_empty() { base.index_mods(&d, cancel.as_ref())?; }
        base.save(&d)?;
        Ok(files)
    }).await?;

    // 4. 要下载的文件先记成清单。包里已经自带的以自带的为准，不下载
    files.retain(|f| crate::engine::safepath::join(&dir, &f.path).is_some_and(|p| !p.exists()));
    pending::save(&dir, &files)?;

    if !warnings.is_empty() {
        // 不致命的问题写进实例目录，方便排查
        let _ = std::fs::write(dir.join("modpack-warnings.txt"), warnings.join("\n"));
    }
    Ok(())
}

#[tokio::test]
async fn online_work_pins_directory_and_name_before_download() {
    let root = tempfile::tempdir().unwrap();
    let state = super::tests::test_state(root.path());
    state.settings.write().await.game_dir = root.path().join("A");
    let (task, name, game) = reserve_existing(&state, "OnlinePack").await.unwrap();
    assert!(state.is_busy());
    assert_eq!(super::versions::ensure_unused(&state, "onlinepack").await.is_err(), cfg!(any(windows, target_os = "macos")));
    ImportReservation::check_write("OnlinePack").unwrap();
    assert!(ImportReservation::building(&state, "OnlinePack").await.is_err());
    assert!(super::versions::start_install(&state, "OnlinePack", false).await.is_err());
    super::versions::start_install(&state, "OnlinePack", true).await.unwrap();
    state.installing.lock().await.clear();
    state.settings.write().await.game_dir = root.path().join("B");
    assert_eq!(game.root, root.path().join("A"));
    drop((task, name));
    assert!(!state.is_busy());
    assert!(super::versions::ensure_unused(&state, "OnlinePack").await.is_ok());
}

#[tokio::test]
async fn building_blocks_launch_repair_and_name_changes_until_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let state = super::tests::test_state(root.path());
    let name = ImportReservation::building(&state, "MyPack").await.unwrap();
    assert_eq!(ImportReservation::building(&state, "mypack").await.is_err(), cfg!(any(windows, target_os = "macos")));
    assert!(super::versions::ensure_unused(&state, "MyPack").await.is_err());
    for launch in [true, false] {
        assert!(super::versions::start_install(&state, "MyPack", launch).await.is_err());
    }
    let installing = state.installing.lock().await;
    assert!(ImportReservation::check(&installing, "MyPack", false).is_err());
    drop(installing);
    drop(name);
    for launch in [true, false] {
        super::versions::start_install(&state, "MyPack", launch).await.unwrap();
        assert_eq!(super::versions::start_install(&state, "mypack", !launch).await.is_err(), cfg!(any(windows, target_os = "macos")));
        assert!(reserve_existing(&state, "MyPack").await.is_err());
        state.installing.lock().await.clear();
    }
}

#[test]
fn cancelled_import_does_not_delete_replacement_directory() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("P");
    let marker = dir.join(".modpack-import-test");
    std::fs::create_dir_all(&marker).unwrap();
    std::fs::rename(&dir, root.path().join("Q")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    discard_import(&dir, &marker);
    assert!(dir.join("saves").is_dir());
    let own = root.path().join("Q");
    discard_import(&own, &own.join(".modpack-import-test"));
    assert!(!own.exists());
}

/// 资源中心里某个整合包的全部版本（整合包自带游戏版本，不按已安装版本筛选），新的在前
#[tauri::command]
pub async fn modpack_versions(state: State<'_, AppState>, source: ResourceSource, project_id: String) -> Result<Vec<ResourceVersion>> {
    http::within(http::SEARCH_TIMEOUT, api(&state).await.versions(source, &project_id, ResourceKind::Modpack, None, None)).await
}

/// 把资源中心选中的整合包版本下载到缓存目录，返回本地路径；之后走和拖进窗口一样的导入流程
#[tauri::command]
pub async fn modpack_download(app: AppHandle, state: State<'_, AppState>, job_id: String, version: ResourceVersion) -> Result<String> {
    let job = state.cancellable(&job_id);
    job.run(download_pack(&app, &state, &job_id, version)).await
}

async fn download_pack(app: &AppHandle, state: &AppState, job_id: &str, version: ResourceVersion) -> Result<String> {
    let file = version
        .file
        .ok_or_else(|| Error::Other("这个版本没有提供下载地址（作者可能限制了第三方下载），请到项目页面手动下载后拖进窗口导入".into()))?;
    let lower = file.filename.to_lowercase();
    if !lower.ends_with(".mrpack") && !lower.ends_with(".zip") {
        return Err(Error::Other(format!("「{}」不是整合包文件（应为 .mrpack 或 .zip）", file.filename)));
    }
    use sha1::{Digest, Sha1};
    let dir = state.data_dir.join("cache").join("modpacks").join(format!("{:x}", Sha1::digest(file.url.as_bytes())));
    crate::engine::safepath::no_links(&state.data_dir, &dir)?;
    std::fs::create_dir_all(&dir)?;
    // 文件名来自平台接口，只当作单个文件名使用，防止越出缓存目录
    let path = local::safe_path(&dir, &file.filename)?;
    let _locks = crate::engine::resources::resolve::cache_locks(vec![path.clone()]).await?;
    crate::engine::resources::resolve::check_cache_path(&dir, &path)?;
    let downloader = downloader(state).await;
    let report = job_reporter(app, job_id);
    let task = DownloadTask { url: file.url, path: path.clone(), sha1: file.sha1, size: (file.size > 0).then_some(file.size) };
    let result = downloader.download_all(vec![task], Arc::new(move |p| report(Stage::Files, p))).await;
    if let Some(f) = result.failed.first() {
        return Err(Error::Other(format!("整合包下载失败：{}", f.reason)));
    }
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn export_candidates(state: State<'_, AppState>, version_id: String) -> Result<Vec<ExportEntry>> {
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir);
    Ok(export::candidates(&instance::game_dir(&game, &version_id, settings.isolate_versions), &version_id))
}

#[tauri::command]
pub async fn modpack_export(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
    version_id: String,
    options: ExportOptions,
    out_path: String,
) -> Result<ExportSummary> {
    let _task = state.begin_task()?;
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir.clone());
    let (game_dir, _write) = state.writing_instance(&game, &version_id, settings.isolate_versions)?;
    let env = GameEnv::detect(&game, &version_id).await?;
    let inst = instance::load(&game, &version_id);
    let export_env = ExportEnv {
        mc: env.mc,
        loader: env.loader,
        loader_version: env.loader_version,
        min_memory_mb: inst.min_memory_mb.or(settings.memory_mb),
        jvm_args: inst.jvm_args,
        game_args: inst.game_args,
    };
    let report = job_reporter(&app, &job_id);
    export::export(&api(&state).await, &game_dir, &options, &export_env, &PathBuf::from(out_path), Arc::new(move |p| report(Stage::Files, p))).await
}

pub(super) fn busy() -> Error {
    Error::coded("modpack.busy", &[], "实例正在使用中，请关闭游戏并等其他任务完成后重试。已下载的文件会保留")
}

#[tauri::command]
pub async fn modpack_updates(state: State<'_, AppState>, version_id: String) -> Result<update::Updates> {
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    let origin = update::config(&game, &version_id)?.modpack.ok_or_else(update::need_link)?;
    let (Some(source), Some(project), Some(current)) = (origin.source, origin.project_id, origin.version_id) else { return Err(update::need_link()) };
    let mc = crate::engine::meta::version::base_minecraft_version(&game.versions(), &version_id).await?;
    Ok(update::updates(modpack_versions(state, source, project).await?, &current, &mc))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn modpack_link(app: AppHandle, state: State<'_, AppState>, job_id: String, version_id: String,
    source: Option<ResourceSource>, project_id: Option<String>, version: Option<ResourceVersion>, path: Option<String>) -> Result<()> {
    let state: &AppState = &state;
    let (_task, _reservation, game) = reserve_existing(state, &version_id).await?;
    let job = state.cancellable(&job_id);
    job.run(async {
        update::complete_config(&game, &version_id)?;
        if version.as_ref().is_some_and(|v| source != Some(v.source) || project_id.as_ref() != Some(&v.project_id)) { return Err(update::need_link()); }
        let (pack, platform) = selected_pack(&app, state, &job_id, path, version).await?;
        let env = GameEnv::detect(&game, &version_id).await?;
        if pack.info.mc != env.mc || pack.info.loader != env.loader { return Err(update::mismatch()); }
        let origin = update::origin(&state.client, &pack, platform).await;
        let (mut files, warnings) = pack.files(&api(state).await).await?;
        if !warnings.is_empty() { return Err(Error::Other(warnings.join("\n"))); }
        let token = cancel::current().unwrap_or_default();
        let base = blocking(move || Baseline::from_pack(&pack, &mut files, None, Some(&token))).await?;
        let guard = state.maintain(&game.versions().join(&version_id), busy()).await?.exclusive(busy())?;
        let token = cancel::current().unwrap_or_default();
        let id = version_id.clone();
        blocking(move || {
            let _guard = guard;
            update::link(&game, &id, origin, base, &token)
        }).await
    }).await
}

async fn selected_pack(app: &AppHandle, state: &AppState, job_id: &str, path: Option<String>, version: Option<ResourceVersion>) -> Result<(Modpack, Option<Platform>)> {
    let (path, platform) = match (path, version) {
        (Some(path), None) => (path, None),
        (None, Some(v)) => {
            let origin = Platform::from(&v);
            (download_pack(app, state, job_id, v).await?, Some(origin))
        }
        _ => return Err(update::need_link()),
    };
    Ok((open_pack(path.into()).await?, platform))
}

#[tauri::command]
pub async fn modpack_update(app: AppHandle, state: State<'_, AppState>, job_id: String, version_id: String, path: Option<String>, version: Option<ResourceVersion>) -> Result<update::Report> {
    let state: &AppState = &state;
    let (_task, _reservation, game) = reserve_existing(state, &version_id).await?;
    validate_version_name(&version_id)?;
    let temp = update::unique(&game, &version_id, "更新中")?;
    let _temporary = ImportReservation::building(state, &temp).await?;
    let job = state.cancellable(&job_id);
    job.run(async {
        let (g, id) = (game.clone(), version_id.clone());
        blocking(move || update::preflight(&g, &id).map(drop)).await?;
        let (pack, origin) = selected_pack(&app, state, &job_id, path, version).await?;
        if version_id.eq_ignore_ascii_case(&pack.info.mc) { return Err(crate::engine::install::not_vanilla(&pack.info.mc)); }
        if temp.eq_ignore_ascii_case(&pack.info.mc) { return Err(update::mismatch()); }
        let origin = update::origin(&state.client, &pack, origin).await;
        let (files, warnings) = pack.files(&api(state).await).await?;
        if !warnings.is_empty() { return Err(Error::Other(warnings.join("\n"))); }
        let report = job_reporter(&app, &job_id);
        let r = report.clone();
        let progress: crate::engine::download::ProgressFn = Arc::new(move |p| r(Stage::Files, p));
        let cache = state.data_dir.join("cache").join("modpack-files");
        crate::engine::safepath::no_links(&state.data_dir, &cache)?;
        let old = game.versions().join(&version_id);
        let (pack, ready) = update::prepare(pack, files, old.clone(), cache, &downloader(state).await, progress.clone()).await?;
        cancel::check()?;
        let dir = game.versions().join(&temp);
        let new_guard = state.maintain(&dir, busy()).await?.exclusive(busy())?;
        validate_version_name(&pack.info.mc)?;
        crate::engine::safepath::no_links(&game.versions(), &game.versions().join(&pack.info.mc))?;
        if dir.try_exists()? { return Err(busy()); }
        install_pack(state, &game, report, &pack.info, &temp).await?;
        let token = cancel::current().unwrap_or_default();
        let work = update::NewInstance::new(game.clone(), version_id.clone(), temp.clone(), token.clone(), progress)?;
        let (mut work, info, new, ready) = blocking(move || {
            let base = update::populate(&dir, &pack, &ready, &token)?;
            Ok((work, pack.info, base, ready))
        }).await?;
        let guard = state.maintain(&old, busy()).await?.exclusive(busy())?;
        let before = GameEnv::detect(&game, &version_id).await?;
        let after = GameEnv::detect(&game, &temp).await?;
        blocking(move || {
            let _new_guard = new_guard;
            let _guard = guard;
            let report = work.finish(info, origin, new, before, after)?;
            ready.cleanup();
            Ok(report)
        }).await
    }).await
}
