//! 更新只写新实例。基准描述作者发布的文件，玩家覆盖后的内容不能反过来成为基准。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use super::{Modpack, ModpackInfo, PackFile, PackFormat};
use crate::engine::cancel::{self, CancelToken};
use crate::engine::download::{sha1_file, DownloadTask, Downloader, Progress, ProgressFn};
use crate::engine::install::{self, GameDir};
use crate::engine::instance::{self, InstanceConfig, ModpackOrigin};
use crate::engine::resources::compat::{check_jar, primary_mod_ids, CompatStatus, GameEnv, RuntimeJar};
use crate::engine::resources::{local, modrinth, resolve, ResourceSource, ResourceVersion};
use crate::engine::{fsutil, safepath, Error, Result};

pub const RECORD: &str = ".modpack-files.json";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Platform {
    pub source: ResourceSource,
    pub project_id: String,
    pub version_id: String,
}

impl From<&ResourceVersion> for Platform {
    fn from(v: &ResourceVersion) -> Self {
        Self { source: v.source, project_id: v.project_id.clone(), version_id: v.id.clone() }
    }
}

pub async fn origin(client: &reqwest::Client, pack: &Modpack, platform: Option<Platform>) -> ModpackOrigin {
    let info = &pack.info;
    let platform = if platform.is_none() && info.format == PackFormat::Modrinth {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let hash = sha1_file(&pack.path).await.ok()?;
            let hits = modrinth::identify_versions(client, std::slice::from_ref(&hash)).await.ok()?;
            hits.get(&hash).map(Platform::from)
        }).await.ok().flatten()
    } else { platform };
    ModpackOrigin {
        format: info.format.label().into(), name: info.name.clone(), version: info.version.clone(),
        source: platform.as_ref().map(|p| p.source), project_id: platform.as_ref().map(|p| p.project_id.clone()),
        version_id: platform.map(|p| p.version_id),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updates {
    versions: Vec<ResourceVersion>,
    recommended: Option<String>,
    current_missing: bool,
    changelogs: HashMap<String, String>,
}

/// 很多整合包同时维护几个游戏版本：优先推荐同一游戏版本的，免得一点更新就把存档升到新的大版本
pub fn updates(mut versions: Vec<ResourceVersion>, current: &str, mc: &str) -> Updates {
    let date = |v: &ResourceVersion| chrono::DateTime::parse_from_rfc3339(&v.published).ok();
    versions.sort_by_cached_key(|v| std::cmp::Reverse(date(v)));
    let rank = |v: &ResourceVersion| match v.release_type.as_str() { "release" => 0, "beta" => 1, _ => 2 };
    let installed = versions.iter().find(|v| v.id == current).map(|v| (date(v), rank(v)));
    let mut recommended = None;
    if let Some((published, stability)) = installed {
        versions.retain(|v| date(v) > published);
        let stable = || versions.iter().filter(|v| rank(v) <= stability && v.file.is_some());
        recommended = stable().find(|v| v.game_versions.iter().any(|g| g == mc)).or_else(|| stable().next()).map(|v| v.id.clone());
    }
    let changelogs = versions.iter().filter_map(|v| {
        let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid(&v.project_id) || !valid(&v.id) { return None; }
        let url = match v.source {
            ResourceSource::Modrinth => format!("https://modrinth.com/modpack/{}/version/{}", v.project_id, v.id),
            ResourceSource::CurseForge => format!("https://www.curseforge.com/projects/{}/files/{}", v.project_id, v.id),
        };
        Some((v.id.clone(), url))
    }).collect();
    Updates { versions, recommended, current_missing: installed.is_none(), changelogs }
}

pub(crate) fn fold(path: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) { path.to_lowercase() } else { path.to_owned() }
}

pub fn internal(rel: &str) -> bool {
    let top = fold(rel.split('/').next().unwrap_or_default());
    top.starts_with(".modpack-") || matches!(top.as_str(), "godbbs.json" | "godbbs.json.broken" | ".godbbs-staging" | ".installing" | "modpack-warnings.txt")
}

pub(super) fn own(rel: &str, id: &str) -> bool {
    let (rel, id) = (fold(rel), fold(id));
    rel == format!("{id}.json") || rel == format!("{id}.jar")
}

fn path(dir: &Path, rel: &str) -> Result<PathBuf> {
    safepath::join(dir, rel).ok_or_else(|| Error::Other(format!("不安全的整合包路径：{rel}")))
}

fn output(dir: &Path, rel: &str) -> Result<PathBuf> {
    let dest = path(dir, rel)?;
    safepath::no_links(dir, &dest)?;
    fs::create_dir_all(dest.parent().unwrap())?;
    Ok(dest)
}

pub(super) fn create_output(dir: &Path, rel: &str) -> Result<File> {
    if dir.file_name().and_then(|s| s.to_str()).is_some_and(|id| own(rel, id)) {
        return Err(Error::Other(format!("整合包不能覆盖版本文件：{rel}")));
    }
    Ok(File::create(output(dir, rel)?)?)
}

fn check(token: Option<&CancelToken>) -> Result<()> {
    if token.is_some_and(CancelToken::is_cancelled) { return Err(cancel::error()); }
    Ok(())
}

pub(super) fn stream_hash(reader: &mut impl Read, mut out: Option<&mut File>, token: Option<&CancelToken>) -> Result<String> {
    let mut hasher = Sha1::new();
    let mut buf = vec![0; 128 * 1024];
    loop {
        check(token)?;
        let n = reader.read(&mut buf)?;
        if n == 0 { break; }
        hasher.update(&buf[..n]);
        if let Some(f) = &mut out { f.write_all(&buf[..n])?; }
    }
    Ok(hex::encode(hasher.finalize()))
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Source { Download, Override }

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Entry {
    sha1: Option<String>,
    source: Source,
    // 旧的 modIds 混有 provides 别名，不能用它认定两个模组相同。
    #[serde(rename = "primaryModIds", default, skip_serializing_if = "Vec::is_empty")]
    mod_ids: Vec<String>,
}

#[derive(Default, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Baseline {
    files: BTreeMap<String, Entry>,
    jvm_args: Option<Vec<String>>,
    game_args: Option<Vec<String>>,
}

pub fn need_link() -> Error {
    Error::coded("modpack.link", &[], "缺少整合包基准，请先关联当前安装的版本或选择旧版整合包文件")
}

pub fn mismatch() -> Error {
    Error::coded("modpack.mismatch", &[], "所选整合包与实例的游戏版本或加载器不一致，请选择当前安装的版本")
}

pub fn config(game: &GameDir, id: &str) -> Result<InstanceConfig> {
    install::validate_version_name(id)?;
    let dir = game.versions().join(id);
    for file in [instance::FILE_NAME, RECORD, &format!("{id}.json")] {
        safepath::no_links(&game.versions(), &dir.join(file))?;
    }
    let cfg: InstanceConfig = fsutil::read_json_strict(&dir.join(instance::FILE_NAME))?;
    if !cfg.isolated || cfg.modpack.is_none() || !game.version_json(id).is_file() { return Err(need_link()); }
    Ok(cfg)
}

impl Baseline {
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join(RECORD);
        safepath::no_links(dir, &file)?;
        let base: Self = fsutil::read_json_strict(&file).map_err(|_| need_link())?;
        let mut paths = HashSet::new();
        if base.files.keys().any(|p| safepath::rel(p).as_ref() != Some(p) || internal(p) || !paths.insert(fold(p))) { return Err(need_link()); }
        Ok(base)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let file = dir.join(RECORD);
        safepath::no_links(dir, &file)?;
        Ok(fsutil::write_atomic(&file, serde_json::to_vec(self)?)?)
    }

    pub async fn complete(dir: &Path, mut downloaded: HashMap<PathBuf, String>, finished: bool) -> Result<()> {
        if !dir.join(RECORD).is_file() { return Ok(()); }
        let dir = dir.to_owned();
        let token = cancel::current();
        blocking(move || {
            // 清单损坏不影响「继续安装」，只要求下次更新前重新关联。
            let Ok(mut base) = Self::load(&dir) else { return Ok(()) };
            for (rel, entry) in &mut base.files {
                if entry.source != Source::Download || entry.sha1.is_some() { continue; }
                entry.sha1 = downloaded.remove(&path(&dir, rel)?);
            }
            if finished { base.index_mods(&dir, token.as_ref())?; }
            base.save(&dir)
        }).await
    }

    pub fn from_pack(pack: &Modpack, files: &mut Vec<PackFile>, dir: Option<&Path>, token: Option<&CancelToken>) -> Result<Self> {
        let mut base = Self { jvm_args: Some(pack.info.jvm_args.clone()), game_args: Some(pack.info.game_args.clone()), ..Default::default() };
        let mut paths = HashMap::new();
        for (rel, hash) in pack.overrides(dir, token, true)? {
            if let Some(previous) = paths.insert(fold(&rel), rel.clone()) { base.files.remove(&previous); }
            base.files.insert(rel, Entry { sha1: Some(hash), source: Source::Override, mod_ids: vec![] });
        }
        files.retain(|f| !internal(&f.path) && !paths.contains_key(&fold(&f.path)));
        for f in files {
            if safepath::rel(&f.path).as_ref() != Some(&f.path) || paths.insert(fold(&f.path), f.path.clone()).is_some() {
                return Err(Error::Other(format!("整合包文件路径重复或无效：{}", f.path)));
            }
            base.files.insert(f.path.clone(), Entry { sha1: f.sha1.as_ref().map(|s| s.to_ascii_lowercase()), source: Source::Download, mod_ids: vec![] });
        }
        Ok(base)
    }

    // 用户删掉模组以后无法再读 jar；记录 id 才能识别新版换过文件名的同一模组。
    pub fn index_mods(&mut self, dir: &Path, token: Option<&CancelToken>) -> Result<()> {
        for (rel, entry) in &mut self.files {
            check(token)?;
            if !jar(rel) { continue; }
            let file = path(dir, rel)?;
            if safepath::no_links(dir, &file).is_err() || !file.is_file() { continue; }
            entry.mod_ids = primary_mod_ids(&file);
        }
        Ok(())
    }
}

pub fn complete_config(game: &GameDir, id: &str) -> Result<InstanceConfig> {
    let cfg = config(game, id)?;
    if super::pending::exists(&game.versions().join(id)) {
        return Err(Error::coded("resource.pending", &[], "整合包还有文件没下完，请先继续安装"));
    }
    Ok(cfg)
}

pub fn link(game: &GameDir, id: &str, origin: ModpackOrigin, mut base: Baseline, token: &CancelToken) -> Result<()> {
    let mut cfg = complete_config(game, id)?;
    let dir = game.versions().join(id);
    base.index_mods(&dir, Some(token))?;
    let record = dir.join(RECORD);
    let previous = if record.try_exists()? { Some(fs::read(&record)?) } else { None };
    cfg.modpack = Some(origin);
    check(Some(token))?;
    base.save(&dir)?;
    if let Err(e) = instance::save(game, id, &cfg) {
        match previous { Some(bytes) => fsutil::write_atomic(&record, bytes)?, None => fs::remove_file(record)? }
        return Err(e);
    }
    Ok(())
}

pub fn sanitize_name(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    cleaned.trim().trim_end_matches('.').to_string()
}

pub fn unique(game: &GameDir, id: &str, label: &str) -> Result<String> {
    let mut base = sanitize_name(id);
    let mut label = sanitize_name(label);
    while label.len() > 100 { label.pop(); }
    for n in 1.. {
        let number = if n == 1 { String::new() } else { format!(" ({n})") };
        let limit = 235 - 3 - number.len();
        while base.len() + label.len() > limit { base.pop(); }
        let name = format!("{} ({}){number}", base.trim_end_matches([' ', '.']), label.trim_end_matches([' ', '.']));
        install::validate_version_name(&name)?;
        let dest = game.versions().join(&name);
        if !dest.try_exists()? && fs::symlink_metadata(dest).is_err() { return Ok(name); }
    }
    unreachable!()
}

pub fn preflight(game: &GameDir, id: &str) -> Result<(InstanceConfig, Baseline)> {
    let cfg = complete_config(game, id)?;
    let deps = install::dependents(game, id);
    if !deps.is_empty() {
        let list = deps.join("、");
        return Err(Error::coded("modpack.dependents", &[("list", &list)], format!("以下版本继承了此实例，无法交换名字：{list}")));
    }
    Ok((cfg, Baseline::load(&game.versions().join(id))?))
}

fn walk(dir: &Path, id: &str, new_dir: Option<&Path>, token: &CancelToken) -> Result<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![(String::new(), dir.to_owned(), vec![dir.canonicalize()?])];
    while let Some((prefix, folder, parents)) = stack.pop() {
        let worlds = fold(&prefix) == "saves/";
        for item in fs::read_dir(folder)? {
            check(Some(token))?;
            let item = item?;
            let name = item.file_name().into_string().map_err(|_| Error::Other("无法识别实例文件名".into()))?;
            if prefix.is_empty() {
                let key = fold(&name);
                if internal(&name) || own(&name, id) || matches!(key.as_str(), "natives" | "logs" | "crash-reports" | ".fabric" | ".quilt" | ".connector" | ".mixin.out") || key.starts_with("natives-") { continue; }
            }
            if !safepath::name_ok(&name) { return Err(Error::Other(format!("无法安全复制文件：{name}"))); }
            let rel = format!("{prefix}{name}");
            let src = item.path();
            let meta = fs::metadata(&src)?;
            if worlds {
                if let Some(dest) = new_dir { replace_world(dest, &rel, meta.is_dir())?; }
            }
            if meta.is_dir() {
                let real = src.canonicalize()?;
                // 只检查当前祖先链：同一个存档目录可以被两个不同的链接引用。
                if parents.contains(&real) || new_dir.is_some_and(|dest| real.starts_with(dest)) { continue; }
                let mut chain = parents.clone();
                chain.push(real);
                stack.push((format!("{rel}/"), src, chain));
            } else if meta.is_file() { files.insert(rel, src); }
        }
    }
    Ok(files)
}

pub struct Ready {
    files: Vec<(PackFile, PathBuf)>,
    /// 这次用到的下载缓存，更新成功后由调用方删掉；失败时留着，重试不用重下
    cached: Vec<PathBuf>,
    _locks: Vec<tokio::sync::OwnedMutexGuard<()>>,
}

impl Ready {
    pub fn cleanup(self) {
        for file in self.cached { let _ = fs::remove_file(file); }
    }
}

fn cache_key(pack_sha1: &str, url: &str) -> String {
    format!("url-{pack_sha1}-{:x}", Sha1::digest(url.as_bytes()))
}

pub async fn prepare(pack: Modpack, mut files: Vec<PackFile>, old: PathBuf, cache: PathBuf, downloader: &Downloader, progress: ProgressFn) -> Result<(Modpack, Ready)> {
    let token = cancel::current().unwrap_or_default();
    let (pack, files, found) = blocking(move || {
        let overrides: HashSet<_> = pack.overrides(None, Some(&token), false)?.into_iter().map(|(rel, _)| fold(&rel)).collect();
        files.retain(|f| !overrides.contains(&fold(&f.path)) && !internal(&f.path));
        let mut wanted: HashSet<_> = files.iter().filter_map(|f| f.sha1.as_ref().map(|s| s.to_ascii_lowercase())).collect();
        let sizes: HashSet<_> = files.iter().filter(|f| f.sha1.is_some()).map(|f| f.size).collect();
        let mut found = HashMap::new();
        if !wanted.is_empty() {
            let id = old.file_name().unwrap().to_string_lossy();
            for (rel, src) in walk(&old, &id, None, &token)? {
                check(Some(&token))?;
                // 存档动辄几个 GB，整合包要下载的文件不会在里面
                let key = fold(&rel);
                if ["saves/", "godbbs-backups/", "screenshots/"].iter().any(|d| key.starts_with(d)) { continue; }
                if !sizes.contains(&0) && !sizes.contains(&src.metadata()?.len()) { continue; }
                let Ok(mut file) = File::open(&src) else { continue };
                let Ok(hash) = stream_hash(&mut file, None, Some(&token)) else { continue };
                if wanted.remove(&hash) { found.insert(hash, src); }
                if wanted.is_empty() { break; }
            }
        }
        Ok((pack, files, found))
    }).await?;
    let mut tasks = Vec::new();
    let mut ready = Vec::new();
    let mut fingerprint = None;
    for f in files {
        let hash = f.sha1.as_deref().unwrap_or_default().to_ascii_lowercase();
        let src = if let Some(src) = found.get(&hash) { src.clone() } else {
            // 同一 URL 在下一版包里可能已换内容，只有同一份包能续用无哈希缓存。
            let key = if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) { hash } else {
                if fingerprint.is_none() { fingerprint = Some(sha1_file(&pack.path).await?); }
                cache_key(fingerprint.as_deref().unwrap(), &f.url)
            };
            let dest = cache.join(key);
            resolve::check_cache_path(&cache, &dest)?;
            tasks.push(DownloadTask { path: dest.clone(), url: f.url.clone(), sha1: f.sha1.clone(), size: (f.size > 0).then_some(f.size) });
            dest
        };
        ready.push((f, src));
    }
    let cached: Vec<_> = tasks.iter().map(|t| t.path.clone()).collect();
    let locks = resolve::cache_locks(cached.clone()).await?;
    let result = downloader.download_all(tasks, progress).await;
    cancel::check()?;
    if let Some(f) = result.failed.first() {
        let rel = ready.iter().find(|(_, p)| p == Path::new(&f.path)).map_or(&f.path, |(file, _)| &file.path);
        let n = result.failed.len();
        return Err(Error::coded("modpack.download", &[("n", &n), ("path", rel), ("reason", &f.reason)],
            format!("还差 {n} 个文件，例如 {rel}：{}。已下载的文件会保留，重试即可", f.reason)));
    }
    Ok((pack, Ready { files: ready, cached, _locks: locks }))
}

pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::Other(e.to_string()))?
}

fn merge(mut cfg: InstanceConfig, base: &Baseline, info: &ModpackInfo, origin: ModpackOrigin) -> InstanceConfig {
    if base.jvm_args.as_ref() == Some(&cfg.jvm_args) { cfg.jvm_args.clone_from(&info.jvm_args); }
    if base.game_args.as_ref() == Some(&cfg.game_args) { cfg.game_args.clone_from(&info.game_args); }
    cfg.min_memory_mb = info.min_memory_mb;
    cfg.modpack = Some(origin);
    cfg
}

pub fn populate(dir: &Path, pack: &Modpack, ready: &Ready, token: &CancelToken) -> Result<Baseline> {
    let mut files = Vec::new();
    for (file, src) in &ready.files {
        check(Some(token))?;
        let mut out = create_output(dir, &file.path)?;
        let hash = stream_hash(&mut File::open(src)?, Some(&mut out), Some(token))?;
        if file.sha1.as_ref().is_some_and(|s| !hash.eq_ignore_ascii_case(s)) || (file.size > 0 && file.size != out.metadata()?.len()) {
            return Err(Error::Other(format!("文件在更新期间发生变化，请重试：{}", file.path)));
        }
        files.push(PackFile { sha1: Some(hash), ..file.clone() });
    }
    let mut base = Baseline::from_pack(pack, &mut files, Some(dir), Some(token))?;
    base.index_mods(dir, Some(token))?;
    base.save(dir)?;
    Ok(base)
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    old_version: String,
    new_version: String,
    backup: String,
    copied: usize,
    replaced: Vec<String>,
    conflicts: Vec<String>,
    duplicates: Vec<String>,
    incompatible: Vec<String>,
    disabled: Vec<String>,
    restored: Vec<String>,
    warnings: Vec<String>,
}

fn jar(rel: &str) -> bool {
    let key = fold(rel);
    key.strip_prefix("mods/").is_some_and(|name| !name.contains('/') && name.ends_with(".jar"))
}

fn visible_jar(rel: &str, env: &GameEnv) -> bool {
    jar(rel) && local::visible_mod(&rel[5..], env.loader)
}

// 玩家世界不能和新模板逐文件叠加，连只有空目录的世界也占用这个名字。
fn replace_world(dir: &Path, rel: &str, is_dir: bool) -> Result<()> {
    let dest = path(dir, rel)?;
    safepath::no_links(dir, &dest)?;
    if dest.try_exists()? {
        if dest.is_dir() { fs::remove_dir_all(&dest)?; } else { fs::remove_file(&dest)?; }
    }
    if is_dir { fs::create_dir_all(dest)?; }
    Ok(())
}

fn available(dir: &Path) -> Option<u64> {
    let real = dir.canonicalize().ok()?;
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks.iter().filter_map(|d| {
        let mount = d.mount_point().canonicalize().ok()?;
        real.starts_with(&mount).then_some((mount.components().count(), d.available_space()))
    }).max_by_key(|v| v.0).map(|v| v.1)
}

pub fn mark_created(dir: &Path, marker: &Path) -> Result<()> {
    if let Err(e) = fs::create_dir(marker) {
        let _ = fs::remove_dir_all(dir);
        return Err(e.into());
    }
    Ok(())
}

pub fn mark_instance(dir: &Path) -> Result<PathBuf> {
    let marker = dir.join(format!(".modpack-import-{}", uuid::Uuid::new_v4().simple()));
    mark_created(dir, &marker)?;
    Ok(marker)
}

pub fn discard_import(dir: &Path, marker: &Path) {
    // 外部程序也能换走目录，只有本次创建的标记还在才允许清理。
    if fs::remove_dir(marker).is_ok() { let _ = fs::remove_dir_all(dir); }
}

// 内容是临时实例自己的文件夹名。更新途中启动器被关掉时，靠它认出没换上去的半成品。
const UPDATING: &str = ".modpack-updating";

pub fn unfinished(game: &GameDir, id: &str) -> bool {
    // 交换、改名或复制后即使标记还在，也不能把正式实例当成残留。
    fs::read_to_string(game.versions().join(id).join(UPDATING)).is_ok_and(|name| name == id)
}

pub fn remove_unfinished(game: &GameDir, id: &str) {
    let dir = game.versions().join(id);
    if dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) && unfinished(game, id) {
        let _ = fs::remove_dir_all(dir);
    }
}

pub struct NewInstance {
    marker: PathBuf,
    pub game: GameDir,
    pub id: String,
    pub temp: String,
    pub token: CancelToken,
    pub progress: ProgressFn,
}

impl Drop for NewInstance {
    fn drop(&mut self) {
        if !self.temp.is_empty() {
            discard_import(&self.game.versions().join(&self.temp), &self.marker);
        }
    }
}

impl NewInstance {
    pub fn new(game: GameDir, id: String, temp: String, token: CancelToken, progress: ProgressFn) -> Result<Self> {
        let marker = mark_instance(&game.versions().join(&temp))?;
        let work = Self { game, id, temp, token, progress, marker };
        fs::write(work.game.versions().join(&work.temp).join(UPDATING), &work.temp)?;
        instance::save(&work.game, &work.temp, &InstanceConfig { isolated: true, ..Default::default() })?;
        Ok(work)
    }

    fn verify(&self) -> Result<()> {
        if !self.marker.is_dir() {
            return Err(Error::coded("modpack.moved", &[], "更新中的实例目录已被移动或替换，请检查版本目录后重试"));
        }
        Ok(())
    }

    pub fn finish(&mut self, pack: ModpackInfo, origin: ModpackOrigin, new: Baseline, before: GameEnv, after: GameEnv) -> Result<Report> {
        self.verify()?;
        let (cfg, old) = preflight(&self.game, &self.id)?;
        let previous = cfg.modpack.as_ref().unwrap();
        let label = if previous.version.is_empty() { &previous.name } else { &previous.version };
        let mut report = Report {
            old_version: previous.version.clone(), new_version: origin.version.clone(),
            backup: unique(&self.game, &self.id, label)?, warnings: pack.warnings.clone(), ..Default::default()
        };
        safepath::no_links(&self.game.versions(), &self.game.versions().join(&self.temp).join(instance::FILE_NAME))?;
        let mut next = merge(cfg, &old, &pack, origin);
        let backup_id = next.play_id.is_empty().then(|| uuid::Uuid::new_v4().to_string());
        next.play_history = next.play_segments(backup_id.as_deref().unwrap_or_default());
        next.play_id = uuid::Uuid::new_v4().to_string();
        instance::save(&self.game, &self.temp, &next)?;
        self.carry(&old, &new, &before, &after, &mut report, available)?;
        fs::remove_file(self.game.versions().join(&self.temp).join(UPDATING))?;
        self.swap(&report.backup)?;
        // 交换前不能改原配置，交换后也只补这一项，保留未知字段。
        if let Some(id) = backup_id {
            let path = self.game.versions().join(&report.backup).join(instance::FILE_NAME);
            let _ = fsutil::read_json_strict::<serde_json::Value>(&path).and_then(|mut value| {
                value["playId"] = id.into();
                fsutil::write_atomic(&path, serde_json::to_string_pretty(&value)?)?;
                Ok(())
            });
        }
        Ok(report)
    }

    fn swap(&mut self, backup: &str) -> Result<()> {
        check(Some(&self.token))?;
        self.verify()?;
        let marker = self.game.versions().join(&self.id).join(self.marker.file_name().unwrap());
        install::rename_version_then(&self.game, &self.id, backup, || install::rename_version(&self.game, &self.temp, &self.id))?;
        self.temp.clear();
        // 已经更新成功；标记删不掉也不影响使用，不能为它撤销。
        let _ = fs::remove_dir(marker);
        Ok(())
    }

    fn carry(&self, old: &Baseline, new: &Baseline, before: &GameEnv, after: &GameEnv, report: &mut Report, free: impl FnOnce(&Path) -> Option<u64>) -> Result<()> {
        let dir = self.game.versions().join(&self.temp);
        let token = Some(&self.token);
        let source = self.game.versions().join(&self.id);
        safepath::no_links(&self.game.versions(), &dir)?;
        let files = walk(&source, &self.id, Some(&dir.canonicalize()?), &self.token)?;
        let changed = before.mc != after.mc || before.loader != after.loader || before.loader_version != after.loader_version;
        let runtime = |env: &GameEnv| env.runtime_jar.as_deref().and_then(RuntimeJar::open);
        let old_runtime = std::cell::LazyCell::new(|| runtime(before));
        let new_runtime = std::cell::LazyCell::new(|| runtime(after));
        let previous: HashMap<_, _> = old.files.iter().map(|(p, e)| (fold(p), e)).collect();
        let next: HashMap<_, _> = new.files.iter().map(|(p, e)| (fold(p), (p, e))).collect();
        let mut ids = HashMap::new();
        for (rel, entry) in &new.files {
            if !visible_jar(rel, after) { continue; }
            for id in &entry.mod_ids { ids.entry(id).or_insert_with(Vec::new).push(rel); }
        }
        let same_ids = |mods: &[String]| mods.iter().filter_map(|id| ids.get(id)).flatten().copied().collect::<Vec<_>>();
        let matching = |key: &str, mods: &[String]| {
            // 旧模组的 id 常有照抄来的，几个文件同 id 时先认同路径的那个。
            same_ids(mods).into_iter().max_by_key(|p| fold(p) == key).or_else(|| {
                let (path, entry) = next.get(key)?;
                (visible_jar(path, after) && (mods.is_empty() || entry.mod_ids.is_empty())).then_some(*path)
            })
        };
        // 禁用是磁盘上的状态，玩家自行升级后文件名可能已经和旧清单完全不同。
        let mut matches = HashMap::new();
        let mut elsewhere = HashMap::new();
        let mut present = HashSet::new();
        let mut disable = HashSet::new();
        let mut active = HashSet::new();
        let mut disabled_names = HashSet::new();
        for (rel, src) in &files {
            check(token)?;
            let key = fold(rel);
            let enabled = key.strip_suffix(".disabled");
            let plain = enabled.unwrap_or(&key);
            if !visible_jar(plain, before) { continue; }
            if enabled.is_some() { disabled_names.insert(key.clone()); }
            let mods = primary_mod_ids(src);
            if let Some(target) = matching(plain, &mods) {
                present.insert(target);
                if enabled.is_some() { disable.insert(target.clone()); } else { active.insert(target.clone()); }
                // 玩家把这个文件换成别的模组时，同路径命中不能掩盖和另一个文件的重复。
                if let Some(other) = same_ids(&mods).into_iter().find(|p| fold(p) != key) { elsewhere.insert(key.clone(), other); }
                matches.insert(key, target);
            }
        }
        // 禁用了包里的旧版、换上自己下的新版：玩家其实在用它
        disable.retain(|p| !active.contains(p));
        disabled_names.extend(disable.iter().map(|p| format!("{}.disabled", fold(p))));
        for (rel, entry) in &old.files {
            if !visible_jar(rel, before) { continue; }
            if let Some(target) = matching(&fold(rel), &entry.mod_ids).filter(|p| present.insert(*p)) {
                report.restored.push(target.clone());
            }
        }
        let mut reported = HashSet::new();
        let mut plan = Vec::new();
        let mut required = 0u64;
        let mut destinations = HashSet::new();
        for (rel, src) in files {
            check(token)?;
            let key = fold(&rel);
            let enabled = key.strip_suffix(".disabled").filter(|p| visible_jar(p, before));
            let plain = enabled.unwrap_or(&key);
            let original = previous.get(&key).or_else(|| previous.get(plain));
            let personal = matches!(key.as_str(), "options.txt" | "servers.dat") || key.starts_with("saves/");
            let mut target = rel.clone();
            if !personal {
                let matched = matches.get(&key).copied();
                if matched.is_some_and(|p| disable.contains(p)) { continue; }
                if let Some(entry) = original {
                    match &entry.sha1 {
                        Some(expected) if stream_hash(&mut File::open(&src)?, None, token)?.eq_ignore_ascii_case(expected) => continue,
                        None if visible_jar(plain, before) => continue,
                        _ => {}
                    }
                }
                if let Some((_, entry)) = next.get(&key) {
                    if !original.is_some_and(|o| o.sha1.is_some() && o.sha1 == entry.sha1) {
                        if matched.is_some_and(|p| !reported.insert(p)) { continue; }
                        if original.is_some() { report.replaced.push(rel); }
                        else if matched.is_some() { report.duplicates.push(rel); }
                        else { report.conflicts.push(rel); }
                        continue;
                    }
                }
                if let Some(p) = elsewhere.get(&key).copied().or(matched.filter(|p| fold(p) != key)) {
                    if reported.insert(p) { report.duplicates.push(rel); }
                    continue;
                }
                if changed && visible_jar(&key, before) && check_jar(&src, after, new_runtime.as_ref()).status == CompatStatus::Problem {
                    if next.contains_key(&key) {
                        report.replaced.push(rel);
                        continue;
                    }
                    // 旧环境已经能用的模组可能依靠兼容层，只有新增的问题才足以禁用它。
                    if check_jar(&src, before, old_runtime.as_ref()).status != CompatStatus::Problem {
                        target.push_str(".disabled");
                        let mut n = 2;
                        while {
                            let name = fold(&target);
                            disabled_names.contains(&name) || next.contains_key(&name) || destinations.contains(&name)
                        } {
                            target = format!("{} ({n}).jar.disabled", &rel[..rel.len() - 4]);
                            n += 1;
                        }
                        report.incompatible.push(rel.clone());
                    }
                }
            }
            if own(&target, &self.temp) || (target != rel && next.contains_key(&fold(&target))) || !destinations.insert(fold(&target)) {
                return Err(Error::Other(format!("复制时文件名冲突：{target}")));
            }
            let size = src.metadata()?.len();
            required = required.saturating_add(size);
            plan.push((src, target, size));
        }
        if free(&dir).is_some_and(|space| required > space) {
            let mb = required.div_ceil(1 << 20);
            return Err(Error::coded("modpack.space", &[("mb", &mb)], format!("目标盘空间不足，复制玩家文件还需要 {mb} MB 可用空间")));
        }
        let total = plan.len();
        let mut bytes = 0;
        let mut last = std::time::Instant::now();
        let mut buf = vec![0; 256 * 1024];
        (self.progress)(Progress { total_files: total, total_bytes: required, ..Default::default() });
        for (i, (src, target, size)) in plan.into_iter().enumerate() {
            check(token)?;
            let dest = output(&dir, &target)?;
            if dest.try_exists()? && !next.contains_key(&fold(&target)) {
                return Err(Error::Other(format!("复制时文件名冲突：{target}")));
            }
            let mut input = File::open(&src)?;
            let mut out = File::create(&dest)?;
            loop {
                check(token)?;
                let n = input.read(&mut buf)?;
                if n == 0 { break; }
                out.write_all(&buf[..n])?;
                bytes += n as u64;
                if last.elapsed().as_millis() >= 200 {
                    (self.progress)(Progress { total_files: total, finished_files: i, total_bytes: required, downloaded_bytes: bytes, ..Default::default() });
                    last = std::time::Instant::now();
                }
            }
            if out.metadata()?.len() != size || input.metadata()?.len() != size {
                return Err(Error::Other(format!("复制后大小不一致：{target}")));
            }
            if let Ok(time) = input.metadata()?.modified() { let _ = out.set_modified(time); }
            report.copied += 1;
        }
        (self.progress)(Progress { total_files: total, finished_files: total, total_bytes: required, downloaded_bytes: bytes, ..Default::default() });
        for rel in disable {
            let src = output(&dir, &rel)?;
            let dest = output(&dir, &format!("{rel}.disabled"))?;
            if dest.try_exists()? { return Err(Error::Other(format!("禁用模组时文件名冲突：{rel}"))); }
            fs::rename(src, dest)?;
            report.disabled.push(rel);
        }
        report.disabled.sort();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::engine::loader::LoaderKind;
    use crate::engine::mirror;

    fn put(dir: &Path, rel: &str, data: impl AsRef<[u8]>) {
        let file = dir.join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, data).unwrap();
    }

    fn setup() -> (tempfile::TempDir, NewInstance, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let game = GameDir::new(root.path());
        let old = game.versions().join("Pack");
        let new = game.versions().join("Next");
        put(&old, "Pack.json", r#"{ "id": "Pack", "inheritsFrom":"1.20", "extra": 42 }"#);
        put(&old, "Pack.jar", "old jar");
        put(&old, "godbbs.json", r#"{"modpack":{"format":"MCBBS","name":"Test","version":"1"},"isolated":true,"playTimeSecs":22}"#);
        put(&new, "Next.json", r#"{"id":"Next","inheritsFrom":"1.21"}"#);
        let work = NewInstance::new(game, "Pack".into(), "Next".into(), CancelToken::default(), Arc::new(|_| {})).unwrap();
        (root, work, old, new)
    }

    fn entry(data: &[u8]) -> Entry {
        Entry { sha1: Some(hex::encode(Sha1::digest(data))), source: Source::Override, mod_ids: vec![] }
    }

    fn env() -> GameEnv {
        GameEnv { mc: "1.21".into(), loader: Some(LoaderKind::Fabric), loader_version: None, runtime_jar: None }
    }

    #[test]
    fn replaced_temp_survives_drop() {
        let (root, work, _, new) = setup();
        fs::rename(&new, root.path().join("moved")).unwrap();
        put(&new, "saves/world/level.dat", "safe");
        drop(work);
        assert!(new.join("saves/world/level.dat").exists());
    }

    #[test]
    fn replaced_temp_stops_finish_and_swap() {
        let (root, mut work, old, new) = setup();
        Baseline::default().save(&old).unwrap();
        fs::rename(&new, root.path().join("moved")).unwrap();
        put(&new, "Next.json", r#"{"id":"Next"}"#);
        assert!(work.finish(pack(root.path()).info, ModpackOrigin::default(), Baseline::default(), env(), env()).is_err());
        assert!(!new.join(instance::FILE_NAME).exists());
        assert!(work.swap("Backup").is_err());
        assert!(old.join("Pack.jar").exists());
    }

    #[test]
    fn isolated_before_population() {
        let (_root, work, _, new) = setup();
        assert_eq!(instance::game_dir(&work.game, &work.temp, false), new);
    }

    #[test]
    fn pending_blocks_update_and_link() {
        let (_root, work, old, _) = setup();
        Baseline::default().save(&old).unwrap();
        put(&old, ".modpack-pending.json", "[]");
        assert!(matches!(preflight(&work.game, "Pack"), Err(Error::Coded { key: "resource.pending", .. })));
        assert!(matches!(link(&work.game, "Pack", ModpackOrigin::default(), Baseline::default(), &work.token), Err(Error::Coded { key: "resource.pending", .. })));
    }

    #[test]
    fn archive_changed() {
        let root = tempfile::tempdir().unwrap();
        let p = pack(root.path());
        File::options().write(true).open(&p.path).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert!(matches!(p.overrides(None, None, true), Err(Error::Coded { key: "modpack.changed", .. })));
    }

    #[test]
    fn long_names_keep_suffix() {
        let (_root, work, _, _) = setup();
        let id = "整".repeat(78);
        let name = unique(&work.game, &id, "更新中").unwrap();
        assert!(name.ends_with(" (更新中)"));
        fs::create_dir(work.game.versions().join(name)).unwrap();
        let next = unique(&work.game, &id, "更新中").unwrap();
        assert!(next.ends_with(" (更新中) (2)") && next.len() <= 235);
    }

    #[test]
    fn edited_jar_matches_another_author_file() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        let mut b = Baseline::default();
        mod_jar(&old, "mods/a.jar", "b");
        for id in ["a", "b"] {
            let rel = format!("mods/{id}.jar");
            mod_jar(&new, &rel, id);
            let bytes = fs::read(new.join(&rel)).unwrap();
            if id == "a" { a.files.insert(rel.clone(), entry(&bytes)); }
            b.files.insert(rel, entry(&bytes));
        }
        b.index_mods(&new, None).unwrap();
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.duplicates, ["mods/a.jar"]);
        assert_eq!(primary_mod_ids(&new.join("mods/a.jar")), ["a"]);
    }

    #[test]
    fn shared_ids_keep_the_disabled_file_apart() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        for name in ["a", "b"] {
            let rel = format!("mods/{name}.jar");
            mod_jar(&new, &rel, "copied");
            a.files.insert(rel.clone(), entry(&fs::read(new.join(&rel)).unwrap()));
            mod_jar(&old, &if name == "a" { format!("{rel}.disabled") } else { rel }, "copied");
        }
        a.index_mods(&new, None).unwrap();
        let mut r = Report::default();
        work.carry(&a, &a, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.disabled, ["mods/a.jar"]);
        assert!(new.join("mods/b.jar").is_file());
        assert!(r.restored.is_empty() && r.duplicates.is_empty());
    }

    #[test]
    fn leftover_marker_does_not_undo_a_finished_update() {
        let (_root, mut work, old, _) = setup();
        fs::write(work.marker.join("scan"), "x").unwrap();
        work.swap("Backup").unwrap();
        assert!(old.is_dir());
    }

    #[tokio::test]
    async fn unfinished_update_is_hidden_until_swap() {
        let (_root, mut work, old, new) = setup();
        let listed = install::list_installed(&work.game).await.unwrap();
        assert_eq!(listed.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["Pack"]);
        assert_eq!(fs::read_to_string(new.join(".modpack-updating")).unwrap(), "Next");
        work.swap("Backup").unwrap();
        assert_eq!(fs::read_to_string(old.join(".modpack-updating")).unwrap(), "Next");
        install::copy_version(&work.game, "Pack", "Copy").unwrap();
        remove_unfinished(&work.game, "Copy");
        install::rename_version(&work.game, "Copy", "Renamed").unwrap();
        remove_unfinished(&work.game, "Renamed");
        remove_unfinished(&work.game, "Pack");
        let listed = install::list_installed(&work.game).await.unwrap();
        assert_eq!(listed.len(), 3);
    }

    #[test]
    fn cleanup_rechecks_the_folder_name_before_removing() {
        let (_root, work, _, new) = setup();
        assert!(unfinished(&work.game, "Next"));
        put(&new, UPDATING, "Next\n");
        remove_unfinished(&work.game, "Next");
        assert!(new.exists());
        put(&new, UPDATING, "Next");
        remove_unfinished(&work.game, "Next");
        assert!(!new.exists());
    }

    #[test]
    fn marker_removal_failure_aborts_swap() {
        let (root, mut work, old, new) = setup();
        Baseline::default().save(&old).unwrap();
        fs::remove_file(new.join(UPDATING)).unwrap();
        fs::create_dir(new.join(UPDATING)).unwrap();
        assert!(work.finish(pack(root.path()).info, ModpackOrigin::default(), Baseline::default(), env(), env()).is_err());
        drop(work);
        assert!(!new.exists());
        assert_eq!(fs::read(old.join("Pack.jar")).unwrap(), b"old jar");
    }

    #[test]
    fn long_labels_keep_the_instance_name() {
        let (_root, work, _, _) = setup();
        let name = unique(&work.game, "MyPack", &"9".repeat(300)).unwrap();
        assert!(name.starts_with("MyPack (999") && name.ends_with(')') && name.len() <= 235);
    }

    #[test]
    fn edited_multi_id_jar_keeps_both_author_files() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        let mut b = Baseline::default();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"[[mods]]\nmodId='a'\n[[mods]]\nmodId='b'").unwrap();
        put(&old, "mods/a.jar", zip.finish().unwrap().into_inner());
        for id in ["a", "b"] {
            let rel = format!("mods/{id}.jar");
            put(&new, &rel, id);
            let mut e = entry(id.as_bytes());
            e.mod_ids.push(id.into());
            b.files.insert(rel, e);
        }
        a.files.insert("mods/a.jar".into(), entry(b"a"));
        let mut r = Report::default();
        let forge = GameEnv { loader: Some(LoaderKind::Forge), ..env() };
        work.carry(&a, &b, &forge, &forge, &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.duplicates, ["mods/a.jar"]);
        assert_eq!(fs::read(new.join("mods/a.jar")).unwrap(), b"a");
    }

    #[test]
    fn edited_jar_no_longer_compatible() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        a.files.insert("mods/a.jar".into(), entry(b"original"));
        put(&new, "mods/a.jar", "original");
        mod_jar(&old, "mods/a.jar", "a");
        let mut r = Report::default();
        work.carry(&a, &a, &GameEnv { mc: "1.20".into(), ..env() }, &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.replaced, ["mods/a.jar"]);
        assert_eq!(fs::read(new.join("mods/a.jar")).unwrap(), b"original");
        let after = GameEnv { mc: "1.22".into(), ..env() };
        let mut r = Report::default();
        work.carry(&a, &a, &env(), &after, &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.replaced, ["mods/a.jar"]);
        assert_eq!(fs::read(new.join("mods/a.jar")).unwrap(), b"original");
    }

    #[test]
    fn hidden_and_nested_jars_are_files() {
        let (_root, work, old, new) = setup();
        let mut b = Baseline::default();
        for (rel, id) in [("mods/map.jar", "map"), ("mods/.lib.jar", "lib"), ("mods/backup/x.jar", "x")] {
            mod_jar(&new, rel, id);
            b.files.insert(rel.into(), entry(b"new"));
        }
        b.index_mods(&new, None).unwrap();
        for (rel, id) in [("mods/.backup.jar", "map"), ("mods/old.jar.disabled", "map"), ("mods/lib.jar", "lib"), ("mods/x.jar", "x")] {
            mod_jar(&old, rel, id);
        }
        let mut r = Report::default();
        work.carry(&Baseline::default(), &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.disabled, ["mods/map.jar"]);
        assert!(r.duplicates.is_empty());
        for rel in ["mods/.backup.jar", "mods/lib.jar", "mods/x.jar"] { assert!(new.join(rel).exists()); }
    }

    #[test]
    fn existing_problem_is_not_disabled() {
        let (_root, work, old, new) = setup();
        mod_jar(&old, "mods/mine.jar", "mine");
        let mut r = Report::default();
        let after = GameEnv { mc: "1.22".into(), ..env() };
        work.carry(&Baseline::default(), &Baseline::default(), &env(), &after, &mut r, |_| Some(u64::MAX)).unwrap();
        assert!(new.join("mods/mine.jar").exists() && r.incompatible.is_empty());
    }

    #[test]
    fn incompatible_mod_keeps_both_disabled_copies() {
        let (root, mut work, old, _) = setup();
        Baseline::default().save(&old).unwrap();
        mod_jar(&old, "mods/X.jar", "mine");
        let original = fs::read(old.join("mods/X.jar")).unwrap();
        put(&old, "mods/X.jar.disabled", "disabled");
        let before = GameEnv { mc: "1.20".into(), ..env() };
        let r = work.finish(pack(root.path()).info, ModpackOrigin::default(), Baseline::default(), before, env()).unwrap();
        assert_eq!(r.incompatible, ["mods/X.jar"]);
        assert!(!old.join("mods/X.jar").exists());
        assert_eq!(fs::read(old.join("mods/X.jar.disabled")).unwrap(), b"disabled");
        assert_eq!(fs::read(old.join("mods/X (2).jar.disabled")).unwrap(), original);
    }

    #[test]
    fn incompatible_mod_skips_disabled_names_in_the_new_pack() {
        let (_root, work, old, new) = setup();
        mod_jar(&old, "mods/X.jar", "mine");
        let mut next = Baseline::default();
        for name in ["mods/X.jar.disabled", "mods/X (2).jar.disabled"] {
            put(&new, name, "author");
            next.files.insert(name.into(), entry(b"author"));
        }
        let before = GameEnv { mc: "1.20".into(), ..env() };
        work.carry(&Baseline::default(), &next, &before, &env(), &mut Report::default(), |_| None).unwrap();
        assert_eq!(fs::read(new.join("mods/X (3).jar.disabled")).unwrap(), fs::read(old.join("mods/X.jar")).unwrap());
        for name in next.files.keys() { assert_eq!(fs::read(new.join(name)).unwrap(), b"author"); }
    }

    fn mod_jar(dir: &Path, rel: &str, id: &str) {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        write!(zip, r#"{{"id":"{id}","depends":{{"minecraft":"1.20"}}}}"#).unwrap();
        put(dir, rel, zip.finish().unwrap().into_inner());
    }

    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for item in fs::read_dir(dir).unwrap() {
                let p = item.unwrap().path();
                if p.is_dir() { visit(root, &p, out); }
                else { out.insert(p.strip_prefix(root).unwrap().into(), fs::read(p).unwrap()); }
            }
        }
        let mut out = BTreeMap::new();
        visit(dir, dir, &mut out);
        out
    }

    #[test]
    fn carries_only_player_files_and_keeps_worlds_independent() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        let mut b = Baseline::default();
        for rel in ["config/removed", "mods/gone.jar", "config/same", "config/changed", "config/untouched", "options.txt", "servers.dat", "saves/test/level.dat"] {
            a.files.insert(rel.into(), entry(b"author"));
            put(&old, rel, if rel.ends_with("untouched") || rel.ends_with("gone.jar") { "author" } else { "edited" });
        }
        a.files.insert("unknown".into(), Entry { sha1: None, source: Source::Download, mod_ids: vec![] });
        put(&old, "unknown", "anything");
        for rel in ["config/changed", "config/same", "custom.cfg", "saves/test/level.dat", "servers.dat", "options.txt", "saves/new/data"] {
            let data = if rel.ends_with("same") { "author" } else { "new" };
            b.files.insert(rel.into(), entry(data.as_bytes()));
            put(&new, rel, data);
        }
        for rel in ["custom.cfg", "saves/new/data", "shaderpacks/p.zip", "resourcepacks/r.zip", "screenshots/a", "godbbs-backups/w.zip", "extra.txt"] { put(&old, rel, "mine"); }
        for rel in ["logs/latest", "crash-reports/a", "natives/lib", "natives-x/a", ".modpack-files.json", ".modpack-pending.json", ".godbbs-staging/x", ".installing", "modpack-warnings.txt"] { put(&old, rel, "skip"); }
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.replaced, ["config/changed"]);
        assert_eq!(r.conflicts, ["custom.cfg"]);
        for rel in ["config/removed", "config/same", "options.txt", "servers.dat", "saves/test/level.dat"] { assert_eq!(fs::read(new.join(rel)).unwrap(), b"edited"); }
        for rel in ["saves/new/data", "shaderpacks/p.zip", "resourcepacks/r.zip", "godbbs-backups/w.zip", "screenshots/a", "extra.txt"] { assert_eq!(fs::read(new.join(rel)).unwrap(), b"mine"); }
        assert_eq!(fs::read(new.join("unknown")).unwrap(), b"anything");
        assert_eq!(r.copied, 12);
        assert_eq!(snapshot(&new).len(), 17);
        assert_eq!(fs::read(new.join("custom.cfg")).unwrap(), b"new");
        assert_eq!(fs::read(new.join("config/changed")).unwrap(), b"new");
        put(&new, "saves/test/level.dat", "opened");
        assert_eq!(fs::read(old.join("saves/test/level.dat")).unwrap(), b"edited");
    }

    #[test]
    fn worlds_replace_templates_before_author_deduplication() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        let mut b = Baseline::default();
        for rel in ["options.txt", "servers.dat", "saves/W/level.dat", "saves/W/region/a", "saves/W/region/b", "saves/Removed/level.dat"] {
            put(&old, rel, "old");
            a.files.insert(rel.into(), entry(b"old"));
        }
        put(&old, "saves/W/region/b", "edited");
        put(&old, "saves/W/sub/godbbs.json", "world file");
        std::fs::create_dir_all(old.join("saves/Empty")).unwrap();
        for rel in ["options.txt", "servers.dat", "saves/W/region/template", "saves/Empty/level.dat", "saves/New/level.dat"] {
            put(&new, rel, "new");
            b.files.insert(rel.into(), entry(b"new"));
        }
        work.carry(&a, &b, &env(), &env(), &mut Report::default(), |_| Some(u64::MAX)).unwrap();
        for rel in a.files.keys() { assert_eq!(fs::read(new.join(rel)).unwrap(), fs::read(old.join(rel)).unwrap()); }
        assert_eq!(snapshot(&new.join("saves/W")), snapshot(&old.join("saves/W")));
        assert_eq!(fs::read(new.join("saves/New/level.dat")).unwrap(), b"new");
        assert!(snapshot(&new.join("saves/Empty")).is_empty());
    }

    #[test]
    fn unknown_author_hash_preserves_only_non_mod_changes() {
        let (_root, work, old, new) = setup();
        let (mut a, mut b) = (Baseline::default(), Baseline::default());
        for rel in ["config/a", "config/b", "mods/old.jar", "mods/old.jar.disabled"] {
            a.files.insert(rel.into(), Entry { sha1: None, source: Source::Download, mod_ids: vec![] });
            put(&old, rel, "edited");
        }
        b.files.insert("config/a".into(), entry(b"new"));
        put(&new, "config/a", "new");
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.replaced, ["config/a"]);
        assert_eq!(fs::read(new.join("config/a")).unwrap(), b"new");
        assert_eq!(fs::read(new.join("config/b")).unwrap(), b"edited");
        assert!(!new.join("mods/old.jar").exists());
        assert!(!new.join("mods/old.jar.disabled").exists());
    }

    #[test]
    fn path_keys_follow_platform_without_changing_spelling() {
        let (_root, work, old, new) = setup();
        let (mut a, mut b) = (Baseline::default(), Baseline::default());
        let insensitive = cfg!(any(windows, target_os = "macos"));
        assert_eq!(jar("Mods/A.JAR"), insensitive);
        assert_eq!(internal("GODBBS.json"), insensitive);
        assert_eq!(own("PACK.json", "Pack"), insensitive);
        put(&old, "mods/Gone.jar", "author");
        a.files.insert("Mods/gone.jar".into(), entry(b"author"));
        put(&old, "Config/Mine", "edited");
        put(&new, "config/mine", "new");
        b.files.insert("config/mine".into(), entry(b"new"));
        put(&old, "MyFile", "mine");
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(new.join("mods/Gone.jar").exists(), !insensitive);
        assert_eq!(r.conflicts == ["Config/Mine"], insensitive);
        assert!(snapshot(&new).contains_key(Path::new("MyFile")));
    }

    #[test]
    fn mod_identity_disabled_removed_and_incompatible() {
        let (_root, work, old, new) = setup();
        let mut a = Baseline::default();
        let mut b = Baseline::default();
        for (name, id) in [("off", "toggle"), ("same", "first"), ("deleted", "gone"), ("changed", "changed")] {
            let rel = format!("mods/{name}.jar");
            let mut record = entry(b"old");
            record.mod_ids.push(id.into());
            a.files.insert(rel.clone(), record);
            if name != "deleted" { mod_jar(&old, &if name == "changed" { rel } else { format!("{rel}.disabled") }, id); }
        }
        for (name, id) in [("new", "toggle"), ("same", "second"), ("renamed", "first"), ("deleted2", "gone"), ("pack", "duplicate")] {
            let rel = format!("mods/{name}.jar");
            mod_jar(&new, &rel, id);
            b.files.insert(rel, entry(b"new"));
        }
        b.index_mods(&new, None).unwrap();
        mod_jar(&old, "mods/user.jar", "duplicate");
        mod_jar(&old, "mods/extra.jar", "extra");
        mod_jar(&old, "mods/own.jar.disabled", "own");
        put(&old, "mods/unreadable.jar.disabled", "old");
        put(&new, "mods/unreadable.jar", "new");
        b.files.insert("mods/unreadable.jar".into(), entry(b"new"));
        let mut r = Report::default();
        work.carry(&a, &b, &GameEnv { mc: "1.20".into(), ..env() }, &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.disabled, ["mods/new.jar", "mods/renamed.jar", "mods/unreadable.jar"]);
        assert!(new.join("mods/same.jar").is_file());
        assert_eq!(r.restored, ["mods/deleted2.jar"]);
        assert_eq!(r.duplicates, ["mods/user.jar"]);
        assert_eq!(r.incompatible, ["mods/changed.jar", "mods/extra.jar"]);
        for name in ["new", "renamed", "changed", "extra", "own", "unreadable"] {
            assert!(new.join(format!("mods/{name}.jar.disabled")).is_file());
            assert!(!new.join(format!("mods/{name}.jar")).exists());
        }
        assert!(!new.join("mods/off.jar.disabled").exists());
        assert!(!new.join("mods/user.jar").exists());
        assert!(new.join("mods/deleted2.jar").exists());
    }

    #[test]
    fn disabled_player_upgrade_uses_primary_ids_and_ignores_aliases() {
        let (_root, work, old, new) = setup();
        let (mut a, mut b) = (Baseline::default(), Baseline::default());
        let mut record = entry(b"old");
        record.mod_ids.push("main".into());
        a.files.insert("mods/one.jar".into(), record);
        let legacy = serde_json::from_str(r#"{"source":"override","modIds":["gone","theirs"]}"#).unwrap();
        a.files.insert("mods/legacy.jar".into(), legacy);
        mod_jar(&old, "mods/two.jar.disabled", "main");
        mod_jar(&new, "mods/three.jar", "main");
        b.files.insert("mods/three.jar".into(), entry(b"new"));
        for (dir, name) in [(&old, "mine"), (&new, "theirs")] {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
            write!(zip, r#"{{"id":"{name}","provides":["shared"]}}"#).unwrap();
            put(dir, &format!("mods/{name}.jar"), zip.finish().unwrap().into_inner());
        }
        b.files.insert("mods/theirs.jar".into(), entry(b"new"));
        b.index_mods(&new, None).unwrap();
        assert_eq!(b.files["mods/theirs.jar"].mod_ids, ["theirs"]);
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert_eq!(r.disabled, ["mods/three.jar"]);
        assert!(new.join("mods/three.jar.disabled").is_file());
        assert!(new.join("mods/mine.jar").is_file());
        assert!(r.duplicates.is_empty() && r.restored.is_empty());
    }

    #[test]
    fn enabled_copy_wins_over_a_disabled_old_file_of_the_same_mod() {
        let (_root, work, old, new) = setup();
        let mut b = Baseline::default();
        // 玩家禁用了包里的旧版，换上自己下的新版在用
        mod_jar(&old, "mods/map-1.jar.disabled", "map");
        mod_jar(&old, "mods/map-2.jar", "map");
        mod_jar(&new, "mods/map-3.jar", "map");
        b.files.insert("mods/map-3.jar".into(), entry(b"new"));
        b.index_mods(&new, None).unwrap();
        let mut r = Report::default();
        work.carry(&Baseline::default(), &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert!(new.join("mods/map-3.jar").is_file(), "玩家正在用的模组不能被禁用");
        assert!(r.disabled.is_empty());
        assert_eq!(r.duplicates.len(), 1);
    }

    #[test]
    fn a_mod_upgraded_by_the_player_is_not_reported_as_deleted() {
        let (_root, work, old, new) = setup();
        let (mut a, mut b) = (Baseline::default(), Baseline::default());
        let mut record = entry(b"old");
        record.mod_ids.push("sodium".into());
        a.files.insert("mods/sodium-1.jar".into(), record);
        mod_jar(&old, "mods/sodium-2.jar", "sodium");
        mod_jar(&new, "mods/sodium-3.jar", "sodium");
        b.files.insert("mods/sodium-3.jar".into(), entry(b"new"));
        b.index_mods(&new, None).unwrap();
        put(&old, ".fabric/remappedJars/x.jar", "cache");
        let mut r = Report::default();
        work.carry(&a, &b, &env(), &env(), &mut r, |_| Some(u64::MAX)).unwrap();
        assert!(r.restored.is_empty());
        assert_eq!(r.duplicates, ["mods/sodium-2.jar"]);
        assert_eq!(r.copied, 0);
    }

    #[test]
    fn follows_directory_links_but_not_cycles() {
        let (root, work, old, new) = setup();
        let outside = root.path().join("worlds");
        put(&outside, "world/data", "real");
        #[cfg(unix)]
        let link = |from: &Path, to: &Path| std::os::unix::fs::symlink(from, to).unwrap();
        #[cfg(windows)]
        let link = |from: &Path, to: &Path| assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(to).arg(from).output().unwrap().status.success());
        link(&outside, &old.join("saves"));
        link(&old, &outside.join("loop"));
        let mut report = Report::default();
        work.carry(&Baseline::default(), &Baseline::default(), &env(), &env(), &mut report, |_| Some(u64::MAX)).unwrap();
        assert_eq!(report.copied, 1);
        put(&new, "saves/world/data", "changed");
        assert_eq!(fs::read(outside.join("world/data")).unwrap(), b"real");
    }

    #[test]
    fn unknown_space_does_not_block_update() {
        let (root, work, old, new) = setup();
        put(&old, "saves/W/level.dat", "world");
        let base = Baseline::default();
        work.carry(&base, &base, &env(), &env(), &mut Report::default(), |_| available(&root.path().join("unmounted"))).unwrap();
        assert_eq!(fs::read(new.join("saves/W/level.dat")).unwrap(), b"world");
    }

    #[test]
    fn failures_preserve_every_byte_and_remove_only_new_directory() {
        for case in ["space", "cancel", "copy", "second rename", "dependent"] {
            let (_root, mut work, old, new) = setup();
            put(&old, "saves/W/level.dat", "world");
            let before = snapshot(&old);
            let versions = work.game.versions();
            if case == "copy" { put(&new, "saves", "blocked"); }
            if case == "dependent" { put(&new, "Next.json", r#"{"id":"Next","inheritsFrom":"Pack"}"#); }
            if case == "cancel" {
                let token = work.token.clone();
                work.progress = Arc::new(move |_| token.cancel());
            }
            let result = if case == "second rename" || case == "dependent" {
                if case == "second rename" { put(&new, "Next.json", "{invalid"); }
                work.swap("Backup")
            } else {
                work.carry(&Baseline::default(), &Baseline::default(), &env(), &env(), &mut Report::default(), |_| Some(if case == "space" { 0 } else { u64::MAX }))
            };
            assert!(result.is_err(), "{case}");
            if case == "space" { assert!(matches!(result, Err(Error::Coded { key: "modpack.space", .. }))); }
            drop(work);
            assert_eq!(snapshot(&old), before, "{case}");
            assert_eq!(fs::read_dir(versions).unwrap().count(), 1, "{case}");
        }
    }

    #[test]
    fn untrusted_record_cannot_supply_paths() {
        let (root, work, old, _) = setup();
        let outside = root.path().join("outside");
        fs::write(&outside, "safe").unwrap();
        for rel in ["../outside", "/etc/passwd", "C:/outside", "mods/../../outside", &outside.display().to_string()] {
            let mut base = Baseline::default();
            base.files.insert(rel.into(), entry(b"fake"));
            base.save(&old).unwrap();
            assert!(preflight(&work.game, "Pack").is_err());
            assert_eq!(fs::read(&outside).unwrap(), b"safe");
        }
    }

    fn pack(root: &Path) -> Modpack {
        let file = root.join("test.mrpack");
        let mut z = zip::ZipWriter::new(File::create(&file).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        z.start_file("modrinth.index.json", opt).unwrap();
        z.write_all(br#"{"name":"Test","versionId":"2","dependencies":{"minecraft":"1.21"}}"#).unwrap();
        for (name, data) in [("overrides/config/a", "default"), ("client-overrides/config/a", "client"), ("overrides/.modpack-pending.json", "invalid")] {
            z.start_file(name, opt).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        drop(z.finish().unwrap());
        Modpack::open(&file).unwrap()
    }

    #[tokio::test]
    async fn failed_download_creates_no_instance_and_reuses_hashed_files() {
        let (root, work, old, _) = setup();
        drop(work);
        put(&old, "mods/renamed.jar.disabled", "same");
        let before = snapshot(&old);
        let mut d = Downloader::new(reqwest::Client::builder().no_proxy().build().unwrap(), mirror::Source::Official, 2);
        d.retries = 1;
        let cache = root.path().join("cache");
        let mut files = vec![PackFile { path: "mods/new.jar".into(), sha1: entry(b"same").sha1, url: "http://127.0.0.1:1/file".into(), size: 4 }];
        files.push(PackFile { path: "config/a".into(), ..files[0].clone() });
        files.push(PackFile { path: "mods/missing.jar".into(), sha1: None, url: "http://127.0.0.1:1/missing".into(), size: 3 });
        let file = pack(root.path()).path;
        let run = || prepare(Modpack::open(&file).unwrap(), files.clone(), old.clone(), cache.clone(), &d, Arc::new(|_| {}));
        let err = run().await.err().unwrap().to_string();
        assert!(err.contains("1 个文件") && err.contains("mods/missing.jar"), "{err}");
        assert_eq!(snapshot(&old), before);
        assert_eq!(fs::read_dir(old.parent().unwrap()).unwrap().count(), 1);
        let key = cache_key(&sha1_file(&file).await.unwrap(), &files[2].url);
        put(&cache, &key, "abc");
        let (pack, ready) = run().await.unwrap();
        assert_eq!(ready.cached.len(), 1, "只清这次下载的，不能把旧实例里复用的文件算进来");
        assert!(ready.cached[0].starts_with(&cache));
        let dest = root.path().join("ready");
        let base = populate(&dest, &pack, &ready, &CancelToken::default()).unwrap();
        let cached = ready.cached.clone();
        assert!(tokio::time::timeout(std::time::Duration::from_millis(30), resolve::cache_locks(cached.clone())).await.is_err());
        ready.cleanup();
        let _locks = resolve::cache_locks(cached).await.unwrap();
        assert!(!cache.join(key).exists());
        assert_eq!(fs::read(dest.join("mods/new.jar")).unwrap(), b"same");
        assert_eq!(fs::read(dest.join("config/a")).unwrap(), b"client");
        assert_eq!(base.files["config/a"], entry(b"client"));
        assert_eq!(base.files["mods/missing.jar"].sha1, entry(b"abc").sha1);
        assert!(!dest.join(".modpack-pending.json").exists());
    }

    #[tokio::test]
    async fn unhashed_cache_is_scoped_to_archive_content() {
        let (root, _work, old, _) = setup();
        let archive = pack(root.path()).path;
        let cache = root.path().join("cache");
        let mut d = Downloader::new(reqwest::Client::builder().no_proxy().build().unwrap(), mirror::Source::Official, 1);
        d.retries = 1;
        let file = PackFile { path: "config/b".into(), url: "http://127.0.0.1:1/same".into(), sha1: None, size: 0 };
        let run = || prepare(Modpack::open(&archive).unwrap(), vec![file.clone()], old.clone(), cache.clone(), &d, Arc::new(|_| {}));
        put(&cache, &cache_key(&sha1_file(&archive).await.unwrap(), &file.url), "v2");
        drop(run().await.unwrap());
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("modrinth.index.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"name":"Test","versionId":"3","dependencies":{"minecraft":"1.21"}}"#).unwrap();
        drop(zip.finish().unwrap());
        assert!(matches!(run().await, Err(Error::Coded { key: "modpack.download", .. })));
    }

    #[test]
    fn linking_reads_published_overrides_without_overwriting_edits() {
        let (root, work, old, _) = setup();
        put(&old, "config/a", "edited");
        let pack = pack(root.path());
        let mut downloads = vec![PackFile { path: "mods/optional.jar".into(), url: "https://example.invalid/a".into(), sha1: None, size: 0 }];
        let base = Baseline::from_pack(&pack, &mut downloads, None, None).unwrap();
        let origin = ModpackOrigin { name: "Test".into(), version: "2".into(), source: Some(ResourceSource::Modrinth), project_id: Some("project".into()), version_id: Some("v2".into()), ..Default::default() };
        link(&work.game, &work.id, origin.clone(), base, &work.token).unwrap();
        let (cfg, baseline) = preflight(&work.game, &work.id).unwrap();
        assert_eq!(cfg.modpack, Some(origin));
        assert_eq!(cfg.play_time_secs, 22);
        assert_eq!(baseline.files["config/a"], entry(b"client"));
        assert_eq!(baseline.files["mods/optional.jar"].source, Source::Download);
        assert_eq!(fs::read(old.join("config/a")).unwrap(), b"edited");
    }

    #[tokio::test]
    async fn updates_preserve_play_segments_across_backups() {
        let (root, mut work, old, new) = setup();
        let game = GameDir::new(root.path());
        let read = |dir: &Path| fsutil::read_json_strict::<serde_json::Value>(&dir.join(instance::FILE_NAME)).unwrap();
        let mut original = read(&old);
        Baseline::default().save(&old).unwrap();
        Baseline::default().save(&new).unwrap();
        let finish = |w: &mut NewInstance| w.finish(pack(root.path()).info, ModpackOrigin { version: "2".into(), ..Default::default() }, Baseline::default(), env(), env()).unwrap();
        let first = finish(&mut work);
        let backup = read(&game.versions().join(&first.backup));
        let a = &backup["playId"];
        assert!(uuid::Uuid::parse_str(a.as_str().unwrap_or_default()).is_ok(), "{backup}");
        original["playId"] = a.clone();
        assert_eq!(backup, original);
        let current = read(&old);
        let b = &current["playId"];
        assert_ne!(a, b);
        assert_eq!(current["playHistory"], serde_json::json!([{"id":a,"secs":22}]));
        instance::record_session(&game, &first.backup, 100, 5).unwrap();
        instance::record_session(&game, "Pack", 200, 7).unwrap();
        put(&new, "Next.json", r#"{"id":"Next","inheritsFrom":"1.21"}"#);
        Baseline::default().save(&new).unwrap();
        let mut next = NewInstance::new(GameDir::new(root.path()), "Pack".into(), "Next".into(), CancelToken::default(), Arc::new(|_| {})).unwrap();
        let second = finish(&mut next);
        assert_eq!(read(&game.versions().join(&second.backup))["playId"], *b);
        fs::remove_dir_all(game.versions().join(second.backup)).unwrap();
        instance::record_session(&game, "Pack", 300, 3).unwrap();
        let c = &read(&old)["playId"];
        assert!(c != a && c != b);
        let installed = serde_json::to_value(install::list_installed(&game).await.unwrap()).unwrap();
        let versions = installed.as_array().unwrap();
        let latest = versions.iter().find(|v| v["id"] == "Pack").unwrap();
        assert_eq!(latest["playTimeSecs"], 32);
        assert_eq!(latest["playSegments"], serde_json::json!([{"id":a,"secs":22},{"id":b,"secs":7},{"id":c,"secs":3}]));
        let oldest = versions.iter().find(|v| v["id"] == first.backup).unwrap();
        assert_eq!(oldest["playSegments"], serde_json::json!([{"id":a,"secs":27}]));
    }

    #[test]
    fn unsuccessful_finish_keeps_original_config_bytes() {
        for cancel in [true, false] {
            let (root, mut work, old, new) = setup();
            Baseline::default().save(&old).unwrap();
            let path = old.join(instance::FILE_NAME);
            let before = fs::read(&path).unwrap();
            if cancel { work.token.cancel(); } else { put(&new, "Next.json", "{invalid"); }
            assert!(work.finish(pack(root.path()).info, ModpackOrigin::default(), Baseline::default(), env(), env()).is_err());
            assert_eq!(fs::read(path).unwrap(), before);
        }
    }

    #[test]
    fn successful_swap_keeps_old_instance_and_player_settings() {
        let (root, mut work, old, new) = setup();
        let mut cfg = config(&work.game, "Pack").unwrap();
        cfg.java_path = Some("java".into());
        cfg.memory_mb = Some(2048);
        cfg.last_played = Some(99);
        cfg.jvm_args = vec!["custom".into()];
        instance::save(&work.game, "Pack", &cfg).unwrap();
        let mut info = pack(root.path()).info;
        info.jvm_args = vec!["new".into()];
        info.game_args = vec!["--new".into()];
        info.min_memory_mb = Some(4096);
        info.warnings.push("OptiFine".into());
        let origin = ModpackOrigin { version: "2".into(), ..Default::default() };
        assert!(merge(cfg.clone(), &Baseline::default(), &info, origin.clone()).game_args.is_empty());
        Baseline { game_args: Some(vec![]), jvm_args: Some(vec![]), ..Default::default() }.save(&old).unwrap();
        Baseline::default().save(&new).unwrap();
        put(&old, "saves/w/data", "original");
        fs::create_dir(work.game.versions().join("Pack (1)")).unwrap();
        assert_eq!(unique(&work.game, "Pack", "1/2").unwrap(), "Pack (1_2)");
        let r = work.finish(info, origin, Baseline::default(), env(), env()).unwrap();
        assert!(!old.join(".modpack-updating").exists());
        assert!(!fs::read_dir(&old).unwrap().flatten().any(|e| e.file_type().unwrap().is_dir() && e.file_name().to_string_lossy().starts_with(".modpack-")));
        assert_eq!(r.backup, "Pack (1) (2)");
        assert_eq!(r.warnings, ["OptiFine"]);
        let backup = config(&work.game, &r.backup).unwrap();
        cfg.play_id.clone_from(&backup.play_id);
        assert_eq!(backup, cfg);
        assert_eq!(fs::read(work.game.version_jar(&r.backup)).unwrap(), b"old jar");
        let next = config(&work.game, "Pack").unwrap();
        assert_eq!((next.play_time_secs, next.last_played, next.memory_mb, next.java_path), (22, Some(99), Some(2048), cfg.java_path));
        assert_eq!(next.min_memory_mb, Some(4096));
        assert_eq!(next.jvm_args, ["custom"]);
        assert_eq!(next.game_args, ["--new"]);
        assert!(!new.exists());
        install::copy_version(&work.game, "Pack", "Copy").unwrap();
        assert!(Baseline::load(&work.game.versions().join("Copy")).is_ok());
        assert!(Baseline::load(&work.game.versions().join(&r.backup)).is_ok());
        assert!(!super::super::export::candidates(&old, "Pack").iter().any(|e| e.name == RECORD));
    }

    #[test]
    fn recommends_latest_at_least_as_stable_or_lists_all_if_missing() {
        let version = |id: &str, date: &str, kind: &str| ResourceVersion {
            id: id.into(), source: ResourceSource::Modrinth, project_id: "p".into(), name: id.into(), version_number: id.into(),
            game_versions: vec![], loaders: vec![], published: format!("2026-01-{date}T00:00:00Z"), release_type: kind.into(),
            file: Some(crate::engine::resources::ResFile { filename: "x.zip".into(), sha1: None, size: 0, url: String::new() }), dependencies: vec![],
        };
        let list = vec![version("stable", "03", "release"), version("old", "02", "beta"), version("newest", "05", "alpha"), version("beta", "04", "beta"), version("same", "02", "release")];
        let r = updates(list.clone(), "old", "");
        assert_eq!(r.recommended.as_deref(), Some("beta"));
        assert_eq!(r.versions.len(), 3);
        assert_eq!(r.versions[0].id, "newest");
        assert!(updates(list.clone(), "stable", "").recommended.is_none());
        let mut lines = list.clone();
        lines.iter_mut().find(|v| v.id == "stable").unwrap().game_versions = vec!["1.21.1".into()];
        assert_eq!(updates(lines, "old", "1.21.1").recommended.as_deref(), Some("stable"));
        let r = updates(list, "missing", "");
        assert!(r.current_missing && r.recommended.is_none());
        assert_eq!(r.versions.len(), 5);
    }
}
