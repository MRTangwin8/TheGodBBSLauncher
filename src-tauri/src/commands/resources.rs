use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use super::versions::INSTALL_PROGRESS_EVENT;
use super::AppState;
use crate::engine::download::{DownloadReport, Downloader, Progress, ProgressFn};
use crate::engine::install::{GameDir, Stage};
use crate::engine::loader::{self, LoaderKind};
use crate::engine::meta::version::base_minecraft_version;
use crate::engine::meta::VersionJson;
use crate::engine::resources::local::{self, LocalResource, UpdateCheck};
use crate::engine::resources::compat::{check_jar, CompatReport, GameEnv, RuntimeJar};
use crate::engine::resources::resolve::{self, Checker, InstallPlan, Target};
use crate::engine::resources::dropin::{self, Dropped, Selection};
use crate::engine::resources::health;
use crate::engine::resources::{ResourceApi, ResourceKind, ResourceSource, ResourceVersion, SearchPage, SearchQuery};
use crate::engine::http::{within, SEARCH_TIMEOUT};
use crate::engine::{Error, Result};

async fn api(state: &AppState) -> ResourceApi {
    let key = state.settings.read().await.curseforge_api_key.trim().to_string();
    ResourceApi { client: state.client.clone(), curseforge_key: (!key.is_empty()).then_some(key) }
}

/// 某个已安装版本的资源目标：游戏版本、加载器、资源目录
async fn target(state: &AppState, version_id: &str, kind: ResourceKind) -> Result<Target> {
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir.clone());
    if !crate::engine::safepath::name_ok(version_id) { return Err(Error::VersionNotFound(version_id.into())); }
    let root = crate::engine::instance::game_dir(&game, version_id, settings.isolate_versions);
    resolve_target(&game, version_id, kind, root).await
}

async fn resolve_target(game: &GameDir, version_id: &str, kind: ResourceKind, root: std::path::PathBuf) -> Result<Target> {
    let merged = VersionJson::resolve(&game.versions(), version_id).await?;
    let mc = base_minecraft_version(&game.versions(), version_id).await?;
    Ok(Target { dir: root.join(kind.folder()), kind, game_version: Some(mc), loader: loader::detect(&merged) })
}

async fn write_target(state: &AppState, id: &str, kind: ResourceKind) -> Result<(Target, super::DirectoryGuard)> {
    super::modpack::ImportReservation::check_write(id)?;
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir);
    let (root, guard) = state.writing_instance(&game, id, settings.isolate_versions)?;
    let target = resolve_target(&game, id, kind, root).await?;
    Ok((target, guard))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfo {
    pub mc_version: Option<String>,
    pub loader: Option<LoaderKind>,
    pub dir: String,
    pub curseforge_via_mirror: bool,
}

#[tauri::command]
pub async fn resource_target(state: State<'_, AppState>, version_id: String, kind: ResourceKind) -> Result<TargetInfo> {
    let t = target(&state, &version_id, kind).await?;
    Ok(TargetInfo {
        mc_version: t.game_version,
        loader: t.loader,
        dir: t.dir.display().to_string(),
        curseforge_via_mirror: api(&state).await.curseforge_key.is_none(),
    })
}

#[tauri::command]
pub async fn resource_search(state: State<'_, AppState>, source: ResourceSource, query: SearchQuery) -> Result<SearchPage> {
    within(SEARCH_TIMEOUT, api(&state).await.search(source, &query)).await
}

#[tauri::command]
pub async fn klpbbs_search(state: State<'_, AppState>, query: SearchQuery) -> Result<SearchPage> {
    within(SEARCH_TIMEOUT, crate::engine::resources::klpbbs::search(&state.client, &query)).await
}

/// 兼容所选游戏版本的资源版本
#[tauri::command]
pub async fn resource_versions(
    state: State<'_, AppState>,
    source: ResourceSource,
    project_id: String,
    kind: ResourceKind,
    version_id: String,
) -> Result<Vec<ResourceVersion>> {
    let t = target(&state, &version_id, kind).await?;
    api(&state).await.versions(source, &project_id, kind, t.game_version.as_deref(), t.loader).await
}

#[tauri::command]
pub async fn resource_plan(
    state: State<'_, AppState>,
    kind: ResourceKind,
    version_id: String,
    resource: ResourceVersion,
) -> Result<InstallPlan> {
    let t = target(&state, &version_id, kind).await?;
    let checker = checker(&state, &version_id).await?;
    resolve::plan(&api(&state).await, &t, resource, Some(&checker)).await
}

fn cache_dir(state: &AppState) -> std::path::PathBuf {
    state.data_dir.join("cache").join("resources")
}

/// 兼容性检查用的游戏环境（游戏 jar 打开一次，供整个计划复用）
async fn checker(state: &AppState, version_id: &str) -> Result<Checker> {
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir.clone());
    let env = GameEnv::detect(&game, version_id).await?;
    let runtime = match env.runtime_jar.clone() {
        Some(p) => tokio::task::spawn_blocking(move || RuntimeJar::open(&p)).await.ok().flatten().map(Arc::new),
        None => None,
    };
    let downloader = Downloader::new(state.client.clone(), state.source().await, settings.concurrency)
        .with_curseforge_key(Some(&settings.curseforge_api_key));
    Ok(Checker { env, runtime, cache_dir: cache_dir(state), downloader })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCompat {
    pub filename: String,
    pub report: CompatReport,
}

/// 检查已安装模组的兼容性
#[tauri::command]
pub async fn local_compat(state: State<'_, AppState>, version_id: String) -> Result<Vec<LocalCompat>> {
    let t = target(&state, &version_id, ResourceKind::Mod).await?;
    let c = checker(&state, &version_id).await?;
    let files = local::scan(&t.dir, ResourceKind::Mod);
    let dir = t.dir.clone();
    Ok(tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|f| LocalCompat { report: check_jar(&dir.join(&f.filename), &c.env, c.runtime.as_deref()), filename: f.filename })
            .collect()
    })
    .await
    .unwrap_or_default())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobProgress {
    version_id: String,
    stage: Stage,
    progress: Progress,
}

fn progress_reporter(app: AppHandle, job_id: String) -> ProgressFn {
    Arc::new(move |progress| {
        let _ = app.emit(INSTALL_PROGRESS_EVENT, JobProgress { version_id: job_id.clone(), stage: Stage::Files, progress });
    })
}

#[tauri::command]
pub async fn resource_install(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
    kind: ResourceKind,
    version_id: String,
    plan: InstallPlan,
) -> Result<DownloadReport> {
    let _task = state.begin_task()?;
    let job = state.cancellable(&job_id);
    let (t, _write) = write_target(&state, &version_id, kind).await?;
    plan.check_dir(&t.dir)?;
    let root = t.dir.parent().ok_or_else(|| Error::Other("找不到资源所在的游戏目录".into()))?;
    let settings = state.settings.read().await.clone();
    let downloader = Downloader::new(state.client.clone(), state.source().await, settings.concurrency)
        .with_curseforge_key(Some(&settings.curseforge_api_key));
    let report = progress_reporter(app, job_id);
    let state = state.inner();
    let maintain = |ready| async move {
        let busy = if ready {
            Error::coded("resource.running", &[], "游戏正在启动或运行，资源没有改动。退出游戏后再试，已缓存的文件不用重下")
        } else {
            Error::coded("resource.busy", &[], "游戏正在启动或运行，请先退出游戏再替换资源文件")
        };
        state.maintain(root, busy).await
    };
    job.run(resolve::execute_guarded(&downloader, &t.dir, &plan, Some(&cache_dir(state)), report, maintain)).await
}

#[tauri::command]
pub async fn local_resources(state: State<'_, AppState>, version_id: String, kind: ResourceKind) -> Result<Vec<LocalResource>> {
    let t = target(&state, &version_id, kind).await?;
    Ok(local::list(&state.client, &t.dir, kind).await)
}

/// 检查已安装模组的更新（Modrinth 和 CurseForge 上认得出的模组）。
/// CurseForge 要每个项目查一次，模组多时比搜索慢，给两倍的时间
#[tauri::command]
pub async fn mod_updates(state: State<'_, AppState>, version_id: String) -> Result<UpdateCheck> {
    let t = target(&state, &version_id, ResourceKind::Mod).await?;
    within(SEARCH_TIMEOUT * 2, local::check_updates(&api(&state).await, &t.dir, t.game_version.as_deref(), t.loader)).await
}

#[tauri::command]
pub async fn mod_update_plan(app: AppHandle, state: State<'_, AppState>, job_id: String, version_id: String, updates: Vec<resolve::UpdateRoot>) -> Result<InstallPlan> {
    let _task = state.begin_task()?;
    let job = state.cancellable(&job_id);
    job.run(async {
        let t = target(&state, &version_id, ResourceKind::Mod).await?;
        let checker = checker(&state, &version_id).await?;
        resolve::update_plan(&api(&state).await, &t, updates, &checker, progress_reporter(app, job_id)).await
    }).await
}

async fn pending_pack(state: &AppState, id: &str) -> Result<Option<health::Report>> {
    if !crate::engine::safepath::name_ok(id) { return Err(Error::VersionNotFound(id.into())); }
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    Ok(health::pending(&game.versions().join(id)))
}

#[tauri::command]
pub async fn mod_health(state: State<'_, AppState>, version_id: String) -> Result<health::Report> {
    if let Some(report) = pending_pack(&state, &version_id).await? { return Ok(report); }
    let t = target(&state, &version_id, ResourceKind::Mod).await?;
    tokio::task::spawn_blocking(move || health::check(&t.dir, t.loader, t.game_version.as_deref().unwrap_or_default())).await
        .map_err(|_| Error::coded("resource.health", &[], "模组体检中断，请重试"))
}

#[tauri::command]
pub async fn mod_fix_plan(app: AppHandle, state: State<'_, AppState>, job_id: String, version_id: String, filenames: Vec<String>) -> Result<InstallPlan> {
    let _task = state.begin_task()?;
    let job = state.cancellable(&job_id);
    job.run(async {
        if pending_pack(&state, &version_id).await?.is_some() {
            return Err(Error::coded("resource.pending", &[], "整合包还有文件没下完，请先继续安装"));
        }
        let t = target(&state, &version_id, ResourceKind::Mod).await?;
        let checker = checker(&state, &version_id).await?;
        resolve::fix_plan(&api(&state).await, &t, &filenames, &checker, progress_reporter(app, job_id)).await
    }).await
}

#[tauri::command]
pub async fn local_resource_toggle(
    state: State<'_, AppState>,
    version_id: String,
    kind: ResourceKind,
    filename: String,
    enabled: bool,
) -> Result<String> {
    let _task = state.begin_task()?;
    let (t, _write) = write_target(&state, &version_id, kind).await?;
    local::set_enabled(&t.dir, &filename, enabled)
}

#[tauri::command]
pub async fn local_resource_delete(state: State<'_, AppState>, version_id: String, kind: ResourceKind, filename: String) -> Result<()> {
    let _task = state.begin_task()?;
    let (t, _write) = write_target(&state, &version_id, kind).await?;
    local::delete(&t.dir, &filename)
}

#[tauri::command]
pub async fn inspect_dropped(state: State<'_, AppState>, paths: Vec<std::path::PathBuf>, version_id: Option<String>) -> Result<Vec<Dropped>> {
    let target = if let Some(id) = version_id {
        let settings = state.settings.read().await.clone();
        let game = GameDir::new(settings.game_dir);
        let env = GameEnv::detect(&game, &id).await?;
        Some((crate::engine::instance::game_dir(&game, &id, settings.isolate_versions), env))
    } else { None };
    tokio::task::spawn_blocking(move || {
        let runtime = target.as_ref().and_then(|(_, env)| env.runtime_jar.as_deref()).and_then(RuntimeJar::open);
        dropin::inspect(paths, target.as_ref().map(|(dir, env)| (dir.as_path(), env, runtime.as_ref())))
    }).await.map_err(|e| Error::Other(format!("读取拖入文件失败：{e}")))
}

#[tauri::command]
pub async fn install_dropped(app: AppHandle, state: State<'_, AppState>, job_id: String, version_id: String, items: Vec<Selection>) -> Result<DownloadReport> {
    let _task = state.begin_task()?;
    let job = state.cancellable(&job_id);
    job.run(async {
        let (t, _write) = write_target(&state, &version_id, ResourceKind::Mod).await?;
        let root = t.dir.parent().ok_or_else(|| Error::Other("找不到资源所在的游戏目录".into()))?;
        let maintain = || state.maintain(root, Error::coded("resource.busy", &[], "游戏正在启动或运行，请先退出游戏再替换资源文件"));
        dropin::install(root.to_owned(), t.loader, items, progress_reporter(app, job_id), maintain).await
    }).await
}
