use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use super::modpack::ImportReservation;
use super::AppState;
use crate::engine::download::{DownloadReport, Downloader, Progress};
use crate::engine::install::{self, GameDir, InstalledVersion, Stage};
use crate::engine::modpack::update::fold;
use crate::engine::meta::{Platform, VersionManifest};
use crate::engine::{Error, Result};

pub const INSTALL_PROGRESS_EVENT: &str = "install-progress";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgress {
    version_id: String,
    stage: Stage,
    progress: Progress,
}

#[tauri::command]
pub async fn get_version_manifest(state: State<'_, AppState>, force: bool) -> Result<VersionManifest> {
    if force {
        *state.manifest.lock().await = None;
    }
    cached_manifest(&state).await
}

#[tauri::command]
pub async fn list_installed_versions(state: State<'_, AppState>) -> Result<Vec<InstalledVersion>> {
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    install::list_installed(&game).await
}

#[tauri::command]
pub async fn install_version(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<DownloadReport> {
    let _task = state.begin_task()?;
    start_install(&state, &id, false).await?;
    let job = state.cancellable(&id);
    let result = job.run(do_install(&app, &state, &id)).await;
    state.installing.lock().await.remove(&id);
    result
}

/// 取消下载 / 安装 / 导入 / 启动前准备；id 就是界面上的任务 id
#[tauri::command]
pub async fn cancel_job(state: State<'_, AppState>, job_id: String) -> Result<()> {
    state.cancel_job(&job_id);
    Ok(())
}

async fn do_install(app: &AppHandle, state: &AppState, id: &str) -> Result<DownloadReport> {
    let manifest = cached_manifest(state).await?;
    let entry = manifest.find(id).ok_or_else(|| Error::VersionNotFound(id.to_string()))?.clone();
    let (game, concurrency) = {
        let s = state.settings.read().await;
        (GameDir::new(s.game_dir.clone()), s.concurrency)
    };
    let downloader = Downloader::new(state.client.clone(), state.source().await, concurrency);

    let (app, version_id) = (app.clone(), id.to_string());
    let report = Arc::new(move |stage: Stage, progress: Progress| {
        let _ = app.emit(INSTALL_PROGRESS_EVENT, InstallProgress { version_id: version_id.clone(), stage, progress });
    });
    install::install_vanilla(&downloader, &game, &entry, &Platform::current(), report).await
}

/// 这个版本正开着游戏，或者正在安装 / 补全时，不能改名、复制、删除
pub(super) async fn ensure_unused(state: &AppState, id: &str) -> Result<ImportReservation> {
    let name = ImportReservation::building(state, id).await?;
    ensure_stopped(state, id).await?;
    Ok(name)
}

async fn reserve_destination(state: &AppState, id: &str, dest: &str) -> Result<Option<ImportReservation>> {
    if fold(id) == fold(dest) { return Ok(None); }
    ImportReservation::building(state, dest).await.map(Some)
}

#[tokio::test]
async fn case_only_destination_does_not_block_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let state = super::tests::test_state(tmp.path());
    let _source = ensure_unused(&state, "CasePack").await.unwrap();
    let dest = reserve_destination(&state, "CasePack", "casepack").await.unwrap();
    assert_eq!(dest.is_none(), cfg!(any(windows, target_os = "macos")));
    assert!(ensure_unused(&state, "casepack").await.is_err());
}

async fn ensure_stopped(state: &AppState, id: &str) -> Result<()> {
    let key = fold(id);
    if state.games.lock().await.values().any(|g| fold(&g.version_id) == key) {
        return Err(Error::coded("install.versionRunning", &[("id", &id)], format!("「{id}」正在运行，先退出游戏")));
    }
    Ok(())
}

pub(super) async fn start_install(state: &AppState, id: &str, launch: bool) -> Result<()> {
    let mut installing = state.installing.lock().await;
    ImportReservation::check(&installing, id, launch)?;
    if !launch { ensure_stopped(state, id).await?; }
    installing.insert(id.into());
    Ok(())
}

/// 补全（修复）任意已安装的版本，包括装了加载器的和整合包
#[tauri::command]
pub async fn repair_version(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<DownloadReport> {
    let _task = state.begin_task()?;
    start_install(&state, &id, false).await?;
    let job = state.cancellable(&id);
    let result = job.run(do_repair(&app, &state, &id)).await;
    state.installing.lock().await.remove(&id);
    result
}

async fn do_repair(app: &AppHandle, state: &AppState, id: &str) -> Result<DownloadReport> {
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir.clone());
    let downloader = Downloader::new(state.client.clone(), state.source().await, settings.concurrency)
        .with_curseforge_key(Some(&settings.curseforge_api_key));
    let report = super::loaders::job_reporter(app, id);
    let platform = Platform::current();
    match install::repair(&downloader, &game, id, &platform, report.clone()).await {
        // 继承的原版不见了（比如被手动删掉）：先把原版装回来再补
        Err(Error::VersionNotFound(parent)) if parent != id => {
            let manifest = cached_manifest(state).await?;
            let entry = manifest.find(&parent).ok_or(Error::VersionNotFound(parent))?.clone();
            let r = install::install_vanilla(&downloader, &game, &entry, &platform, report.clone()).await?;
            if !r.failed.is_empty() {
                return Ok(r);
            }
            install::repair(&downloader, &game, id, &platform, report).await
        }
        r => r,
    }
}

/// 删除前的确认框要显示的信息
#[tauri::command]
pub async fn version_delete_info(state: State<'_, AppState>, id: String) -> Result<install::DeleteInfo> {
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    tokio::task::spawn_blocking(move || install::delete_info(&game, &id)).await.map_err(|e| Error::Other(e.to_string()))?
}

/// 删除版本，默认移到回收站；`permanent` 为 true 时彻底删除（回收站用不了、用户再次确认之后）
#[tauri::command]
pub async fn delete_version(state: State<'_, AppState>, id: String, permanent: bool) -> Result<()> {
    let _task = state.begin_task()?;
    let _source = ensure_unused(&state, &id).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    let target = id.clone();
    tokio::task::spawn_blocking(move || install::delete_version(&game, &target, permanent)).await.map_err(|e| Error::Other(e.to_string()))??;
    let mut s = state.settings.write().await;
    if s.last_version.as_deref() == Some(id.as_str()) {
        s.last_version = None;
        crate::config::save(&state.config_path, &s)?;
    }
    Ok(())
}

/// 重命名已安装的版本（整个文件夹一起改名）
#[tauri::command]
pub async fn rename_version(state: State<'_, AppState>, id: String, new_name: String) -> Result<()> {
    state.ensure_not_migrating()?;
    let _source = ensure_unused(&state, &id).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    let new_name = new_name.trim();
    if id == new_name { return Ok(()); }
    let _dest = reserve_destination(&state, &id, new_name).await?;
    install::rename_version(&game, &id, new_name)?;
    // 「上次启动的版本」和首页快捷按钮里记的名字跟着改，不然按钮就失效了
    let mut s = state.settings.write().await;
    let before = s.clone();
    if s.last_version.as_deref() == Some(id.as_str()) {
        s.last_version = Some(new_name.to_string());
    }
    s.buttons.rename_version(&id, new_name);
    if *s != before {
        crate::config::save(&state.config_path, &s)?;
    }
    Ok(())
}

/// 复制一个已安装的版本（版本隔离时连模组、存档一起），返回新版本 id
#[tauri::command]
pub async fn copy_version(state: State<'_, AppState>, id: String, new_name: String) -> Result<String> {
    let _task = state.begin_task()?;
    // 游戏开着时存档写了一半，复制出来可能是坏的
    let _source = ensure_unused(&state, &id).await?;
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    let new_name = new_name.trim().to_string();
    let _dest = reserve_destination(&state, &id, &new_name).await?;
    let n = new_name.clone();
    tokio::task::spawn_blocking(move || install::copy_version(&game, &id, &n)).await.map_err(|e| Error::Other(e.to_string()))??;
    Ok(new_name)
}

pub async fn cached_manifest(state: &AppState) -> Result<VersionManifest> {
    if let Some(m) = state.manifest.lock().await.clone() {
        return Ok(m);
    }
    let m = install::fetch_manifest(&state.client, state.source().await).await?;
    *state.manifest.lock().await = Some(m.clone());
    Ok(m)
}
