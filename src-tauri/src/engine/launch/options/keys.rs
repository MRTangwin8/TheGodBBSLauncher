use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use serde::Serialize;

use crate::engine::{fsutil, safepath, Error, Result};
use crate::engine::launch::since;

// 只收录 LWJGL2 和 GLFW 两边都有对应含义的键；国际键、系统电源键等不能靠位置猜。
const KEYS: &[(i32, &str)] = &[
    (0,"unknown"), (1,"escape"), (2,"1"), (3,"2"), (4,"3"), (5,"4"), (6,"5"), (7,"6"), (8,"7"), (9,"8"), (10,"9"), (11,"0"),
    (12,"minus"), (13,"equal"), (14,"backspace"), (15,"tab"), (16,"q"), (17,"w"), (18,"e"), (19,"r"), (20,"t"), (21,"y"),
    (22,"u"), (23,"i"), (24,"o"), (25,"p"), (26,"left.bracket"), (27,"right.bracket"), (28,"enter"), (29,"left.control"),
    (30,"a"), (31,"s"), (32,"d"), (33,"f"), (34,"g"), (35,"h"), (36,"j"), (37,"k"), (38,"l"), (39,"semicolon"),
    (40,"apostrophe"), (41,"grave.accent"), (42,"left.shift"), (43,"backslash"), (44,"z"), (45,"x"), (46,"c"), (47,"v"),
    (48,"b"), (49,"n"), (50,"m"), (51,"comma"), (52,"period"), (53,"slash"), (54,"right.shift"), (55,"keypad.multiply"),
    (56,"left.alt"), (57,"space"), (58,"caps.lock"), (59,"f1"), (60,"f2"), (61,"f3"), (62,"f4"), (63,"f5"), (64,"f6"),
    (65,"f7"), (66,"f8"), (67,"f9"), (68,"f10"), (69,"num.lock"), (70,"scroll.lock"), (71,"keypad.7"), (72,"keypad.8"),
    (73,"keypad.9"), (74,"keypad.subtract"), (75,"keypad.4"), (76,"keypad.5"), (77,"keypad.6"), (78,"keypad.add"),
    (79,"keypad.1"), (80,"keypad.2"), (81,"keypad.3"), (82,"keypad.0"), (83,"keypad.decimal"), (87,"f11"), (88,"f12"),
    (100,"f13"), (101,"f14"), (102,"f15"), (103,"f16"), (104,"f17"), (105,"f18"), (113,"f19"), (141,"keypad.equal"),
    (156,"keypad.enter"), (157,"right.control"), (181,"keypad.divide"), (183,"print.screen"), (184,"right.alt"),
    (197,"pause"), (199,"home"), (200,"up"), (201,"page.up"), (203,"left"), (205,"right"), (207,"end"), (208,"down"),
    (209,"page.down"), (210,"insert"), (211,"delete"), (219,"left.win"), (220,"right.win"), (221,"menu"),
];
const MOUSE: &[&str] = &["left", "right", "middle", "4", "5", "6", "7", "8"];

fn named(code: i32) -> Option<String> {
    if (-100..=-93).contains(&code) {
        return Some(format!("key.mouse.{}", MOUSE[(code + 100) as usize]));
    }
    KEYS.iter().find(|(c, _)| *c == code).map(|(_, name)| format!("key.keyboard.{name}"))
}

fn numeric(key: &str) -> Option<i32> {
    if let Some(mouse) = key.strip_prefix("key.mouse.") {
        return MOUSE.iter().position(|&n| n == mouse).map(|i| i as i32 - 100);
    }
    let name = key.strip_prefix("key.keyboard.")?;
    KEYS.iter().find(|(_, n)| *n == name).map(|(c, _)| *c)
}

fn convert(value: &str, modern: bool, forge: bool) -> Option<String> {
    let (key, modifier) = value.split_once(':').unwrap_or((value, "NONE"));
    if modifier != "NONE" && !(forge && matches!(modifier, "SHIFT" | "CONTROL" | "ALT")) {
        return None;
    }
    let mut out = match (key.parse::<i32>(), modern) {
        (Ok(code), true) => named(code)?,
        (Ok(code), false) if (-100..=255).contains(&code) => code.to_string(),
        (Err(_), false) => numeric(key)?.to_string(),
        (Err(_), true) if numeric(key).is_some()
            || key.strip_prefix("key.keyboard.f").is_some_and(|n| matches!(n, "20" | "21" | "22" | "23" | "24" | "25"))
            || key.strip_prefix("scancode.").is_some_and(|n| n.parse::<u16>().is_ok()) => key.into(),
        _ => return None,
    };
    if modifier != "NONE" {
        out.push(':');
        out.push_str(modifier);
    }
    Some(out)
}

fn common_key(key: &str, value: &str) -> bool {
    (matches!(key, "mouseSensitivity" | "invertYMouse" | "fov" | "guiScale" | "autoJump" | "toggleCrouch" | "toggleSprint") || key.starts_with("soundCategory_"))
        && (matches!(value, "true" | "false") || value.parse::<f64>().is_ok_and(f64::is_finite))
}

fn world_version(path: &Path) -> Option<u64> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).ok()?).ok()?;
    let v: serde_json::Value = serde_json::from_reader(zip.by_name("version.json").ok()?.take(1 << 20)).ok()?;
    v["world_version"].as_u64().filter(|v| (1..=i32::MAX as u64).contains(v))
}

#[derive(Default, Debug, Serialize)]
pub struct Copied {
    copied: usize,
    skipped: usize,
    common: usize,
}

fn merge(src: &[u8], dst: &[u8], mc: &str, jar: &Path, forge: bool, common: bool, lang: &str) -> Result<(Vec<u8>, Copied)> {
    let lines = || dst.split_inclusive(|&b| b == b'\n');
    let fields = || lines().filter_map(|l| std::str::from_utf8(l).ok()?.trim_end_matches(['\r', '\n']).split_once(':'));
    let version = fields().filter(|(k, _)| *k == "version").find_map(|(_, v)| v.parse::<i32>().ok());
    let numeric_keys = || fields().any(|(k, v)| k.starts_with("key_") && v.split(':').next().unwrap().parse::<i32>().is_ok());
    let named_keys = || fields().any(|(k, v)| k.starts_with("key_") && ["key.keyboard.", "key.mouse.", "scancode."].iter().any(|prefix| v.starts_with(prefix)));
    let world = std::cell::LazyCell::new(|| world_version(jar));
    let modern = if crate::engine::meta::version::looks_like_mc(mc) {
        since(mc, 13, (17, 43))
    } else if world.is_some() || version.is_some_and(|v| v >= 1631) || named_keys() {
        true
    } else if numeric_keys() {
        false
    } else {
        return Err(Error::coded("optionsVersion", &[], "无法判断目标游戏版本，请先「补全文件」或确认游戏版本"));
    };
    let mut result = Copied::default();
    let mut changes = BTreeMap::new();
    let mut swap = None;
    for raw in src.split(|&b| b == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        let Some((k, v)) = std::str::from_utf8(line).ok().filter(|s| !s.contains(char::is_control)).and_then(|s| s.split_once(':')) else {
            result.skipped += usize::from(line.starts_with(b"key_"));
            continue;
        };
        if k.starts_with("key_") {
            let Some(value) = convert(v, modern, forge) else { result.skipped += 1; continue };
            if matches!(k, "key_key.swapHands" | "key_key.swapOffhand") {
                if swap.is_none() || k == "key_key.swapOffhand" { swap = Some(value); }
            } else {
                result.copied += usize::from(changes.insert(k, value).is_none());
            }
        } else if common && common_key(k, v) {
            result.common += usize::from(changes.insert(k, v.into()).is_none());
        }
    }
    if let Some(value) = swap {
        result.copied += 1;
        changes.insert("key_key.swapHands", value.clone());
        changes.insert("key_key.swapOffhand", value);
    }
    if super::valid(lang) && !lines().any(|l| l.starts_with(b"lang:")) {
        changes.insert("lang", super::for_version(lang, modern || since(mc, 11, (16, 32))));
    }
    let migrate = if modern {
        version.map_or_else(numeric_keys, |v| v < 1631)
    } else {
        fields().any(|(k, v)| k.starts_with("key_") && (v.starts_with("key.") || v.starts_with("scancode.")))
    };
    // 旧设置只迁移到 1.13.2，后续的数据修复仍交给游戏。
    if modern && (migrate || version.is_none()) {
        changes.insert("version", if migrate { 1631 } else { world.unwrap_or(1631) }.to_string());
    }
    let newline: &[u8] = if lines().next().is_some_and(|l| l.ends_with(b"\r\n")) { b"\r\n" } else { b"\n" };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in lines() {
        let key = line.iter().position(|&b| b == b':').and_then(|i| std::str::from_utf8(&line[..i]).ok());
        let replacement = if let Some((k, value)) = key.and_then(|k| changes.get_key_value(k)) {
            seen.insert(*k);
            Some(format!("{k}:{value}"))
        } else if migrate && !modern && key == Some("version") {
            continue;
        } else if migrate && line.starts_with(b"key_") {
            let Some((k, v)) = std::str::from_utf8(line).ok().and_then(|s| s.trim_end_matches(['\r', '\n']).split_once(':')) else { continue };
            let Some(value) = convert(v, modern, forge) else { continue };
            Some(format!("{k}:{value}"))
        } else if migrate && modern && key == Some("lang") {
            out.extend(line.iter().map(u8::to_ascii_lowercase));
            continue;
        } else { None };
        if let Some(value) = replacement {
            out.extend_from_slice(value.as_bytes());
            if line.ends_with(b"\r\n") { out.extend_from_slice(b"\r\n"); }
            else if line.ends_with(b"\n") { out.push(b'\n'); }
        } else {
            out.extend_from_slice(line);
        }
    }
    for (k, value) in changes {
        if seen.contains(k) { continue; }
        if !out.is_empty() && !out.ends_with(b"\n") { out.extend_from_slice(newline); }
        out.extend_from_slice(format!("{k}:{value}").as_bytes());
        out.extend_from_slice(newline);
    }
    Ok((out, result))
}

#[derive(Serialize)]
pub struct Source {
    id: String,
    keys: usize,
    modified: u64,
}

pub fn sources(target: &Path, dirs: impl Iterator<Item = (String, std::path::PathBuf)>) -> Result<Vec<Source>> {
    let mut seen = HashSet::from([target.canonicalize()?]);
    let mut list = Vec::new();
    for (id, dir) in dirs {
        let Ok(path) = dir.canonicalize() else { continue };
        if !seen.insert(path) { continue; }
        let file = dir.join("options.txt");
        let Ok(bytes) = fs::read(&file) else { continue };
        let keys = bytes.split(|&b| b == b'\n').filter(|l| l.starts_with(b"key_") && l.contains(&b':')).count();
        if keys > 0 {
            let modified = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            list.push(Source { id, keys, modified });
        }
    }
    list.sort_by_key(|s| std::cmp::Reverse(s.modified));
    Ok(list)
}

pub fn copy(from: &Path, to: &Path, mc: &str, jar: &Path, forge: bool, common: bool, lang: &str) -> Result<Copied> {
    if from.canonicalize()? == to.canonicalize()? {
        return Err(Error::coded("optionsShared", &[], "这两个版本本来就共用一份设置"));
    }
    let src = fs::read(from.join("options.txt")).map_err(|_| Error::coded("optionsSource", &[], "无法读取来源设置，请重新选择版本"))?;
    let file = to.join("options.txt");
    let backup = to.join("options.txt.bak");
    safepath::no_links(to, &file)?;
    safepath::no_links(to, &backup)?;
    let original = match fs::read(&file) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let (bytes, result) = merge(&src, original.as_deref().unwrap_or_default(), mc, jar, forge, common, lang)?;
    if result.copied + result.common != 0 {
        let write = |path: &Path, bytes| fsutil::write_atomic(path, bytes).map_err(|e| {
            let name = path.display();
            Error::coded("optionsWrite", &[("name", &name), ("reason", &e)], format!("写入「{name}」失败，请检查文件权限和可用空间：{e}"))
        });
        if let Some(old) = original { write(&backup, old)?; }
        write(&file, bytes)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn unknown_mc_preserves_modern_options() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        fs::write(from.path().join("options.txt"), "key_jump:57").unwrap();
        let file = to.path().join("options.txt");
        let run = || copy(from.path(), to.path(), "Pack", Path::new("missing.jar"), false, false, "zh_cn");
        fs::write(&file, "fov:0").unwrap();
        assert!(matches!(run(), Err(Error::Coded { key: "optionsVersion", .. })));
        assert!(!to.path().join("options.txt.bak").exists());
        assert_eq!(fs::read(&file).unwrap(), b"fov:0");
        for line in ["version:3953", "key_custom:key.keyboard.f25", "key_custom:key.mouse.4", "key_custom:scancode.12"] {
            fs::write(&file, line).unwrap();
            run().unwrap();
            let out = fs::read_to_string(&file).unwrap();
            assert!(out.contains(line) && out.contains("key_jump:key.keyboard.space") && out.contains("lang:zh_cn"));
        }
        fs::write(&file, "key_other:17").unwrap();
        run().unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("key_jump:57"));
    }

    #[test]
    fn keyboard_and_mouse_roundtrip() {
        for code in KEYS.iter().map(|p| p.0).chain(-100..=-93) {
            let key = named(code).unwrap();
            assert_eq!(numeric(&key), Some(code));
            assert_eq!(convert(&key, false, false), Some(code.to_string()));
        }
        for (code, key) in [(17,"w"),(30,"a"),(31,"s"),(32,"d"),(57,"space"),(42,"left.shift"),(29,"left.control"),(18,"e"),(16,"q"),(63,"f5"),(82,"keypad.0"),(0,"unknown")] {
            assert_eq!(named(code).unwrap(), format!("key.keyboard.{key}"));
        }
        for (code, key) in [(-100,"left"),(-99,"right"),(-98,"middle"),(-97,"4")] {
            assert_eq!(named(code).unwrap(), format!("key.mouse.{key}"));
        }
        assert_eq!(convert("key.keyboard.c:CONTROL", false, true).as_deref(), Some("46:CONTROL"));
        assert_eq!(convert("46:NONE", true, false).as_deref(), Some("key.keyboard.c"));
        assert!(convert("46:SHIFT", true, false).is_none());
        assert!(convert("999", true, false).is_none());
        assert!(convert("key.keyboard.f25", false, true).is_none());
    }

    #[test]
    fn snapshot_boundary_and_safe_settings() {
        let src = b"key_key.swapHands:17\nkey_x:key.keyboard.c:CONTROL\nkey_y:18\rfoo:1\nkey_\x00:17\nsoundCategory_music:0.1\nmouseSensitivity:NaN\nfov:1\nautoJump:false\nlang:zh_CN\nversion:555\ngamma:99\n";
        for mc in ["1.13", "1.21.4", "17w43a", "18w01a", "26.1-snapshot-2"] {
            let (out, r) = merge(src, b"key_key.swapOffhand:old\r\nraw:\x81\x88\r\n", mc, Path::new(""), false, true, "zh_cn").unwrap();
            assert_eq!((r.copied, r.skipped, r.common), (1,3,3));
            assert_eq!(out, b"key_key.swapOffhand:key.keyboard.w\r\nraw:\x81\x88\r\nautoJump:false\r\nfov:1\r\nkey_key.swapHands:key.keyboard.w\r\nlang:zh_cn\r\nsoundCategory_music:0.1\r\nversion:1631\r\n");
        }
        for mc in ["1.12.2", "17w42a", "16w50a"] {
            let (out, _) = merge(src, b"lang:en_us", mc, Path::new(""), false, false, "zh_cn").unwrap();
            assert_eq!(out, b"lang:en_us\nkey_key.swapHands:17\nkey_key.swapOffhand:17\n");
        }
        assert!(merge(src, b"", "1.8.9", Path::new(""), false, false, "zh_cn").unwrap().0.ends_with(b"lang:zh_CN\n"));
    }

    #[test]
    fn new_file_and_invalid_version_are_safe_for_modern_keys() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (from, to) = (a.path(), b.path());
        let jar = to.join("absent.jar");
        fs::write(from.join("options.txt"), "key_key.swapOffhand:key.keyboard.c:CONTROL\nkey_x:17:NONE\nlang:en_US\n").unwrap();
        let r = copy(from, to, "1.13.2", &jar, false, false, "zh_cn").unwrap();
        assert_eq!((r.copied, r.skipped), (1, 1));
        let file = to.join("options.txt");
        assert!(!to.join("options.txt.bak").exists());
        assert_eq!(fs::read(&file).unwrap(), b"key_x:key.keyboard.w\nlang:zh_cn\nversion:1631\n");
        fs::write(&file, b"version:bad\nlang:ja_jp\n").unwrap();
        copy(from, to, "1.16", &jar, true, false, "zh_cn").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"version:1631\nlang:ja_jp\nkey_key.swapHands:key.keyboard.c:CONTROL\nkey_key.swapOffhand:key.keyboard.c:CONTROL\nkey_x:key.keyboard.w\n");
        fs::write(from.join("options.txt"), b"key_x:9999\n").unwrap();
        let before = fs::read(&file).unwrap();
        assert_eq!(copy(from, to, "1.21", &jar, false, false, "zh_cn").unwrap().skipped, 1);
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read(to.join("options.txt.bak")).unwrap(), b"version:bad\nlang:ja_jp\n");
    }

    #[test]
    fn shared_options_migrate_uncovered_keys_both_ways() {
        let src = b"key_x:17\n";
        for prefix in ["version:1343\r\n", "version:bad\r\n", ""] {
            let dst = format!("{prefix}lang:zh_CN\r\nkey_x:999\r\nkey_y:-100\r\nkey_z:999\r\n");
            let (out, count) = merge(src, dst.as_bytes(), "1.21", Path::new(""), false, false, "en_us").unwrap();
            assert_eq!((count.copied, count.skipped, count.common), (1, 0, 0));
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("lang:zh_cn\r\nkey_x:key.keyboard.w\r\nkey_y:key.mouse.left\r\n"));
            assert!(text.contains("version:1631\r\n") && !text.contains("key_z"));
        }
        let dst = b"version:3120\nkey_y:key.mouse.left\nkey_z:key.keyboard.f25\nlang:ja_jp\n";
        let run = |mc| merge(src, dst, mc, Path::new(""), false, false, "en_us").unwrap().0;
        assert_eq!(run("1.12.2"), b"key_y:-100\nlang:ja_jp\nkey_x:17\n");
        assert!(run("1.21").starts_with(dst));
    }

    #[test]
    fn missing_language_uses_launcher_even_with_common_settings() {
        for (mc, expected) in [("1.8.9", "ja_JP"), ("1.12.2", "ja_jp"), ("1.21", "ja_jp")] {
            let (out, _) = merge(b"lang:en_us\nkey_x:17", b"", mc, Path::new(""), false, true, "ja_jp").unwrap();
            assert!(String::from_utf8(out).unwrap().contains(&format!("lang:{expected}\n")));
        }
    }

    #[test]
    fn copy_backs_up_and_deduplicates_actual_directories() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (from, to) = (a.path(), b.path());
        let jar = to.join("client.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&jar).unwrap());
        zip.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"world_version":3953}"#).unwrap();
        zip.finish().unwrap();
        fs::write(from.join("options.txt"), "key_x:-100\n").unwrap();
        let file = to.join("options.txt");
        fs::write(&file, b"key_x:old\n").unwrap();
        let list = sources(to, [to, from, from].into_iter().map(|p| ("id".into(), p.into()))).unwrap();
        assert_eq!((list.len(), list[0].keys), (1,1));
        assert!(copy(from, from, "1.21", &jar, false, false, "zh_cn").is_err());
        copy(from, to, "MyPack", &jar, false, false, "zh_cn").unwrap();
        assert_eq!(fs::read(to.join("options.txt.bak")).unwrap(), b"key_x:old\n");
        assert_eq!(fs::read(&file).unwrap(), b"key_x:key.mouse.left\nlang:zh_cn\nversion:3953\n");
        fs::write(&file, "version:1234\n").unwrap();
        copy(from, to, "1.21", &jar, false, false, "zh_cn").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"version:1631\nkey_x:key.mouse.left\nlang:zh_cn\n");
    }
}
