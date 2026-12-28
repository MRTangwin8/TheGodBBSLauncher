use super::*;

fn rules() -> RuleSet {
    RuleSet::parse(BUILTIN_RULES).expect("内置规则必须能解析")
}

fn ids(findings: &[Finding]) -> Vec<&str> {
    findings.iter().map(|f| f.id.as_str()).collect()
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("fixtures/", $name))
    };
}

#[test]
fn builtin_rules_are_valid() {
    let r = rules();
    assert!(r.len() >= 20);
    // 规则 id 用于覆盖合并，不能重复
    let file: RuleFile = serde_json::from_str(BUILTIN_RULES).unwrap();
    let mut seen = HashSet::new();
    for rule in &file.rules {
        assert!(seen.insert(rule.id.clone()), "规则 id 重复：{}", rule.id);
    }
}

#[test]
fn fabric_missing_and_wrong_version() {
    let f = rules().analyze(fixture!("fabric_deps.log"), Some(1));
    assert!(ids(&f).contains(&"fabric-missing-dependency"));
    let missing = f.iter().find(|x| x.id == "fabric-missing-dependency").unwrap();
    assert_eq!(missing.title, "模组缺少前置：fabric-api");
    assert!(missing.description.contains("Sodium Extra"));
    let wrong = f.iter().find(|x| x.id == "fabric-wrong-dependency-version").unwrap();
    assert!(wrong.description.contains("1.20.4"), "{}", wrong.description);
    assert!(wrong.description.contains("1.20.1"));
    assert!(wrong.description.contains("Minecraft"));
}

#[test]
fn fabric_chinese_locale_messages() {
    // 系统语言是中文时 Fabric 会输出中文错误（取自真实日志）
    let f = rules().analyze(fixture!("fabric_deps_zh.log"), Some(1));
    let missing = f.iter().find(|x| x.id == "fabric-missing-dependency").unwrap();
    assert_eq!(missing.title, "模组缺少前置：fabric-api");
    assert!(missing.description.contains("GodBBS Crash Test"), "{}", missing.description);
    let wrong = f.iter().find(|x| x.id == "fabric-wrong-dependency-version").unwrap();
    assert!(wrong.description.contains("Mod Menu"));
    assert!(wrong.description.contains("1.20.1"), "{}", wrong.description);
}

#[test]
fn fabric_language_neutral_reason() {
    let f = rules().analyze(fixture!("fabric_deps_neutral.log"), Some(1));
    let missing = f.iter().find(|x| x.id == "fabric-missing-dependency").unwrap();
    assert!(missing.description.contains("sodium-extra"));
    assert_eq!(missing.title, "模组缺少前置：fabric-api");
}

#[test]
fn forge_missing_dependency() {
    let f = rules().analyze(fixture!("forge_deps.log"), Some(1));
    let d = f.iter().find(|x| x.id == "forge-missing-dependency").unwrap();
    assert_eq!(d.title, "模组缺少前置：geckolib");
    assert!(d.description.contains("alexsmobs"));
    assert!(d.description.contains("[4.0,)"));
    assert!(!d.description.contains('{'), "未替换的占位符：{}", d.description);
}

#[test]
fn java_too_old_computes_required_version() {
    let f = rules().analyze(fixture!("java_too_old.log"), Some(1));
    assert_eq!(f[0].id, "java-too-old");
    assert!(f[0].description.contains("Java 21"), "{}", f[0].description);
    // 已经有具体结论，兜底的"缺少游戏文件"不应出现
    assert!(!ids(&f).contains(&"class-not-found"));
}

#[test]
fn legacy_forge_on_new_java() {
    let f = rules().analyze(fixture!("legacy_java.log"), Some(1));
    assert_eq!(f[0].id, "java-too-new-legacy");
}

#[test]
fn java_version_and_gc_messages() {
    let first = |log: &str| rules().analyze(log, Some(1)).into_iter().next().expect("要有结论");
    let f = first("Exception in thread \"main\" java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main : Unsupported major.minor version 52.0");
    assert_eq!(f.id, "java-too-old");
    assert!(f.description.contains("Java 8"), "{}", f.description);
    let f = first("java.lang.IllegalArgumentException: Unsupported class file major version 69");
    assert_eq!(f.id, "java-too-new");
    assert!(f.description.contains("Java 25"), "{}", f.description);
    let f = first("Error occurred during initialization of VM\nMultiple garbage collectors selected\nError: Could not create the Java Virtual Machine.");
    assert_eq!(f.id, "jvm-multiple-gc");
}

#[test]
fn out_of_memory() {
    let f = rules().analyze(fixture!("oom.log"), Some(-1));
    assert_eq!(f[0].id, "out-of-memory");
    assert!(f[0].description.contains("Java heap space"));
    assert_eq!(f[0].evidence.as_deref(), Some("java.lang.OutOfMemoryError: Java heap space"));
}

#[test]
fn natives_blocked() {
    let f = rules().analyze(fixture!("natives.log"), Some(1));
    assert_eq!(f[0].id, "natives-load-failed");
    assert!(f[0].description.contains("lwjgl.dll"));
}

#[test]
fn graphics_driver_from_hs_err() {
    let f = rules().analyze(fixture!("hs_err_intel.log"), Some(-1073741819));
    assert_eq!(f[0].id, "graphics-driver-crash");
    assert!(f[0].description.contains("ig9icd64.dll"));
    assert!(!ids(&f).contains(&"access-violation"), "有具体原因时不显示兜底");
}

#[test]
fn access_violation_by_exit_code_only() {
    let f = rules().analyze("nothing useful here", Some(-1073741819));
    assert_eq!(ids(&f), ["access-violation"]);
    assert!(f[0].description.contains("-1073741819"));
    assert!(rules().analyze("nothing useful here", Some(1)).is_empty());
}

#[test]
fn mod_built_for_other_loader_version() {
    // 真实崩溃：Sodium 0.9.2 在 NeoForge 26.3.0.97 上找不到注入目标
    let f = rules().analyze(fixture!("neoforge_sodium_mismatch.log"), Some(-1));
    assert_eq!(f[0].id, "mixin-target-missing");
    assert_eq!(f[0].title, "模组版本与游戏/加载器不匹配：sodium");
    assert!(!ids(&f).contains(&"mixin-failed"), "已被更具体的结论取代");
    assert!(!ids(&f).contains(&"graphics-driver-crash"), "Modules 列表里出现驱动 DLL 不代表崩在驱动里：{:?}", ids(&f));
}

#[test]
fn loopback_failure_is_not_blamed_on_the_mod() {
    // 真实崩溃：Debugify 只是第一个联网的模组，真正原因是 Java 建不了本地套接字
    let f = rules().analyze(fixture!("loopback.log"), Some(-1));
    assert_eq!(f[0].id, "loopback-connection");
    assert!(!ids(&f).contains(&"mod-init-failed"), "{:?}", ids(&f));
}

#[test]
fn mixin_conflict_names_mod() {
    let f = rules().analyze(fixture!("mixin.log"), Some(1));
    let m = f.iter().find(|x| x.id == "mixin-failed").unwrap();
    assert!(m.description.contains("create"));
}

#[test]
fn manual_crash_suppresses_generic() {
    let f = rules().analyze(fixture!("manual.log"), Some(-1));
    assert_eq!(ids(&f), ["manual-crash"]);
    assert_eq!(f[0].severity, Severity::Info);
}

#[test]
fn bad_jvm_argument() {
    let f = rules().analyze(fixture!("jvm_arg.log"), Some(1));
    assert_eq!(f[0].id, "jvm-bad-argument");
    assert!(f[0].description.contains("UseZGCC"));
    assert!(!f[0].description.contains("{opt2}"));
}

#[test]
fn clean_exit_keeps_only_specific_errors() {
    let text = format!("{}\njava.lang.ClassNotFoundException: optional.Thing", fixture!("forge_deps.log"));
    let mut a = analyze_run(&rules(), &text, &[], Some(0));
    keep_for_clean_exit(&mut a);
    assert_eq!(ids(&a.findings), ["forge-missing-dependency"]);
    let mut noise = analyze_run(&rules(), "java.lang.ClassNotFoundException: optional.Thing", &[], Some(0));
    keep_for_clean_exit(&mut noise);
    assert!(noise.findings.is_empty(), "正常退出时日志噪音不报");
}

#[test]
fn recognizes_normal_shutdown_from_log() {
    assert!(stopped_normally(fixture!("clean.log")));
    assert!(stopped_normally("[22:14:01] [Render thread/INFO]: Stopping!\n[22:14:02] [Render thread/WARN]: some mod noise"));
    assert!(stopped_normally("[12:00:00] [Client thread/INFO]: Stopping!"), "1.12 及以前的线程名");
    assert!(!stopped_normally("[22:14:01] [Render thread/INFO]: Loading world"));
    assert!(!stopped_normally("[22:14:01] [Render thread/INFO]: Stopping!\n#@!@# Game crashed! Crash report saved to: x"));
    assert!(!stopped_normally("[22:14:01] [Render thread/INFO]: [CHAT] <Steve> Stopping!"), "聊天里的字不算");
    let old = format!("[1] [Render thread/INFO]: Stopping!\n{}", "[2] [main/INFO]: line\n".repeat(400));
    assert!(!stopped_normally(&old), "只看结尾：很早以前的 Stopping! 不算");
}

#[test]
fn clean_log_has_no_findings() {
    assert!(rules().analyze(fixture!("clean.log"), Some(0)).is_empty());
}

#[test]
fn errors_sort_before_warnings() {
    let text = format!("{}\n{}", fixture!("oom.log"), "java.lang.ClassNotFoundException: a.b");
    let f = rules().analyze(&text, Some(1));
    assert_eq!(f[0].severity, Severity::Error);
}

#[test]
fn user_rules_override_and_extend() {
    let custom = r#"{"version": 2, "rules": [
        {"id": "out-of-memory", "title": "自定义内存规则", "severity": "warning", "patterns": ["OutOfMemoryError"], "description": "改过了"},
        {"id": "my-rule", "title": "我的规则", "severity": "info", "patterns": ["SpecialMarker"], "description": "命中"}
    ]}"#;
    let r = RuleSet::with_override(BUILTIN_RULES, Some(custom)).unwrap();
    assert_eq!(r.version, 2);
    let f = r.analyze("java.lang.OutOfMemoryError\nSpecialMarker", None);
    assert!(f.iter().any(|x| x.title == "自定义内存规则" && x.description == "改过了"));
    assert!(f.iter().any(|x| x.id == "my-rule"));
}

#[test]
fn reports_which_rule_has_bad_regex() {
    let bad = r#"{"version": 1, "rules": [{"id": "broken", "title": "t", "severity": "error", "patterns": ["(unclosed"], "description": "d"}]}"#;
    let err = RuleSet::parse(bad).err().unwrap().to_string();
    assert!(err.contains("broken"), "{err}");
}

#[test]
fn collects_new_crash_files_only() {
    let dir = tempfile::tempdir().unwrap();
    let reports = dir.path().join("crash-reports");
    std::fs::create_dir_all(&reports).unwrap();
    std::fs::write(reports.join("crash-2020-01-01_00.00.00-client.txt"), "old").unwrap();
    let since = SystemTime::now() + std::time::Duration::from_secs(3600);
    assert!(collect_crash_files(dir.path(), since).is_empty(), "启动前的旧报告不算");
    std::fs::write(dir.path().join("hs_err_pid42.log"), "x").unwrap();
    let files = collect_crash_files(dir.path(), SystemTime::UNIX_EPOCH);
    assert_eq!(files.len(), 2);
}

#[test]
fn tail_respects_char_boundaries() {
    let s = "中文日志";
    assert_eq!(tail(s, 4), "志");
    assert_eq!(tail("abc", 10), "abc");
}

#[test]
fn diagnostic_evidence_does_not_expose_credentials() {
    let text = "java.lang.OutOfMemoryError: Java heap space --accessToken secret-access";
    let findings = rules().analyze(text, Some(1));
    let serialized = serde_json::to_string(&findings).unwrap();
    assert!(serialized.contains("OutOfMemoryError"));
    assert!(!serialized.contains("secret-access"));
}

#[test]
fn known_tokens_are_removed_from_all_diagnostic_fields() {
    let mut analysis = CrashAnalysis {
        exit_code: Some(1),
        findings: vec![Finding {
            id: "test".into(),
            title: "secret-value".into(),
            severity: Severity::Error,
            description: "secret-value".into(),
            solutions: vec!["secret-value".into()],
            evidence: Some("secret-value".into()),
            generic: false,
        }],
        files: vec!["secret-value/report.log".into()],
    };
    analysis.redact(&LogRedactor::new(["secret-value".into()]));
    assert!(!serde_json::to_string(&analysis).unwrap().contains("secret-value"));
    assert_eq!(analysis.findings[0].id, "test");
}

#[test]
fn credentials_in_crash_files_are_redacted_too() {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("crash.txt");
    std::fs::write(&report, "java.lang.OutOfMemoryError: Java heap space Authorization: Bearer secret-token").unwrap();
    let analysis = analyze_run(&rules(), "", &[report], Some(1));
    assert!(!analysis.findings.is_empty());
    assert!(!serde_json::to_string(&analysis).unwrap().contains("secret-token"));
}

#[test]
fn long_tokens_are_redacted_before_evidence_is_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("crash.txt");
    let token = "private-token-fragment".repeat(50);
    std::fs::write(&report, format!("java.lang.OutOfMemoryError: Java heap space {token}")).unwrap();
    let analysis = analyze_run_with_redactor(&rules(), "", &[report], Some(1), &LogRedactor::new([token]));
    assert!(!analysis.findings.is_empty());
    assert!(!serde_json::to_string(&analysis).unwrap().contains("private-token-fragment"));
}
