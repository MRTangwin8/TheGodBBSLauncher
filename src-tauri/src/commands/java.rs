use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tauri::State;

use super::AppState;
use crate::config::auto_memory_mb;
use crate::engine::download::{Downloader, Progress};
use crate::engine::install::GameDir;
use crate::engine::instance;
use crate::engine::java::{self, JavaInstall, JavaIssueKind};
use crate::engine::meta::{Platform, VersionJson};
use crate::engine::Result;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaIssue {
    pub kind: JavaIssueKind,
    pub required: u32,
    pub actual: Option<u32>,
    pub path: PathBuf,
}

/// 启动前看看玩家指定的 Java（版本自己的或全局的）合不合适。自动选择的不用看；版本读不出来时交给启动流程报错
#[tauri::command]
pub async fn java_check(state: State<'_, AppState>, version_id: String) -> Result<Option<JavaIssue>> {
    let settings = state.settings.read().await.clone();
    let game = GameDir::new(settings.game_dir);
    let Ok(version) = VersionJson::resolve(&game.versions(), &version_id).await else { return Ok(None) };
    let Some(path) = instance::load(&game, &version_id).java_path.or(settings.java_path) else { return Ok(None) };
    let required = java::required_major(&version);
    let actual = java::inspect(&path).await;
    let kind = java::check_specified(required, actual.as_ref(), &Platform::current());
    Ok(kind.map(|kind| JavaIssue { kind, required, actual: actual.map(|j| j.major), path }))
}

fn needs_scan(cache: Option<&[JavaInstall]>, force: bool) -> bool {
    force || cache.is_none_or(|javas| javas.iter().any(|j| !j.path.is_file()))
}

pub async fn cached_javas(state: &AppState, force: bool) -> Vec<JavaInstall> {
    let mut cache = state.java_cache.lock().await;
    if needs_scan(cache.as_deref(), force) {
        *cache = Some(java::scan(vec![state.runtime_dir()]).await);
    }
    cache.clone().unwrap_or_default()
}

/// 按版本的 javaVersion 挑本机 Java，没有正好的就下载 Mojang 官方 runtime；下载不了（比如断网）时才将就用更高的版本
pub async fn ensure_java(
    state: &AppState,
    version: &VersionJson,
    downloader: &Downloader,
    on_progress: Arc<dyn Fn(Progress) + Send + Sync>,
) -> Result<PathBuf> {
    let platform = Platform::current();
    let major = java::required_major(version);
    let javas = cached_javas(state, false).await;
    if let Some(j) = java::pick_exact(&javas, major, &platform) {
        return Ok(j.path.clone());
    }
    let component = version
        .java_version
        .as_ref()
        .and_then(|j| j.component.clone())
        .unwrap_or_else(|| "jre-legacy".into());
    match java::install_runtime(downloader, &state.client, &state.runtime_dir(), major, &component, &platform, on_progress).await {
        Ok(path) => {
            *state.java_cache.lock().await = None;
            Ok(path)
        }
        Err(e) => {
            crate::engine::cancel::check()?;
            java::pick(&javas, major, &platform).map(|j| j.path.clone()).ok_or(e)
        }
    }
}

#[tauri::command]
pub async fn list_java(state: State<'_, AppState>, force: bool) -> Result<Vec<JavaInstall>> {
    Ok(cached_javas(&state, force).await)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInfo {
    pub total_mb: u64,
    pub auto_mb: u32,
}

pub fn total_memory_mb() -> u64 {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.total_memory() / 1024 / 1024
}

#[tauri::command]
pub async fn memory_info() -> Result<MemoryInfo> {
    let total_mb = total_memory_mb();
    Ok(MemoryInfo { total_mb, auto_mb: auto_memory_mb(total_mb) })
}

#[test]
fn deleted_java_invalidates_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = ["java17", "java21"].map(|name| {
        let path = tmp.path().join(name);
        std::fs::write(&path, b"").unwrap();
        JavaInstall { path, major: 21, version: "21".into(), arch: "x86_64".into(), vendor: None }
    });
    assert!(!needs_scan(Some(&cache), false));
    assert!(needs_scan(Some(&cache), true));
    assert!(needs_scan(None, false));
    std::fs::remove_file(&cache[1].path).unwrap();
    assert!(needs_scan(Some(&cache), false));
}
