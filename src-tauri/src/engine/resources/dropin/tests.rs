use super::*;
use std::sync::Arc;

fn archive(path: &Path, entries: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut w = zip::ZipWriter::new(File::create(path).unwrap());
    for &(key, text) in entries {
        w.start_file(key, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(text.as_bytes()).unwrap();
    }
    w.finish().unwrap();
    path.into()
}

fn fabric(path: &Path, id: &str) -> PathBuf {
    archive(path, &[("fabric.mod.json", &format!(r#"{{"id":"{id}","name":"Test"}}"#))])
}

fn preview(root: &Path, paths: Vec<PathBuf>) -> Vec<Dropped> {
    let env = GameEnv { mc: "1.21.1".into(), loader: Some(LoaderKind::Fabric), loader_version: None, runtime_jar: None };
    inspect(paths, Some((root, &env, None)))
}

fn choose(item: Dropped) -> Selection {
    Selection { path: item.path, hash: item.hash, kind: item.kind, replaces: item.replaces, allow_unknown: false }
}

async fn run(root: &Path, items: Vec<Selection>) -> Result<DownloadReport> {
    install(root.into(), Some(LoaderKind::Fabric), items, Arc::new(|_| {}), || async { Ok(()) }).await
}

#[test]
fn recognizes_manifests_and_rejects_other_archives() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (file, key, body, kind) in [
        ("a.mrpack", "modrinth.index.json", r#"{"dependencies":{"minecraft":"1.21"}}"#, Kind::Modpack),
        ("a.zip", "modrinth.index.json", r#"{"dependencies":{"minecraft":"1.21"}}"#, Kind::Modpack),
        ("a.zip", "mcbbs.packmeta", r#"{"addons":[{"id":"game","version":"1.20"}]}"#, Kind::Modpack),
        ("a.zip", "manifest.json", r#"{"manifestType":"minecraftModpack","minecraft":{"version":"1.21"}}"#, Kind::Modpack),
        ("a.zip", "manifest.json", "{}", Kind::Unsupported),
        ("a.zip", "shaders/program.vsh", "", Kind::Shader),
        ("a.zip", "outer/shaders/program.vsh", "", Kind::Shader),
        ("a.zip", "a/b/shaders/program.vsh", "", Kind::Unsupported),
        ("a.zip", "pack.mcmeta", "{}", Kind::Resourcepack),
        ("a.jar", "optifine/Patcher.class", "", Kind::Optifine),
        ("a.jar", "install_profile.json", "", Kind::Installer),
        ("a.jar", "net/fabricmc/installer/Main.class", "", Kind::Installer),
        ("a.jar", "META-INF/MANIFEST.MF", "Main-Class: net.fabricmc.installer.Main", Kind::Installer),
        ("a.jar", "core.class", "", Kind::UnknownJar),
        ("a.jar.disabled", "fabric.mod.json", "{}", Kind::Unsupported),
    ] {
        let path = archive(&root.join(file), &[(key, body)]);
        assert_eq!(inspect(vec![path], None)[0].kind, kind, "{key}");
    }
    for (key, body, loader) in [
        ("fabric.mod.json", r#"{"id":"sample","name":"Test"}"#, LoaderKind::Fabric),
        ("quilt.mod.json", r#"{"quilt_loader":{"id":"sample","metadata":{"name":"Test"}}}"#, LoaderKind::Quilt),
        ("META-INF/mods.toml", "[[mods]]\nmodId='sample'\ndisplayName='Test'", LoaderKind::Forge),
        ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId='sample'\ndisplayName='Test'", LoaderKind::NeoForge),
        ("mcmod.info", r#"[{"modid":"sample","name":"Test"}]"#, LoaderKind::Forge),
    ] {
        let path = archive(&root.join("a.jar"), &[(key, body)]);
        let item = preview(root, vec![path]).pop().unwrap();
        assert_eq!(item.kind, Kind::Mod);
        assert_eq!(item.mod_id.as_deref(), Some("sample"));
        assert_eq!(item.name, "Test");
        assert_eq!(item.loaders, [loader]);
        assert_eq!(item.compat.unwrap().problems.is_empty(), loader == LoaderKind::Fabric);
    }
}

#[tokio::test]
async fn bad_files_are_independent_and_cannot_be_forced_into_packs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("bad.zip"), "broken").unwrap();
    let files = preview(root, vec![root.join("bad.zip"), root.into(), root.join("missing.jar"),
        archive(&root.join("data.zip"), &[("pack.mcmeta", ""), ("data/x", "")]),
        archive(&root.join("world.zip"), &[("save/level.dat", ""), ("pack.mcmeta", "")]),
        archive(&root.join("big.jar"), &[("fabric.mod.json", &"x".repeat(MAX_META as usize + 1))]),
        archive(&root.join("ok.zip"), &[("pack.mcmeta", ""), ("data/x", ""), ("assets/x", "")]),
    ]);
    assert_eq!(files.iter().map(|i| i.issue.unwrap_or_default()).collect::<Vec<_>>(), ["broken", "folder", "missing", "datapack", "world", "limit", ""]);
    for item in files.into_iter().skip(3).take(2) {
        let mut forged = choose(item);
        forged.kind = Kind::Resourcepack;
        forged.hash = digest(&forged.path, std::io::sink(), &CancelToken::default()).unwrap();
        assert!(run(root, vec![forged]).await.is_err());
    }
    assert!(!root.join("resourcepacks").exists());
}

#[tokio::test]
async fn replaces_disabled_by_id_and_skips_identical_files_including_source() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let old = fabric(&root.join("mods/old.jar.disabled"), "sample");
    let path = fabric(&root.join("new.jar"), "sample");
    let dest = root.join("mods/new.jar");
    let mut files = preview(root, vec![path.clone()]);
    assert_eq!(files[0].replaces, ["old.jar.disabled"]);
    run(root, vec![choose(files.remove(0))]).await.unwrap();
    assert!(!old.exists() && path.is_file() && dest.is_file());
    for source in [&path, &dest] {
        let item = preview(root, vec![source.clone()]).pop().unwrap();
        assert!(item.installed && item.replaces.is_empty());
        assert_eq!(run(root, vec![choose(item)]).await.unwrap().skipped, 1);
        assert_eq!(fs::read(&dest).unwrap(), fs::read(&path).unwrap());
    }
}

#[tokio::test]
async fn collisions_and_changed_previews_do_not_overwrite_silently() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dest = fabric(&root.join("mods/a.jar"), "old");
    let a = fabric(&root.join("a.jar"), "new");
    let b = fabric(&root.join("other/A.jar"), "other");
    let files = preview(root, vec![a.clone(), b]);
    assert_eq!(files[0].replaces, ["a.jar"]);
    assert!(run(root, files.into_iter().map(choose).collect()).await.is_err());
    let item = preview(root, vec![a.clone()]).pop().unwrap();
    fabric(&a, "changed");
    assert!(run(root, vec![choose(item)]).await.is_err());
    assert_eq!(describe(&dest, filename(&dest)).mod_id.as_deref(), Some("old"));
    run(root, preview(root, vec![a.clone()]).into_iter().map(choose).collect()).await.unwrap();
    assert_eq!(fs::read(dest).unwrap(), fs::read(a).unwrap());
}

#[tokio::test]
async fn unknown_jars_require_opt_in_and_mixed_batches_use_each_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let jar = archive(&root.join("old.jar"), &[("a.class", "")]);
    let shader = archive(&root.join("shader.zip"), &[("shaders/a", "")]);
    let pack = archive(&root.join("pack.zip"), &[("pack.mcmeta", "")]);
    assert!(run(root, preview(root, vec![jar.clone()]).into_iter().map(choose).collect()).await.is_err());
    let mut selected: Vec<_> = preview(root, vec![jar, shader, pack]).into_iter().map(choose).collect();
    selected[0].allow_unknown = true;
    assert_eq!(run(root, selected).await.unwrap().downloaded, 3);
    for p in ["mods/old.jar", "shaderpacks/shader.zip", "resourcepacks/pack.zip"] { assert!(root.join(p).is_file()); }
}

#[tokio::test]
async fn checks_loader_and_replacements_again_after_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let jar = fabric(&root.join("a.jar"), "sample");
    let optifine = archive(&root.join("optifine.jar"), &[("optifine/Patcher.class", "")]);
    let env = GameEnv { mc: "1.21.1".into(), loader: Some(LoaderKind::Forge), loader_version: None, runtime_jar: None };
    let selected = inspect(vec![optifine], Some((root, &env, None))).into_iter().map(choose).collect();
    assert!(run(root, selected).await.is_err());
    let selected = preview(root, vec![jar.clone()]).into_iter().map(choose).collect();
    assert!(install(root.into(), None, selected, Arc::new(|_| {}), || async { Ok(()) }).await.is_err());
    let selected = preview(root, vec![jar.clone()]).into_iter().map(choose).collect();
    let old = fabric(&root.join("mods/previous.jar"), "sample");
    assert!(run(root, selected).await.is_err());
    let mut selected = preview(root, vec![jar]).pop().map(choose).unwrap();
    selected.replaces.push("unrelated.jar".into());
    assert!(run(root, vec![selected]).await.is_err());
    assert!(old.is_file() && !root.join("mods/a.jar").exists());
}

#[tokio::test]
async fn game_start_during_staging_blocks_only_replacements() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = fabric(&root.join("new.jar"), "sample");
    let old = fabric(&root.join("mods/old.jar"), "sample");
    let b = fabric(&root.join("other.jar"), "other");
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let maintain = || {
        let first = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
        async move { if first { Ok(()) } else { Err(Error::Other("游戏已启动".into())) } }
    };
    let selected = preview(root, vec![a]).into_iter().map(choose).collect();
    let result = install(root.into(), Some(LoaderKind::Fabric), selected, Arc::new(|_| {}), maintain).await;
    assert_eq!(result.unwrap_err().to_string(), "游戏已启动");
    assert!(old.exists() && !root.join("mods/new.jar").exists());
    let selected = preview(root, vec![b]).into_iter().map(choose).collect();
    install(root.into(), Some(LoaderKind::Fabric), selected, Arc::new(|_| {}), maintain).await.unwrap();
    assert!(root.join("mods/other.jar").is_file());
}
