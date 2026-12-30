use super::*;
use super::super::{fetch, save, to_skin};
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&vec![128; (width * height * 4) as usize]).unwrap();
    writer.finish().unwrap();
    bytes
}

#[test]
fn skin_replaced_after_preview() {
    use sha1::{Digest, Sha1};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("skin.png");
    let bytes = png(64, 64);
    std::fs::write(&path, &bytes).unwrap();
    let info = serde_json::to_value(preview(&path).unwrap()).unwrap();
    let hash = hex::encode(Sha1::digest(&bytes));
    std::fs::write(&path, png(64, 32)).unwrap();
    assert!(matches!(read_for_upload(&path, false, &hash), Err(Error::Coded { key: "skin.changed", .. })));
    assert_eq!(info["sha1"], hash);
}

#[test]
fn preview_and_upload_validate_the_same_png() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.png");
    assert!(preview(dir.path()).is_err());
    assert!(preview(&path).is_err());
    let valid = png(64, 64);
    std::fs::write(&path, &valid).unwrap();
    let file = preview(&path).unwrap();
    assert_eq!((file.width, file.height), (64, 64));
    assert_eq!(read_for_upload(&path, true, &file.sha1).unwrap(), valid);
    assert_eq!(file.data_url, to_skin(&valid, true).data_url);
    std::fs::write(&path, png(64, 32)).unwrap();
    assert_eq!(preview(&path).unwrap().height, 32);
    assert!(matches!(read_for_upload(&path, true, &preview(&path).unwrap().sha1), Err(Error::Coded { key: "skin.legacy", .. })));
    let mut bad = vec![vec![], png(63, 64), png(64, 33), valid[..33].to_vec(), valid[..valid.len() - 5].to_vec()];
    for index in [0, 7, 11, 12, 24, 28, 32] {
        let mut bytes = valid.clone();
        bytes[index] ^= 1;
        bad.push(bytes);
    }
    let mut oversized = valid;
    oversized.resize(MAX_SIZE + 1, 0);
    bad.push(oversized);
    for bytes in bad {
        std::fs::write(&path, bytes).unwrap();
        assert!(matches!(preview(&path), Err(Error::Coded { key: "skin.invalid", .. })));
        assert!(read_for_upload(&path, false, &file.sha1).is_err());
    }
}

#[test]
fn default_texture_requires_active_state_and_official_host() {
    let profile = |url: &str| json!({"skins":[
        {"state":"INACTIVE", "url":"https://textures.minecraft.net/old"},
        {"state":"ACTIVE", "url":url, "variant":"SLIM"}
    ]});
    let (url, slim) = active(&profile("http://textures.minecraft.net/texture/new")).unwrap();
    assert_eq!(url.as_str(), "https://textures.minecraft.net/texture/new");
    assert!(slim);
    for url in ["https://textures.minecraft.net.example/a", "https://textures.minecraft.net@evil.test/a",
        "https://user@textures.minecraft.net/a", "ftp://textures.minecraft.net/a", "https://textures.minecraft.net:123/a"] {
        assert!(active(&profile(url)).is_none());
    }
    assert!(active(&json!({"skins":[]})).is_none());
}

fn client() -> Client {
    Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap()
}

async fn server(statuses: Vec<u16>) -> (String, JoinHandle<Vec<(String, Vec<u8>)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for status in statuses {
            let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
            let mut reader = BufReader::new(socket);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut head).await.unwrap(), 0);
            }
            let head = head.to_ascii_lowercase();
            let len = head.lines().find_map(|s| s.strip_prefix("content-length: ")).unwrap_or("0").parse().unwrap();
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await.unwrap();
            requests.push((head, body));
            if status != 0 {
                let text = if status == 200 { r#"{"skins":[]}"# } else { "fake-bearer fake-renewed" };
                let response = format!("HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}", text.len());
                reader.get_mut().write_all(response.as_bytes()).await.unwrap();
            }
        }
        requests
    });
    (base, handle)
}

#[tokio::test]
async fn upload_sends_only_the_expected_fields_and_retries_401_once() {
    let bytes = png(64, 64);
    for slim in [true, false] {
        let (base, server) = server(vec![401, 200]).await;
        request(&client(), &base, "fake-bearer", Some((&bytes, slim)), || async { Ok("fake-renewed".into()) }).await.unwrap();
        let requests = server.await.unwrap();
        assert!(requests[0].0.contains("authorization: bearer fake-bearer\r\n"));
        assert!(requests[1].0.contains("authorization: bearer fake-renewed\r\n"));
        for (head, body) in requests {
            assert!(head.starts_with("post /minecraft/profile/skins http/1.1\r\n"));
            let boundary = head.lines().find_map(|s| s.strip_prefix("content-type: multipart/form-data; boundary=")).unwrap();
            let variant = if slim { "slim" } else { "classic" };
            let fields = body.strip_prefix(format!("--{boundary}\r\n").as_bytes()).unwrap();
            let fields = fields.strip_suffix(format!("\r\n--{boundary}--\r\n").as_bytes()).unwrap();
            let headers = std::str::from_utf8(fields.strip_suffix(bytes.as_slice()).unwrap()).unwrap();
            assert_eq!(headers, format!("Content-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n"));
        }
    }
}

#[tokio::test]
async fn reset_uses_delete_and_no_active_texture_clears_cached_skin() {
    let (base, server) = server(vec![200]).await;
    let resp = request(&client(), &base, "fake-bearer", None, || async { panic!() }).await.unwrap();
    let requests = server.await.unwrap();
    assert!(requests[0].0.starts_with("delete /minecraft/profile/skins/active http/1.1\r\n"));
    assert!(requests[0].0.contains("authorization: bearer fake-bearer\r\n"));
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path();
    let bytes = png(64, 64);
    let saved = save(cache, "uuid", &bytes, true);
    let cached = fetch(&client(), cache, Some(&base), "uuid").await.unwrap().unwrap();
    assert!(cached.slim && cached.data_url == saved.data_url);
    assert!(cache_reset(cache, "uuid", resp).await.is_none());
    assert_eq!(std::fs::read_dir(cache).unwrap().count(), 0);
}

#[tokio::test]
async fn cache_failures_keep_successful_skin_and_clear_the_other_half() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path();
    let bytes = png(64, 64);
    for (blocked, other) in [("png", "json"), ("json", "png")] {
        let other = cache.join(format!("{blocked}.{other}"));
        std::fs::create_dir(cache.join(format!("{blocked}.{blocked}"))).unwrap();
        std::fs::write(&other, b"old").unwrap();
        let skin = save(cache, blocked, &bytes, true);
        assert!(skin.slim && skin.data_url == to_skin(&bytes, true).data_url);
        assert!(!other.exists());
        std::fs::write(&other, b"old").unwrap();
        let (base, handle) = server(vec![200]).await;
        let resp = request(&client(), &base, "fake", None, || async { panic!() }).await.unwrap();
        handle.await.unwrap();
        assert!(cache_reset(cache, blocked, resp).await.is_none());
        assert!(!other.exists());
    }
}

#[tokio::test]
async fn status_errors_do_not_echo_credentials_or_retry_other_failures() {
    for (status, expected) in [(401, "auth.msExpired"), (400, "skin.rejected"), (429, "skin.frequent"), (503, "auth.unavailable"), (0, "")] {
        let (base, server) = server(if status == 401 { vec![401, 401] } else { vec![status] }).await;
        let err = request(&client(), &base, "fake-bearer", Some((&png(64, 64), false)), || async {
            assert_eq!(status, 401);
            Ok("fake-renewed".into())
        }).await.unwrap_err();
        if status == 0 {
            assert!(matches!(err, Error::Http(_)));
        } else {
            assert!(matches!(&err, Error::Coded { key, .. } if *key == expected));
        }
        if matches!(status, 0 | 503) { assert!(err.is_transient()); }
        assert!(!serde_json::to_string(&err).unwrap().contains("fake-"));
        assert_eq!(server.await.unwrap().len(), if status == 401 { 2 } else { 1 });
    }
}
