use super::*;
use super::compat::tests::zip_bytes;
use std::fs;

fn check(dir: &Path, loader: Option<LoaderKind>) -> Report {
    super::check(dir, loader, "1.21.1")
}

fn put(dir: &Path, filename: &str, manifest: &str, text: &str) {
    fs::write(dir.join(filename), zip_bytes(vec![(manifest, text.as_bytes().to_vec())])).unwrap();
}

fn issues(dir: &Path, loader: LoaderKind) -> Vec<(String, String)> {
    check(dir, Some(loader)).issues.into_iter().map(|i| (i.kind.into(), i.mod_id)).collect()
}

#[test]
fn all_disabled_constraints() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    put(dir, "a.jar", FAB, r#"{"id":"a","depends":{"lib":">=2"}}"#);
    put(dir, "b.jar", FAB, r#"{"id":"b","depends":{"lib":"<3"}}"#);
    for v in ["1", "2", "3", "dev"] {
        put(dir, &format!("{v}.jar.disabled"), FAB, &format!(r#"{{"id":"lib","version":"{v}"}}"#));
    }
    assert_eq!(check(dir, Some(Fabric)).issues[0].disabled, ["2.jar.disabled", "dev.jar.disabled"]);
}

#[test]
fn unreadable_zip_is_retried() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("lib.jar");
    let bytes = zip_bytes(vec![(FAB, br#"{"id":"lib"}"#.to_vec())]);
    fs::write(&path, vec![0; bytes.len()]).unwrap();
    let time = path.metadata().unwrap().modified().unwrap();
    assert!(cached(&path, bytes.len() as u64, Platform::Fabric).0.top.is_empty());
    fs::write(&path, &bytes).unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    assert_eq!(cached(&path, bytes.len() as u64, Platform::Fabric).0.top.len(), 1);
}

#[test]
fn override_files_downgrade_dependencies_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("mods");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(tmp.path().join("config")).unwrap();
    put(&dir, "a.jar", FAB, r#"{"id":"a","depends":{"missing":"*","b":">2"},"breaks":{"b":"1"}}"#);
    for file in ["b.jar", "c.jar"] { put(&dir, file, FAB, r#"{"id":"b","version":"1"}"#); }
    for (kind, file) in [(Fabric,"fabric_loader_dependencies.json"), (Quilt,"quilt-loader-overrides.json")] {
        let path = tmp.path().join("config").join(file);
        fs::write(&path, "{}").unwrap();
        let r = check(&dir, Some(kind));
        assert_eq!(r.issues.len(), 4);
        for issue in r.issues { assert_eq!(issue.severity, if issue.kind == "duplicate" { "error" } else { "warning" }); }
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn compound_predicates() {
    for (range, v, expected) in [(">=1.0 <2.0", "2.1", Some(false)), (">=1.0 <2.0", "1.9", Some(true)), ("<1 beta", "2", None)] {
        let dep = Dep { id: "lib".into(), maven: false, range: Value::from(range), breaks: false };
        assert_eq!(dep.matches(v), expected);
    }
}

#[test]
fn legacy_placeholder_is_not_primary() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "a.jar", OLD, r#"[{"modid":"examplemod"},{"modid":"actual"}]"#);
    assert_eq!(compat::primary_mod_ids(&tmp.path().join("a.jar")), ["actual"]);
}

#[test]
fn enabled_roots_only_and_disabled_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    assert_eq!(check(&dir.join("absent"), Some(Fabric)).checked, 0);
    put(dir, "a.jar", FAB, r#"{"id":"a","depends":{"lib":"*"},"suggests":{"x":"*"}}"#);
    put(dir, "b.jar.disabled", FAB, r#"{"id":"other","provides":["lib"],"depends":{"x":"*"}}"#);
    put(dir, "server.jar", FAB, r#"{"id":"a","environment":"server","depends":{"server_api":"*"}}"#);
    assert_eq!(check(dir, None).checked, 0);
    let r = check(dir, Some(Fabric));
    assert_eq!((r.checked, r.issues.len()), (2, 1));
    assert_eq!((r.issues[0].kind, r.issues[0].severity), ("missing", "error"));
    assert_eq!(r.issues[0].disabled, ["b.jar.disabled"]);
    // 读不懂的文件和缺的前置无关时照样是错误；看着就是那个前置时只提醒
    fs::write(dir.join("broken.jar"), b"???").unwrap();
    assert_eq!(check(dir, Some(Fabric)).issues[0].severity, "error");
    fs::write(dir.join("L_ib-1.0.jar"), b"???").unwrap();
    assert_eq!(check(dir, Some(Fabric)).issues[0].severity, "warning");
    fs::remove_file(dir.join("L_ib-1.0.jar")).unwrap();
    put(dir, "broken.jar", FAB, r#"{"id":"lib","description":"没转义的
换行"}"#);
    assert_eq!(issues(dir, Fabric).len(), 0, "加载器读得懂的写法不能当成坏文件");
    put(dir, "broken.jar", FAB, r#"{"id":"lib","#);
    assert_eq!(check(dir, Some(Fabric)).issues[0].severity, "warning");
    local::set_enabled(dir, "b.jar.disabled", true).unwrap();
    assert_eq!(issues(dir, Fabric), [("missing".into(), "x".into())]);
    put(dir, "x.jar", FAB, r#"{"id":"x"}"#);
    assert!(issues(dir, Fabric).is_empty());
    put(dir, "another.jar", FAB, r#"{"id":"a","name":"Second","version":"1.2"}"#);
    let r = check(dir, Some(Fabric));
    assert_eq!(r.issues.len(), 1);
    assert_eq!(r.issues[0].kind, "duplicate");
    assert_eq!(r.issues[0].files.len(), 2);
    assert_eq!(r.issues[0].files[1].name, "Second");
}

#[test]
fn nested_modules_aliases_and_builtins() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let lib = zip_bytes(vec![(FAB, br#"{"id":"fabric-events-v1","version":"1.2+mc1.20"}"#.to_vec())]);
    let child = zip_bytes(vec![(FAB, br#"{"id":"module"}"#.to_vec()), ("META-INF/jarjar/lib.jar", lib)]);
    for name in ["api", "bundle"] {
        let meta = format!(r#"{{"id":"{name}","provides":["fabric"]}}"#);
        fs::write(dir.join(format!("{name}.jar")), zip_bytes(vec![(FAB, meta.into_bytes()), ("META-INF/jars/m.jar", child.clone())])).unwrap();
    }
    put(dir, "consumer.jar", FAB, r#"{"id":"module","depends":{"fabric":"*","fabric-events-v1":">=1.1","minecraft":"*","java":"*","fabricloader":"*","fabric-loader":"*","quilt_loader":"*","quilt":"*","forge":"*","neoforge":"*","fml":"*","mcp":"*","mixinextras":"*"}}"#);
    assert!(issues(dir, Fabric).is_empty());
    assert!(issues(dir, Quilt).is_empty());
}

#[test]
fn quilt_precedence_and_conditional_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("multi.jar"), zip_bytes(vec![
        (QUILT, br#"{"quilt_loader":{"id":"qsl","provides":[{"id":"fabric-api","version":"3"},"fabric"],"depends":[{"id":"skip","unless":"other"},{"id":"maybe","optional":true},["a","b"],"needed"]}}"#.to_vec()),
        (FAB, br#"{"id":"api","depends":{"fabric-only":"*"}}"#.to_vec()),
    ])).unwrap();
    put(dir, "client.jar", FAB, r#"{"id":"client","depends":{"fabric-api":">=2","fabric":"*"}}"#);
    assert_eq!(issues(dir, Quilt), [("missing".into(),"needed".into())]);
    assert_eq!(issues(dir, Fabric).len(), 3);
    put(dir, "one.jar", QUILT, r#"{"quilt_loader":{"id":"one","breaks":[{"id":"fabric-api","versions":">=3"}]}}"#);
    assert!(issues(dir, Quilt).contains(&("breaks".into(),"fabric-api".into())));
    assert!(issues(dir, Fabric).iter().any(|p| p.0 == "wrongLoader"));
}

#[test]
fn version_and_breaks_require_certainty() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    put(dir, "a.jar", FAB, r#"{"id":"a","depends":{"b":[">=2","1.1"],"beta":">5","odd":">=1-rc","x":"<2 >1-rc"},"breaks":{"b":"<2","beta":"*","odd":"1-rc","x":">=2","absent":"*"}}"#);
    put(dir, "b.jar", FAB, r#"{"id":"b","version":"1.0+build.5","provides":["odd","x"]}"#);
    put(dir, "c.jar", FAB, r#"{"id":"beta","version":"1.0-beta"}"#);
    assert_eq!(issues(dir, Fabric), [("version".into(),"b".into()), ("breaks".into(),"b".into())]);
    for v in ["2.2", "no-number", "1.2-rc.1"] {
        put(dir, "d.jar", FAB, &format!(r#"{{"id":"second","provides":["b"],"version":"{v}"}}"#));
        assert_eq!(issues(dir, Fabric), [("breaks".into(), "b".into())]);
    }
}

#[test]
fn forge_manifests_sides_and_legacy() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let forge = b"[[mods]]\nmodId='a'\n[[dependencies.a]]\nmodId='needs'\nmandatory=true\n[[dependencies.a]]\nmodId='optional'\nmandatory=false\n[[dependencies.a]]\nmodId='srv'\nmandatory=true\nside='SERVER'";
    let neo = b"[[mods]]\nmodId='a'\n[[dependencies.a]]\nmodId='lib'\nversionRange='[2,)'\n[[dependencies.a]]\nmodId='lib'\ntype='incompatible'\nversionRange='[1,2)'\n[[dependencies.a]]\nmodId='lib'\nversionRange='[3, 4)'\n[[dependencies.a]]\nmodId='optional'\ntype='optional'\n[[dependencies.a]]\nmodId='server'\ntype='required'\nside='SERVER'";
    fs::write(dir.join("a.jar"), zip_bytes(vec![(FORGE, forge.to_vec()), (NEO, neo.to_vec())])).unwrap();
    let lib = "[[mods]]\nmodId='lib'\nversion='${file.jarVersion}'";
    fs::write(dir.join("lib.jar"), zip_bytes(vec![(FORGE, lib.as_bytes().to_vec()), (NEO, lib.as_bytes().to_vec())])).unwrap();
    assert_eq!(issues(dir, Forge), [("missing".into(), "needs".into())]);
    assert!(issues(dir, NeoForge).is_empty());
    fs::write(dir.join("lib.jar"), zip_bytes(vec![(NEO, lib.as_bytes().to_vec()), ("META-INF/MANIFEST.MF", b"Implementation-Version: 1.4\r\n".to_vec())])).unwrap();
    assert_eq!(issues(dir, NeoForge), [("version".into(),"lib".into()), ("breaks".into(),"lib".into())]);
    put(dir, "old.jar", OLD, r#"[{"modid":"needs","requiredMods":["missing"]}]"#);
    assert!(issues(dir, Forge).iter().any(|(kind, _)| kind == "missing"));
    let legacy = tempfile::tempdir().unwrap();
    put(legacy.path(), "old.jar", OLD, r#"[{"modid":"needs","requiredMods":["missing"]}]"#);
    assert!(super::check(legacy.path(), Some(Forge), "1.12.2").issues.is_empty());
    put(legacy.path(), "old2.jar", OLD, r#"{"modList":[{"modid":"needs"}]}"#);
    let duplicates = super::check(legacy.path(), Some(Forge), "1.7.10");
    assert_eq!(duplicates.issues[0].kind, "duplicate");
}

#[test]
fn connector_skips_fabric_and_cache_tracks_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("a.jar");
    put(dir, "a.jar", FAB, r#"{"id":"a","depends":{"fabric-api":"*"}}"#);
    let size = path.metadata().unwrap().len();
    let old = cached(&path, size, Platform::Forge).0;
    assert!(Arc::ptr_eq(&old, &cached(&path, size, Platform::Forge).0));
    assert!(!Arc::ptr_eq(&old, &cached(&path, size + 1, Platform::Forge).0));
    fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)).unwrap();
    assert!(!Arc::ptr_eq(&old, &cached(&path, size, Platform::Forge).0));
    assert_eq!(check(dir, Some(Forge)).issues[0].severity, "warning");
    put(dir, "api.jar", FORGE, "[[mods]]\nmodId='fabric_api'");
    put(dir, "consumer.jar", FORGE, "[[mods]]\nmodId='consumer'\n[[dependencies.consumer]]\nmodId='fabric-api'\nmandatory=true");
    for id in ["connector", "connectormod"] {
        put(dir, "connector.jar", FORGE, &format!("[[mods]]\nmodId='{id}'"));
        assert!(issues(dir, Forge).is_empty());
        assert!(super::check(dir, Some(NeoForge), "1.20.4").issues.is_empty());
    }
}

#[test]
fn uncertain_ranges_never_report_a_conflict_or_mismatch() {
    for (maven, range, v, expected) in [
        (true,"[2.0.0,)","2",Some(true)), (true,"(,2)","2.0",Some(false)),
        (true,"[1, 2)","1.1",None), (true,"[1-rc,)","2",None), (true,"[1,)","beta",None),
        (false,"=2.0","2.0.0+build",Some(true)), (false,"<1.3","1.2-rc",None),
        (false,">=1+build <3","4",Some(false)), (false,"1.x","1.2+build",Some(true)),
    ] {
        let dep = Dep { id: "lib".into(), maven, range: Value::from(range), breaks: false };
        assert_eq!(dep.matches(v), expected, "{range} {v}");
    }
}

#[test]
fn large_pack_reuses_metadata_and_detects_renamed_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for i in 0..300 {
        let next = (i + 1) % 300;
        put(dir, &format!("{i}.jar"), FAB, &format!(r#"{{"id":"mod{i}","version":"1.0","depends":{{"mod{next}":">=1"}}}}"#));
    }
    for phase in ["首次", "缓存"] {
        let start = std::time::Instant::now();
        let report = check(dir, Some(Fabric));
        println!("{phase}：{:?}", start.elapsed());
        assert_eq!(report.checked, 300);
        assert!(report.issues.is_empty());
    }
    local::set_enabled(dir, "1.jar", false).unwrap();
    let report = check(dir, Some(Fabric));
    assert_eq!(report.checked, 299);
    assert_eq!(report.issues.len(), 1);
    assert_eq!(report.issues[0].disabled, ["1.jar.disabled"]);
}

#[test]
fn nested_mods_neither_require_nor_break_top_level_mods() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let inner = zip_bytes(vec![(FAB, br#"{"id":"inner","version":"1","depends":{"absent":"*"},"breaks":{"outer":"*"}}"#.to_vec())]);
    fs::write(dir.join("outer.jar"), zip_bytes(vec![(FAB, br#"{"id":"outer","version":"1.0","breaks":{"inner":"*","outer":"*"}}"#.to_vec()), ("META-INF/jars/i.jar", inner)])).unwrap();
    assert!(issues(dir, Fabric).is_empty());
    assert!(issues(dir, Quilt).is_empty());

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let inner = zip_bytes(vec![(NEO, b"[[mods]]\nmodId='inner'\n[[dependencies.inner]]\nmodId='absent'".to_vec())]);
    fs::write(dir.join("outer.jar"), zip_bytes(vec![(NEO, b"[[mods]]\nmodId='outer'\nprovides=['alias']\n[[dependencies.outer]]\nmodId='alias'".to_vec()), ("META-INF/jarjar/i.jar", inner)])).unwrap();
    assert!(issues(dir, NeoForge).is_empty());
}

#[test]
fn one_missing_prerequisite_is_one_issue() {
    let tmp = tempfile::tempdir().unwrap();
    for (i, range) in ["*", ">=1", ">=1", ">=2"].iter().enumerate() {
        put(tmp.path(), &format!("m{i}.jar"), FAB, &format!(r#"{{"id":"m{i}","depends":{{"lib":"{range}"}}}}"#));
    }
    let r = check(tmp.path(), Some(Fabric));
    assert_eq!(r.issues.len(), 1);
    assert_eq!((r.issues[0].files.len(), r.issues[0].range.as_str()), (4, ">=1 / >=2"));
}

#[test]
fn connector_is_recognized_when_its_manifest_is_nested() {
    let tmp = tempfile::tempdir().unwrap();
    let inner = zip_bytes(vec![(NEO, b"[[mods]]\nmodId='connector'".to_vec())]);
    fs::write(tmp.path().join("connector-full.jar"), zip_bytes(vec![("META-INF/jarjar/c.jar", inner)])).unwrap();
    put(tmp.path(), "fab.jar", FAB, r#"{"id":"fab","depends":{"fabric-api":"*"}}"#);
    assert!(issues(tmp.path(), NeoForge).is_empty());
}

#[test]
fn legacy_ids_are_only_hints() {
    let tmp = tempfile::tempdir().unwrap();
    for (file, id) in [("a.jar", "examplemod"), ("b.jar", "examplemod"), ("c.jar", "real"), ("d.jar", "real")] {
        put(tmp.path(), file, OLD, &format!(r#"[{{"modid":"{id}"}}]"#));
    }
    let r = super::check(tmp.path(), Some(Forge), "1.12.2");
    assert_eq!(r.issues.iter().map(|i| (i.mod_id.as_str(), i.severity)).collect::<Vec<_>>(), [("real", "warning")]);
}

#[test]
fn manifest_fields_and_fanout_are_bounded() {
    let long = "界".repeat(1000);
    let aliases: Vec<_> = (0..500).map(|i| format!("alias{i}")).collect();
    let deps: serde_json::Map<_, _> = (0..500).map(|i| (format!("dep{i}"), Value::from("*"))).collect();
    let v = serde_json::json!({"id":"root","name":long,"version":long,"provides":aliases,"depends":deps});
    let m = json_mod(&v, false).unwrap();
    assert!(m.name.len() <= 256 && m.version.len() <= 256);
    assert_eq!((m.aliases.len(), m.deps.len()), (128, 256));
    assert!(m.aliases.iter().all(|a| a.1.len() <= 256));
    assert!(json_mod(&serde_json::json!({"id":long}), false).is_none());
    let v = serde_json::json!({"id":"root","depends":{"a":long,"b":[long],"c":"*"}});
    assert_eq!(json_mod(&v, false).unwrap().deps.len(), 1);
    let tmp = tempfile::tempdir().unwrap();
    let text = format!("[[mods]]\nmodId='lib'\nversion='{long}'\ndisplayName='{long}'\n[[dependencies.lib]]\nmodId='x'\nversionRange='{long}'");
    put(tmp.path(), "a.jar", NEO, &text);
    let m = parse(&tmp.path().join("a.jar"), Platform::NeoForge).unwrap().top.pop().unwrap();
    assert!(m.version.is_empty() && m.name.is_empty() && m.deps.is_empty());
}

#[test]
fn declared_nested_paths_must_be_safe() {
    for (loader, name, meta) in [
        (Fabric, FAB, r#"{"id":"root","jars":[{"file":"libs/api.jar"},{"file":"../bad.jar"}]}"#),
        (Quilt, QUILT, r#"{"quilt_loader":{"id":"root","jars":["libs/api.jar","../bad.jar"]}}"#),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let inner = |id| zip_bytes(vec![(FAB, format!(r#"{{"id":"{id}"}}"#).into_bytes())]);
        fs::write(tmp.path().join("outer.jar"), zip_bytes(vec![(name, meta.as_bytes().to_vec()),
            ("libs/api.jar", inner("api")), ("../bad.jar", inner("bad"))])).unwrap();
        put(tmp.path(), "consumer.jar", FAB, r#"{"id":"consumer","depends":{"api":"*","bad":"*"}}"#);
        assert_eq!(issues(tmp.path(), loader), [("missing".into(), "bad".into())]);
    }
}

#[test]
fn compat_stops_at_two_levels_health_at_four() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("outer.jar");
    let env = compat::GameEnv { mc: "1.21".into(), loader: Some(Fabric), loader_version: None, runtime_jar: None };
    let mut jar = zip_bytes(vec![(FAB, br#"{"id":"deep","depends":{"minecraft":"<1.10"}}"#.to_vec())]);
    for depth in 1..=5 {
        jar = zip_bytes(vec![(FAB, br#"{"id":"lib"}"#.to_vec()), ("META-INF/jars/i.jar", jar)]);
        fs::write(&path, &jar).unwrap();
        assert_eq!(compat::check_jar(&path, &env, None).status, compat::CompatStatus::Ok);
        assert_eq!(parse(&path, Platform::Fabric).unwrap().nested.iter().any(|m| m.id == "deep"), depth <= 4);
    }
}

#[test]
fn neo_manifest_boundary_and_cache_follow_patch_and_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "a.jar", FORGE, "[[mods]]\nmodId='a'");
    for (mc, modern) in [("1.20.4", false), ("1.20.5", true), ("24w13a", false), ("24w14a", true), ("1.21", true)] {
        let r = super::check(tmp.path(), Some(NeoForge), mc);
        assert_eq!(r.issues.len(), usize::from(modern), "{mc}");
        if modern { assert_eq!((r.issues[0].kind, r.issues[0].severity), ("wrongLoader", "warning")); }
        let env = compat::GameEnv { mc: mc.into(), loader: Some(NeoForge), loader_version: None, runtime_jar: None };
        assert_eq!(compat::check_jar(&tmp.path().join("a.jar"), &env, None).status == compat::CompatStatus::Problem, modern);
    }
    let inner = zip_bytes(vec![(FORGE, b"[[mods]]\nmodId='lib'\n[[dependencies.lib]]\nmodId='minecraft'\nversionRange='[1.8]'".to_vec())]);
    let path = tmp.path().join("neo.jar");
    fs::write(&path, zip_bytes(vec![(NEO, b"[[mods]]\nmodId='a'".to_vec()), ("META-INF/jarjar/lib.jar", inner)])).unwrap();
    let env = compat::GameEnv { mc: "1.20.5".into(), loader: Some(NeoForge), loader_version: None, runtime_jar: None };
    assert_eq!(compat::check_jar(&path, &env, None).status, compat::CompatStatus::Ok);
    assert_eq!(issues(tmp.path(), NeoForge), [("wrongLoader".into(), String::new())]);
}

#[test]
fn only_fabric_aliases_are_generic_and_none_are_primary() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("multi.jar");
    fs::write(&path, zip_bytes(vec![
        (FAB, br#"{"id":"a","provides":["fab"]}"#.to_vec()),
        (QUILT, br#"{"quilt_loader":{"id":"b","provides":["quilt"]}}"#.to_vec()),
        (NEO, b"[[mods]]\nmodId='c'\nprovides=['neo']".to_vec()),
    ])).unwrap();
    assert_eq!(compat::mod_ids(&path), ["a", "fab", "b", "c"]);
    assert_eq!(compat::primary_mod_ids(&path), ["a", "b", "c"]);
}

#[test]
fn pending_pack_returns_no_issues_before_resume() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(pending(tmp.path()).is_none());
    fs::write(tmp.path().join(".modpack-pending.json"), b"[]").unwrap();
    let report = pending(tmp.path()).unwrap();
    assert!(report.pending && report.issues.is_empty() && report.checked == 0);
}
