//! 依赖解析：从选中的版本出发，递归找出必需的前置，生成安装计划；确认后再下载。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::compat::{check_jar, mod_ids, CompatReport, CompatStatus, GameEnv, RuntimeJar};
use super::{best_version, health, local, DepKind, ResFile, ResourceApi, ResourceKind, ResourceSource, ResourceVersion};
use crate::engine::download::{DownloadTask, Downloader, ProgressFn};
use crate::engine::loader::LoaderKind;
use crate::engine::{cancel, Error, Result};

pub(super) mod transaction;
pub use transaction::{execute, execute_guarded};
pub(crate) use transaction::{cache_locks, check_cache_path};

/// 安装到哪里、按什么条件挑前置版本
#[derive(Debug, Clone)]
pub struct Target {
    pub dir: PathBuf,
    pub kind: ResourceKind,
    pub game_version: Option<String>,
    pub loader: Option<LoaderKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub source: ResourceSource,
    pub project_id: String,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub file: ResFile,
    /// 作为谁的前置被拉进来；None 表示用户选中的本体
    pub required_by: Option<String>,
    /// 会被替换掉的旧文件（同一项目的旧版本）
    pub replaces: Vec<String>,
    /// 下载时做的兼容性检查结果
    #[serde(default)]
    pub compat: Option<CompatReport>,
    /// 自动换版本之类的说明
    #[serde(default)]
    pub note: Option<String>,
    /// 用户选的版本不兼容时，推荐的兼容版本
    #[serde(default)]
    pub alternative: Option<ResourceVersion>,
    /// 共享前置的问题要告诉所有依赖它的本体，按原文件名对应到选择列表。
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub incompatible: Vec<String>,
    #[serde(default)]
    pub unresolved: Vec<String>,
}

/// 下载时检查兼容性需要的东西
pub struct Checker {
    pub env: GameEnv,
    pub runtime: Option<Arc<RuntimeJar>>,
    /// 检查时先下载到这里，确认安装时直接复制过去
    pub cache_dir: PathBuf,
    pub downloader: Downloader,
}

pub fn cache_path(cache_dir: &std::path::Path, file: &ResFile) -> PathBuf {
    let name = file.filename.strip_suffix(".disabled").unwrap_or(&file.filename);
    let hash = file.sha1.as_deref().unwrap_or_default().to_ascii_lowercase();
    if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        let key = format!("{hash}-{name}");
        if key.len() > 250 || key.to_ascii_lowercase().ends_with(".part") {
            return cache_dir.join(hash);
        }
        return local::safe_path(cache_dir, &key).unwrap_or_else(|_| cache_dir.join(hash));
    }
    cache_dir.join(uuid::Uuid::new_v4().simple().to_string())
}

type Checked = (CompatReport, Vec<String>, Vec<health::Mod>);

fn unknown() -> Checked {
    (CompatReport { status: CompatStatus::Unknown, problems: vec![], notes: vec!["下载失败，没能检查兼容性".into()] }, vec![], vec![])
}

struct CheckFile {
    path: PathBuf,
    temporary: bool,
}

impl Drop for CheckFile {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(self.path.with_extension("part"));
        }
    }
}

async fn check_files(c: &Checker, files: &[&ResFile], progress: ProgressFn, repair: bool) -> Result<Vec<Checked>> {
    let mut tasks = Vec::new();
    let mut paths = Vec::new();
    for file in files {
        cancel::check()?;
        local::safe_path(&c.cache_dir, &file.filename)?;
        let path = cache_path(&c.cache_dir, file);
        transaction::check_cache_path(&c.cache_dir, &path)?;
        tasks.push(DownloadTask { url: file.url.clone(), path: path.clone(), sha1: file.sha1.clone(), size: (file.size > 0).then_some(file.size) });
        paths.push(CheckFile { path, temporary: file.sha1.is_none() });
    }
    let _locks = transaction::cache_locks(tasks.iter().map(|t| t.path.clone()).collect()).await?;
    let report = c.downloader.download_all(tasks, progress).await;
    cancel::check()?;
    if repair && !report.failed.is_empty() {
        return Err(Error::coded("resource.precheck", &[], "前置模组下载失败，无法预检，请重试"));
    }
    // 失败时缓存里可能还有校验没过的旧文件；这轮不读它，正式安装时再试。
    let failed: HashSet<_> = report.failed.into_iter().map(|f| f.path).collect();
    let mut results = Vec::new();
    for file in paths {
        cancel::check()?;
        if failed.contains(&file.path.display().to_string()) {
            results.push(unknown());
            continue;
        }
        let (env, rt) = (c.env.clone(), c.runtime.clone());
        let checked = tokio::task::spawn_blocking(move || {
            let mods = if repair { health::top_mods(&file.path, &env).unwrap_or_default() } else { vec![] };
            let ids = if repair { mods.iter().map(|m| m.id.clone()).collect() } else { mod_ids(&file.path) };
            (check_jar(&file.path, &env, rt.as_deref()), ids, mods)
        }).await.unwrap_or_else(|_| unknown());
        results.push(checked);
    }
    cancel::check()?;
    Ok(results)
}

async fn check_file(c: &Checker, file: &ResFile, repair: Option<&Repair>) -> Result<Checked> {
    let progress = repair.map(|r| r.progress.clone()).unwrap_or_else(|| Arc::new(|_| {}));
    Ok(check_files(c, &[file], progress, repair.is_some()).await?.pop().unwrap_or_else(unknown))
}

/// 同一个项目里找第一个能通过检查的版本（新的在前，测试版也算），最多试 6 个
async fn find_compatible(api: &ResourceApi, c: &Checker, target: &Target, original: &ResourceVersion, repair: Option<&Repair>, rejected: &[String]) -> Option<(ResourceVersion, Checked)> {
    let list = metadata(api.versions(original.source, &original.project_id, ResourceKind::Mod, target.game_version.as_deref(), target.loader)).await.ok()?.ok()?;
    try_versions(c, list, original, repair, rejected).await
}

async fn try_versions(c: &Checker, mut list: Vec<ResourceVersion>, original: &ResourceVersion, repair: Option<&Repair>, rejected: &[String]) -> Option<(ResourceVersion, Checked)> {
    if repair.is_some() { list.sort_by(|a, b| b.published.cmp(&a.published)); }
    for v in list.into_iter().filter(|v| v.id != original.id && v.project_id == original.project_id && v.file.is_some()).take(6) {
        cancel::check().ok()?;
        let Ok(checked) = check_file(c, v.file.as_ref()?, repair).await else { continue };
        if checked.0.status != CompatStatus::Ok { continue; }
        if let Some(r) = repair {
            let fits = r.local.constraints.matches(&checked.2);
            if fits == Some(false) || (!rejected.is_empty() && (fits.is_none() || !checked.1.iter().any(|id| rejected.contains(id)))) { continue; }
        }
        return Some((v, checked));
    }
    None
}

fn type_hint(release_type: &str) -> &'static str {
    match release_type {
        "beta" => "（测试版）",
        "alpha" => "（开发版）",
        _ => "",
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    pub items: Vec<PlanItem>,
    /// 已经装好的前置
    pub already_installed: Vec<String>,
    /// 找不到兼容版本的前置
    pub unresolved: Vec<String>,
    /// 可选前置（不自动安装，只提示）
    pub optional: Vec<String>,
    /// 已安装且与新模组冲突的
    pub incompatible: Vec<String>,
    #[serde(default)]
    pub unknown_files: Vec<String>,
    #[serde(default)]
    pub dependencies_only: bool,
    /// 按哪个文件夹算的：确认期间换了游戏目录，就不能照旧计划去改另一边的同名版本
    #[serde(default)]
    pub dir: String,
}

impl InstallPlan {
    pub fn check_dir(&self, dir: &std::path::Path) -> Result<()> {
        if !self.dir.is_empty() && self.dir != dir.to_string_lossy() {
            return Err(Error::coded("resource.dirChanged", &[], "游戏目录已经换了，这次没有安装。请重新操作。"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRoot {
    pub resource: ResourceVersion,
    pub filename: String,
    pub enabled: bool,
}

struct Root {
    resource: ResourceVersion,
    old: Vec<String>,
    disabled: bool,
    checked: Option<Checked>,
}

pub async fn plan(api: &ResourceApi, target: &Target, root: ResourceVersion, checker: Option<&Checker>) -> Result<InstallPlan> {
    plan_roots(api, target, vec![Root { resource: root, old: vec![], disabled: false, checked: None }], checker, None).await
}

fn merge_updates(target: &Target, updates: Vec<UpdateRoot>) -> Result<Vec<Root>> {
    let mut roots: Vec<Root> = Vec::new();
    let mut indices = HashMap::new();
    for u in updates {
        cancel::check()?;
        local::safe_path(&target.dir, &u.filename)?;
        let file = u.resource.file.as_ref().ok_or_else(|| Error::Other(format!("「{}」没有可下载的更新文件，请重新检查更新", u.filename)))?;
        local::safe_path(&target.dir, &file.filename)?;
        let key = (u.resource.source, u.resource.project_id.clone(), u.resource.id.clone());
        let index = *indices.entry(key).or_insert_with(|| {
            roots.push(Root { resource: u.resource, old: vec![], disabled: true, checked: None });
            roots.len() - 1
        });
        let root = &mut roots[index];
        root.disabled &= !u.enabled;
        if !root.old.contains(&u.filename) {
            root.old.push(u.filename);
        }
    }
    Ok(roots)
}

pub async fn update_plan(api: &ResourceApi, target: &Target, updates: Vec<UpdateRoot>, checker: &Checker, progress: ProgressFn) -> Result<InstallPlan> {
    let mut roots = merge_updates(target, updates)?;
    let files: Vec<_> = roots.iter().filter_map(|r| r.resource.file.as_ref()).collect();
    let checked = check_files(checker, &files, progress, false).await?;
    for (root, result) in roots.iter_mut().zip(checked) {
        root.checked = Some(result);
    }
    plan_roots(api, target, roots, Some(checker), None).await
}

struct Repair {
    progress: ProgressFn,
    local: RepairLocal,
    candidates: HashMap<(ResourceSource, String), (Vec<String>, bool)>,
}

impl Repair {
    fn deduplicate(&self, items: &mut Vec<PlanItem>) {
        let candidate = |item: &PlanItem| self.candidates.get(&(item.source, item.project_id.clone()));
        items.sort_by_key(|i| !candidate(i).is_some_and(|c| c.1));
        let (mut hashes, mut ids) = (HashSet::new(), HashSet::new());
        items.retain(|item| {
            let hash = item.file.sha1.as_deref().filter(|h| !h.is_empty()).map(str::to_ascii_lowercase);
            let primary = candidate(item).map(|c| c.0.as_slice()).unwrap_or_default();
            if hash.as_ref().is_some_and(|h| hashes.contains(h)) || provided_by_installed(primary, &ids) { return false; }
            hashes.extend(hash);
            ids.extend(primary.iter().cloned());
            true
        });
    }
}

#[derive(Default)]
struct RepairLocal {
    constraints: health::Constraints,
    installed: Vec<local::LocalResource>,
    provided: HashSet<String>,
    filenames: HashSet<String>,
}

async fn repair_inputs(target: &Target, filenames: &[String], env: GameEnv) -> Result<(Vec<local::LocalResource>, RepairLocal)> {
    let dir = target.dir.clone();
    let token = cancel::current();
    let local = tokio::task::spawn_blocking(move || {
        let mut local = RepairLocal::default();
        for file in local::scan(&dir, ResourceKind::Mod) {
            if token.as_ref().is_some_and(|t| t.is_cancelled()) { break; }
            // 不参与加载的文件也不能被同名下载覆盖。
            local.filenames.insert(file.filename.to_ascii_lowercase());
            if !file.enabled || !local::visible_mod(&file.filename, env.loader) { continue; }
            let Ok(path) = local::safe_path(&dir, &file.filename) else { continue };
            if let Some(mods) = health::top_mods(&path, &env) {
                if mods.is_empty() { continue; }
                for m in &mods {
                    local.provided.insert(m.id.clone());
                    local.provided.extend(m.aliases.iter().map(|(id, _)| id.clone()));
                }
                local.constraints.add(mods);
            } else {
                local.provided.extend(mod_ids(&path));
            }
            local.installed.push(file);
        }
        local
    }).await.map_err(|_| Error::coded("resource.health", &[], "模组体检中断，请重试"))?;
    cancel::check()?;
    let names: HashSet<_> = filenames.iter().collect();
    let roots = local.installed.iter().filter(|f| names.contains(&f.filename)).cloned().collect();
    Ok((roots, local))
}

pub async fn fix_plan(api: &ResourceApi, target: &Target, filenames: &[String], checker: &Checker, progress: ProgressFn) -> Result<InstallPlan> {
    let (files, local) = repair_inputs(target, filenames, checker.env.clone()).await?;
    let found = metadata(local::current_versions(api, &target.dir, &files)).await??;
    let repair = Repair { progress, local, candidates: HashMap::new() };
    let unknown_files = filenames.iter().filter(|n| !found.contains_key(*n)).cloned().collect();
    let roots = found.into_iter().map(|(name, resource)| Root { resource, old: vec![name], disabled: false, checked: None }).collect();
    let mut plan = plan_roots(api, target, roots, Some(checker), Some(repair)).await?;
    plan.unknown_files = unknown_files;
    plan.dependencies_only = true;
    Ok(plan)
}

fn only_dependencies(plan: &mut InstallPlan) {
    plan.items.retain(|item| item.required_by.is_some());
    for item in &mut plan.items { item.replaces.clear(); }
}

// 元数据请求没有下载器的取消监听，等平台响应时也要能停。
async fn metadata<T>(future: impl std::future::Future<Output = T>) -> Result<T> {
    match cancel::current() {
        Some(token) => tokio::select! {
            _ = token.cancelled() => Err(cancel::error()),
            value = future => Ok(value),
        },
        None => Ok(future.await),
    }
}

async fn plan_roots(api: &ResourceApi, target: &Target, roots: Vec<Root>, checker: Option<&Checker>, mut repair: Option<Repair>) -> Result<InstallPlan> {
    cancel::check()?;

    let mut groups: HashMap<ResourceSource, Vec<Root>> = HashMap::new();
    for root in roots {
        groups.entry(root.resource.source).or_default().push(root);
    }
    let (list, provided) = if let Some(r) = &mut repair {
        (std::mem::take(&mut r.local.installed), std::mem::take(&mut r.local.provided))
    } else {
        let mut list = local::scan(&target.dir, target.kind);
        if target.kind == ResourceKind::Mod { list.retain(|r| local::visible_mod(&r.filename, target.loader)); }
        let provided = if !groups.is_empty() && target.kind == ResourceKind::Mod && checker.is_some() {
            enabled_mod_ids(target, &list).await?
        } else { HashSet::new() };
        (list, provided)
    };
    let mut plan = InstallPlan { dir: target.dir.to_string_lossy().into_owned(), ..Default::default() };
    for source in [ResourceSource::Modrinth, ResourceSource::CurseForge] {
        cancel::check()?;
        let Some(roots) = groups.remove(&source) else { continue };
        let installed = match source {
            ResourceSource::Modrinth => metadata(local::installed_modrinth(&api.client, &target.dir, &list)).await?,
            ResourceSource::CurseForge => metadata(local::installed_curseforge(api, &target.dir, &list)).await?,
        };
        let mut group = plan_source(api, target, roots, checker, installed, &provided, repair.as_mut()).await?;
        if let Some(r) = &repair {
            only_dependencies(&mut group);
            group.items.retain(|i| !r.local.filenames.contains(&i.file.filename.to_ascii_lowercase()));
        }
        metadata(fill_titles(api, source, &mut group)).await?;
        plan.items.extend(group.items);
        plan.already_installed.extend(group.already_installed);
        plan.unresolved.extend(group.unresolved);
        plan.optional.extend(group.optional);
        plan.incompatible.extend(group.incompatible);
    }
    cancel::check()?;
    if let Some(repair) = repair { repair.deduplicate(&mut plan.items); }
    transaction::validate(&target.dir, &plan)?;
    Ok(plan)
}

async fn enabled_mod_ids(target: &Target, list: &[local::LocalResource]) -> Result<HashSet<String>> {
    let paths: Vec<_> = list.iter().filter(|r| r.enabled && r.size > 0 && local::visible_mod(&r.filename, target.loader))
        .filter_map(|r| local::safe_path(&target.dir, &r.filename).ok()).collect();
    let token = cancel::current();
    let ids = tokio::task::spawn_blocking(move || {
        let mut ids = HashSet::new();
        for path in paths {
            if token.as_ref().is_some_and(|t| t.is_cancelled()) {
                break;
            }
            ids.extend(mod_ids(&path));
        }
        ids
    }).await.unwrap_or_default();
    cancel::check()?;
    Ok(ids)
}

fn provided_by_installed(ids: &[String], provided: &HashSet<String>) -> bool {
    ids.iter().any(|id| provided.contains(id))
}

// 图建完后再从每个本体往下标记，后遇到的共享前置、环也不会漏报。
fn mark_roots(items: &mut [PlanItem], edges: &HashMap<String, Vec<String>>, roots: &[(String, String)]) {
    for (id, filename) in roots {
        let mut pending = vec![id.as_str()];
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                pending.extend(edges.get(id).into_iter().flatten().map(String::as_str));
            }
        }
        for item in items.iter_mut().filter(|i| seen.contains(i.project_id.as_str())) {
            item.roots.push(filename.clone());
        }
    }
}

async fn plan_source(
    api: &ResourceApi,
    target: &Target,
    roots: Vec<Root>,
    checker: Option<&Checker>,
    installed: HashMap<String, Vec<String>>,
    provided: &HashSet<String>,
    mut repair: Option<&mut Repair>,
) -> Result<InstallPlan> {
    let source = roots[0].resource.source;
    let mut plan = InstallPlan::default();
    let mut seen = HashSet::new();
    let mut queue: VecDeque<(Root, Option<String>)> = VecDeque::new();
    let mut selected = Vec::new();
    let mut enabled_roots = HashSet::new();
    for root in roots {
        let id = root.resource.project_id.clone();
        seen.insert(id.clone());
        if !root.disabled {
            enabled_roots.insert(id.clone());
        }
        selected.extend(root.old.iter().map(|old| (id.clone(), old.clone())));
        queue.push_back((root, None));
    }
    let root_ids = seen.clone();
    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    let mut missing = HashSet::new();
    while let Some((root, parent)) = queue.pop_front() {
        cancel::check()?;
        let mut v = root.resource;
        // 已安装的本体只作为依赖图入口，不要求下载地址，也不对它挑替代版本。
        let installed_root = repair.is_some() && parent.is_none();
        let mut file = match (&v.file, installed_root) {
            (_, true) => ResFile { filename: root.old[0].clone(), url: String::new(), sha1: None, size: 0 },
            (Some(file), false) => file.clone(),
            (None, false) => { missing.insert(v.project_id); continue; }
        };
        let path = local::safe_path(&target.dir, &file.filename)?;
        if parent.is_some() && !file.filename.ends_with(".disabled") && path.is_file() {
            plan.already_installed.push(v.project_id);
            continue;
        }
        let (mut compat, mut note, mut alternative) = (None, None, None);
        if let (Some(c), ResourceKind::Mod, false) = (checker, target.kind, installed_root) {
            let (mut report, mut ids, mut mods) = match root.checked {
                Some(checked) => checked,
                None => check_file(c, &file, repair.as_deref()).await?,
            };
            if parent.is_some() && provided_by_installed(&ids, provided) {
                plan.already_installed.push(v.project_id);
                continue;
            }
            let mismatch = repair.as_ref().is_some_and(|r| r.local.constraints.matches(&mods) == Some(false));
            if report.status == CompatStatus::Problem || mismatch {
                let rejected = if mismatch { ids.as_slice() } else { &[] };
                if let Some((alt, (alt_report, alt_ids, alt_mods))) = find_compatible(api, c, target, &v, repair.as_deref(), rejected).await {
                    if parent.is_some() {
                        if provided_by_installed(&alt_ids, provided) {
                            plan.already_installed.push(v.project_id);
                            continue;
                        }
                        if !mismatch {
                            note = Some(format!("原定的 {} 不兼容（{}），已自动换成 {}{}", v.version_number,
                                report.problems.first().map(String::as_str).unwrap_or("未通过检查"), alt.version_number, type_hint(&alt.release_type)));
                        }
                        file = alt.file.clone().expect("候选版本都有文件");
                        v = alt;
                        report = alt_report;
                        ids = alt_ids;
                        mods = alt_mods;
                    } else {
                        alternative = Some(alt);
                    }
                } else if mismatch {
                    missing.insert(v.project_id);
                    continue;
                }
            }
            if let Some(r) = repair.as_deref_mut() {
                r.candidates.insert((source, v.project_id.clone()), (ids, r.local.constraints.matches(&mods) == Some(true)));
            }
            compat = Some(report);
        }
        if root.disabled && !file.filename.ends_with(".disabled") {
            file.filename.push_str(".disabled");
        }
        let replaces = if root.old.is_empty() {
            installed.get(&v.project_id).into_iter().flatten().filter(|f| **f != file.filename).cloned().collect()
        } else {
            root.old
        };
        let mut item = PlanItem {
            source, project_id: v.project_id.clone(), title: v.project_id.clone(), version_id: v.id.clone(), version_number: v.version_number.clone(),
            file, required_by: parent, replaces, compat, note, alternative, roots: vec![], incompatible: vec![], unresolved: vec![],
        };
        for dep in &v.dependencies {
            cancel::check()?;
            let (project_id, pinned) = if dep.project_id.is_empty() {
                let Some(vid) = &dep.version_id else { continue };
                match metadata(api.version(source, "", vid)).await? {
                    Ok(dv) => (dv.project_id.clone(), Some(dv)),
                    Err(_) => {
                        if dep.kind == DepKind::Required {
                            item.unresolved.push(vid.clone());
                        }
                        continue;
                    }
                }
            } else {
                (dep.project_id.clone(), None)
            };
            // 本体自己是禁用的：前置跟着一起禁用很正常，在就算有；也谈不上和别的模组冲突
            let present = if root.disabled {
                root_ids.contains(&project_id) || installed.contains_key(&project_id)
            } else {
                enabled_roots.contains(&project_id) || installed.get(&project_id).is_some_and(|files| files.iter().any(|f| !f.ends_with(".disabled")))
            };
            match dep.kind {
                DepKind::Optional if !present => plan.optional.push(project_id),
                DepKind::Incompatible if present && !root.disabled => item.incompatible.push(project_id),
                DepKind::Required if present && root_ids.contains(&project_id) => continue,
                DepKind::Required if present => plan.already_installed.push(project_id),
                DepKind::Required if root_ids.contains(&project_id) => item.unresolved.push(project_id),
                DepKind::Required => {
                    edges.entry(v.project_id.clone()).or_default().push(project_id.clone());
                    if !seen.insert(project_id.clone()) {
                        continue;
                    }
                    let resolved = match (pinned, &dep.version_id) {
                        (Some(dv), _) => Some(dv),
                        (None, Some(vid)) => metadata(api.version(source, &project_id, vid)).await?.ok(),
                        (None, None) => metadata(api.versions(source, &project_id, ResourceKind::Mod, target.game_version.as_deref(), target.loader))
                            .await?.ok().and_then(|list| best_version(&list).cloned()),
                    };
                    if let Some(resource) = resolved {
                        queue.push_back((Root { resource, old: vec![], disabled: false, checked: None }, Some(v.project_id.clone())));
                    } else {
                        missing.insert(project_id);
                    }
                }
                _ => {}
            }
        }
        plan.items.push(item);
    }
    cancel::check()?;
    mark_roots(&mut plan.items, &edges, &selected);
    for item in &mut plan.items {
        item.unresolved.extend(edges.get(&item.project_id).into_iter().flatten().filter(|id| missing.contains(*id)).cloned());
        plan.unresolved.extend(item.unresolved.iter().cloned());
        plan.incompatible.extend(item.incompatible.iter().cloned());
    }
    plan.unresolved.extend(missing);
    Ok(plan)
}

async fn fill_titles(api: &ResourceApi, source: ResourceSource, plan: &mut InstallPlan) {
    let mut ids: Vec<String> = plan.items.iter().map(|i| i.project_id.clone()).collect();
    ids.extend(plan.already_installed.iter().chain(&plan.unresolved).chain(&plan.optional).chain(&plan.incompatible).cloned());
    ids.sort();
    ids.dedup();
    let titles = api.titles(source, &ids).await.unwrap_or_default();
    let name = |id: &String| titles.get(id).cloned().unwrap_or_else(|| id.clone());
    let names = |list: &mut Vec<String>| {
        for id in list.iter_mut() {
            *id = name(id);
        }
        list.sort();
        list.dedup();
    };
    for item in &mut plan.items {
        item.title = name(&item.project_id);
        item.required_by = item.required_by.as_ref().map(name);
        names(&mut item.incompatible);
        names(&mut item.unresolved);
    }
    names(&mut plan.already_installed);
    names(&mut plan.unresolved);
    names(&mut plan.optional);
    names(&mut plan.incompatible);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn plan_keeps_the_checked_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let target = Target { dir: tmp.path().join("mods"), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let plan = plan_roots(&api, &target, vec![], None, None).await.unwrap();
        let mut json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["dir"], target.dir.to_string_lossy().as_ref());
        plan.check_dir(&target.dir).unwrap();
        let other = tmp.path().join("other/mods");
        assert!(matches!(plan.check_dir(&other), Err(Error::Coded { key: "resource.dirChanged", .. })));
        json.as_object_mut().unwrap().remove("dir");
        serde_json::from_value::<InstallPlan>(json).unwrap().check_dir(&other).unwrap();
    }

    #[tokio::test]
    async fn repair_ignores_inactive_providers() {
        use super::super::compat::tests::zip_bytes;
        let tmp = tempfile::tempdir().unwrap();
        let target = Target { dir: tmp.path().into(), kind: ResourceKind::Mod, game_version: Some("1.21".into()), loader: Some(LoaderKind::Fabric) };
        for (file, name, text) in [
            ("wrong.jar", "META-INF/mods.toml", "[[mods]]\nmodId='wrong'"),
            ("server.jar", "fabric.mod.json", r#"{"id":"server","environment":"server"}"#),
            (".hidden.jar", "fabric.mod.json", r#"{"id":"hidden"}"#),
            ("good.jar", "fabric.mod.json", r#"{"id":"good"}"#),
        ] { std::fs::write(tmp.path().join(file), zip_bytes(vec![(name, text.as_bytes().to_vec())])).unwrap(); }
        std::fs::write(tmp.path().join("broken.jar"), b"?").unwrap();
        let env = GameEnv { mc: "1.21".into(), loader: target.loader, loader_version: None, runtime_jar: None };
        let (_, local) = repair_inputs(&target, &[], env).await.unwrap();
        let list = local.installed;
        assert_eq!(list.iter().map(|f| f.filename.as_str()).collect::<Vec<_>>(), ["broken.jar", "good.jar"]);
        assert_eq!(local.provided, HashSet::from(["good".into()]));
        assert_eq!(local.filenames.len(), 5);
        let normal = enabled_mod_ids(&target, &local::scan(&target.dir, target.kind)).await.unwrap();
        assert!(normal.contains("wrong") && normal.contains("server"));
    }

    #[tokio::test]
    async fn constraints_include_non_roots() {
        use super::super::compat::tests::zip_bytes;
        let tmp = tempfile::tempdir().unwrap();
        let target = Target { dir: tmp.path().into(), kind: ResourceKind::Mod, game_version: None, loader: Some(LoaderKind::Fabric) };
        let env = GameEnv { mc: "1.21".into(), loader: target.loader, loader_version: None, runtime_jar: None };
        for (file, range) in [("a.jar", "*"), ("b.jar", "<2"), (".c.jar", "<1"), ("d.jar.disabled", "<1")] {
            let text = format!(r#"{{"id":"{file}","depends":{{"lib":"{range}"}}}}"#);
            std::fs::write(tmp.path().join(file), zip_bytes(vec![("fabric.mod.json", text.into_bytes())])).unwrap();
        }
        let (roots, local) = repair_inputs(&target, &["a.jar".into()], env.clone()).await.unwrap();
        assert_eq!(roots.len(), 1);
        let path = tmp.path().join("lib.jar");
        for (version, fits) in [("2", false), ("1", true)] {
            let text = format!(r#"{{"id":"lib","version":"{version}"}}"#);
            std::fs::write(&path, zip_bytes(vec![("fabric.mod.json", text.into_bytes())])).unwrap();
            assert_eq!(local.constraints.matches(&health::top_mods(&path, &env).unwrap()), Some(fits));
        }
    }

    #[tokio::test]
    async fn repair_download_failure_requires_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Checker {
            cache_dir: tmp.path().into(), runtime: None,
            env: GameEnv { mc: "1.21".into(), loader: Some(LoaderKind::Fabric), loader_version: None, runtime_jar: None },
            downloader: Downloader::new(reqwest::Client::builder().no_proxy().build().unwrap(), crate::engine::mirror::Source::Official, 1),
        };
        c.downloader.retries = 1;
        let mut file = root("lib", false).resource.file.unwrap();
        file.url = "http://127.0.0.1:1/missing".into();
        assert!(check_files(&c, &[&file], Arc::new(|_| {}), true).await.is_err());
        assert_eq!(check_file(&c, &file, None).await.unwrap().0.status, CompatStatus::Unknown);
    }

    #[tokio::test]
    async fn dot_jars_are_listed_but_do_not_provide_fabric_or_quilt_mods() {
        use super::super::compat::tests::zip_bytes;
        use crate::engine::loader::LoaderKind::*;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join(".lib.jar"), zip_bytes(vec![("fabric.mod.json", br#"{"id":"lib"}"#.to_vec())])).unwrap();
        std::fs::write(dir.join("a.jar"), zip_bytes(vec![("fabric.mod.json", br#"{"id":"a","depends":{"lib":"*"}}"#.to_vec())])).unwrap();
        let list = local::scan(dir, ResourceKind::Mod);
        assert_eq!(list.len(), 2);
        for loader in [Fabric, Quilt, Forge] {
            let target = Target { dir: dir.into(), loader: Some(loader), kind: ResourceKind::Mod, game_version: None };
            let ids = enabled_mod_ids(&target, &list).await.unwrap();
            assert_eq!(ids.contains("lib"), loader == Forge);
            let r = serde_json::to_value(health::check(dir, target.loader, "1.21")).unwrap();
            if loader != Forge {
                assert_eq!(r["checked"], 1);
                assert_eq!(r["issues"][0]["kind"], "missing");
            }
        }
    }

    #[tokio::test]
    async fn repair_tries_six_newest_against_all_local_constraints() {
        use super::super::compat::tests::zip_bytes;
        use sha1::{Digest, Sha1};
        let tmp = tempfile::tempdir().unwrap();
        let c = Checker {
            cache_dir: tmp.path().into(), runtime: None,
            env: GameEnv { mc: "1.21".into(), loader: Some(LoaderKind::Fabric), loader_version: None, runtime_jar: None },
            downloader: Downloader::new(reqwest::Client::new(), crate::engine::mirror::Source::Official, 2),
        };
        let mut repair = Repair { progress: Arc::new(|_| {}), local: Default::default(), candidates: HashMap::new() };
        for (id, range) in [("a", "<2"), ("b", ">=1.5")] {
            let path = tmp.path().join(format!("{id}.jar"));
            let meta = format!(r#"{{"id":"{id}","depends":{{"lib":"{range}"}}}}"#);
            std::fs::write(&path, zip_bytes(vec![("fabric.mod.json", meta.into_bytes())])).unwrap();
            repair.local.constraints.add(health::top_mods(&path, &c.env).unwrap());
        }
        let make = |date: &str, version: &str| {
            let mut v = root("project", false).resource;
            v.id = date.into();
            v.published = date.into();
            let file = v.file.as_mut().unwrap();
            let meta = format!(r#"{{"id":"lib","version":"{version}"}}"#);
            let bytes = zip_bytes(vec![("fabric.mod.json", meta.into_bytes())]);
            file.sha1 = Some(hex::encode(Sha1::digest(&bytes)));
            file.size = bytes.len() as u64;
            std::fs::write(cache_path(&c.cache_dir, file), bytes).unwrap();
            v
        };
        let original = make("9", "2.0");
        let (_, ids, mods) = check_file(&c, original.file.as_ref().unwrap(), Some(&repair)).await.unwrap();
        assert_eq!(repair.local.constraints.matches(&mods), Some(false));
        let mut list = vec![make("1", "1.5"), make("2", "1.9"), make("3", "1.0"), original.clone()];
        assert_eq!(try_versions(&c, list.clone(), &original, Some(&repair), &ids).await.unwrap().0.id, "2");
        for date in ["4", "5", "6", "7", "8"] { list.push(make(date, "2.1")); }
        assert!(try_versions(&c, list, &original, Some(&repair), &ids).await.is_none());
    }

    #[test]
    fn repair_deduplicates_by_hash_or_primary_id_preferring_confirmed_matches() {
        let mut repair = Repair { progress: Arc::new(|_| {}), local: Default::default(), candidates: HashMap::new() };
        let mut items = Vec::new();
        for (source, project, id, hash, fits) in [
            ("modrinth", "first", "lib", "a", false), ("curseforge", "second", "lib", "b", true),
            ("modrinth", "third", "", "B", false), ("modrinth", "fourth", "other", "c", false),
        ] {
            let item: PlanItem = serde_json::from_value(serde_json::json!({
                "source":source, "projectId":project, "title":project, "versionId":"1", "versionNumber":"1",
                "file":{"filename":format!("{project}.jar"), "sha1":hash.repeat(40), "url":"", "size":1}, "replaces":[], "requiredBy":"root"
            })).unwrap();
            let ids = if id.is_empty() { vec![] } else { vec![id.into()] };
            repair.candidates.insert((item.source, project.into()), (ids, fits));
            items.push(item);
        }
        repair.deduplicate(&mut items);
        assert_eq!(items.iter().map(|i| i.project_id.as_str()).collect::<Vec<_>>(), ["second", "fourth"]);
    }

    #[test]
    fn recognizes_installed_dependency_across_loaders_and_filenames() {
        let temp = tempfile::tempdir().unwrap();
        let jar = |name: &str, entry: &str, data: &str| {
            let path = temp.path().join(name);
            let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            w.start_file(entry, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data.as_bytes()).unwrap();
            w.finish().unwrap();
            mod_ids(&path)
        };
        let installed = jar("other-platform.jar", "fabric.mod.json", r#"{"id":"library"}"#).into_iter().collect();
        for (entry, data) in [
            ("quilt.mod.json", r#"{"quilt_loader":{"id":"library"}}"#),
            ("META-INF/mods.toml", "[[mods]]\nmodId='library'"),
            ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId='extra'\n[[mods]]\nmodId='library'"),
            ("mcmod.info", r#"[{"modid":"library"}]"#),
            ("mcmod.info", r#"{"modList":[{"modid":"library"}]}"#),
        ] {
            assert!(provided_by_installed(&jar("dep.jar", entry, data), &installed), "{entry}");
        }
        let other = jar("dep.jar", "META-INF/mods.toml", "[[mods]]\nmodId='other'\n[[dependencies.other]]\nmodId='library'");
        assert!(!provided_by_installed(&other, &installed));
        assert!(!provided_by_installed(&jar("dep.jar", "fabric.mod.json", "{"), &installed));
    }

    fn root(id: &str, disabled: bool) -> Root {
        Root {
            old: vec![format!("{id}-old.jar{}", if disabled { ".disabled" } else { "" })],
            checked: None,
            disabled,
            resource: ResourceVersion {
                source: ResourceSource::CurseForge, id: id.into(), project_id: id.into(), name: id.into(), version_number: "2".into(),
                game_versions: vec![], loaders: vec![], published: String::new(), release_type: "release".into(), dependencies: vec![],
                file: Some(ResFile { filename: format!("{id}.jar"), sha1: None, size: 5, url: String::new() }),
            },
        }
    }

    #[tokio::test]
    async fn repair_never_reinstalls_roots_or_replaces_files() {
        let temp = tempfile::tempdir().unwrap();
        let target = Target { dir: temp.path().to_owned(), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let mut a = root("a", false);
        a.resource.file = None;
        a.resource.dependencies.push(crate::engine::resources::Dependency { project_id: "b".into(), version_id: None, kind: DepKind::Required });
        let progress: ProgressFn = Arc::new(|_| panic!("不应下载本体"));
        let mut repair = Repair { progress, local: Default::default(), candidates: HashMap::new() };
        let mut plan = plan_source(&api, &target, vec![a, root("b", false)], None, HashMap::new(), &HashSet::new(), Some(&mut repair)).await.unwrap();
        assert!(plan.unresolved.is_empty());
        assert_eq!(plan.items[0].file.filename, "a-old.jar");
        let mut dep = plan.items[0].clone();
        dep.required_by = Some("a".into());
        dep.file.filename = "dep.jar".into();
        plan.items.push(dep);
        only_dependencies(&mut plan);
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].file.filename, "dep.jar");
        assert!(plan.items[0].replaces.is_empty());
    }

    #[tokio::test]
    async fn duplicate_updates_merge_old_names_and_keep_only_fully_disabled_projects_disabled() {
        let temp = tempfile::tempdir().unwrap();
        let target = Target { dir: temp.path().join("mods"), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        for enabled in [false, true] {
            let second = if enabled { "a-2.jar" } else { "a-2.jar.disabled" };
            let update = |name: &str, enabled| UpdateRoot { resource: root("a", false).resource, filename: name.into(), enabled };
            let roots = merge_updates(&target, vec![update("a-1.jar.disabled", false), update(second, enabled), update(second, enabled)]).unwrap();
            let plan = plan_source(&api, &target, roots, None, HashMap::new(), &HashSet::new(), None).await.unwrap();
            assert_eq!(plan.items.len(), 1);
            let item = &plan.items[0];
            assert_eq!(item.file.filename, if enabled { "a.jar" } else { "a.jar.disabled" });
            assert_eq!(item.replaces, ["a-1.jar.disabled", second]);
            assert_eq!(item.roots, item.replaces);
        }
    }

    #[tokio::test]
    async fn disabled_files_do_not_provide_ids_but_are_still_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let target = Target { dir: temp.path().to_owned(), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let mut w = zip::ZipWriter::new(std::fs::File::create(target.dir.join("old.jar.disabled")).unwrap());
        w.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(br#"{"id":"library"}"#).unwrap();
        w.finish().unwrap();
        let ids = enabled_mod_ids(&target, &local::scan(&target.dir, target.kind)).await.unwrap();
        assert!(ids.is_empty());
        let mut a = root("1", false);
        a.old.clear();
        a.resource.dependencies.push(crate::engine::resources::Dependency { kind: DepKind::Optional, project_id: "2".into(), version_id: None });
        let installed = HashMap::from([("1".into(), vec!["old.jar.disabled".into()]), ("2".into(), vec!["dep.jar.disabled".into()])]);
        let plan = plan_source(&api, &target, vec![a], None, installed, &ids, None).await.unwrap();
        assert_eq!(plan.items[0].replaces, ["old.jar.disabled"]);
        assert_eq!(plan.optional, ["2"]);
        local::set_enabled(&target.dir, "old.jar.disabled", true).unwrap();
        let ids = enabled_mod_ids(&target, &local::scan(&target.dir, target.kind)).await.unwrap();
        assert!(ids.contains("library"));
    }

    #[tokio::test]
    async fn selected_dependency_keeps_its_disabled_target_and_conflicts_belong_to_the_right_root() {
        use crate::engine::resources::Dependency;
        let temp = tempfile::tempdir().unwrap();
        let target = Target { dir: temp.path().join("mods"), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let mut a = root("1", false);
        a.resource.dependencies = vec![
            Dependency { kind: DepKind::Required, project_id: "2".into(), version_id: None },
            Dependency { kind: DepKind::Incompatible, project_id: "3".into(), version_id: None },
            Dependency { kind: DepKind::Required, project_id: "4".into(), version_id: None },
        ];
        let installed = HashMap::from([("3".into(), vec!["conflict.jar".into()]), ("4".into(), vec!["lib.jar".into()])]);
        let plan = plan_source(&api, &target, vec![a, root("2", true)], None, installed, &HashSet::new(), None).await.unwrap();
        assert_eq!(plan.items.len(), 2);
        assert_eq!(plan.items[0].incompatible, ["3"]);
        assert_eq!(plan.items[0].unresolved, ["2"]);
        assert_eq!(plan.items[0].roots, ["1-old.jar"]);
        assert_eq!(plan.items[1].file.filename, "2.jar.disabled");
        assert_eq!(plan.items[1].replaces, ["2-old.jar.disabled"]);
        assert!(plan.items[1].incompatible.is_empty());
        assert_eq!(plan.already_installed, ["4"]);
    }

    #[tokio::test]
    async fn disabled_mod_and_its_disabled_dependency_update_together() {
        use crate::engine::resources::Dependency;
        let temp = tempfile::tempdir().unwrap();
        let target = Target { dir: temp.path().join("mods"), kind: ResourceKind::Mod, game_version: None, loader: None };
        let api = ResourceApi { client: reqwest::Client::new(), curseforge_key: None };
        let roots = |a_disabled: bool| {
            let root = |id: &str, disabled: bool, deps: &[&str]| Root {
                old: vec![format!("{id}-old.jar")],
                disabled,
                checked: None,
                resource: ResourceVersion {
                    source: ResourceSource::CurseForge, id: id.into(), project_id: id.into(), name: id.into(), version_number: "2".into(),
                    game_versions: vec![], loaders: vec![], published: String::new(), release_type: "release".into(),
                    dependencies: deps.iter().map(|d| Dependency { kind: DepKind::Required, project_id: d.to_string(), version_id: None }).collect(),
                    file: Some(ResFile { filename: format!("{id}.jar"), sha1: None, size: 5, url: String::new() }),
                },
            };
            vec![root("1", a_disabled, &["2", "3"]), root("2", true, &[])]
        };
        let installed = || HashMap::from([("3".to_string(), vec!["lib.jar.disabled".to_string()])]);
        let plan = plan_source(&api, &target, roots(true), None, installed(), &HashSet::new(), None).await.unwrap();
        assert_eq!(plan.items.len(), 2);
        assert!(plan.unresolved.is_empty(), "{:?}", plan.unresolved);
        // 本体启用而前置禁用着，才要提醒
        let mut enabled = roots(false);
        enabled[0].resource.dependencies.truncate(1);
        let plan = plan_source(&api, &target, enabled, None, installed(), &HashSet::new(), None).await.unwrap();
        assert_eq!(plan.unresolved, ["2"]);
    }

    #[test]
    fn shared_transitive_dependency_reports_both_roots_even_with_a_cycle() {
        let mut items: Vec<PlanItem> = serde_json::from_value(serde_json::json!([{
            "source":"modrinth", "projectId":"dep", "title":"dep", "versionId":"1", "versionNumber":"1",
            "file": {"filename":"dep.jar", "url":"", "size":1}, "replaces":[], "requiredBy":"middle"
        }])).unwrap();
        let edges = HashMap::from([
            ("a".into(), vec!["middle".into()]), ("b".into(), vec!["middle".into()]),
            ("middle".into(), vec!["dep".into()]), ("dep".into(), vec!["middle".into()]),
        ]);
        mark_roots(&mut items, &edges, &[("a".into(), "a.jar".into()), ("b".into(), "b.jar".into()), ("c".into(), "c.jar".into())]);
        assert_eq!(items[0].roots, ["a.jar", "b.jar"]);
    }
}
