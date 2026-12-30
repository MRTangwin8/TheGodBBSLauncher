//! 启动前只看加载器声明；下载时的字节码、Mixin 检查仍由 compat 负责。
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;
use zip::ZipArchive;

use super::{compat, local, ResourceKind};
use crate::engine::loader::LoaderKind::{self, *};

const FAB: &str = "fabric.mod.json";
const QUILT: &str = "quilt.mod.json";
const NEO: &str = "META-INF/neoforge.mods.toml";
const FORGE: &str = "META-INF/mods.toml";
const OLD: &str = "mcmod.info";
pub(super) const MANIFESTS: [&str; 5] = [FAB, QUILT, NEO, FORGE, OLD];

#[derive(Default)]
pub(super) struct Mod {
    pub id: String,
    name: String,
    version: String,
    pub aliases: Vec<(String, String)>,
    deps: Vec<Dep>,
    server: bool,
}

const MAX_DEPS: usize = 256;
const MAX_ALIASES: usize = 128;
const MAX_RANGE: usize = 512;

fn bounded(value: &str) -> String {
    if value.len() > 256 { String::new() } else { value.to_owned() }
}

fn range(value: &Value) -> Option<Value> {
    let terms = value.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(value));
    if terms.len() > 32 { return None; }
    let mut size = 0;
    for term in terms { size += term.as_str()?.len(); }
    (size <= MAX_RANGE).then(|| value.clone())
}

struct Dep {
    id: String,
    range: Value,
    maven: bool,
    breaks: bool,
}

fn id(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 128 && !s.contains(char::is_control)).then(|| s.to_ascii_lowercase())
}

fn json_mod(v: &Value, quilt: bool) -> Option<Mod> {
    let meta = if quilt { &v["quilt_loader"] } else { v };
    let mut m = Mod {
        id: id(meta["id"].as_str()?)?,
        name: bounded((if quilt { &meta["metadata"]["name"] } else { &meta["name"] }).as_str().unwrap_or_default()),
        version: bounded(meta["version"].as_str().unwrap_or_default()),
        server: v["environment"] == "server" || v["minecraft"]["environment"] == "server",
        ..Mod::default()
    };
    for alias in meta["provides"].as_array().into_iter().flatten().take(MAX_ALIASES) {
        if let Some(alias_id) = alias.as_str().or_else(|| alias["id"].as_str()).and_then(id) {
            m.aliases.push((alias_id, bounded(alias["version"].as_str().unwrap_or(&m.version))));
        }
    }
    for (key, breaks) in [("depends", false), ("breaks", true)] {
        if quilt {
            for d in meta[key].as_array().into_iter().flatten().take(MAX_DEPS - m.deps.len()) {
                // 条件依赖和多选依赖不能拆成多条硬依赖。
                if d["optional"] == true || !d["unless"].is_null() { continue; }
                let Some(id) = d.as_str().or_else(|| d["id"].as_str()).and_then(id) else { continue };
                let Some(range) = range(d.get("versions").unwrap_or(&Value::from("*"))) else { continue };
                m.deps.push(Dep { id, range, maven: false, breaks });
            }
        } else if let Some(deps) = meta[key].as_object() {
            for (name, value) in deps.iter().take(MAX_DEPS - m.deps.len()) {
                if let (Some(id), Some(range)) = (id(name), range(value)) {
                    m.deps.push(Dep { id, range, maven: false, breaks });
                }
            }
        }
    }
    Some(m)
}

fn json(text: &str) -> Option<Value> {
    // 有的模组在字符串里直接换行，加载器照样能读。
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).or_else(|_| serde_json::from_str(&text.replace(char::is_control, " "))).ok()
}

pub(super) fn manifest<R: Read + Seek>(jar: &mut ZipArchive<R>, name: &str) -> Option<Vec<Mod>> {
    let bytes = compat::read(jar, name)?;
    let text = std::str::from_utf8(&bytes).ok()?.trim_start_matches('\u{feff}');
    let mut mods = Vec::new();
    if matches!(name, FORGE | NEO) {
        let mut declared = HashSet::new();
        let t = text.parse::<toml::Table>().ok()?;
        for entry in t.get("mods")?.as_array()?.iter().take(128) {
            let raw_id = entry.get("modId")?.as_str()?;
            let Some(id_value) = id(raw_id) else { continue };
            if !declared.insert(id_value.clone()) { continue; }
            let mut m = Mod {
                id: id_value,
                name: bounded(entry.get("displayName").and_then(|n| n.as_str()).unwrap_or_default()),
                version: bounded(entry.get("version").and_then(|n| n.as_str()).unwrap_or_default()),
                ..Mod::default()
            };
            if m.version == "${file.jarVersion}" {
                m.version = compat::read(jar, "META-INF/MANIFEST.MF").and_then(|bytes| {
                    std::str::from_utf8(&bytes).ok()?.lines().take_while(|l| !l.is_empty())
                        .find_map(|l| l.strip_prefix("Implementation-Version:").map(|v| bounded(v.trim())))
                }).unwrap_or_default();
            }
            for alias in entry.get("provides").and_then(|v| v.as_array()).into_iter().flatten().take(MAX_ALIASES) {
                if let Some(alias) = alias.as_str().and_then(id) { m.aliases.push((alias, m.version.clone())); }
            }
            for d in t.get("dependencies").and_then(|t| t.get(raw_id)).and_then(|v| v.as_array()).into_iter().flatten().take(MAX_DEPS) {
                let field = |k: &str| d.get(k).and_then(|v| v.as_str());
                if field("side").is_some_and(|s| s.eq_ignore_ascii_case("SERVER")) { continue; }
                let ty = field("type").unwrap_or("required");
                let breaks = ty.eq_ignore_ascii_case("incompatible");
                let required = if name == NEO { ty.eq_ignore_ascii_case("required") } else { d.get("mandatory").and_then(|v| v.as_bool()) == Some(true) };
                if !required && !breaks { continue; }
                let Some(id) = field("modId").and_then(id) else { continue };
                let range = field("versionRange").unwrap_or("*");
                if range.len() > MAX_RANGE { continue; }
                m.deps.push(Dep { id, range: Value::from(range), maven: true, breaks });
            }
            mods.push(m);
        }
    } else {
        let v = json(text)?;
        if name == OLD {
            let list = v.as_array().or_else(|| v["modList"].as_array()).map(Vec::as_slice).unwrap_or(std::slice::from_ref(&v));
            for entry in list.iter().take(128) {
                if let Some(id) = entry["modid"].as_str().and_then(id).filter(|id| id != "examplemod") { mods.push(Mod { id, ..Mod::default() }); }
            }
        } else {
            mods.push(json_mod(&v, name == QUILT)?);
        }
    }
    (!mods.is_empty()).then_some(mods)
}

#[derive(Default)]
struct Parsed {
    top: Vec<Mod>,
    nested: Vec<Mod>,
    wrong: bool,
    fabric_only: bool,
    /// 没读懂的部分（内嵌 jar 名、清单原文，见 flat）；非空时文件名也算，缺的前置可能就在这里面
    unread: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Platform { Fabric, Quilt, Forge, Legacy, NeoForge, EarlyNeo }

fn platform(loader: LoaderKind, mc: &str) -> Platform {
    match loader {
        Fabric => Platform::Fabric,
        Quilt => Platform::Quilt,
        NeoForge if compat::neo_requires_own_manifest(mc) => Platform::NeoForge,
        NeoForge => Platform::EarlyNeo,
        Forge if !crate::engine::launch::since(mc, 13, (17,43)) => Platform::Legacy,
        Forge => Platform::Forge,
    }
}

fn select<R: Read + Seek>(jar: &ZipArchive<R>, loader: Platform) -> Option<&'static str> {
    let choices: &[&str] = match loader {
        Platform::Fabric => &[FAB], Platform::Quilt => &[QUILT, FAB], Platform::Forge => &[FORGE],
        Platform::Legacy => &[OLD], Platform::NeoForge => &[NEO], Platform::EarlyNeo => &[NEO, FORGE],
    };
    choices.iter().copied().find(|n| jar.index_for_name(n).is_some())
}

// None 是读不懂，空列表才表示确定不适用。
pub(super) fn top_mods(path: &Path, env: &compat::GameEnv) -> Option<Vec<Mod>> {
    let mut jar = ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let Some(name) = select(&jar, platform(env.loader?, &env.mc)) else {
        return MANIFESTS.iter().any(|n| jar.index_for_name(n).is_some()).then(Vec::new);
    };
    let mut mods = manifest(&mut jar, name)?;
    mods.retain(|m| !m.server);
    Some(mods)
}

pub(super) fn nested_compatible(jar: &mut compat::Unit, env: &compat::GameEnv) -> bool {
    let Some(loader @ (Fabric | Quilt)) = env.loader else { return true };
    let Some(name) = select(jar, platform(loader, &env.mc)) else { return true };
    let Some(mods) = manifest(jar, name) else { return true };
    mods.iter().flat_map(|m| &m.deps).filter(|d| !d.breaks).all(|dep| {
        let version = match dep.id.as_str() {
            "minecraft" if compat::plain_version(&env.mc) => Some(env.mc.as_str()),
            "fabricloader" => env.loader_version.as_deref(),
            _ => None,
        };
        version.is_none_or(|v| compat::fabric_predicate_matches(&dep.range, v))
    })
}

#[derive(Default)]
pub(super) struct Constraints(HashMap<String, Vec<Dep>>);

impl Constraints {
    pub fn add(&mut self, mods: Vec<Mod>) {
        for d in mods.into_iter().flat_map(|m| m.deps).filter(|d| !d.breaks && !builtin(&d.id)) {
            self.0.entry(d.id.clone()).or_default().push(d);
        }
    }

    pub fn matches(&self, mods: &[Mod]) -> Option<bool> {
        let mut matched = false;
        for (id, version) in mods.iter().flat_map(ids) {
            for d in self.0.get(id).into_iter().flatten() {
                match d.matches(version) {
                    Some(false) => return Some(false),
                    Some(true) => matched = true,
                    None => {}
                }
            }
        }
        matched.then_some(true)
    }
}

pub(super) fn declared_jars<R: Read + Seek>(jar: &mut ZipArchive<R>, loader: Platform) -> Vec<String> {
    let Some(name @ (FAB | QUILT)) = select(jar, loader) else { return vec![] };
    let Some(v) = compat::read(jar, name).and_then(|b| json(std::str::from_utf8(&b).ok()?)) else { return vec![] };
    let meta = if name == QUILT { &v["quilt_loader"] } else { &v };
    meta["jars"].as_array().into_iter().flatten().take(128)
        .filter_map(|item| item.as_str().or_else(|| item["file"].as_str()))
        .filter(|n| n.len() <= 1024 && n.ends_with(".jar"))
        .filter_map(crate::engine::safepath::rel).collect()
}

fn parse(path: &Path, loader: Platform) -> Option<Parsed> {
    let mut jar = ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    if jar.len() > 65536 { return None; }
    let mut p = Parsed::default();
    let top = select(&jar, loader);
    p.fabric_only = top.is_none() && jar.index_for_name(FAB).is_some();
    if let Some(name) = top {
        match manifest(&mut jar, name) {
            Some(mods) if mods.iter().all(|m| m.server) => return Some(Parsed::default()),
            Some(mods) => p.top = mods,
            None => p.unread.push(raw(&mut jar, name)),
        }
    }
    if loader == Platform::NeoForge && top.is_none() && jar.index_for_name(FORGE).is_some() {
        return Some(Parsed { wrong: true, ..p });
    }
    let (nested, skipped) = compat::nested_units(&mut jar, compat::Scan::Health(loader));
    p.unread.extend(skipped.iter().map(|n| flat(n)));
    let mut other = MANIFESTS.iter().any(|n| jar.index_for_name(n).is_some());
    for mut inner in nested {
        if let Some(name) = select(&inner, loader) {
            match manifest(&mut inner, name) {
                Some(mods) => p.nested.extend(mods.into_iter().map(|m| Mod { deps: vec![], ..m })),
                None => p.unread.push(raw(&mut inner, name)),
            }
        } else {
            other |= MANIFESTS.iter().any(|n| inner.index_for_name(n).is_some());
        }
    }
    if top.is_none() && p.nested.is_empty() {
        p.wrong = other && p.unread.is_empty();
        if !p.wrong { p.unread.push(String::new()); }
    }
    Some(p)
}

/// 只留字母数字：`cloth-config`、`cloth_config` 当成一样
fn flat(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

fn raw<R: Read + Seek>(jar: &mut ZipArchive<R>, name: &str) -> String {
    compat::read(jar, name).map(|b| flat(&String::from_utf8_lossy(&b))).unwrap_or_default()
}

type CacheKey = (PathBuf, u64, SystemTime, Platform);
static CACHE: LazyLock<Mutex<HashMap<CacheKey, Arc<Parsed>>>> = LazyLock::new(Mutex::default);

fn cached(path: &Path, size: u64, loader: Platform) -> (Arc<Parsed>, u64) {
    let modified = path.metadata().and_then(|m| m.modified()).ok();
    let time = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    let key = modified.map(|t| (path.to_owned(), size, t, loader));
    if let Some(hit) = key.as_ref().and_then(|k| CACHE.lock().ok()?.get(k).cloned()) { return (hit, time); }
    let parsed = Arc::new(parse(path, loader).unwrap_or_else(|| Parsed { unread: vec![String::new()], ..Parsed::default() }));
    if !parsed.unread.is_empty() { return (parsed, time); }
    if let (Some(key), Ok(mut cache)) = (key, CACHE.lock()) {
        if cache.len() >= 2048 { cache.clear(); }
        cache.insert(key, parsed.clone());
    }
    (parsed, time)
}

fn numeric(v: &str) -> bool {
    compat::plain_version(v) && v.split('.').all(|s| s.parse::<u64>().is_ok())
}

fn core(v: &str) -> &str { v.split_once('+').map_or(v, |(s, _)| s) }

impl Dep {
    fn matches(&self, version: &str) -> Option<bool> {
        let v = if self.maven { version } else { core(version) };
        if !numeric(v) { return None; }
        if self.maven {
            let s = self.range.as_str()?;
            if s == "*" || s == "(,)" { return Some(true); }
            if !s.starts_with(['[','(']) || !s.ends_with([']',')']) { return None; }
            let body = &s[1..s.len()-1];
            let valid = match body.split_once(',') {
                Some((a,b)) => (a.is_empty() || numeric(a)) && (b.is_empty() || numeric(b)),
                None => numeric(body) && s.starts_with('[') && s.ends_with(']'),
            };
            return valid.then(|| compat::maven_range_matches(s, v));
        }
        let terms = self.range.as_array().map(Vec::as_slice).unwrap_or(std::slice::from_ref(&self.range));
        if terms.is_empty() { return None; }
        let mut matched = false;
        for term in terms {
            let raw = term.as_str()?;
            if raw.trim().is_empty() { return None; }
            let mut fits = true;
            for s in raw.split_whitespace().map(core) {
                let n = [">=", "<=", "=", ">", "<", "^", "~"].into_iter().find_map(|op| s.strip_prefix(op)).unwrap_or(s);
                let wildcard = [".x", ".X", ".*"].into_iter().find_map(|suffix| s.strip_suffix(suffix));
                if s != "*" && !numeric(n) && !wildcard.is_some_and(numeric) { return None; }
                fits &= compat::fabric_term_matches(s, v);
            }
            matched |= fits;
        }
        Some(matched)
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct FileInfo {
    filename: String,
    name: String,
    version: String,
    modified: u64,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    kind: &'static str,
    severity: &'static str,
    mod_id: String,
    files: Vec<FileInfo>,
    range: String,
    current: String,
    disabled: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    issues: Vec<Issue>,
    checked: usize,
    pending: bool,
}

struct Jar {
    file: FileInfo,
    data: Arc<Parsed>,
}

impl Jar {
    fn mods(&self) -> impl Iterator<Item = &Mod> {
        self.data.top.iter().chain(&self.data.nested).filter(|m| !m.server)
    }
    fn info(&self, m: &Mod) -> FileInfo {
        FileInfo { name: m.name.clone(), version: m.version.clone(), ..self.file.clone() }
    }
}

fn read_jars(dir: &Path, files: &[local::LocalResource], loader: Platform) -> Vec<Jar> {
    if files.is_empty() { return vec![]; }
    std::thread::scope(|scope| {
        let workers: Vec<_> = files.chunks(files.len().div_ceil(4)).map(|chunk| scope.spawn(move || {
            chunk.iter().map(|f| {
                let (data, modified) = cached(&dir.join(&f.filename), f.size, loader);
                Jar { file: FileInfo { filename: f.filename.clone(), modified, ..FileInfo::default() }, data }
            }).collect::<Vec<_>>()
        })).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
    })
}

fn builtin(id: &str) -> bool {
    matches!(id, "minecraft" | "java" | "fabricloader" | "fabric-loader" | "quilt_loader" | "quilt" | "forge" | "neoforge" | "fml" | "mcp"
        | "mixinextras" | "mixinextras-forge" | "mixinextras-neoforge" | "mixinextras-fabric" | "mixin" | "javafml" | "lowcodefml" | "minecraftforge")
}

fn ids(m: &Mod) -> impl Iterator<Item = (&str, &str)> {
    std::iter::once((m.id.as_str(), m.version.as_str())).chain(m.aliases.iter().map(|(a,v)| (a.as_str(), v.as_str())))
}

pub fn pending(version_dir: &Path) -> Option<Report> {
    crate::engine::modpack::pending::exists(version_dir).then(|| Report { pending: true, ..Report::default() })
}

pub fn check(dir: &Path, loader: Option<LoaderKind>, mc: &str) -> Report {
    let Some(kind) = loader else { return Report::default() };
    let loader = platform(kind, mc);
    let (enabled, disabled): (Vec<_>, _) = local::scan(dir, ResourceKind::Mod).into_iter()
        .filter(|f| local::visible_mod(&f.filename, Some(kind))).partition(|f| f.enabled);
    let jars = read_jars(dir, &enabled, loader);
    let connector = matches!(loader, Platform::Forge | Platform::NeoForge | Platform::EarlyNeo) && jars.iter().flat_map(Jar::mods) // Connector 的清单在内嵌 jar 里
        .any(|m| matches!(m.id.as_str(), "connector" | "connectormod"));
    let mut report = Report { checked: jars.len(), ..Report::default() };
    let mut top = BTreeMap::<&str, Vec<FileInfo>>::new();
    let mut providers = HashMap::<&str, Vec<(&Jar, &Mod, &str, bool)>>::new();
    let mut unread = Vec::new();
    for jar in &jars {
        if connector && jar.data.fabric_only { continue; }
        if !jar.data.unread.is_empty() {
            unread.push(flat(&jar.file.filename));
            unread.extend(jar.data.unread.iter().cloned());
        }
        for m in jar.data.top.iter().filter(|m| !m.server) {
            let group = top.entry(&m.id).or_default();
            if group.last().is_none_or(|f| f.filename != jar.file.filename) { group.push(jar.info(m)); }
        }
        for (mods, top) in [(&jar.data.top, true), (&jar.data.nested, false)] {
            for m in mods.iter().filter(|m| !m.server) {
                for (id, version) in ids(m) {
                    let group = providers.entry(id).or_default();
                    if group.last().is_none_or(|p| !std::ptr::eq(p.1, m)) { group.push((jar, m, version, top)); }
                }
            }
        }
    }
    // mcmod.info 只是说明文件（真正的 id 写在代码里），常有照抄来的 id，只提醒。
    let duplicate = if loader == Platform::Legacy { "warning" } else { "error" };
    for (id, files) in top.into_iter().filter(|(_, files)| files.len() > 1) {
        report.issues.push(Issue { kind: "duplicate", severity: duplicate, mod_id: id.into(), files, ..Issue::default() });
    }
    let overrides = dir.parent().is_some_and(|root| {
        ["config/fabric_loader_dependencies.json", "config/quilt-loader-overrides.json"].iter().any(|p| root.join(p).is_file())
    });
    let severity = if overrides { "warning" } else { "error" };
    let mut missing = HashMap::<&str, (usize, HashSet<String>, Vec<&Dep>)>::new();
    let forgified = connector && ["fabric_api", "forgified_fabric_api", "forgified-fabric-api"].iter().any(|id| providers.contains_key(id));
    for jar in &jars {
        if connector && jar.data.fabric_only { continue; }
        if jar.data.wrong {
            report.issues.push(Issue { kind: "wrongLoader", severity: "warning", files: vec![jar.file.clone()], ..Issue::default() });
        }
        for m in jar.data.top.iter().filter(|m| !m.server) {
            for dep in &m.deps {
                if builtin(&dep.id) { continue; }
                if forgified && matches!(dep.id.as_str(), "fabric-api" | "fabric") { continue; }
                let range = || dep.range.as_str().map(str::to_owned).unwrap_or_else(|| dep.range.to_string());
                let Some(found) = providers.get(dep.id.as_str()) else {
                    if dep.breaks { continue; }
                    let (index, ranges, deps) = missing.entry(&dep.id).or_insert_with(|| {
                        let wanted = flat(&dep.id);
                        let severity = if unread.iter().any(|u| u.contains(&wanted)) { "warning" } else { severity };
                        report.issues.push(Issue { kind: "missing", severity, mod_id: dep.id.clone(), range: "*".into(), ..Issue::default() });
                        (report.issues.len() - 1, HashSet::new(), vec![])
                    });
                    deps.push(dep);
                    let issue = &mut report.issues[*index];
                    if issue.files.last().is_none_or(|f| f.filename != jar.file.filename) { issue.files.push(jar.info(m)); }
                    let r = range();
                    if r != "*" && ranges.insert(r.clone()) {
                        if issue.range == "*" { issue.range.clear(); } else { issue.range.push_str(" / "); }
                        issue.range.push_str(&r);
                    }
                    continue;
                };
                // 内嵌候选可能不加载，不能据此确定冲突。
                let hits: Vec<_> = if dep.breaks {
                    found.iter().filter(|(_, other, v, top)| *top && !std::ptr::eq(*other, m) && dep.matches(v) == Some(true)).collect()
                } else {
                    if !found.iter().all(|p| dep.matches(p.2) == Some(false)) { continue; }
                    found.iter().collect()
                };
                if hits.is_empty() { continue; }
                let kind = if dep.breaks { "breaks" } else { "version" };
                let mut files = vec![jar.info(m)];
                files.extend(hits.iter().map(|(j, provider, _, _)| j.info(provider)));
                let current = hits.iter().map(|p| p.2).collect::<Vec<_>>().join(", ");
                report.issues.push(Issue { kind, severity, mod_id: dep.id.clone(), files, range: range(), current, disabled: vec![] });
            }
        }
    }
    if !missing.is_empty() {
        for jar in read_jars(dir, &disabled, loader) {
            for (id, version) in jar.mods().flat_map(ids) {
                if let Some((index, _, deps)) = missing.get(id) {
                    if deps.iter().any(|d| d.matches(version) == Some(false)) { continue; }
                    let files = &mut report.issues[*index].disabled;
                    if files.last() != Some(&jar.file.filename) { files.push(jar.file.filename.clone()); }
                }
            }
        }
    }
    report
}

#[cfg(test)]
mod tests;
