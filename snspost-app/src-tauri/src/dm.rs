//! X DM(글만) 여러 명에게: 목록 CSV → 확인 → 발송. 파이썬 dm.py 와 같은 열 이름·기록 파일·확인 코드.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{folder::read_text, paths, xapi};

const NAME_COLS: [&str; 4] = ["이름", "받는 분", "받는분", "name"];
const ID_COLS: [&str; 6] = ["아이디", "X 계정", "X계정", "X 아이디", "username", "x"];
const TEXT_COLS: [&str; 5] = ["문구", "DM 문구", "글", "text", "message"];

fn record_file() -> PathBuf {
    paths::home().join("DM기록.json")
}

fn col(head: &[String], cols: &[&str]) -> Option<usize> {
    // 파이썬과 같이: 후보 순서대로, 머리줄에서 처음 맞는 열
    for c in cols {
        if let Some(i) = head.iter().position(|h| h.trim().to_lowercase() == c.to_lowercase()) {
            return Some(i);
        }
    }
    None
}

/// 머리줄 + 줄들(빈 줄 제외)
fn read_table(path: &Path) -> Result<Vec<Vec<String>>, String> {
    let text = read_text(path)?;
    let mut rdr = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(text.as_bytes());
    let mut out = Vec::new();
    for r in rdr.records() {
        let r = r.map_err(|e| format!("목록 CSV를 읽지 못했습니다: {e}"))?;
        let row: Vec<String> = r.iter().map(String::from).collect();
        if row.iter().all(|c| c.is_empty()) {
            continue;
        }
        out.push(row);
    }
    Ok(out)
}

fn write_table(path: &Path, table: &[Vec<String>]) -> Result<(), String> {
    let mut w = csv::WriterBuilder::new().flexible(true).terminator(csv::Terminator::CRLF).from_writer(Vec::new());
    for row in table {
        w.write_record(row).map_err(|e| e.to_string())?;
    }
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend(w.into_inner().map_err(|e| e.to_string())?);
    fs::write(path, body).map_err(|e| format!("목록을 저장하지 못했습니다: {e}"))
}

#[derive(Clone)]
pub struct Row {
    pub idx: usize,
    pub name: String,
    pub username: String,
    pub text: String,
}

pub fn load_list(path: &Path) -> Result<Vec<Row>, String> {
    if !path.is_file() {
        return Err(format!("목록 파일이 없습니다: {}", path.display()));
    }
    let table = read_table(path)?;
    if table.is_empty() {
        return Err("목록이 비어 있습니다.".into());
    }
    let head = &table[0];
    let (ic, tc) = (col(head, &ID_COLS), col(head, &TEXT_COLS));
    if ic.is_none() || tc.is_none() {
        return Err(format!("'아이디'와 '문구' 열이 필요합니다. 지금 열: {head:?}"));
    }
    let nc = col(head, &NAME_COLS);
    let get = |r: &Vec<String>, c: Option<usize>| c.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut out = Vec::new();
    for (i, r) in table[1..].iter().enumerate() {
        let uname = get(r, ic).trim_start_matches('@').trim().to_string();
        let text = get(r, tc).replace("\r\n", "\n");
        if uname.is_empty() && text.is_empty() {
            continue;
        }
        let name = get(r, nc);
        out.push(Row { idx: i, name: if name.is_empty() { uname.clone() } else { name }, username: uname, text });
    }
    Ok(out)
}

pub fn set_text(path: &Path, idx: usize, text: &str) -> Result<(), String> {
    let mut table = read_table(path)?;
    let c = col(&table[0], &TEXT_COLS).ok_or("'문구' 열을 찾지 못했습니다.")?;
    let row = table.get_mut(idx + 1).ok_or("그 줄을 찾지 못했습니다.")?;
    while row.len() <= c {
        row.push(String::new());
    }
    row[c] = text.trim().to_string();
    write_table(path, &table)
}

/// 새 목록 파일(머리줄만)
pub fn create_list(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Err("같은 이름의 파일이 이미 있습니다.".into());
    }
    write_table(path, &[vec!["이름".into(), "아이디".into(), "문구".into()]])
}

/// 받는 사람들을 끝에 붙인다. (이름, 아이디, 문구)
pub fn add_rows(path: &Path, rows: &[(String, String, String)]) -> Result<usize, String> {
    let mut table = read_table(path)?;
    if table.is_empty() {
        table.push(vec!["이름".into(), "아이디".into(), "문구".into()]);
    }
    let need = |cols: &[&str], name: &str, table: &mut Vec<Vec<String>>| -> usize {
        match col(&table[0], cols) {
            Some(i) => i,
            None => {
                table[0].push(name.into());
                table[0].len() - 1
            }
        }
    };
    let nc = need(&NAME_COLS, "이름", &mut table);
    let ic = need(&ID_COLS, "아이디", &mut table);
    let tc = need(&TEXT_COLS, "문구", &mut table);
    let width = table[0].len();
    let mut n = 0;
    for (name, id, text) in rows {
        let id = id.trim().trim_start_matches('@').trim();
        if id.is_empty() {
            continue;
        }
        let mut r = vec![String::new(); width];
        r[nc] = name.trim().into();
        r[ic] = id.into();
        r[tc] = text.trim().into();
        table.push(r);
        n += 1;
    }
    write_table(path, &table)?;
    Ok(n)
}

/// idx번째 줄을 빼고, 뺀 줄은 옆 '<이름>_뺀사람.csv'에 모아 둔다(되살릴 수 있게).
pub fn remove_row(path: &Path, idx: usize) -> Result<(), String> {
    let mut table = read_table(path)?;
    if idx + 1 >= table.len() {
        return Err("그 줄을 찾지 못했습니다.".into());
    }
    let row = table.remove(idx + 1);
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let side = path.with_file_name(format!("{stem}_뺀사람.csv"));
    let mut old = if side.is_file() { read_table(&side)? } else { vec![table[0].clone()] };
    old.push(row);
    write_table(&side, &old)?;
    write_table(path, &table)
}

pub fn load_records() -> Vec<Value> {
    fs::read_to_string(record_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn add_record(rec: Value) -> Result<(), String> {
    let mut recs = load_records();
    let mut m = Map::new();
    m.insert("time".into(), json!(chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()));
    if let Value::Object(o) = rec {
        m.extend(o);
    }
    recs.push(Value::Object(m));
    let f = record_file();
    if let Some(d) = f.parent() {
        let _ = fs::create_dir_all(d);
    }
    fs::write(&f, serde_json::to_string_pretty(&recs).unwrap()).map_err(|e| e.to_string())
}

fn already_sent(user_id: &str) -> bool {
    load_records().iter().any(|r| r["user_id"].as_str() == Some(user_id) && r["ok"].as_bool() == Some(true))
}

fn user_cache() -> &'static Mutex<HashMap<String, Value>> {
    static C: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct Check {
    pub rows: Vec<Value>,
    pub send: Vec<Value>,
    pub code: String,
    pub problems: Vec<String>,
    pub cost: f64,
}

/// 목록을 읽고 아이디를 X에서 확인한다. 줄마다 상태(send/skip/bad).
pub fn check(path: &Path) -> Result<Check, String> {
    let rows = load_list(path)?;
    let mut problems = Vec::new();
    if let Some(scopes) = xapi::granted_scopes() {
        if !(scopes.iter().any(|s| s == "dm.write") && scopes.iter().any(|s| s == "dm.read")) {
            problems.push("지금 X 로그인에 DM 권한이 없습니다. 'X 로그인'으로 다시 승인해 주세요.".to_string());
        }
    }
    let need: Vec<String> = {
        let c = user_cache().lock().unwrap();
        rows.iter().filter(|r| !r.username.is_empty() && !c.contains_key(&r.username.to_lowercase())).map(|r| r.username.clone()).collect()
    };
    if !need.is_empty() {
        let found = xapi::lookup_users(&need)?;
        user_cache().lock().unwrap().extend(found);
    }
    let cache = user_cache().lock().unwrap().clone();
    let (mut out, mut send) = (Vec::new(), Vec::new());
    let mut queued: HashSet<String> = HashSet::new();
    let mut h = Sha256::new();
    for r in rows {
        let u = if r.username.is_empty() { None } else { cache.get(&r.username.to_lowercase()) };
        let uid = u.and_then(|u| u["id"].as_str()).unwrap_or("").to_string();
        let (status, note) = if r.username.is_empty() {
            ("bad", "X 아이디 없음")
        } else if u.is_none() {
            ("bad", "X 아이디를 찾지 못함")
        } else if r.text.is_empty() {
            ("bad", "문구 없음")
        } else if r.text.chars().count() > xapi::DM_MAX_CHARS {
            ("bad", "문구가 너무 김")
        } else if queued.contains(&uid) {
            ("skip", "목록에 같은 계정이 또 있음")
        } else if already_sent(&uid) {
            ("skip", "이미 보냄")
        } else {
            ("send", "")
        };
        let username = u.and_then(|u| u["username"].as_str()).map(String::from).unwrap_or(r.username.clone());
        let item = json!({
            "idx": r.idx, "name": r.name, "username": username, "text": r.text,
            "display": u.and_then(|u| u["name"].as_str()).unwrap_or(""),
            "status": status, "note": note, "user_id": uid,
        });
        if status == "bad" {
            problems.push(format!("{}: {note}", r.name));
        } else if status == "send" {
            h.update(format!("{}\u{0}{}\u{1}", username.to_lowercase(), r.text).as_bytes());
            queued.insert(uid);
            send.push(item.clone());
        }
        out.push(item);
    }
    let code = hex::encode(h.finalize())[..6].to_uppercase();
    let cost = (send.len() as f64 * 0.015 * 1000.0).round() / 1000.0;
    Ok(Check { rows: out, send, code, problems, cost })
}

/// 한 명씩 보내고 바로 기록한다. 같은 실패가 3번 연속이면 멈춘다. (보낸 수, 못 보낸 이름)
pub fn send_all(rows: &[Value], log: &dyn Fn(String)) -> (usize, Vec<String>) {
    let (mut ok, mut failed, mut streak) = (0, Vec::new(), 0);
    for (i, r) in rows.iter().enumerate() {
        let (name, uname, uid, text) = (
            r["name"].as_str().unwrap_or(""),
            r["username"].as_str().unwrap_or(""),
            r["user_id"].as_str().unwrap_or(""),
            r["text"].as_str().unwrap_or(""),
        );
        if already_sent(uid) {
            log(format!("  건너뜀(이미 보냄): {name}"));
            continue;
        }
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
        match xapi::send_dm(uid, text) {
            Ok(data) => {
                let _ = add_record(json!({"name": name, "username": uname, "user_id": uid, "text": text, "ok": true,
                    "dm_event_id": data["dm_event_id"], "dm_conversation_id": data["dm_conversation_id"]}));
                log(format!("  보냄: {name} (@{uname})"));
                ok += 1;
                streak = 0;
            }
            Err(e) => {
                let _ = add_record(json!({"name": name, "username": uname, "user_id": uid, "text": text, "ok": false,
                    "error": e.chars().take(500).collect::<String>()}));
                log(format!("  실패: {name} (@{uname}) — {e}"));
                failed.push(name.to_string());
                streak += 1;
                if e.contains("HTTP 401") || streak >= 3 {
                    log("  연속 실패라 멈춥니다. 남은 사람은 보내지 않았습니다.".into());
                    failed.extend(rows[i + 1..].iter().map(|x| x["name"].as_str().unwrap_or("").to_string()));
                    break;
                }
            }
        }
    }
    (ok, failed)
}

#[cfg(test)]
mod list_tests {
    use super::*;

    #[test]
    fn create_and_add() {
        let f = std::env::temp_dir().join(format!("snspost-dm-{}.csv", std::process::id()));
        let _ = fs::remove_file(&f);
        create_list(&f).unwrap();
        assert!(load_list(&f).unwrap().is_empty());
        assert_eq!(add_rows(&f, &[("사메".into(), "@4_Sa_me".into(), "안녕".into()), ("".into(), " ".into(), "x".into())]).unwrap(), 1);
        let rows = load_list(&f).unwrap();
        assert_eq!((rows[0].name.as_str(), rows[0].username.as_str(), rows[0].text.as_str()), ("사메", "4_Sa_me", "안녕"));
        assert!(create_list(&f).is_err());
        let _ = fs::remove_file(&f);
    }
}
