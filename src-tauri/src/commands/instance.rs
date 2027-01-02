//! 版本管理 → 管理：单个版本的 Java / 内存 / 参数、存档的备份和恢复、服务器列表、截图。
//! 模组列表直接用资源中心的 local_resources / local_resource_toggle / local_resource_delete。

use std::path::PathBuf;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use super::modpack::ImportReservation;
use super::AppState;
use crate::engine::install::GameDir;
use crate::engine::instance::{self, InstanceSettings, ModpackOrigin};
use crate::engine::launch::server::parse_server;
use crate::engine::launch::options::keys;
use crate::engine::loader::{self, LoaderKind};
use crate::engine::meta::{version::{base_minecraft_version, looks_like_mc}, VersionJson};
use crate::engine::saves::{self, Backup, World};
use crate::engine::screenshots::{self, Screenshot};
use crate::engine::servers::{self, SavedServer, ServerStatus};
use crate::engine::{Error, Result};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub settings: InstanceSettings,
    /// 整合包建议的最少内存
    pub min_memory_mb: Option<u32>,
    pub modpack: Option<ModpackOrigin>,
    pub modpack_baseline: bool,
    /// 这个版本运行时用的游戏目录（存档、模组都在这里）
    pub game_dir: String,
    /// 全局设置里开了版本隔离：那这里的「隔离」开关不起作用
    pub global_isolate: bool,
    pub play_time_secs: u64,
    pub last_played: Option<u64>,
}

/// 确认版本存在，返回 (游戏根目录, 这个版本的游戏目录, 全局隔离)
async fn locate(state: &AppState, version_id: &str) -> Result<(GameDir, PathBuf, bool)> {
    let settings = state.settings.read().await;
    let game = GameDir::new(settings.game_dir.clone());
    let plain = !version_id.is_empty() && !version_id.contains(['/', '\\']) && version_id != "." && version_id != "..";
    if !plain || !game.versions().join(version_id).is_dir() {
        return Err(Error::VersionNotFound(version_id.to_string()));
    }
    let dir = instance::game_dir(&game, version_id, settings.isolate_versions);
    Ok((game, dir, settings.isolate_versions))
}

fn info(game: &GameDir, version_id: &str, global_isolate: bool) -> InstanceInfo {
    let cfg = instance::load(game, version_id);
    InstanceInfo {
        settings: cfg.settings(),
        min_memory_mb: cfg.min_memory_mb,
        modpack: cfg.modpack.clone(),
        modpack_baseline: cfg.modpack.is_some() && crate::engine::modpack::update::Baseline::load(&game.versions().join(version_id)).is_ok(),
        game_dir: instance::game_dir(game, version_id, global_isolate).display().to_string(),
        global_isolate,
        play_time_secs: cfg.play_time_secs,
        last_played: cfg.last_played,
    }
}

#[tauri::command]
pub async fn instance_info(state: State<'_, AppState>, version_id: String) -> Result<InstanceInfo> {
    let (game, _, global) = locate(&state, &version_id).await?;
    Ok(info(&game, &version_id, global))
}

#[tauri::command]
pub async fn instance_save(state: State<'_, AppState>, version_id: String, settings: InstanceSettings) -> Result<InstanceInfo> {
    state.ensure_not_migrating()?;
    let installing = state.installing.lock().await;
    ImportReservation::check(&installing, &version_id, false)?;
    let (game, _, global) = locate(&state, &version_id).await?;
    let mut cfg = instance::load(&game, &version_id);
    cfg.apply(settings)?;
    instance::save(&game, &version_id, &cfg)?;
    Ok(info(&game, &version_id, global))
}

#[tauri::command]
pub async fn world_list(state: State<'_, AppState>, version_id: String) -> Result<Vec<World>> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    Ok(tokio::task::spawn_blocking(move || saves::list(&dir)).await.unwrap_or_default())
}

#[tauri::command]
pub async fn old_saves(state: State<'_, AppState>, version_id: String) -> Result<Option<instance::OldSaves>> {
    let settings = state.settings.read().await.clone();
    blocking(move || Ok(instance::old_saves(&GameDir::new(settings.game_dir), &version_id, settings.isolate_versions))).await
}

#[tauri::command]
pub async fn old_saves_move(app: AppHandle, version_id: String) -> Result<()> {
    blocking(move || {
        let state = app.state::<AppState>();
        let _task = state.begin_task()?;
        let settings = state.settings.blocking_read().clone();
        let game = GameDir::new(settings.game_dir);
        let Some(info) = instance::old_saves(&game, &version_id, settings.isolate_versions) else { return Ok(()) };
        if info.shared {
            return Err(Error::coded("launch.oldSavesShared", &[], "这个文件夹还在和其他版本共用，不能自动搬运存档。"));
        }
        ImportReservation::check_write(&version_id)?;
        let old = PathBuf::from(info.path);
        let new = instance::game_dir(&game, &version_id, settings.isolate_versions);
        let _from = tauri::async_runtime::block_on(state.maintain_worlds(&old))?;
        let _to = tauri::async_runtime::block_on(state.maintain_worlds(&new))?;
        instance::move_old_saves(&old, &new)
    }).await
}

#[tauri::command]
pub async fn world_backups(state: State<'_, AppState>, version_id: String) -> Result<Vec<Backup>> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    Ok(saves::backups(&dir))
}

#[tauri::command]
pub async fn world_backup(state: State<'_, AppState>, version_id: String, world: String) -> Result<Backup> {
    let _task = state.begin_task()?;
    ImportReservation::check_write(&version_id)?;
    let (_, dir, _) = locate(&state, &version_id).await?;
    // 游戏开着时区块写了一半，备份出来可能是坏档
    let guard = state.maintain_worlds(&dir).await?;
    blocking(move || {
        let _guard = guard;
        saves::backup(&dir, &world)
    }).await
}

/// 恢复会替换存档文件夹，用到同一个游戏目录的游戏都得先关掉
#[tauri::command]
pub async fn world_restore(state: State<'_, AppState>, version_id: String, file: String) -> Result<Option<Backup>> {
    let _task = state.begin_task()?;
    ImportReservation::check_write(&version_id)?;
    let (_, dir, _) = locate(&state, &version_id).await?;
    let guard = state.maintain_worlds(&dir).await?;
    blocking(move || {
        let _guard = guard;
        saves::restore(&dir, &file)
    }).await
}

#[tauri::command]
pub async fn world_backup_delete(state: State<'_, AppState>, version_id: String, file: String) -> Result<()> {
    state.ensure_not_migrating()?;
    ImportReservation::check_write(&version_id)?;
    let (_, dir, _) = locate(&state, &version_id).await?;
    let _guard = state.maintain_worlds(&dir).await?;
    saves::delete_backup(&dir, &file)
}

// ---- 服务器列表（servers.dat） ----

fn servers_file(dir: &std::path::Path) -> PathBuf {
    dir.join("servers.dat")
}

fn checked_address(address: &str) -> Result<String> {
    parse_server(address).ok_or_else(|| Error::Other(format!("服务器地址不合法：{}（应为 主机名 或 主机名:端口）", address.trim())))?;
    Ok(address.trim().to_string())
}

#[tauri::command]
pub async fn server_list(state: State<'_, AppState>, version_id: String) -> Result<Vec<SavedServer>> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    blocking(move || servers::list(&servers_file(&dir))).await
}

/// 改列表前先确认游戏没开：游戏退出时会把它内存里的列表写回 servers.dat，改了也会被盖掉
async fn editable(state: &AppState, version_id: &str) -> Result<(PathBuf, super::DirectoryGuard)> {
    state.ensure_not_migrating()?;
    ImportReservation::check_write(version_id)?;
    let (_, dir, _) = locate(state, version_id).await?;
    let guard = state.maintain(&dir, Error::coded("serversBusy", &[], "游戏正在启动或运行，请先退出游戏再改服务器列表，以免改动被覆盖")).await?;
    Ok((servers_file(&dir), guard))
}

#[tauri::command]
pub async fn server_add(state: State<'_, AppState>, version_id: String, name: String, address: String) -> Result<Vec<SavedServer>> {
    let ip = checked_address(&address)?;
    let (file, guard) = editable(&state, &version_id).await?;
    blocking(move || {
        let _guard = guard;
        servers::add(&file, &name, &ip)?;
        servers::list(&file)
    })
    .await
}

#[tauri::command]
pub async fn server_update(state: State<'_, AppState>, version_id: String, index: usize, name: String, address: String, expected_name: String, expected_ip: String) -> Result<Vec<SavedServer>> {
    let ip = checked_address(&address)?;
    let (file, guard) = editable(&state, &version_id).await?;
    blocking(move || {
        let _guard = guard;
        servers::update(&file, index, &name, &ip, (&expected_name, &expected_ip))?;
        servers::list(&file)
    })
    .await
}

#[tauri::command]
pub async fn server_remove(state: State<'_, AppState>, version_id: String, index: usize, expected_name: String, expected_ip: String) -> Result<Vec<SavedServer>> {
    let (file, guard) = editable(&state, &version_id).await?;
    blocking(move || {
        let _guard = guard;
        servers::remove(&file, index, (&expected_name, &expected_ip))?;
        servers::list(&file)
    })
    .await
}

#[tauri::command]
pub async fn server_move(state: State<'_, AppState>, version_id: String, from: usize, to: usize, expected_name: String, expected_ip: String) -> Result<Vec<SavedServer>> {
    let (file, guard) = editable(&state, &version_id).await?;
    blocking(move || {
        let _guard = guard;
        servers::reorder(&file, from, to, (&expected_name, &expected_ip))?;
        servers::list(&file)
    })
    .await
}

/// 查询服务器状态（延迟、在线人数、MOTD）
#[tauri::command]
pub async fn server_ping(address: String) -> Result<ServerStatus> {
    let (host, port) = parse_server(&address).ok_or_else(|| Error::Other(format!("服务器地址不合法：{}", address.trim())))?;
    servers::ping(&host, port).await
}

// ---- 截图 ----

#[tauri::command]
pub async fn screenshot_list(state: State<'_, AppState>, version_id: String) -> Result<Vec<Screenshot>> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    Ok(tokio::task::spawn_blocking(move || screenshots::list(&dir)).await.unwrap_or_default())
}

/// 图片原始字节，界面里转成 blob 显示（不开放本地文件协议，只能读 screenshots 里的图片）
#[tauri::command]
pub async fn screenshot_data(state: State<'_, AppState>, version_id: String, name: String) -> Result<tauri::ipc::Response> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    let path = screenshots::path(&dir, &name)?;
    Ok(tauri::ipc::Response::new(tokio::fs::read(path).await?))
}

/// 用系统的看图程序打开
#[tauri::command]
pub async fn screenshot_open(app: AppHandle, state: State<'_, AppState>, version_id: String, name: String) -> Result<()> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    let path = screenshots::path(&dir, &name)?;
    app.opener().open_path(path.display().to_string(), None::<&str>).map_err(|e| Error::Other(format!("打不开图片：{e}")))
}

/// 在文件管理器里选中这张图
#[tauri::command]
pub async fn screenshot_reveal(app: AppHandle, state: State<'_, AppState>, version_id: String, name: String) -> Result<()> {
    let (_, dir, _) = locate(&state, &version_id).await?;
    let path = screenshots::path(&dir, &name)?;
    app.opener().reveal_item_in_dir(path).map_err(|e| Error::Other(format!("打不开文件夹：{e}")))
}

#[tauri::command]
pub async fn screenshot_delete(state: State<'_, AppState>, version_id: String, name: String) -> Result<()> {
    delete_screenshot(&state, &version_id, &name).await
}

async fn delete_screenshot(state: &AppState, id: &str, name: &str) -> Result<()> {
    state.ensure_not_migrating()?;
    ImportReservation::check_write(id)?;
    let (game, _, global) = locate(state, id).await?;
    let (dir, _guard) = state.writing_instance(&game, id, global)?;
    screenshots::delete(&dir, name)
}

#[tokio::test]
async fn building_allows_reads_only() {
    let tmp = tempfile::tempdir().unwrap();
    let state = super::tests::test_state(tmp.path());
    state.settings.write().await.game_dir = tmp.path().into();
    let id = "EditingPack";
    std::fs::create_dir_all(tmp.path().join("versions").join(id)).unwrap();
    let _name = super::modpack::ImportReservation::building(&state, id).await.unwrap();
    assert!(locate(&state, id).await.is_ok());
    assert!(matches!(editable(&state, id).await, Err(Error::Coded { key: "install.busy", .. })));
    assert!(matches!(delete_screenshot(&state, id, "a.png").await, Err(Error::Coded { key: "install.busy", .. })));
}

#[tokio::test]
async fn screenshot_delete_respects_exchange() {
    let tmp = tempfile::tempdir().unwrap();
    let state = super::tests::test_state(tmp.path());
    state.settings.write().await.game_dir = tmp.path().into();
    let dir = tmp.path().join("versions/PhotoPack");
    std::fs::create_dir_all(dir.join("screenshots")).unwrap();
    std::fs::write(dir.join("godbbs.json"), r#"{"isolated":true}"#).unwrap();
    let file = dir.join("screenshots/a.png");
    std::fs::write(&file, b"image").unwrap();
    let busy = || Error::Other("占用".into());
    let guard = state.maintain(&dir, busy()).await.unwrap().exclusive(busy()).unwrap();
    assert!(delete_screenshot(&state, "PhotoPack", "a.png").await.is_err());
    assert!(file.exists());
    drop(guard);
    delete_screenshot(&state, "PhotoPack", "a.png").await.unwrap();
}

#[tauri::command]
pub async fn options_sources(state: State<'_, AppState>, version_id: String) -> Result<Vec<keys::Source>> {
    let (game, dir, global) = locate(&state, &version_id).await?;
    let list = crate::engine::install::list_installed(&game).await?;
    blocking(move || keys::sources(&dir, list.into_iter().map(|v| {
        let source = instance::game_dir(&game, &v.id, global);
        (v.id, source)
    }))).await
}

// 其他启动器建的版本可能改过名。资源索引名到 1.18 都跟着游戏版本走（1.12.2 是 1.12），只分新旧格式够用。
fn known_mc(mc: String, version: &VersionJson) -> String {
    if looks_like_mc(&mc) { return mc; }
    [&version.jar, &version.assets].into_iter().flatten().find(|id| looks_like_mc(id)).cloned().unwrap_or(mc)
}

#[test]
fn renamed_versions_fall_back_to_jar_then_assets() {
    let mc = |json: &str| known_mc("MyPack".into(), &serde_json::from_str(json).unwrap());
    let base = r#""id":"MyPack","mainClass":"m","libraries":[]"#;
    assert_eq!(mc(&format!(r#"{{{base},"jar":"1.21.1","assets":"17"}}"#)), "1.21.1");
    assert_eq!(mc(&format!(r#"{{{base},"jar":"MyPack","assets":"1.12"}}"#)), "1.12");
    assert_eq!(mc(&format!(r#"{{{base},"assets":"17"}}"#)), "MyPack");
}

#[tauri::command]
pub async fn copy_options(state: State<'_, AppState>, version_id: String, from_id: String, common: bool, game_language: String) -> Result<keys::Copied> {
    state.ensure_not_migrating()?;
    let _task = state.begin_task()?;
    ImportReservation::check_write(&version_id)?;
    let (game, dir, global) = locate(&state, &version_id).await?;
    let guard = state.maintain(&dir, Error::coded("optionsBusy", &[], "游戏正在启动或运行，请退出游戏后再复制按键设置")).await?;
    if !crate::engine::safepath::name_ok(&from_id) || !game.version_json(&from_id).is_file() {
        return Err(Error::VersionNotFound(from_id));
    }
    let from = instance::game_dir(&game, &from_id, global);
    let version = VersionJson::resolve(&game.versions(), &version_id).await?;
    let mc = known_mc(base_minecraft_version(&game.versions(), &version_id).await?, &version);
    let forge = matches!(loader::detect(&version), Some(LoaderKind::Forge | LoaderKind::NeoForge));
    let mut jar = game.version_jar(&version_id);
    if !jar.is_file() && crate::engine::safepath::name_ok(version.jar_id()) { jar = game.version_jar(version.jar_id()); }
    blocking(move || {
        let _guard = guard;
        keys::copy(&from, &dir, &mc, &jar, forge, common, &game_language)
    }).await
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::Other(format!("任务意外中断：{e}")))?
}
