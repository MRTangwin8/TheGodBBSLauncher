//! 配置类小文件（账号、设置、实例配置）的安全读写。
//!
//! 直接覆盖写会先把原文件清空：这时磁盘满了或断电，文件就只剩一半，下次启动读不出来，账号和设置全没了。
//! 所以先写同目录的临时文件、落盘，再改名换上去；中途失败时原文件一个字节都不动。

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    // 有人会把配置文件做成符号链接：写到它指向的文件，不要把链接本身换掉
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        #[cfg(unix)]
        if let Ok(m) = std::fs::metadata(&path) {
            f.set_permissions(m.permissions())?;
        }
        f.write_all(data.as_ref())?;
        f.sync_all()?;
        drop(f);
        replace(&tmp, &path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// 改名覆盖。Windows 上杀毒软件可能正好占着目标文件，稍等再试几次
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_retry(from, to, 5)
}

/// 最多等 0.02 × max² 秒左右；整个文件夹改名时里面任何一个文件被占着都会失败，要多等一会儿
pub fn rename_retry(from: &Path, to: &Path, max: u64) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if cfg!(windows) && tries < max && e.kind() != std::io::ErrorKind::NotFound => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(40 * tries));
            }
            r => return r,
        }
    }
}

/// 读 JSON 配置。文件在但读不懂时，先另存一份 `<文件名>.broken` 再返回 None：
/// 调用方会用默认值顶上、之后还会把它写回去，不留备份就彻底找不回来了
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(_) => {
            if !text.trim().is_empty() {
                let mut backup = path.as_os_str().to_owned();
                backup.push(".broken");
                let _ = std::fs::copy(path, PathBuf::from(backup));
            }
            None
        }
    }
}

// 更新事务只能读旧实例，解析失败时不能在里面写 .broken，也不能用默认值继续。
pub fn read_json_strict<T: DeserializeOwned>(path: &Path) -> crate::engine::Result<T> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_content_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub").join("a.json");
        write_atomic(&f, "1").unwrap();
        write_atomic(&f, "22").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "22");
        assert_eq!(std::fs::read_dir(f.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn atomic_write_accepts_long_file_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{}.json", "x".repeat(245)));
        write_atomic(&path, "ok").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"ok");
    }

    #[test]
    fn failed_write_keeps_the_original() {
        let dir = tempfile::tempdir().unwrap();
        // 目标是个非空文件夹，改名一定失败
        let target = dir.path().join("a.json");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), "x").unwrap();
        assert!(write_atomic(&target, "new").is_err());
        assert!(target.join("keep").is_file());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "临时文件要清掉");
    }

    #[test]
    fn broken_json_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("accounts.json");
        assert_eq!(read_json::<Vec<u32>>(&f), None);
        std::fs::write(&f, "[1, 2").unwrap();
        assert_eq!(read_json::<Vec<u32>>(&f), None);
        assert_eq!(std::fs::read_to_string(dir.path().join("accounts.json.broken")).unwrap(), "[1, 2");
        std::fs::write(&f, "[1, 2]").unwrap();
        assert_eq!(read_json::<Vec<u32>>(&f), Some(vec![1, 2]));
    }
}
