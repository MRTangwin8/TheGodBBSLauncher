//! 整合包没下完的文件清单：`versions/<id>/.modpack-pending.json`。
//!
//! 整合包动辄几百个文件，有一两个下载失败很常见。失败时不删已经下好的，把清单留在版本目录里，
//! 之后「继续安装 / 补全文件」或直接启动都会接着下，全部到齐才删掉清单。
//! 手动把缺的文件放到对应位置也算数（有 SHA1 的会核对）。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::PackFile;
use crate::engine::download::{DownloadReport, DownloadTask, Downloader, ProgressFn};
use crate::engine::{fsutil, safepath, Error, Result};

const FILE_NAME: &str = ".modpack-pending.json";

#[derive(Debug, Serialize, Deserialize)]
struct Item {
    path: String,
    url: String,
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    size: u64,
}

fn file(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

pub fn exists(dir: &Path) -> bool {
    file(dir).is_file()
}

/// 记下还要下载的文件；一个都没有就不留清单
pub fn save(dir: &Path, files: &[PackFile]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let items: Vec<Item> = files.iter().map(|f| Item { path: f.path.clone(), url: f.url.clone(), sha1: f.sha1.clone(), size: f.size }).collect();
    fsutil::write_atomic(&file(dir), serde_json::to_string(&items)?)?;
    Ok(())
}

/// 清单 → 下载任务。清单在磁盘上放着，路径和网址重新检查一遍，不合格的丢掉
fn tasks(dir: &Path) -> Vec<DownloadTask> {
    let items: Vec<Item> = fsutil::read_json(&file(dir)).unwrap_or_default();
    items
        .into_iter()
        .filter(|i| i.url.starts_with("https://") || i.url.starts_with("http://"))
        .filter_map(|i| {
            let path = safepath::join(dir, &i.path)?;
            safepath::no_links(dir, &path).ok()?;
            Some(DownloadTask { url: i.url, path, sha1: i.sha1, size: (i.size > 0).then_some(i.size) })
        })
        .collect()
}

/// 接着下载清单里的文件；没有清单返回空报告。全部到齐后删掉清单，还差文件就报错（清单留着，下次继续）
pub async fn resume(downloader: &Downloader, dir: &Path, on_progress: ProgressFn) -> Result<DownloadReport> {
    if !exists(dir) {
        return Ok(DownloadReport::default());
    }
    let mut report = downloader.download_all(tasks(dir), on_progress).await;
    crate::engine::cancel::check()?;
    if report.failed.is_empty() || !report.unhashed_downloads.is_empty() {
        super::update::Baseline::complete(dir, std::mem::take(&mut report.unhashed_downloads), report.failed.is_empty()).await?;
    }
    if let Some(f) = report.failed.first() {
        // 只显示包内的相对路径，完整路径太长看不清
        let failed = Path::new(&f.path);
        let path = failed.strip_prefix(dir).unwrap_or(failed).display();
        return Err(Error::coded(
            "modpack.partial",
            &[("n", &report.failed.len()), ("path", &path), ("reason", &f.reason)],
            format!("整合包还有 {} 个文件没下好，例如 {}：{}。已经下好的都保留着，可以继续安装", report.failed.len(), path, f.reason),
        ));
    }
    std::fs::remove_file(file(dir))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::mirror::Source;
    use std::sync::Arc;

    fn pack_file(path: &str, url: &str) -> PackFile {
        PackFile { path: path.into(), url: url.into(), sha1: None, size: 0 }
    }

    #[test]
    fn stored_paths_and_urls_are_checked_again() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &[]).unwrap();
        assert!(!exists(dir.path()), "没有要下的就不留清单");
        save(dir.path(), &[pack_file("mods/a.jar", "https://x/a"), pack_file("../b.jar", "https://x/b"), pack_file("mods/c.jar", "file:///c")]).unwrap();
        let t = tasks(dir.path());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].path, dir.path().join("mods").join("a.jar"));
    }

    #[tokio::test]
    async fn failure_keeps_finished_files_and_a_later_run_completes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("mods")).unwrap();
        std::fs::write(dir.path().join("mods/done.jar"), "done").unwrap();
        // 端口 1 上没有服务，一定连不上
        save(dir.path(), &[pack_file("mods/done.jar", "http://127.0.0.1:1/done"), pack_file("mods/missing.jar", "http://127.0.0.1:1/missing")]).unwrap();
        let mut d = Downloader::new(reqwest::Client::builder().no_proxy().build().unwrap(), Source::Official, 2);
        d.retries = 1;
        let err = resume(&d, dir.path(), Arc::new(|_| {})).await.unwrap_err();
        assert!(err.to_string().contains("还有 1 个文件"), "{err}");
        assert!(err.to_string().contains(&format!("例如 {}：", Path::new("mods").join("missing.jar").display())), "{err}");
        assert!(exists(dir.path()));
        assert!(dir.path().join("mods/done.jar").is_file(), "下好的不能删");

        std::fs::write(dir.path().join("mods/missing.jar"), "manual").unwrap();
        resume(&d, dir.path(), Arc::new(|_| {})).await.unwrap();
        assert!(!exists(dir.path()), "到齐了就删掉清单");
    }
}
