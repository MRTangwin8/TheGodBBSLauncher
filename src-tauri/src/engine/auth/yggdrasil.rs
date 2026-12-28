//! 外置登录：Yggdrasil API + authlib-injector。
//! 规范见 https://github.com/yushijinhun/authlib-injector/wiki

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use super::Secret;
use crate::engine::download::{DownloadTask, Downloader};
use crate::engine::install::fetch_json;
use crate::engine::{Error, Result};

const INJECTOR_LATEST: &str = "https://authlib-injector.yushi.moe/artifact/latest.json";

#[derive(Debug, Clone)]
pub struct ServerInfo {
    /// API 根地址，不带结尾斜杠
    pub api_root: String,
    pub name: String,
    /// 根地址返回的元数据原文，启动时 base64 后预先喂给 authlib-injector，省一次请求
    pub metadata: String,
}

#[derive(Debug, Clone)]
pub struct YggSession {
    pub name: String,
    pub uuid: String,
    pub secret: Secret,
}

/// 用户输入的地址可能是皮肤站首页，按 ALI 头（X-Authlib-Injector-API-Location）找到真正的 API 根
pub async fn resolve_server(client: &reqwest::Client, input: &str) -> Result<ServerInfo> {
    let mut url = input.trim().to_string();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        url = format!("https://{url}");
    }
    let resp = client.get(&url).send().await?;
    if let Some(loc) = resp.headers().get("x-authlib-injector-api-location").and_then(|v| v.to_str().ok()) {
        let base = reqwest::Url::parse(&url).map_err(|e| Error::Other(e.to_string()))?;
        let api = base.join(loc).map_err(|e| Error::Other(e.to_string()))?.to_string();
        if api.trim_end_matches('/') != url.trim_end_matches('/') {
            url = api;
        }
    }
    let url = url.trim_end_matches('/').to_string();
    // 之后密码会发到这个地址，明文 http 只允许本机调试用
    ensure_secure(&url)?;
    let resp = client.get(&url).send().await?;
    if let Some(e) = Error::auth_unavailable(resp.status().as_u16()) {
        return Err(e);
    }
    let metadata = resp.text().await?;
    let v: Value = serde_json::from_str(&metadata)
        .map_err(|_| Error::coded("auth.notYgg", &[], "这个地址不是 Yggdrasil 认证服务器"))?;
    if v.get("meta").is_none() {
        return Err(Error::coded("auth.notYgg", &[], "这个地址不是 Yggdrasil 认证服务器"));
    }
    Ok(ServerInfo {
        name: v["meta"]["serverName"].as_str().unwrap_or("外置登录").to_string(),
        api_root: url,
        metadata,
    })
}

/// 启动时用的服务器信息。连不上时（`offline` 或临时故障）用上次成功时存下的，都没有返回 None
pub async fn server_for_launch(client: &reqwest::Client, cache_dir: &Path, api_root: &str, offline: bool) -> Result<Option<ServerInfo>> {
    use sha1::{Digest, Sha1};
    let file = cache_dir.join(format!("{}.json", hex::encode(Sha1::digest(api_root.as_bytes()))));
    if !offline {
        match resolve_server(client, api_root).await {
            Ok(info) => {
                let _ = crate::engine::fsutil::write_atomic(&file, &info.metadata);
                return Ok(Some(info));
            }
            Err(e) if e.is_transient() => {}
            Err(e) => return Err(e),
        }
    }
    let Some(v) = crate::engine::fsutil::read_json::<Value>(&file) else { return Ok(None) };
    Ok(Some(ServerInfo {
        name: v["meta"]["serverName"].as_str().unwrap_or("外置登录").to_string(),
        api_root: api_root.to_string(),
        metadata: v.to_string(),
    }))
}

fn ensure_secure(url: &str) -> Result<()> {
    let u = reqwest::Url::parse(url).map_err(|e| Error::Other(format!("地址格式不对：{e}")))?;
    let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if u.scheme() == "https" || (u.scheme() == "http" && local) {
        Ok(())
    } else {
        Err(Error::coded("auth.yggHttps", &[], "认证服务器必须使用 https，否则密码会明文传输。请联系皮肤站管理员开启 https"))
    }
}

async fn post(client: &reqwest::Client, url: String, body: Value) -> Result<(u16, Value)> {
    let resp = client.post(url).json(&body).send().await?;
    let status = resp.status().as_u16();
    if let Some(e) = Error::auth_unavailable(status) {
        return Err(e);
    }
    let text = resp.text().await?;
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

fn ygg_error(status: u16, v: &Value) -> Error {
    let msg = v["errorMessage"].as_str().or(v["error"].as_str()).unwrap_or("未知错误");
    Error::coded("auth.ygg", &[("status", &status), ("msg", &msg)], format!("外置登录失败（{status}）：{msg}"))
}

fn session_from(v: &Value, client_token: &str) -> Result<YggSession> {
    // 有多个角色时服务器可能不给 selectedProfile，先用第一个角色
    let profile = if v["selectedProfile"].is_object() { &v["selectedProfile"] } else { &v["availableProfiles"][0] };
    if !profile.is_object() {
        return Err(Error::coded("auth.yggNoProfile", &[], "这个账号下还没有角色，请先去皮肤站创建"));
    }
    Ok(YggSession {
        name: profile["name"].as_str().unwrap_or_default().to_string(),
        uuid: profile["id"].as_str().unwrap_or_default().to_string(),
        secret: Secret {
            access_token: v["accessToken"].as_str().unwrap_or_default().to_string(),
            expires_at: 0,
            refresh_token: None,
            client_token: Some(client_token.to_string()),
        },
    })
}

/// 用账号密码登录。密码只用这一次，不会保存
pub async fn authenticate(client: &reqwest::Client, api_root: &str, username: &str, password: &str) -> Result<YggSession> {
    let client_token = uuid::Uuid::new_v4().simple().to_string();
    let (status, v) = post(
        client,
        format!("{api_root}/authserver/authenticate"),
        json!({
            "agent": {"name": "Minecraft", "version": 1},
            "username": username,
            "password": password,
            "clientToken": client_token,
            "requestUser": true
        }),
    )
    .await?;
    if status != 200 {
        return Err(ygg_error(status, &v));
    }
    session_from(&v, &client_token)
}

/// 令牌仍然有效返回 None；失效则刷新并返回新会话
pub async fn ensure_valid(client: &reqwest::Client, api_root: &str, secret: &Secret) -> Result<Option<YggSession>> {
    let client_token = secret.client_token.clone().unwrap_or_default();
    let (status, _) = post(
        client,
        format!("{api_root}/authserver/validate"),
        json!({"accessToken": secret.access_token, "clientToken": client_token}),
    )
    .await?;
    if status == 204 {
        return Ok(None);
    }
    let (status, v) = post(
        client,
        format!("{api_root}/authserver/refresh"),
        json!({"accessToken": secret.access_token, "clientToken": client_token, "requestUser": true}),
    )
    .await?;
    match status {
        200 => session_from(&v, &client_token).map(Some),
        _ => Err(Error::coded("auth.yggExpired", &[], "外置登录已失效，请重新登录")),
    }
}

#[derive(Deserialize)]
struct InjectorArtifact {
    download_url: String,
}

/// 确保 authlib-injector.jar 存在（已存在就不重复下载）
pub async fn ensure_injector(downloader: &Downloader, client: &reqwest::Client, dir: &Path) -> Result<PathBuf> {
    let path = dir.join("authlib-injector.jar");
    if path.is_file() {
        return Ok(path);
    }
    let latest: InjectorArtifact = fetch_json(client, INJECTOR_LATEST, downloader.primary).await?;
    let report = downloader
        .download_all(
            vec![DownloadTask { url: latest.download_url, path: path.clone(), sha1: None, size: None }],
            std::sync::Arc::new(|_| {}),
        )
        .await;
    match report.failed.first() {
        Some(f) => Err(Error::Other(format!("下载 authlib-injector 失败：{}", f.reason))),
        None => Ok(path),
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_secure, ensure_valid, server_for_launch};
    use crate::engine::auth::Secret;

    #[tokio::test]
    async fn unreachable_server_is_transient_and_uses_the_saved_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // 端口 1 上没有服务，一定连不上
        let api = "http://127.0.0.1:1/api";
        let err = ensure_valid(&client, api, &Secret::default()).await.unwrap_err();
        assert!(err.is_transient(), "{err}");
        assert!(server_for_launch(&client, dir.path(), api, false).await.unwrap().is_none());
        use sha1::{Digest, Sha1};
        let file = dir.path().join(format!("{}.json", hex::encode(Sha1::digest(api.as_bytes()))));
        std::fs::write(file, r#"{"meta": {"serverName": "皮肤站"}}"#).unwrap();
        for offline in [true, false] {
            assert_eq!(server_for_launch(&client, dir.path(), api, offline).await.unwrap().unwrap().name, "皮肤站");
        }
    }

    #[test]
    fn password_only_over_https() {
        assert!(ensure_secure("https://littleskin.cn/api/yggdrasil").is_ok());
        assert!(ensure_secure("http://127.0.0.1:8080/api/yggdrasil").is_ok());
        assert!(ensure_secure("http://localhost/api").is_ok());
        assert!(ensure_secure("http://example.com/api/yggdrasil").is_err());
        assert!(ensure_secure("ftp://example.com").is_err());
    }
}
