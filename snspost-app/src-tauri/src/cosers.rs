//! 코스어 주소록: 이름·X·인스타·메일·메모. ~/.snspost/코스어.json 에 저장한다.
//! 저장할 때마다 바로 앞 내용을 코스어.json.bak 으로 남긴다.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Coser {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub instagram: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub memo: String,
    #[serde(default)]
    pub updated: String,
}

/// 내 계정은 코스어로 잡지 않는다.
const MINE: [&str; 2] = ["madcat009", "madcat135"];

fn file() -> PathBuf {
    paths::home().join("코스어.json")
}

pub fn load() -> Vec<Coser> {
    let mut v: Vec<Coser> = fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    v
}

fn save_all(v: &[Coser]) -> Result<(), String> {
    let f = file();
    fs::create_dir_all(paths::home()).map_err(|e| e.to_string())?;
    if f.exists() {
        let _ = fs::copy(&f, f.with_extension("json.bak"));
    }
    let tmp = f.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &f).map_err(|e| e.to_string())
}

fn handle(s: &str) -> String {
    let s = s.trim();
    let s = s.rsplit(['/']).find(|p| !p.is_empty()).unwrap_or(s); // 주소를 붙여 넣어도 아이디만
    let s = s.split('?').next().unwrap_or(s);
    s.trim_start_matches('@').trim().to_string()
}

fn new_id() -> String {
    let mut b = [0u8; 6];
    let _ = getrandom::fill(&mut b);
    hex::encode(b)
}

/// 새로 넣거나 고친다. 같은 X·인스타 아이디가 다른 사람에게 있으면 막는다.
pub fn upsert(mut c: Coser) -> Result<Vec<Coser>, String> {
    c.name = c.name.trim().to_string();
    c.x = handle(&c.x);
    c.instagram = handle(&c.instagram);
    c.email = c.email.trim().to_string();
    c.memo = c.memo.trim().to_string();
    if c.name.is_empty() {
        return Err("이름을 적어 주세요.".into());
    }
    if !c.email.is_empty() && !(c.email.contains('@') && c.email.rsplit('@').next().unwrap_or("").contains('.')) {
        return Err("메일 주소 모양이 아닙니다.".into());
    }
    let mut all = load();
    for o in all.iter().filter(|o| o.id != c.id) {
        if !c.x.is_empty() && o.x.eq_ignore_ascii_case(&c.x) {
            return Err(format!("X 아이디 @{}는 이미 {}님으로 저장돼 있습니다.", c.x, o.name));
        }
        if !c.instagram.is_empty() && o.instagram.eq_ignore_ascii_case(&c.instagram) {
            return Err(format!("인스타 아이디 @{}는 이미 {}님으로 저장돼 있습니다.", c.instagram, o.name));
        }
    }
    c.updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    match all.iter_mut().find(|o| !c.id.is_empty() && o.id == c.id) {
        Some(o) => *o = c,
        None => {
            c.id = new_id();
            all.push(c);
        }
    }
    save_all(&all)?;
    Ok(load())
}

pub fn delete(id: &str) -> Result<Vec<Coser>, String> {
    let mut all = load();
    let before = all.len();
    all.retain(|c| c.id != id);
    if all.len() == before {
        return Err("주소록에 없는 사람입니다.".into());
    }
    save_all(&all)?;
    Ok(load())
}

/// 글에 나오는 @아이디들(내 계정 빼고, 처음 나온 모양 그대로, 대소문자 다르면 같은 것으로)
pub fn handles_in(text: &str) -> Vec<String> {
    let re = Regex::new(r"@([A-Za-z0-9_.]+)").unwrap();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for c in re.captures_iter(text) {
        let h = c[1].trim_end_matches('.').to_string();
        let low = h.to_lowercase();
        if !h.is_empty() && !MINE.contains(&low.as_str()) && seen.insert(low) {
            out.push(h);
        }
    }
    out
}

/// 글에 나오는 코스어(주소록에 있는 사람)와, 주소록에 없는 아이디
pub fn match_text(text: &str) -> (Vec<Coser>, Vec<String>) {
    let all = load();
    let mut found: Vec<Coser> = Vec::new();
    let mut unknown = Vec::new();
    for h in handles_in(text) {
        match all.iter().find(|c| c.x.eq_ignore_ascii_case(&h) || c.instagram.eq_ignore_ascii_case(&h)) {
            Some(c) if !found.iter().any(|f| f.id == c.id) => found.push(c.clone()),
            Some(_) => {}
            None => unknown.push(h),
        }
    }
    (found, unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles() {
        assert_eq!(handle(" @4_Sa_me "), "4_Sa_me");
        assert_eq!(handle("https://www.instagram.com/4_sa_me_cos/"), "4_sa_me_cos");
        assert_eq!(handle("https://x.com/4_Sa_me?s=20"), "4_Sa_me");
        assert_eq!(handles_in("Cos : @4_Sa_me\nphoto by : @madcat009 @a.b."), vec!["4_Sa_me", "a.b"]);
    }

    #[test]
    fn upsert_and_match() {
        let dir = std::env::temp_dir().join(format!("snspost-cosers-{}", new_id()));
        std::env::set_var("SNSPOST_HOME", &dir);
        let v = upsert(Coser { name: "사메".into(), x: "@4_Sa_me".into(), instagram: "4_sa_me_cos".into(), ..Default::default() }).unwrap();
        assert_eq!(v.len(), 1);
        assert!(upsert(Coser { name: "다른".into(), x: "4_sa_me".into(), ..Default::default() }).is_err());
        assert!(upsert(Coser { name: "메일".into(), email: "abc".into(), ..Default::default() }).is_err());
        let mut c = v[0].clone();
        c.email = "a@b.com".into();
        let v = upsert(c).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].email, "a@b.com");
        let (f, u) = match_text("Cos : @4_SA_ME @other");
        assert_eq!(f.len(), 1);
        assert_eq!(u, vec!["other"]);
        assert!(delete(&v[0].id).unwrap().is_empty());
        std::env::remove_var("SNSPOST_HOME");
        let _ = fs::remove_dir_all(dir);
    }
}
