use std::future::Future;
use std::io::{Cursor, Read};
use std::path::Path;

use reqwest::{header, Client, Response, Url};
use serde::Serialize;
use serde_json::Value;
use sha1::{Digest, Sha1};
use tokio::sync::Mutex;

use super::Skin;
use crate::engine::auth::{microsoft, store::AccountStore};
use crate::engine::{http, Error, Result};

#[cfg(test)]
mod tests;

const API: &str = "https://api.minecraftservices.com";
const MAX_SIZE: usize = 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    data_url: String,
    width: u32,
    height: u32,
    sha1: String,
}

fn invalid() -> Error {
    Error::coded("skin.invalid", &[], "请选择不超过 1 MB 的 64×64 或 64×32 PNG 皮肤文件")
}

fn validate(bytes: &[u8], slim: bool) -> Result<u32> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits { bytes: 4 * MAX_SIZE });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let (width, height) = decoder.read_header_info().map_err(|_| invalid())?.size();
    if width != 64 || !matches!(height, 32 | 64) {
        return Err(invalid());
    }
    if slim && height == 32 {
        return Err(Error::coded("skin.legacy", &[], "64×32 的皮肤只能用经典手臂"));
    }
    // 只检查文件头会放过截断的 PNG，导致预览空白。
    let mut reader = decoder.read_info().map_err(|_| invalid())?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or_else(invalid)?];
    reader.next_frame(&mut pixels).map_err(|_| invalid())?;
    reader.finish().map_err(|_| invalid())?;
    Ok(height)
}

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_SIZE as u64 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SIZE as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SIZE {
        return Err(invalid());
    }
    Ok(bytes)
}

pub fn preview(path: &Path) -> Result<Preview> {
    let bytes = read_bytes(path)?;
    let height = validate(&bytes, false)?;
    Ok(Preview { data_url: super::to_skin(&bytes, false).data_url, width: 64, height, sha1: hex::encode(Sha1::digest(&bytes)) })
}

fn upload_request(client: &Client, url: &str, bytes: &[u8], slim: bool) -> reqwest::RequestBuilder {
    let boundary = uuid::Uuid::new_v4().simple().to_string();
    let variant = if slim { "slim" } else { "classic" };
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n"
    ).into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    client.post(url).header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}")).body(body)
}

async fn request<F: Future<Output = Result<String>>>(
    client: &Client, base: &str, token: &str, upload: Option<(&[u8], bool)>, renew: impl FnOnce() -> F,
) -> Result<Response> {
    let url = format!("{base}/minecraft/profile/skins");
    let send = |token: &str| {
        let req = match upload {
            Some((bytes, slim)) => upload_request(client, &url, bytes, slim),
            None => client.delete(format!("{url}/active")),
        };
        req.bearer_auth(token).send()
    };
    let mut resp = send(token).await?;
    if resp.status() == 401 {
        resp = send(&renew().await?).await?;
    }
    // 错误正文可能回显凭据，只使用状态码。
    let status = resp.status().as_u16();
    match status {
        200..=299 => Ok(resp),
        400 => Err(Error::coded("skin.rejected", &[], "服务器不接受这个皮肤文件，请换一张 PNG 图片")),
        401 => Err(microsoft::expired()),
        429 => Err(Error::coded("skin.frequent", &[], "换皮肤太频繁了，请稍后再试")),
        _ => Err(Error::auth_unavailable(status).unwrap_or(Error::BadStatus { url, status })),
    }
}

async fn change(accounts: &Mutex<AccountStore>, id: &str, upload: Option<(&[u8], bool)>) -> Result<(String, Response)> {
    // 上传不是幂等操作，不跟随跳转，也不允许传输层重发。
    let client = crate::engine::http_client_builder().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never()).build()?;
    let session = microsoft::session(accounts, &client, id, None).await?;
    let token = &session.secret.access_token;
    let resp = request(&client, API, token, upload, || async {
        Ok(microsoft::session(accounts, &client, id, Some(token)).await?.secret.access_token)
    }).await?;
    Ok((session.uuid, resp))
}

fn read_for_upload(path: &Path, slim: bool, sha1: &str) -> Result<Vec<u8>> {
    let bytes = read_bytes(path)?;
    if hex::encode(Sha1::digest(&bytes)) != sha1 {
        return Err(Error::coded("skin.changed", &[], "图片已被修改，请重新选择"));
    }
    validate(&bytes, slim)?;
    Ok(bytes)
}

pub async fn upload(accounts: &Mutex<AccountStore>, cache: &Path, id: &str, path: &Path, slim: bool, sha1: &str) -> Result<Skin> {
    let locks = accounts.lock().await.microsoft_locks(id)?;
    let bytes = read_for_upload(path, slim, sha1)?;
    let _guard = locks.skin.lock().await;
    let (uuid, _) = change(accounts, id, Some((&bytes, slim))).await?;
    Ok(super::save(cache, &uuid, &bytes, slim))
}

fn active(profile: &Value) -> Option<(Url, bool)> {
    let skin = profile["skins"].as_array()?.iter().find(|s| s["state"] == "ACTIVE")?;
    let mut url = Url::parse(skin["url"].as_str()?).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https" || url.host_str() != Some("textures.minecraft.net") || url.port().is_some()
        || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some((url, skin["variant"].as_str().is_some_and(|v| v.eq_ignore_ascii_case("slim"))))
}

async fn default_skin(resp: Response) -> Option<(Vec<u8>, bool)> {
    let (url, slim) = active(&resp.json().await.ok()?)?;
    let mut resp = http::credential_client().get(url).header(header::ACCEPT_ENCODING, "identity").send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_SIZE {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    validate(&bytes, slim).ok()?;
    Some((bytes, slim))
}

pub async fn reset(accounts: &Mutex<AccountStore>, cache: &Path, id: &str) -> Result<Option<Skin>> {
    let locks = accounts.lock().await.microsoft_locks(id)?;
    let _guard = locks.skin.lock().await;
    let (uuid, resp) = change(accounts, id, None).await?;
    Ok(cache_reset(cache, &uuid, resp).await)
}

async fn cache_reset(cache: &Path, uuid: &str, resp: Response) -> Option<Skin> {
    // 恢复已经成功；默认贴图暂时取不到也不能再显示旧皮肤。
    if let Some((bytes, slim)) = default_skin(resp).await {
        return Some(super::save(cache, uuid, &bytes, slim));
    }
    super::clear(cache, uuid);
    None
}
