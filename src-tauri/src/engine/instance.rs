//! 单个版本（实例）自己的设置：versions/<id>/godbbs.json。
//! 整合包导入后需要强制版本隔离，并带上整合包要求的内存和参数；没有这个文件时全部跟随全局设置。
//! 「版本管理 → 管理」页面也在这里改：单独的 Java、内存、参数。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::engine::install::GameDir;
use crate::engine::modpack::update::{fold, internal};
use crate::engine::{fsutil, safepath, saves, Error, Result};

pub const FILE_NAME: &str = "godbbs.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaySegment {
    pub id: String,
    pub secs: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceConfig {
    /// 强制版本隔离（整合包必须）
    pub isolated: bool,
    /// 这个版本专用的 Java；空着就跟随全局设置
    pub java_path: Option<PathBuf>,
    /// 这个版本专用的内存 MB；空着就跟随全局设置
    pub memory_mb: Option<u32>,
    /// 最少内存 MB（整合包要求）：启动时取它和实际内存里较大的那个
    pub min_memory_mb: Option<u32>,
    /// 额外 JVM 参数，追加在全局参数之后
    pub jvm_args: Vec<String>,
    /// 额外游戏参数
    pub game_args: Vec<String>,
    /// 来自哪个整合包
    pub modpack: Option<ModpackOrigin>,
    /// 累计游戏时长（秒）
    pub play_time_secs: u64,
    pub play_id: String,
    pub play_history: Vec<PlaySegment>,
    /// 上次启动时间（unix 秒）
    pub last_played: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackOrigin {
    pub format: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub source: Option<crate::engine::resources::ResourceSource>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
}

pub fn load(game: &GameDir, id: &str) -> InstanceConfig {
    load_from(&game.versions().join(id))
}

fn load_from(dir: &Path) -> InstanceConfig {
    crate::engine::fsutil::read_json(&dir.join(FILE_NAME)).unwrap_or_default()
}

pub fn save(game: &GameDir, id: &str, config: &InstanceConfig) -> Result<()> {
    let dir = game.versions().join(id);
    crate::engine::fsutil::write_atomic(&dir.join(FILE_NAME), serde_json::to_string_pretty(config)?)?;
    Ok(())
}

/// 记一次游戏会话：累加时长、更新最近游玩时间
pub fn record_session(game: &GameDir, id: &str, started_at: u64, secs: u64) -> Result<()> {
    if !game.versions().join(id).is_dir() {
        return Ok(());
    }
    let mut cfg = load(game, id);
    cfg.play_time_secs += secs;
    cfg.last_played = Some(started_at);
    save(game, id, &cfg)
}

/// 用户在管理页里能改的那部分
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceSettings {
    pub isolated: bool,
    pub java_path: Option<PathBuf>,
    pub memory_mb: Option<u32>,
    /// 一行文本，和全局设置里的写法一样（空格分隔，带空格的参数用引号括起来）
    pub jvm_args: String,
    pub game_args: String,
}

pub const MEMORY_RANGE: std::ops::RangeInclusive<u32> = 512..=262_144;

impl InstanceConfig {
    pub fn play_segments(&self, fallback: &str) -> Vec<PlaySegment> {
        let mut segments = self.play_history.clone();
        let inherited = segments.iter().map(|s| s.secs).sum();
        let id = if self.play_id.is_empty() { fallback } else { &self.play_id };
        segments.push(PlaySegment { id: id.into(), secs: self.play_time_secs.saturating_sub(inherited) });
        segments
    }

    pub fn settings(&self) -> InstanceSettings {
        InstanceSettings {
            isolated: self.isolated,
            java_path: self.java_path.clone(),
            memory_mb: self.memory_mb,
            jvm_args: join_args(&self.jvm_args),
            game_args: join_args(&self.game_args),
        }
    }

    /// 应用管理页的修改。整合包实例不能关掉隔离（它的模组、配置都在隔离目录里）
    pub fn apply(&mut self, s: InstanceSettings) -> Result<()> {
        if let Some(mb) = s.memory_mb {
            if !MEMORY_RANGE.contains(&mb) {
                return Err(crate::engine::Error::Other(format!("内存要在 {} ~ {} MB 之间", MEMORY_RANGE.start(), MEMORY_RANGE.end())));
            }
        }
        let java_path = s.java_path.filter(|p| !p.as_os_str().is_empty());
        if let Some(p) = &java_path {
            if !p.is_file() {
                return Err(crate::engine::Error::Other(format!("找不到这个 Java：{}", p.display())));
            }
        }
        self.isolated = s.isolated || self.modpack.is_some();
        self.java_path = java_path;
        self.memory_mb = s.memory_mb;
        self.jvm_args = crate::config::split_args(&s.jvm_args);
        self.game_args = crate::config::split_args(&s.game_args);
        Ok(())
    }
}

/// 参数列表 → 一行文本（split_args 的逆操作）
fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) || a.contains(['"', '\'']) {
                let q = if a.contains('"') { '\'' } else { '"' };
                format!("{q}{a}{q}")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 这个版本运行时用的游戏目录
pub fn game_dir(game: &GameDir, id: &str, global_isolate: bool) -> std::path::PathBuf {
    if global_isolate || load(game, id).isolated {
        game.versions().join(id)
    } else {
        game.root.clone()
    }
}

/// 0.4.4 及以前按 JSON 里的 id 决定游戏目录，现在按文件夹名。两者不一致的版本（手动改过文件夹名），
/// 以前的存档和设置还留在旧目录里，启动前要问玩家怎么处理
#[derive(Debug, Serialize)]
pub struct OldSaves {
    pub path: String,
    pub worlds: usize,
    /// 旧目录别的版本也在用，只能告诉玩家在哪里，不能搬走
    pub shared: bool,
}

fn json_id(game: &GameDir, folder: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Header { id: String }
    fsutil::read_json_strict::<Header>(&game.version_json(folder)).ok().map(|h| h.id)
}

pub fn old_saves(game: &GameDir, id: &str, global_isolate: bool) -> Option<OldSaves> {
    if !safepath::name_ok(id) { return None; }
    let previous = json_id(game, id)?;
    if !safepath::name_ok(&previous) || fold(&previous) == fold(id) { return None; }
    let old = game_dir(game, &previous, global_isolate);
    let new = game_dir(game, id, global_isolate);
    if old == new { return None; }
    let worlds = saves::list(&old);
    // 新目录里可能有整合包自带的或复制文件夹时带来的旧存档，所以比时间，不能只看有没有
    let latest = worlds.first()?.modified;
    if saves::list(&new).first().is_some_and(|w| w.modified >= latest) { return None; }
    let shared = old == game.root || new == game.root || game.version_json(&previous).is_file() ||
        fs::read_dir(game.versions()).ok()?.flatten().any(|entry| {
            let folder = entry.file_name().to_string_lossy().into_owned();
            fold(&folder) != fold(id) && json_id(game, &folder).is_some_and(|other| fold(&other) == fold(&previous))
        });
    Some(OldSaves { path: old.to_string_lossy().into_owned(), worlds: worlds.len(), shared })
}

/// 只改名，不复制也不覆盖。中途失败时两边都没有丢东西，再搬一次会接着来
pub fn move_old_saves(old: &Path, new: &Path) -> Result<()> {
    merge(old, new, true, false).map_err(|reason| {
        let path = old.display();
        Error::coded("launch.oldSavesMove", &[("path", &path), ("reason", &reason)],
            format!("搬运存档和设置失败：{path}（{reason}）。没搬完的还在原处，已经搬过来的也没丢。"))
    })
}

fn merge(old: &Path, new: &Path, root: bool, worlds: bool) -> std::io::Result<()> {
    if !old.symlink_metadata()?.is_dir() || !new.symlink_metadata()?.is_dir() {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    let mut entries = fs::read_dir(old)?.collect::<std::io::Result<Vec<_>>>()?;
    // 存档留到最后，前面的文件搬失败时下次启动还能发现旧目录。
    let is_saves = |e: &fs::DirEntry| root && fold(&e.file_name().to_string_lossy()) == "saves";
    if root { entries.sort_by_key(is_saves); }
    for entry in entries {
        let filename = entry.file_name();
        let name = filename.to_string_lossy();
        let dir = entry.file_type()?.is_dir();
        if root && (internal(&name) || (dir && fold(&name).starts_with("natives"))) { continue; }
        let mut target = new.join(&filename);
        let mut n = 2;
        loop {
            match target.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => fsutil::rename_retry(&entry.path(), &target, 12)?,
                Err(e) => return Err(e),
                Ok(_) if worlds && dir => {
                    target = new.join(format!("{name} ({n})"));
                    n += 1;
                    continue;
                }
                Ok(meta) if dir && meta.is_dir() => merge(&entry.path(), &target, false, is_saves(&entry))?,
                Ok(_) if is_saves(&entry) => return Err(std::io::ErrorKind::NotADirectory.into()),
                Ok(_) => {}
            }
            break;
        }
    }
    let _ = fs::remove_dir(old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(game: &GameDir, folder: &str, id: &str) -> PathBuf {
        let dir = game.versions().join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(game.version_json(folder), serde_json::json!({"id": id}).to_string()).unwrap();
        dir
    }

    fn world(dir: &Path, name: &str, time: u64) {
        let folder = dir.join("saves").join(name);
        fs::create_dir_all(&folder).unwrap();
        let file = fs::File::create(folder.join("level.dat")).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time)).unwrap();
    }

    #[test]
    fn old_saves_only_when_newer_and_id_differs() {
        let root = tempfile::tempdir().unwrap();
        let game = GameDir::new(root.path());
        let new = version(&game, "New", "New");
        let old = game.versions().join("Old");
        world(&old, "A", 100);
        assert!(old_saves(&game, "New", true).is_none());
        version(&game, "New", "Old");
        let info = old_saves(&game, "New", true).unwrap();
        assert_eq!(info.path, old.to_string_lossy());
        assert_eq!(info.worlds, 1);
        assert!(!info.shared);
        world(&new, "A", 50);
        assert!(old_saves(&game, "New", true).is_some());
        world(&new, "B", 100);
        assert!(old_saves(&game, "New", true).is_none());
        world(&new, "B", 150);
        assert!(old_saves(&game, "New", true).is_none());
    }

    #[test]
    fn old_saves_shared_root_version_or_another_json() {
        let root = tempfile::tempdir().unwrap();
        let game = GameDir::new(root.path());
        version(&game, "New", "Old");
        world(&game.root, "A", 100);
        assert!(old_saves(&game, "New", false).is_none());
        save(&game, "New", &InstanceConfig { isolated: true, ..Default::default() }).unwrap();
        assert!(old_saves(&game, "New", false).unwrap().shared);
        world(&game.versions().join("Old"), "A", 100);
        version(&game, "Old", "Other");
        assert!(old_saves(&game, "New", true).unwrap().shared);
        fs::remove_file(game.version_json("Old")).unwrap();
        version(&game, "Another", "Old");
        assert!(old_saves(&game, "New", true).unwrap().shared);
        fs::remove_file(game.version_json("Another")).unwrap();
        assert!(!old_saves(&game, "New", true).unwrap().shared);
        fs::remove_dir_all(game.root.join("saves")).unwrap();
        for (id, isolated) in [("Old", true), ("New", false)] {
            save(&game, id, &InstanceConfig { isolated, ..Default::default() }).unwrap();
        }
        assert!(old_saves(&game, "New", false).unwrap().shared, "不能把一个版本的模组搬进公共目录");
    }

    #[test]
    fn old_saves_merge_preserves_files_and_separates_worlds() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (root.path().join("Old"), root.path().join("New"));
        world(&old, "A", 100);
        world(&new, "A", 50);
        world(&new, "A (2)", 50);
        fs::write(old.join("saves/A/data"), "old").unwrap();
        for dir in [&old, &new] {
            fs::create_dir(dir.join("config")).unwrap();
            fs::write(dir.join("config/common"), dir.file_name().unwrap().to_str().unwrap()).unwrap();
        }
        fs::write(old.join("config/only"), "mine").unwrap();
        fs::write(old.join(FILE_NAME), "{}").unwrap();
        fs::create_dir(old.join("natives-123")).unwrap();
        move_old_saves(&old, &new).unwrap();
        assert_eq!(fs::read_to_string(new.join("config/only")).unwrap(), "mine");
        assert!(!old.join("config/only").exists());
        assert_eq!(fs::read_to_string(new.join("config/common")).unwrap(), "New");
        assert_eq!(fs::read_to_string(old.join("config/common")).unwrap(), "Old");
        assert!(new.join("saves/A (3)/data").is_file());
        assert!(!new.join("saves/A/data").exists());
        assert!(old.join(FILE_NAME).is_file() && old.join("natives-123").is_dir());
    }

    #[test]
    fn old_saves_interrupted_move_can_resume() {
        let root = tempfile::tempdir().unwrap();
        let game = GameDir::new(root.path());
        let new = version(&game, "New", "Old");
        let old = game.versions().join("Old");
        world(&old, "A", 100);
        for name in ["options.txt", "servers.dat"] { fs::write(old.join(name), "mine").unwrap(); }
        fs::write(new.join("saves"), "blocked").unwrap();
        assert!(matches!(move_old_saves(&old, &new), Err(crate::engine::Error::Coded { key: "launch.oldSavesMove", .. })));
        assert!(new.join("options.txt").is_file() && new.join("servers.dat").is_file());
        assert!(old.join("saves/A/level.dat").is_file(), "存档要最后搬，不然下次发现不了旧目录");
        assert!(old_saves(&game, "New", true).is_some());
        fs::remove_file(new.join("saves")).unwrap();
        move_old_saves(&old, &new).unwrap();
        assert!(!old.exists() && new.join("saves/A/level.dat").is_file());
    }

    #[test]
    fn missing_file_means_defaults_and_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        assert_eq!(load(&game, "x"), InstanceConfig::default());
        assert_eq!(game_dir(&game, "x", false), game.root);

        let cfg = InstanceConfig { isolated: true, min_memory_mb: Some(6144), jvm_args: vec!["-XX:+UseZGC".into()], ..Default::default() };
        save(&game, "x", &cfg).unwrap();
        assert_eq!(load(&game, "x"), cfg);
        assert_eq!(game_dir(&game, "x", false), game.versions().join("x"), "整合包实例即使全局关了隔离也要隔离");
    }

    #[test]
    fn settings_roundtrip_and_validation() {
        let mut cfg = InstanceConfig { jvm_args: vec!["-Dfoo=a b".into(), "-Xss2m".into()], play_time_secs: 99, ..Default::default() };
        let s = cfg.settings();
        assert_eq!(s.jvm_args, "\"-Dfoo=a b\" -Xss2m");
        assert_eq!(crate::config::split_args(&s.jvm_args), cfg.jvm_args, "显示的文本再解析回来要一样");

        cfg.apply(InstanceSettings { memory_mb: Some(4096), game_args: "--demo".into(), ..s.clone() }).unwrap();
        assert_eq!((cfg.memory_mb, cfg.game_args.clone(), cfg.play_time_secs), (Some(4096), vec!["--demo".to_string()], 99));

        assert!(cfg.apply(InstanceSettings { memory_mb: Some(100), ..Default::default() }).is_err());
        assert!(cfg.apply(InstanceSettings { java_path: Some("/没有/这个/java".into()), ..Default::default() }).is_err());
        cfg.apply(InstanceSettings { java_path: Some(PathBuf::new()), ..Default::default() }).unwrap();
        assert_eq!(cfg.java_path, None, "空路径当作跟随全局");

        let mut pack: InstanceConfig = serde_json::from_str(r#"{"isolated":true,"modpack":{"format":"modrinth","name":"p","version":"1"}}"#).unwrap();
        assert_eq!(pack.modpack.as_ref().unwrap().source, None);
        pack.apply(InstanceSettings::default()).unwrap();
        assert!(pack.isolated, "整合包实例关不掉隔离");
    }

    #[test]
    fn records_play_time() {
        let dir = tempfile::tempdir().unwrap();
        let game = GameDir::new(dir.path());
        std::fs::create_dir_all(game.versions().join("v")).unwrap();
        record_session(&game, "v", 100, 60).unwrap();
        record_session(&game, "v", 200, 30).unwrap();
        let cfg = load(&game, "v");
        assert_eq!((cfg.play_time_secs, cfg.last_played), (90, Some(200)));
        record_session(&game, "gone", 1, 1).unwrap();
        assert!(!game.versions().join("gone").exists(), "版本被删了就不记");
    }
}
