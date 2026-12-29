//! 拖入文件只读。预览不提供写入路径；安装时从暂存副本重新识别，再核对替换清单。
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use super::compat::{check_jar, CompatReport, GameEnv, RuntimeJar};
use super::resolve::transaction::{resolve_dir, swap_batch, swap_lock, Changes, Staging};
use super::{local, ResourceKind};
use crate::engine::cancel::{self, CancelToken};
use crate::engine::download::{DownloadReport, Progress, ProgressFn};
use crate::engine::loader::LoaderKind;
use crate::engine::modpack::Modpack;
use crate::engine::{safepath, Error, Result};

const MAX_ENTRIES: usize = 65536;
const MAX_META: u64 = 4 << 20;
const MAX_JAR: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Mod, UnknownJar, Optifine, Installer, Resourcepack, Shader, Modpack, Datapack, World, Unsupported,
}

impl Kind {
    fn resource(self) -> Option<ResourceKind> {
        match self {
            Self::Mod | Self::UnknownJar | Self::Optifine => Some(ResourceKind::Mod),
            Self::Resourcepack => Some(ResourceKind::ResourcePack),
            Self::Shader => Some(ResourceKind::Shader),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    path: PathBuf,
    filename: String,
    kind: Kind,
    name: String,
    mod_id: Option<String>,
    loaders: Vec<LoaderKind>,
    size: u64,
    issue: Option<&'static str>,
    compat: Option<CompatReport>,
    replaces: Vec<String>,
    installed: bool,
    hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    path: PathBuf,
    kind: Kind,
    hash: String,
    replaces: Vec<String>,
    allow_unknown: bool,
}

type Check<T> = std::result::Result<T, &'static str>;

fn metadata(zip: &mut ZipArchive<File>, key: &str) -> Check<String> {
    let entry = zip.by_name(key).map_err(|_| "broken")?;
    if entry.size() > MAX_META { return Err("limit"); }
    let mut buf = Vec::new();
    entry.take(MAX_META + 1).read_to_end(&mut buf).map_err(|_| "broken")?;
    if buf.len() as u64 > MAX_META { return Err("limit"); }
    Ok(String::from_utf8_lossy(&buf).trim_start_matches('\u{feff}').to_owned())
}

// 换文件只按主模组 id，不能拿 provides 的别名或内嵌依赖去替换独立模组。
fn jar(zip: &mut ZipArchive<File>, item: &mut Dropped) -> Check<Kind> {
    let has = |key| zip.index_for_name(key).is_some();
    if has("optifine/Patcher.class") || has("optifine/Installer.class") {
        item.name = "OptiFine".into();
        item.mod_id = Some("optifine".into());
        item.loaders.push(LoaderKind::Forge);
        return Ok(Kind::Optifine);
    }
    let installers = ["net/fabricmc/installer/", "net/minecraftforge/installer/", "net/neoforged/installer/", "org/quiltmc/installer/"];
    if has("install_profile.json") || zip.file_names().any(|n| installers.iter().any(|p| n.starts_with(p))) {
        return Ok(Kind::Installer);
    }
    if has("META-INF/MANIFEST.MF") {
        let manifest = metadata(zip, "META-INF/MANIFEST.MF")?;
        if manifest.lines().filter_map(|l| l.strip_prefix("Main-Class:")).any(|main| {
            let class = main.trim().replace('.', "/");
            installers.iter().any(|p| class.starts_with(p))
        }) { return Ok(Kind::Installer); }
    }
    for (key, loader) in [
        ("fabric.mod.json", LoaderKind::Fabric), ("quilt.mod.json", LoaderKind::Quilt),
        ("META-INF/neoforge.mods.toml", LoaderKind::NeoForge), ("META-INF/mods.toml", LoaderKind::Forge), ("mcmod.info", LoaderKind::Forge),
    ] {
        if zip.index_for_name(key).is_none() { continue; }
        if !item.loaders.contains(&loader) { item.loaders.push(loader); }
        let text = metadata(zip, key)?;
        let mut identify = |id: Option<&str>, name: Option<&str>| {
            if item.mod_id.is_none() {
                item.mod_id = id.map(str::trim).filter(|s| !s.is_empty() && s.len() <= 128).map(str::to_ascii_lowercase);
                if let Some(s) = name.filter(|s| !s.is_empty()) { item.name = s.chars().take(256).collect(); }
            }
        };
        if key.ends_with(".toml") {
            if let Ok(t) = text.parse::<toml::Table>() {
                if let Some(m) = t.get("mods").and_then(|v| v.get(0)) {
                    identify(m.get("modId").and_then(|v| v.as_str()), m.get("displayName").and_then(|v| v.as_str()));
                }
            }
        } else if let Ok(v) = serde_json::from_str::<Value>(&text) {
            match key {
                "fabric.mod.json" => identify(v["id"].as_str(), v["name"].as_str()),
                "quilt.mod.json" => identify(v["quilt_loader"]["id"].as_str(), v["quilt_loader"]["metadata"]["name"].as_str()),
                _ => {
                    let m = v.get(0).or_else(|| v["modList"].get(0)).unwrap_or(&v);
                    identify(m["modid"].as_str(), m["name"].as_str());
                }
            }
        }
    }
    Ok(if item.loaders.is_empty() { Kind::UnknownJar } else { Kind::Mod })
}

fn classify(path: &Path, item: &mut Dropped) -> Check<Kind> {
    let meta = fs::metadata(path).map_err(|_| "missing")?;
    if !meta.is_file() { return Err("folder"); }
    item.size = meta.len();
    if !safepath::name_ok(&item.filename) { return Err("invalid"); }
    let name = item.filename.to_ascii_lowercase();
    let is_jar = name.ends_with(".jar");
    let mr = name.ends_with(".mrpack");
    if !is_jar && !mr && !name.ends_with(".zip") { return Err("unsupported"); }
    if is_jar && item.size > MAX_JAR { return Err("limit"); }
    let file = File::open(path).map_err(|_| "missing")?;
    let mut zip = ZipArchive::new(file).map_err(|_| "broken")?;
    if zip.len() > MAX_ENTRIES { return Err("limit"); }
    if is_jar { return jar(&mut zip, item); }
    let has = |key| zip.index_for_name(key).is_some();
    if mr || has("modrinth.index.json") || has("mcbbs.packmeta") || has("manifest.json") {
        match Modpack::open(path) {
            Ok(pack) => {
                if !pack.info.name.is_empty() { item.name = pack.info.name.chars().take(256).collect(); }
                item.loaders.extend(pack.info.loader);
                return Ok(Kind::Modpack);
            }
            Err(_) if mr || has("modrinth.index.json") || has("mcbbs.packmeta") => return Err("broken"),
            Err(_) => {} // 别的 zip 也可能带有同名 manifest.json。
        }
    }
    if zip.file_names().any(|n| n == "level.dat" || n.ends_with("/level.dat")) { return Ok(Kind::World); }
    let pack = has("pack.mcmeta");
    if pack && zip.file_names().any(|n| n.starts_with("data/")) && !zip.file_names().any(|n| n.starts_with("assets/")) {
        return Ok(Kind::Datapack);
    }
    if zip.file_names().any(|n| n.starts_with("shaders/") || n.split_once('/').is_some_and(|(_, rest)| rest.starts_with("shaders/"))) {
        return Ok(Kind::Shader);
    }
    if pack { return Ok(Kind::Resourcepack); }
    Err("unsupported")
}

fn describe(path: &Path, filename: String) -> Dropped {
    let mut item = Dropped {
        path: path.into(), name: filename.clone(), filename, size: 0, kind: Kind::Unsupported, mod_id: None, loaders: vec![],
        issue: None, compat: None, replaces: vec![], installed: false, hash: String::new(),
    };
    match classify(path, &mut item) {
        Ok(kind) => {
            item.kind = kind;
            item.issue = match kind {
                Kind::World => Some("world"), Kind::Datapack => Some("datapack"), Kind::Installer => Some("installer"),
                Kind::UnknownJar => Some("unknownJar"), Kind::Shader => Some("shader"), _ => None,
            };
        }
        Err(issue) => item.issue = Some(issue),
    }
    item
}

fn filename(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn check_cancel(token: &CancelToken) -> Result<()> {
    if token.is_cancelled() { Err(cancel::error()) } else { Ok(()) }
}

// 边复制边核对预览时的内容，不继承源文件的只读属性。
fn digest(path: &Path, mut output: impl Write, token: &CancelToken) -> Result<String> {
    let mut input = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        check_cancel(token)?;
        let n = input.read(&mut buf)?;
        if n == 0 { break; }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

type Installed = HashMap<String, Vec<String>>;

fn installed_mods(dir: &Path, token: &CancelToken) -> Result<Installed> {
    let mut ids = Installed::new();
    for file in local::scan(dir, ResourceKind::Mod) {
        check_cancel(token)?;
        let Ok(path) = local::safe_path(dir, &file.filename) else { continue };
        if safepath::no_links(dir, &path).is_err() { continue; }
        let name = file.filename.trim_end_matches(".disabled");
        let item = describe(&path, name.into());
        if let (Kind::Mod | Kind::Optifine, Some(id)) = (item.kind, item.mod_id) {
            ids.entry(id).or_default().push(file.filename);
        }
    }
    Ok(ids)
}

fn plan(item: &mut Dropped, dir: &Path, ids: &mut Option<Installed>, token: &CancelToken) -> Result<()> {
    let dest = local::safe_path(dir, &item.filename)?;
    safepath::no_links(dir, &dest)?;
    if dest.try_exists()? {
        if !dest.is_file() { return Err(Error::Other("同名目标不是普通文件".into())); }
        if digest(&dest, std::io::sink(), token)? == item.hash {
            item.installed = true;
            return Ok(());
        }
        item.replaces.push(item.filename.clone());
    }
    let disabled = format!("{}.disabled", item.filename);
    if safepath::name_ok(&disabled) && dir.join(&disabled).is_file() { item.replaces.push(disabled); }
    if let Some(id) = &item.mod_id {
        if ids.is_none() { *ids = Some(installed_mods(dir, token)?); }
        if let Some(old) = ids.as_ref().and_then(|m| m.get(id)) { item.replaces.extend(old.iter().cloned()); }
    }
    item.replaces.sort();
    item.replaces.dedup();
    for old in &item.replaces { safepath::no_links(dir, &local::safe_path(dir, old)?)?; }
    Ok(())
}

fn blocked(kind: Kind, loader: Option<LoaderKind>) -> Option<&'static str> {
    if kind.resource() == Some(ResourceKind::Mod) && loader.is_none() { return Some("vanilla"); }
    if kind == Kind::Optifine && loader != Some(LoaderKind::Forge) { return Some("forge"); }
    None
}

pub fn inspect(paths: Vec<PathBuf>, target: Option<(&Path, &GameEnv, Option<&RuntimeJar>)>) -> Vec<Dropped> {
    let mut ids = None;
    let token = CancelToken::default();
    paths.into_iter().map(|path| {
        let mut item = describe(&path, filename(&path));
        let (Some((root, env, runtime)), Some(kind)) = (target, item.kind.resource()) else { return item };
        if let Some(issue) = blocked(item.kind, env.loader) {
            item.issue = Some(issue);
            return item;
        }
        if kind == ResourceKind::Mod && item.kind != Kind::Optifine {
            item.compat = Some(check_jar(&path, env, runtime));
        }
        let mut prepare = || -> Result<()> {
            let dir = resolve_dir(&root.join(kind.folder()))?;
            item.hash = digest(&path, std::io::sink(), &token)?;
            plan(&mut item, &dir, &mut ids, &token)
        };
        if prepare().is_err() {
            item.hash.clear();
            item.issue = Some("unreadable");
        }
        item
    }).collect()
}

fn changed() -> Error {
    Error::coded("resource.dropChanged", &[], "文件或替换清单已变化，请重新拖入确认")
}

struct Group {
    dir: PathBuf,
    stage: Staging,
    items: Vec<(Dropped, Selection, PathBuf)>,
}

fn stage(root: &Path, items: Vec<Selection>, token: &CancelToken, progress: ProgressFn) -> Result<Vec<Group>> {
    let mut groups: Vec<Group> = vec![];
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    let total_files = items.len();
    for (i, selection) in items.into_iter().enumerate() {
        check_cancel(token)?;
        let name = filename(&selection.path);
        let kind = selection.kind.resource().ok_or_else(changed)?;
        let dir = resolve_dir(&root.join(kind.folder()))?;
        local::safe_path(&dir, &name)?;
        if !names.insert((dir.clone(), name.to_lowercase())) {
            return Err(Error::coded("resource.duplicate", &[("name", &name)], format!("安装计划中有重名文件「{name}」，请分开安装")));
        }
        let group = if let Some(g) = groups.iter_mut().find(|g| g.dir == dir) { g } else {
            let parent = dir.parent().ok_or_else(changed)?;
            safepath::no_links(parent, &dir)?;
            let stage = Staging::create(parent)?;
            groups.push(Group { dir, stage, items: vec![] });
            groups.last_mut().unwrap()
        };
        let ready = group.stage.path.join(i.to_string());
        safepath::no_links(&group.stage.path, &ready)?;
        if !selection.path.is_file() { return Err(changed()); }
        let hash = digest(&selection.path, File::create_new(&ready)?, token)?;
        let mut item = describe(&ready, name);
        if item.kind != selection.kind || hash != selection.hash || (item.kind == Kind::UnknownJar && !selection.allow_unknown) {
            return Err(changed());
        }
        if let Some(id) = &item.mod_id {
            if !ids.insert(id.clone()) {
                return Err(Error::coded("resource.dropDuplicate", &[("id", id)], format!("同一批里有多个 {id}，请只选一个版本")));
            }
        }
        item.hash = hash;
        group.items.push((item, selection, ready));
        progress(Progress { total_files, finished_files: i + 1, ..Default::default() });
    }
    Ok(groups)
}

type Batch = Vec<(PathBuf, Staging, Changes)>;

fn prepare_swap(groups: Vec<Group>, loader: Option<LoaderKind>, token: &CancelToken) -> Result<(Batch, DownloadReport)> {
    let mut batch = vec![];
    let mut report = DownloadReport::default();
    let sources = groups.iter().flat_map(|g| &g.items).map(|(_, s, _)| s.path.canonicalize()).collect::<std::io::Result<HashSet<_>>>()?;
    for Group { dir, stage, items } in groups {
        let parent = dir.parent().ok_or_else(changed)?;
        safepath::no_links(parent, &dir)?;
        safepath::no_links(parent, &stage.path.join("old"))?;
        let mut ids = None;
        let mut changes = Changes { old: vec![], new: vec![] };
        for (mut item, selection, ready) in items {
            check_cancel(token)?;
            if blocked(item.kind, loader).is_some() { return Err(changed()); }
            safepath::no_links(&stage.path, &ready)?;
            plan(&mut item, &dir, &mut ids, token)?;
            report.total += 1;
            if item.installed {
                report.skipped += 1;
                continue;
            }
            if item.replaces != selection.replaces { return Err(changed()); }
            for old in &item.replaces {
                if sources.contains(&local::safe_path(&dir, old)?.canonicalize()?) { return Err(changed()); }
            }
            changes.old.extend(item.replaces);
            changes.new.push((item.filename, ready));
            report.downloaded += 1;
        }
        changes.old.sort();
        changes.old.dedup();
        if !changes.new.is_empty() { batch.push((dir, stage, changes)); }
    }
    Ok((batch, report))
}

pub async fn install<G, F>(root: PathBuf, loader: Option<LoaderKind>, items: Vec<Selection>, progress: ProgressFn, maintain: impl Fn() -> F) -> Result<DownloadReport>
where
    G: Send + 'static,
    F: Future<Output = Result<G>>,
{
    if items.iter().any(|s| !s.replaces.is_empty()) { drop(maintain().await?); }
    let token = cancel::current().unwrap_or_default();
    let groups = tokio::task::spawn_blocking(move || stage(&root, items, &token, progress)).await
        .map_err(|e| Error::Other(format!("暂存文件失败：{e}")))??;
    let lock = swap_lock().await?;
    let token = cancel::current().unwrap_or_default();
    let (batch, report) = tokio::task::spawn_blocking(move || prepare_swap(groups, loader, &token)).await
        .map_err(|e| Error::Other(format!("核对替换清单失败：{e}")))??;
    cancel::check()?;
    // 和在线安装一致：只新增文件不占用游戏，替换则要挡住启动，直到换入或回滚完成。
    let guard = if batch.iter().any(|(_, _, c)| !c.old.is_empty()) { Some(maintain().await?) } else { None };
    let token = cancel::current().unwrap_or_default();
    let backups = batch.iter().map(|(_, s, _)| s.path.join("old").display().to_string()).collect::<Vec<_>>().join("、");
    tokio::task::spawn_blocking(move || {
        let (_guard, _lock) = (guard, lock);
        check_cancel(&token)?;
        swap_batch(batch)
    }).await.map_err(|e| Error::coded("resource.rollback", &[("name", &e), ("path", &backups)],
        format!("替换任务意外中断：{e}。请检查资源目录，未恢复的旧文件保留在 {backups}")))??;
    Ok(report)
}

#[cfg(test)]
mod tests;
