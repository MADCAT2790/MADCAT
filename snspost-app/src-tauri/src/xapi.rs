//! X(트위터) 공식 API: OAuth 2.0(PKCE) 로그인, 사진 + 글 게시, 삭제, 크레딧, DM.
//! 토큰은 secrets(자격 증명 관리자)에 파이썬 snspost 와 같은 이름으로 둔다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use reqwest::blocking::{multipart, Client, RequestBuilder, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::{imgutil, secrets};

const API: &str = "https://api.x.com/2";
pub const MAX_IMAGES: usize = 20; // 한 게시물 사진 20장(2026-11 변경)
pub const MAX_WEIGHT: usize = 280;
pub const DM_MAX_CHARS: usize = 10000;
const AUTHORIZE_URL: &str = "https://x.com/i/oauth2/authorize";
const REDIRECT_URI: &str = "http://127.0.0.1:8765/callback";
const SCOPES: &str = "tweet.read tweet.write users.read media.write dm.read dm.write offline.access";

// ---- 글자 수(트위터 규칙 근사: 라틴·기호 1, 한글·일본어·이모지 2, 링크 23) ----
fn char_weight(c: char) -> usize {
    let cp = c as u32;
    if cp <= 4351 || (8192..=8205).contains(&cp) || (8208..=8223).contains(&cp) || (8242..=8247).contains(&cp) {
        1
    } else {
        2
    }
}

pub fn weighted_length(text: &str) -> usize {
    let text: String = text.nfc().collect();
    let url_re = regex::Regex::new(r"https?://\S+").unwrap();
    let (mut total, mut pos) = (0, 0);
    for m in url_re.find_iter(&text) {
        total += text[pos..m.start()].chars().map(char_weight).sum::<usize>() + 23;
        pos = m.end();
    }
    total + text[pos..].chars().map(char_weight).sum::<usize>()
}

pub fn split_images(images: &[PathBuf]) -> Vec<Vec<PathBuf>> {
    images.chunks(MAX_IMAGES).map(|c| c.to_vec()).collect()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn client() -> Client {
    Client::builder().timeout(Duration::from_secs(120)).build().expect("http client")
}

fn check(resp: reqwest::Result<Response>, what: &str) -> Result<Value, String> {
    let resp = resp.map_err(|e| format!("{what} 실패 (연결 오류): {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    let body: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text.chars().take(500).collect::<String>()}));
    if status.as_u16() >= 300 {
        return Err(format!("{what} 실패 (HTTP {}): {}", status.as_u16(), body));
    }
    Ok(body)
}

// ---- 인증 ----
fn client_keys() -> Result<(String, Option<String>), String> {
    let cid = secrets::get("x", "client_id").ok_or("X Client ID가 없습니다. 'X 로그인'에서 먼저 넣어 주세요.")?;
    Ok((cid, secrets::get("x", "client_secret")))
}

fn save_tokens(body: &Value) -> Result<(), String> {
    let at = body["access_token"].as_str().ok_or("토큰 응답에 access_token 이 없습니다")?;
    secrets::set("x", "access_token2", at)?;
    if let Some(rt) = body["refresh_token"].as_str() {
        secrets::set("x", "refresh_token", rt)?;
    }
    let exp = body["expires_in"].as_u64().unwrap_or(7200);
    secrets::set("x", "expires_at", &(now() + exp - 60).to_string())
}

fn token_request(form: &[(&str, &str)]) -> Result<Value, String> {
    let (cid, csec) = client_keys()?;
    let c = client();
    let url = format!("{API}/oauth2/token");
    let resp = match csec {
        Some(sec) => c.post(&url).basic_auth(&cid, Some(sec)).form(form).send(),
        None => {
            let mut f: Vec<(&str, &str)> = form.to_vec();
            f.push(("client_id", &cid));
            c.post(&url).form(&f).send()
        }
    };
    check(resp, "X 토큰 발급")
}

pub fn has_client_id() -> bool {
    secrets::get("x", "client_id").is_some()
}

pub fn save_client(client_id: &str, client_secret: &str) -> Result<(), String> {
    let id = client_id.trim();
    if id.is_empty() {
        return Err("Client ID가 비어 있습니다.".into());
    }
    secrets::set("x", "client_id", id)?;
    if client_secret.trim().is_empty() {
        secrets::delete("x", "client_secret");
    } else {
        secrets::set("x", "client_secret", client_secret.trim())?;
    }
    Ok(())
}

fn random_token(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("random");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

/// 브라우저로 X 승인 화면을 열고, 이 PC(127.0.0.1:8765)로 돌아온 코드로 토큰을 받는다.
pub fn login(log: &dyn Fn(String), open_url: &dyn Fn(&str)) -> Result<(), String> {
    let (cid, _) = client_keys()?;
    let verifier: String = random_token(72).chars().take(96).collect();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token(16);
    let mut url = url::Url::parse(AUTHORIZE_URL).unwrap();
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cid)
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", SCOPES)
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    let server = tiny_http::Server::http("127.0.0.1:8765").map_err(|e| format!("8765 포트를 열지 못했습니다(이전 로그인 창이 열려 있을 수 있음): {e}"))?;
    log("브라우저에서 X 승인 화면이 열립니다. @madcat009 계정인지 확인하고 '앱 승인'을 눌러 주세요.".into());
    open_url(url.as_str());
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    let mut result: HashMap<String, String> = HashMap::new();
    while std::time::Instant::now() < deadline {
        let Ok(Some(req)) = server.recv_timeout(Duration::from_secs(1)) else { continue };
        let u = url::Url::parse(&format!("http://127.0.0.1{}", req.url())).unwrap();
        if u.path() != "/callback" {
            let _ = req.respond(tiny_http::Response::empty(404));
            continue;
        }
        result = u.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let page = tiny_http::Response::from_string("<h2>SNS 업로드: 승인 완료. 이 창은 닫으셔도 됩니다.</h2>")
            .with_header("Content-Type: text/html; charset=utf-8".parse::<tiny_http::Header>().unwrap());
        let _ = req.respond(page);
        break;
    }
    if result.is_empty() {
        return Err("5분 안에 승인 응답을 받지 못했습니다.".into());
    }
    if result.contains_key("error") {
        return Err(format!("승인 거부 또는 오류: {result:?}"));
    }
    if result.get("state") != Some(&state) {
        return Err("승인 응답이 맞지 않습니다(state 불일치). 다시 시도해 주세요.".into());
    }
    let code = result.get("code").cloned().unwrap_or_default();
    let body = token_request(&[
        ("code", &code),
        ("grant_type", "authorization_code"),
        ("redirect_uri", REDIRECT_URI),
        ("code_verifier", &verifier),
    ])?;
    save_tokens(&body)?;
    secrets::set("x", "scope", body["scope"].as_str().unwrap_or(""))?;
    log(format!("로그인 완료. 받은 권한: {}", body["scope"].as_str().unwrap_or("")));
    Ok(())
}

fn access_token() -> Result<String, String> {
    let tok = secrets::get("x", "access_token2").ok_or("X 로그인이 필요합니다. 'X 로그인'을 눌러 주세요.")?;
    let exp: u64 = secrets::get("x", "expires_at").and_then(|s| s.parse().ok()).unwrap_or(0);
    if exp > now() {
        return Ok(tok);
    }
    let rt = secrets::get("x", "refresh_token").ok_or("X 로그인이 만료됐습니다. 'X 로그인'을 다시 해 주세요.")?;
    save_tokens(&token_request(&[("refresh_token", &rt), ("grant_type", "refresh_token")])?)?;
    secrets::get("x", "access_token2").ok_or_else(|| "토큰을 저장하지 못했습니다".into())
}

struct Session {
    c: Client,
    token: String,
}

impl Session {
    fn new() -> Result<Self, String> {
        Ok(Self { c: client(), token: access_token()? })
    }
    fn get(&self, path: &str) -> RequestBuilder {
        self.c.get(format!("{API}{path}")).bearer_auth(&self.token)
    }
    fn post(&self, path: &str) -> RequestBuilder {
        self.c.post(format!("{API}{path}")).bearer_auth(&self.token)
    }
    fn delete(&self, path: &str) -> RequestBuilder {
        self.c.delete(format!("{API}{path}")).bearer_auth(&self.token)
    }
}

pub fn whoami() -> Result<Value, String> {
    Ok(check(Session::new()?.get("/users/me").send(), "계정 확인")?["data"].clone())
}

pub fn credits() -> Result<Value, String> {
    Ok(check(Session::new()?.get("/usage/credits").send(), "크레딧 확인")?
        .get("data")
        .cloned()
        .unwrap_or(json!({})))
}

fn upload_image(s: &Session, data: Vec<u8>, filename: &str) -> Result<String, String> {
    let part = multipart::Part::bytes(data).file_name(filename.to_string());
    let form = multipart::Form::new().part("media", part).text("media_category", "tweet_image");
    let body = check(s.post("/media/upload").multipart(form).send(), &format!("사진 업로드({filename})"))?;
    body["data"]["id"].as_str().map(String::from).ok_or_else(|| format!("사진 업로드 응답이 이상합니다: {body}"))
}

fn create_post(s: &Session, text: &str, media_ids: &[String], reply_to: Option<&str>) -> Result<String, String> {
    let mut payload = serde_json::Map::new();
    if !text.is_empty() {
        payload.insert("text".into(), json!(text));
    }
    if !media_ids.is_empty() {
        payload.insert("media".into(), json!({ "media_ids": media_ids }));
    }
    if let Some(r) = reply_to {
        payload.insert("reply".into(), json!({ "in_reply_to_tweet_id": r }));
    }
    let body = check(s.post("/tweets").json(&payload).send(), "게시")?;
    body["data"]["id"].as_str().map(String::from).ok_or_else(|| format!("게시 응답이 이상합니다: {body}"))
}

/// 첫 게시물(글 + 사진 20장) 뒤에 남은 사진을 20장씩 답글로 단다.
/// ids 에 게시된 번호를 바로바로 넣으므로 중간에 실패해도 어디까지 올라갔는지 남는다.
pub fn post_thread(images: &[PathBuf], text: &str, reply_text: &str, log: &dyn Fn(String), ids: &mut Vec<String>) -> Result<(), String> {
    let s = Session::new()?;
    for (i, group) in split_images(images).iter().enumerate() {
        let mut media_ids = Vec::new();
        for p in group {
            let (data, name, note) = imgutil::prepare_for_x(p)?;
            log(format!("  사진 올리는 중: {} ({note})", crate::folder::file_name(p)));
            media_ids.push(upload_image(&s, data, &name)?);
        }
        let t = if i == 0 { text } else { reply_text };
        let id = create_post(&s, t, &media_ids, ids.last().map(|x| x.as_str()))?;
        log(format!("  {} 완료: https://x.com/i/status/{id}", if i == 0 { "게시" } else { "답글" }));
        ids.push(id);
    }
    Ok(())
}

pub fn delete_post(id: &str) -> Result<(), String> {
    check(Session::new()?.delete(&format!("/tweets/{id}")).send(), "삭제").map(|_| ())
}

// ---- DM ----
pub fn granted_scopes() -> Option<Vec<String>> {
    secrets::get("x", "scope").map(|s| s.split_whitespace().map(String::from).collect())
}

/// 아이디(@ 없이, 소문자 키) → {id, name, username}. 100개씩.
pub fn lookup_users(usernames: &[String]) -> Result<HashMap<String, Value>, String> {
    let s = Session::new()?;
    let mut out = HashMap::new();
    for chunk in usernames.chunks(100) {
        let body = check(s.get("/users/by").query(&[("usernames", chunk.join(","))]).send(), "아이디 확인")?;
        for u in body["data"].as_array().cloned().unwrap_or_default() {
            if let Some(n) = u["username"].as_str() {
                out.insert(n.to_lowercase(), u.clone());
            }
        }
    }
    Ok(out)
}

pub fn send_dm(user_id: &str, text: &str) -> Result<Value, String> {
    let body = check(
        Session::new()?.post(&format!("/dm_conversations/with/{user_id}/messages")).json(&json!({"text": text})).send(),
        "DM 보내기",
    )?;
    Ok(body.get("data").cloned().unwrap_or(json!({})))
}

pub fn is_image_too_big(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.len() > imgutil::MAX_X_IMAGE_BYTES).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weight() {
        assert_eq!(weighted_length("abc"), 3);
        assert_eq!(weighted_length("가나"), 4);
        assert_eq!(weighted_length("see https://example.com/x ok"), 4 + 23 + 3);
    }
}
