use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use super::java::ensure_java;
use super::versions::{cached_manifest, INSTALL_PROGRESS_EVENT};
use super::AppState;
use crate::engine::download::{Downloader, Progress};
use crate::engine::install::{self, GameDir, Stage};
use crate::engine::loader::optifine::{self, OptiFineVersion};
use crate::engine::loader::{self, LoaderContext, LoaderKind, LoaderVersion};
use crate::engine::meta::{Platform, VersionJson};
use crate::engine::{Error, Result};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct JobProgress {
    version_id: String,
    stage: Stage,
    progress: Progress,
}

#[tauri::command]
pub async fn list_loader_versions(state: State<'_, AppState>, kind: LoaderKind, mc_version: String) -> Result<Vec<LoaderVersion>> {
    loader::list_versions(&state.client, state.source().await, kind, &mc_version).await
}

/// 安装原版 + 加载器，返回新版本 id。进度事件的 versionId 用前端给的 jobId。
#[tauri::command]
pub async fn install_loader(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
    mc_version: String,
    kind: LoaderKind,
    loader_id: String,
    name: Option<String>,
) -> Result<String> {
    let state: &AppState = &state;
    let _task = state.begin_task()?;
    let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
        .unwrap_or_else(|| loader::default_version_name(kind, &mc_version, &loader_id));
    let _name = super::versions::ensure_unused(state, &name).await?;
    let job = state.cancellable(&job_id);
    let game = GameDir::new(state.settings.read().await.game_dir.clone());
    job.run(install_game(state, &game, job_reporter(&app, &job_id), &mc_version, Some((kind, &loader_id)), Some(&name))).await
}

pub type ReportFn = Arc<dyn Fn(Stage, Progress) + Send + Sync>;

/// 把进度事件发给前端，versionId 用任务 id
pub fn job_reporter(app: &AppHandle, job_id: &str) -> ReportFn {
    let (app, job_id) = (app.clone(), job_id.to_string());
    Arc::new(move |stage, progress| {
        let _ = app.emit(INSTALL_PROGRESS_EVENT, JobProgress { version_id: job_id.clone(), stage, progress });
    })
}

/// 安装原版 + 可选的加载器，返回版本 id。
/// 没有加载器但给了名字时，生成一个继承原版的同名版本（整合包实例需要自己的文件夹）。
pub async fn install_game(state: &AppState, game: &GameDir, report: ReportFn, mc: &str, loader: Option<(LoaderKind, &str)>, name: Option<&str>) -> Result<String> {
    if let Some(name) = name { install::validate_version_name(name)?; }
    let concurrency = state.settings.read().await.concurrency;
    let platform = Platform::current();
    let mut downloader = Downloader::new(state.client.clone(), state.source().await, concurrency);

    // 原版已经装过就只做快速补全，不重算几百 MB 的 SHA1
    downloader.verify_existing = !game.version_json(mc).is_file();
    let manifest = cached_manifest(state).await?;
    let entry = manifest.find(mc).ok_or_else(|| Error::VersionNotFound(mc.to_string()))?.clone();
    let r = install::install_vanilla(&downloader, game, &entry, &platform, report.clone()).await?;
    if let Some(f) = r.failed.first() {
        return Err(Error::coded(
            "install.vanillaFailed",
            &[("mc", &mc), ("n", &r.failed.len()), ("reason", &f.reason)],
            format!("原版 {mc} 有 {} 个文件下载失败：{}", r.failed.len(), f.reason),
        ));
    }
    downloader.verify_existing = true;

    let Some((kind, loader_id)) = loader else {
        return match name {
            Some(name) if name != mc => {
                install::create_inheriting_version(game, name, mc)?;
                Ok(name.to_string())
            }
            _ => Ok(mc.to_string()),
        };
    };

    // Forge / NeoForge 安装器需要 Java（按原版要求挑）
    let java = match kind {
        LoaderKind::Forge | LoaderKind::NeoForge => {
            let vanilla = VersionJson::resolve(&game.versions(), mc).await?;
            let r = report.clone();
            Some(ensure_java(state, &vanilla, &downloader, Arc::new(move |p| r(Stage::Java, p))).await?)
        }
        _ => None,
    };

    let ctx = LoaderContext { downloader: &downloader, client: &state.client, game, platform: &platform, java, report };
    loader::install(&ctx, kind, mc, loader_id, name).await
}

/// 整合包里写的加载器版本号 → 安装用的 id（Forge 的 id 是完整 maven 版本，比如 1.20.1-47.2.0）
pub async fn loader_id_for(state: &AppState, kind: LoaderKind, mc: &str, version: &str) -> String {
    if let Ok(list) = loader::list_versions(&state.client, state.source().await, kind, mc).await {
        if let Some(v) = list.iter().find(|v| v.version == version || v.id == version) {
            return v.id.clone();
        }
    }
    match kind {
        LoaderKind::Forge => format!("{mc}-{version}"),
        _ => version.to_string(),
    }
}

#[tauri::command]
pub async fn list_optifine(state: State<'_, AppState>, mc_version: String) -> Result<Vec<OptiFineVersion>> {
    crate::engine::http::within(crate::engine::http::SEARCH_TIMEOUT, optifine::list(&state.client, &mc_version)).await
}

/// 安装 OptiFine，返回版本 id。
/// - `forge` 为空：原版 + OptiFine 单独成一个版本；
/// - `forge` 给了 Forge 的 loader id：先装 Forge，再把 OptiFine 安装包作为模组放进这个版本的 mods
#[tauri::command]
pub async fn install_optifine(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
    mc_version: String,
    optifine: OptiFineVersion,
    forge: Option<String>,
    name: Option<String>,
) -> Result<String> {
    let state: &AppState = &state;
    let _task = state.begin_task()?;
    let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| match &forge {
        Some(id) => loader::default_version_name(LoaderKind::Forge, &mc_version, id),
        None => optifine::default_version_name(&mc_version, &optifine),
    });
    let _name = super::versions::ensure_unused(state, &name).await?;
    let job = state.cancellable(&job_id);
    job.run(do_install_optifine(&app, state, &job_id, &mc_version, &optifine, forge.as_deref(), &name)).await
}

async fn do_install_optifine(
    app: &AppHandle,
    state: &AppState,
    job_id: &str,
    mc: &str,
    of: &OptiFineVersion,
    forge: Option<&str>,
    name: &str,
) -> Result<String> {
    install::validate_version_name(name)?;
    let report = job_reporter(app, job_id);
    let (game, isolate, concurrency) = {
        let s = state.settings.read().await;
        (GameDir::new(s.game_dir.clone()), s.isolate_versions, s.concurrency)
    };
    // Patcher 由 Java 读这个文件：放在 runtime 目录（商店版不在 AppData，见 AppState::runtime_dir）
    let cache = state.runtime_dir().join("cache").join("optifine");
    std::fs::create_dir_all(&cache)?;
    let downloader = Downloader::new(state.client.clone(), state.source().await, concurrency);
    let r = report.clone();

    match forge {
        Some(forge_id) => {
            let id = install_game(state, &game, report.clone(), mc, Some((LoaderKind::Forge, forge_id)), Some(name)).await?;
            let added = async {
                let jar = optifine::download(&downloader, &cache, mc, of, Arc::new(move |p| r(Stage::Loader, p))).await?;
                let mods = crate::engine::instance::game_dir(&game, &id, isolate).join("mods");
                std::fs::create_dir_all(&mods)?;
                std::fs::copy(&jar, mods.join(of.jar_name(mc)))?;
                Ok(())
            }
            .await;
            // OptiFine 没装上：刚新建的 Forge 版本也不留，免得名字带 OptiFine 却没有它
            if let Err(e) = added {
                let _ = std::fs::remove_dir_all(game.versions().join(&id));
                return Err(e);
            }
            Ok(id)
        }
        None => {
            install_game(state, &game, report.clone(), mc, None, None).await?;
            let jar = optifine::download(&downloader, &cache, mc, of, Arc::new(move |p| r(Stage::Loader, p))).await?;
            let vanilla = VersionJson::resolve(&game.versions(), mc).await?;
            let r = report.clone();
            let java = ensure_java(state, &vanilla, &downloader, Arc::new(move |p| r(Stage::Java, p))).await?;
            report(Stage::Processor, Progress { total_files: 1, ..Default::default() });
            let id = optifine::install(&game, &java, &jar, mc, of, name).await?;
            report(Stage::Processor, Progress { total_files: 1, finished_files: 1, ..Default::default() });
            Ok(id)
        }
    }
}
