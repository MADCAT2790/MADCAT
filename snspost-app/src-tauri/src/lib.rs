//! SNS 업로드 앱(Tauri). 화면은 ui/index.html, 일은 여기서 한다.
//! 예전 파이썬 앱과 같은 설정(~/.snspost/gui.json)·게시기록·로그인 정보를 그대로 쓴다.

mod caption;
mod cosers;
mod dm;
mod folder;
mod ig;
mod imgutil;
mod manage;
mod newpost;
mod paths;
mod secrets;
mod xapi;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use folder::PostFolder;

#[cfg(windows)]
const DEFAULT_ROOT: &str = r"H:\사진 및 영상\11_SNS 업로드";
#[cfg(not(windows))]
const DEFAULT_ROOT: &str = "";

// ---------------- 상태 ----------------
#[derive(Default)]
struct Job {
    running: bool,
    log: Vec<String>,
    result: Option<Value>,
    stoppable: bool,
    progress: Value,
}

struct AppState {
    settings: Mutex<Value>,
    job: Arc<Mutex<Job>>,
    stop: Arc<AtomicBool>,
    child: ig::ChildSlot,
    /// 새 게시물 만들기에서 끌어다 놓은 사진(썸네일·복사 허용)
    staged: Mutex<std::collections::HashSet<PathBuf>>,
    /// 차례로 올리기: 남은 것 취소 / 첫 게시 뒤 계속
    cancel: Arc<AtomicBool>,
    resume: Arc<AtomicBool>,
}

fn settings_file() -> PathBuf {
    paths::home().join("gui.json")
}

fn load_settings() -> Value {
    fs::read_to_string(settings_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}))
}

fn save_settings(v: &Value) {
    let _ = fs::create_dir_all(paths::home());
    let _ = fs::write(settings_file(), serde_json::to_string_pretty(v).unwrap_or_default());
}

impl AppState {
    fn root(&self) -> Option<PathBuf> {
        let s = self.settings.lock().unwrap();
        self.root_of(&s)
    }

    fn root_of(&self, s: &Value) -> Option<PathBuf> {
        if let Some(r) = s["root"].as_str() {
            if Path::new(r).is_dir() {
                return Some(PathBuf::from(r));
            }
        }
        let d = PathBuf::from(DEFAULT_ROOT);
        (!DEFAULT_ROOT.is_empty() && d.is_dir()).then_some(d)
    }

    fn lib_args(&self) -> (Option<PathBuf>, Vec<String>, Vec<String>) {
        let s = self.settings.lock().unwrap();
        (self.root_of(&s), str_list(&s["extra_posts"]), str_list(&s["hidden_posts"]))
    }

    /// 설정 안의 경로 목록 하나를 고치고 저장
    fn edit_list(&self, key: &str, f: impl FnOnce(&mut Vec<String>)) {
        let mut s = self.settings.lock().unwrap();
        let mut v = str_list(&s[key]);
        f(&mut v);
        s[key] = json!(v);
        save_settings(&s);
    }

    /// 게시물 경로가 바뀌거나 없어졌을 때 설정 속 목록(불러온 것·숨긴 것·올릴 목록)을 맞춘다
    fn path_changed(&self, old: &str, new: Option<&str>) {
        let mut s = self.settings.lock().unwrap();
        for key in ["extra_posts", "hidden_posts"] {
            let mut v = str_list(&s[key]);
            match new {
                Some(n) => v.iter_mut().filter(|x| x.as_str() == old).for_each(|x| *x = n.to_string()),
                None => v.retain(|x| x != old),
            }
            s[key] = json!(v);
        }
        if let Some(q) = s["work"].as_array_mut() {
            match new {
                Some(n) => q.iter_mut().filter(|i| i["path"] == json!(old)).for_each(|i| i["path"] = json!(n)),
                None => q.retain(|i| i["path"] != json!(old)),
            }
        }
        if let Some(q) = s["queue"].as_array_mut() {
            match new {
                Some(n) => q.iter_mut().filter(|i| i["path"] == json!(old)).for_each(|i| i["path"] = json!(n)),
                None => q.retain(|i| i["path"] != json!(old)),
            }
        }
        save_settings(&s);
    }

    fn allowed(&self, p: &Path) -> bool {
        let Ok(p) = folder::resolve(p) else { return false };
        if self.staged.lock().unwrap().contains(&p) {
            return true;
        }
        let mut roots = vec![paths::home().join("prepared")];
        if let Some(r) = self.root() {
            roots.push(r);
        }
        {
            let s = self.settings.lock().unwrap();
            roots.extend(str_list(&s["extra_posts"]).into_iter().map(PathBuf::from));
            if let Some(w) = s["work"].as_array() {
                roots.extend(w.iter().filter_map(|i| i["path"].as_str()).map(PathBuf::from));
            }
        }
        roots.iter().filter_map(|r| folder::resolve(r).ok()).any(|r| p.starts_with(&r))
    }

    fn logger(&self) -> impl Fn(String) + Send + 'static {
        let job = self.job.clone();
        move |m: String| job.lock().unwrap().log.push(m)
    }

    /// 다른 작업이 없으면 시작 표시를 하고 true
    fn begin(&self, stoppable: bool) -> bool {
        let mut j = self.job.lock().unwrap();
        if j.running {
            return false;
        }
        *j = Job { running: true, stoppable, ..Default::default() };
        self.stop.store(false, Ordering::SeqCst);
        true
    }

    /// 백그라운드에서 돌리고, 끝나면 결과를 job 에 남긴다.
    fn spawn<F>(&self, f: F) -> Value
    where
        F: FnOnce() -> Value + Send + 'static,
    {
        if !self.begin(false) {
            return json!({"ok": false, "error": "다른 작업이 진행 중입니다."});
        }
        self.run_bg(f);
        json!({"ok": true})
    }

    fn run_bg<F>(&self, f: F)
    where
        F: FnOnce() -> Value + Send + 'static,
    {
        let job = self.job.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| json!({"ok": false, "message": "예상하지 못한 오류가 났습니다."}));
            let mut j = job.lock().unwrap();
            if r["ok"] == json!(false) {
                if let Some(m) = r["message"].as_str() {
                    j.log.push(format!("오류: {m}"));
                }
            }
            j.running = false;
            j.result = Some(r);
        });
    }
}

fn err(e: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": e.to_string()})
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tauri::async_runtime::spawn_blocking(f).await.expect("blocking task")
}

// ---------------- 게시물 목록·미리보기 ----------------
fn is_post_folder(p: &Path) -> bool {
    let Ok(rd) = fs::read_dir(p) else { return false };
    let files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.iter().any(|f| folder::is_image(f))
        && files.iter().any(|f| f.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("txt")).unwrap_or(false))
}

fn sorted_dirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(p).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// 폴더 안(그 폴더, 바로 아래, 한 단계 더 아래)의 게시물 폴더들. (묶음 이름, 경로)
fn scan_posts(root: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    if is_post_folder(root) {
        found.push((String::new(), root.to_path_buf()));
    }
    for d in sorted_dirs(root) {
        if is_post_folder(&d) {
            found.push((String::new(), d));
        } else {
            for sub in sorted_dirs(&d) {
                if is_post_folder(&sub) {
                    found.push((folder::file_name(&d), sub));
                }
            }
        }
    }
    found.sort_by(|a, b| (!a.0.is_empty(), &a.0, folder::file_name(&a.1)).cmp(&(!b.0.is_empty(), &b.0, folder::file_name(&b.1))));
    found
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

#[allow(dead_code)]
fn list_posts_impl(root: Option<PathBuf>) -> Value {
    list_posts_full(root, vec![], vec![])
}

fn list_posts_full(root: Option<PathBuf>, extras: Vec<String>, hidden: Vec<String>) -> Value {
    let mut found: Vec<(String, PathBuf)> = root.as_deref().map(scan_posts).unwrap_or_default();
    let hidden_n = found.iter().filter(|(_, p)| hidden.contains(&p.to_string_lossy().to_string())).count();
    found.retain(|(_, p)| !hidden.contains(&p.to_string_lossy().to_string()));
    for e in &extras {
        let p = PathBuf::from(e);
        if p.is_dir() && !found.iter().any(|(_, f)| f == &p) {
            found.push(("불러온 게시물".into(), p));
        }
    }
    let posts: Vec<Value> = found
        .into_iter()
        .map(|(group, p)| {
            let posted: serde_json::Map<String, Value> = ["x", "instagram"]
                .iter()
                .map(|plat| {
                    let done = PostFolder::bare(&p, plat).map(|f| !f.already_posted().is_empty()).unwrap_or(false);
                    (plat.to_string(), json!(done))
                })
                .collect();
            let extra = extras.contains(&p.to_string_lossy().to_string());
            json!({"name": folder::file_name(&p), "group": group, "path": p.to_string_lossy(),
                   "images": folder::list_images(&p).len(), "posted": posted, "extra": extra})
        })
        .collect();
    json!({"root": root.map(|r| r.to_string_lossy().to_string()), "posts": posts, "hidden": hidden_n})
}

fn post_detail_impl(path: &str, plat: &str, fit: &str, reply: &str) -> Value {
    let f = match PostFolder::load(path, plat) {
        Ok(f) => f,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let (mut problems, mut notes, mut images): (Vec<String>, Vec<String>, Vec<Value>) = (vec![], vec![], vec![]);
    let mut first_ratio = Value::Null;
    let count;
    let extra;
    if plat == "x" {
        let groups = xapi::split_images(&f.images);
        for (gi, g) in groups.iter().enumerate() {
            for p in g {
                images.push(json!({"path": p.to_string_lossy(), "name": folder::file_name(p), "group": gi}));
            }
        }
        let n = xapi::weighted_length(&f.text);
        count = json!({"n": n, "max": xapi::MAX_WEIGHT, "note": "한글·일본어·이모지는 2자로 셉니다"});
        if n > xapi::MAX_WEIGHT {
            problems.push(format!("글이 {}자 넘칩니다", n - xapi::MAX_WEIGHT));
        }
        if groups.len() > 1 {
            notes.push(format!("사진 {}장이라 {}장씩 나눠 답글 {}개로 이어 올립니다", f.images.len(), xapi::MAX_IMAGES, groups.len() - 1));
            if xapi::weighted_length(reply) > xapi::MAX_WEIGHT {
                problems.push("답글 글이 너무 깁니다".into());
            }
        }
        let big = f.images.iter().filter(|p| xapi::is_image_too_big(p)).count();
        if big > 0 {
            notes.push(format!("5MB 넘는 사진 {big}장은 올릴 때만 줄입니다(원본 유지)"));
        }
        extra = format!("reply:{reply}");
    } else {
        let fit = if ig::RATIOS.contains(&fit) { fit } else { "original" };
        for p in &f.images {
            images.push(json!({"path": p.to_string_lossy(), "name": folder::file_name(p), "group": 0}));
        }
        if let Ok((w, h)) = imgutil::oriented_size(&f.images[0]) {
            let r = (w as f64 / h as f64).clamp(0.8, 1.91);
            first_ratio = json!(format!("{r:.4}/1"));
        }
        notes.push(if fit == "original" {
            "사진은 원본 그대로 올리고, 비율은 인스타 화면에서 고릅니다. 여러 장이면 첫 사진 비율로 모두 맞춰집니다.".to_string()
        } else {
            format!("인스타 화면에서 {fit} 비율로 맞춥니다(넘치는 부분은 잘림).")
        });
        let n = f.text.chars().count();
        count = json!({"n": n, "max": ig::MAX_CAPTION, "note": ""});
        if n > ig::MAX_CAPTION {
            problems.push("글이 너무 깁니다".into());
        }
        if f.images.len() > ig::MAX_IMAGES {
            problems.push(format!("사진은 {}장까지입니다", ig::MAX_IMAGES));
        }
        let tags = f.text.matches('#').count();
        if tags > ig::MAX_HASHTAGS {
            problems.push(format!("해시태그가 {tags}개입니다(최대 {})", ig::MAX_HASHTAGS));
        }
        extra = format!("browser|{fit}");
    }
    let code = match f.confirm_code(&extra) {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    let (cs, unknown) = cosers::match_text(&f.text);
    let posted: Vec<Value> = f
        .already_posted()
        .iter()
        .map(|r| json!({"time": r["time"], "url": r["url"], "ids": r.get("ids").cloned().unwrap_or(json!([]))}))
        .collect();
    json!({
        "ok": true, "platform": plat, "name": folder::file_name(&f.path), "path": f.path.to_string_lossy(),
        "text": f.text, "text_source": f.text_source, "images": images, "count": count, "notes": notes,
        "problems": problems, "posted": posted, "code": code, "first_ratio": first_ratio,
        "cosers": cs, "unknown_handles": unknown,
    })
}

#[tauri::command]
async fn list_posts(state: State<'_, AppState>) -> Result<Value, ()> {
    let (root, ex, hi) = state.lib_args();
    Ok(blocking(move || list_posts_full(root, ex, hi)).await)
}

#[tauri::command]
async fn post_detail(path: String, platform: String, fit: Option<String>, reply: Option<String>) -> Result<Value, ()> {
    Ok(blocking(move || post_detail_impl(&path, &platform, fit.as_deref().unwrap_or("original"), reply.as_deref().unwrap_or(""))).await)
}

#[tauri::command]
async fn pick_root(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || app.dialog().file().set_title("게시물 폴더들이 들어 있는 폴더를 고르세요").blocking_pick_folder()).await;
    if let Some(p) = picked.and_then(|p| p.into_path().ok()) {
        let mut s = state.settings.lock().unwrap();
        s["root"] = json!(p.to_string_lossy());
        save_settings(&s);
    }
    let (root, ex, hi) = state.lib_args();
    Ok(blocking(move || list_posts_full(root, ex, hi)).await)
}

// ---------------- 게시 ----------------
struct PubReq {
    path: String,
    plat: String,
    fit: String,
    reply: String,
    manual: bool,
    force: bool,
    code: String,
}

impl PubReq {
    fn from(v: &Value, manual: bool, force: bool) -> Self {
        let g = |k: &str, d: &str| v[k].as_str().unwrap_or(d).to_string();
        PubReq { path: g("path", ""), plat: g("platform", ""), fit: g("fit", "original"), reply: g("reply", ""), manual, force, code: g("code", "") }
    }
}

/// 미리보기를 다시 계산해서 올려도 되는지 본다.
fn precheck(r: &PubReq) -> Result<Value, Value> {
    let detail = post_detail_impl(&r.path, &r.plat, &r.fit, &r.reply);
    if detail["ok"] != json!(true) {
        return Err(detail);
    }
    let problems: Vec<String> = serde_json::from_value(detail["problems"].clone()).unwrap_or_default();
    if !problems.is_empty() {
        return Err(err(format!("문제가 있어 올리지 않습니다: {}", problems.join(", "))));
    }
    if detail["code"].as_str() != Some(r.code.as_str()) {
        return Err(json!({"ok": false, "error": "미리보기 뒤에 사진이나 글이 바뀌었습니다. 화면을 새로 보고 다시 눌러 주세요.", "changed": true}));
    }
    if detail["posted"].as_array().map(|a| !a.is_empty()).unwrap_or(false) && !r.force {
        return Err(json!({"ok": false, "error": "이미 올린 게시물입니다.", "already": true}));
    }
    Ok(detail)
}

/// 한 건 올리기(백그라운드 스레드에서). 결과: {ok, message, url?, ask_mark?}
fn publish_one(r: &PubReq, log: &dyn Fn(String), slot: &ig::ChildSlot, stop: &AtomicBool) -> Value {
    stop.store(false, Ordering::SeqCst);
    if r.plat == "x" {
        let f = match PostFolder::load(&r.path, "x") {
            Ok(f) => f,
            Err(e) => return json!({"ok": false, "message": e}),
        };
        let mut ids = Vec::new();
        let res = xapi::post_thread(&f.images, &f.text, &r.reply, log, &mut ids);
        if let Some(first) = ids.first() {
            let complete = ids.len() == xapi::split_images(&f.images).len();
            let _ = f.add_record(json!({"via": "api", "ids": ids, "url": format!("https://x.com/i/status/{first}"), "complete": complete}));
        }
        return match res {
            Ok(()) => json!({"ok": true, "message": "X에 올렸습니다.", "url": format!("https://x.com/i/status/{}", ids[0])}),
            Err(e) => json!({"ok": false, "message": e}),
        };
    }
    let ratio = if ig::RATIOS.contains(&r.fit.as_str()) { r.fit.clone() } else { "original".into() };
    let mut args = vec!["ig".into(), r.path.clone(), "--via".into(), "browser".into(), "--ratio".into(), ratio, "--confirm".into(), r.code.clone()];
    if r.manual {
        args.push("--manual".into());
    }
    if r.force {
        args.push("--force".into());
    }
    match ig::run(&args, slot, log) {
        Err(e) => json!({"ok": false, "message": e}),
        Ok((_, out)) if out.contains("완료: 인스타그램에 공유했습니다.") => json!({"ok": true, "message": "인스타에 공유했습니다."}),
        Ok(_) if stop.load(Ordering::SeqCst) => json!({"ok": true, "message": "창을 닫고 끝냈습니다.", "ask_mark": true}),
        Ok((_, out)) if out.contains("오류:") || out.contains("확인 코드가 다릅니다") || out.contains("멈춥니다") => {
            let line = out.lines().rev().find(|l| l.contains("오류:") || l.contains("확인 코드") || l.contains("멈춥니다")).unwrap_or("");
            json!({"ok": false, "message": line.trim()})
        }
        Ok(_) => json!({"ok": true, "message": "공유 직전 화면을 닫았습니다.", "ask_mark": true}),
    }
}

#[tauri::command]
async fn publish(body: Value, state: State<'_, AppState>) -> Result<Value, ()> {
    if state.job.lock().unwrap().running {
        return Ok(err("다른 작업이 진행 중입니다."));
    }
    let req = PubReq::from(&body, body["manual"].as_bool().unwrap_or(false), body["force"].as_bool().unwrap_or(false));
    let req = match blocking(move || precheck(&req).map(|_| req)).await {
        Ok(r) => r,
        Err(e) => return Ok(e),
    };
    if !state.begin(req.plat == "instagram" && req.manual) {
        return Ok(err("다른 작업이 진행 중입니다."));
    }
    let log = state.logger();
    let (slot, stop) = (state.child.clone(), state.stop.clone());
    state.run_bg(move || publish_one(&req, &log, &slot, &stop));
    Ok(json!({"ok": true}))
}

// ---------------- 차례로 올리기 ----------------
#[tauri::command]
fn queue_start(items: Vec<Value>, gap_secs: u64, manual: bool, pause_first: bool, state: State<'_, AppState>) -> Value {
    if items.is_empty() {
        return err("올릴 게시물을 골라 주세요.");
    }
    if !state.begin(true) {
        return err("다른 작업이 진행 중입니다.");
    }
    state.cancel.store(false, Ordering::SeqCst);
    state.resume.store(false, Ordering::SeqCst);
    let reqs: Vec<(String, PubReq)> = items.iter().map(|v| (v["name"].as_str().unwrap_or("").to_string(), PubReq::from(v, manual, false))).collect();
    let log = state.logger();
    let (slot, stop, cancel, resume, job) = (state.child.clone(), state.stop.clone(), state.cancel.clone(), state.resume.clone(), state.job.clone());
    let gap = gap_secs.clamp(0, 3600);
    state.run_bg(move || {
        let n = reqs.len();
        let mut results: Vec<Value> = Vec::new();
        let set_progress = |i: usize, name: &str, plat: &str, waiting: bool, results: &Vec<Value>| {
            job.lock().unwrap().progress = json!({"i": i, "n": n, "name": name, "platform": plat, "waiting": waiting, "results": results});
        };
        let plat_ko = |p: &str| if p == "x" { "X" } else { "인스타" };
        for (i, (name, req)) in reqs.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            if i > 0 && gap > 0 {
                set_progress(i, name, &req.plat, false, &results);
                log(format!("— 다음 게시까지 {gap}초 기다립니다"));
                let mut left = gap * 10;
                while left > 0 && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    left -= 1;
                }
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
            }
            set_progress(i, name, &req.plat, false, &results);
            log(format!("[{}/{n}] {name} → {}", i + 1, plat_ko(&req.plat)));
            let r = match precheck(req) {
                Err(e) => json!({"ok": false, "message": e["error"].as_str().unwrap_or("올릴 수 없습니다")}),
                Ok(_) => publish_one(req, &log, &slot, &stop),
            };
            let status = if r["ok"] != json!(true) { "fail" } else if r["ask_mark"] == json!(true) { "check" } else { "ok" };
            log(format!("  {} {}", match status { "ok" => "✓", "check" => "?", _ => "✕" }, r["message"].as_str().unwrap_or("")));
            results.push(json!({"name": name, "path": req.path, "platform": req.plat, "status": status, "message": r["message"], "url": r["url"]}));
            if status == "fail" {
                log("실패해서 남은 게시물은 올리지 않고 멈춥니다.".into());
                break;
            }
            if i == 0 && pause_first && n > 1 {
                set_progress(i + 1, name, &req.plat, true, &results);
                log("첫 게시물을 확인한 뒤 '계속'을 눌러 주세요.".into());
                while !resume.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
        }
        let done = results.iter().filter(|r| r["status"] != json!("fail")).count();
        let failed = results.iter().any(|r| r["status"] == json!("fail"));
        let cancelled = cancel.load(Ordering::SeqCst) && results.len() < n;
        set_progress(results.len(), "", "", false, &results);
        let mut msg = format!("{n}개 중 {done}개를 마쳤습니다.");
        if cancelled {
            msg += " 나머지는 취소했습니다.";
        }
        json!({"ok": !failed, "message": msg, "results": results, "queue": true})
    });
    json!({"ok": true})
}

#[tauri::command]
fn queue_resume(state: State<'_, AppState>) -> Value {
    state.resume.store(true, Ordering::SeqCst);
    json!({"ok": true})
}

#[tauri::command]
fn queue_cancel(state: State<'_, AppState>) -> Value {
    state.cancel.store(true, Ordering::SeqCst);
    json!({"ok": true})
}

#[tauri::command]
fn job(state: State<'_, AppState>) -> Value {
    let j = state.job.lock().unwrap();
    json!({"running": j.running, "log": j.log, "result": j.result, "stoppable": j.stoppable, "progress": j.progress})
}

#[tauri::command]
fn job_stop(state: State<'_, AppState>) -> Value {
    state.stop.store(true, Ordering::SeqCst);
    ig::kill(&state.child);
    json!({"ok": true})
}

#[tauri::command]
fn mark_posted(path: String, platform: String, state: State<'_, AppState>) -> Value {
    if !state.allowed(Path::new(&path)) || !["x", "instagram"].contains(&platform.as_str()) {
        return err("허용되지 않은 폴더입니다.");
    }
    match PostFolder::bare(Path::new(&path), &platform).and_then(|f| f.add_record(json!({"via": "manual"}))) {
        Ok(()) => json!({"ok": true}),
        Err(e) => err(e),
    }
}

#[tauri::command]
fn unmark(path: String, platform: String, delete_x: bool, state: State<'_, AppState>) -> Value {
    if !state.allowed(Path::new(&path)) || !["x", "instagram"].contains(&platform.as_str()) {
        return err("허용되지 않은 폴더입니다.");
    }
    let log = state.logger();
    state.spawn(move || {
        let f = match PostFolder::bare(Path::new(&path), &platform) {
            Ok(f) => f,
            Err(e) => return json!({"ok": false, "message": e}),
        };
        if platform == "x" && delete_x {
            for r in f.already_posted() {
                for id in r["ids"].as_array().cloned().unwrap_or_default() {
                    let id = id.as_str().unwrap_or("").to_string();
                    match xapi::delete_post(&id) {
                        Ok(()) => log(format!("  X 글 삭제: {id}")),
                        Err(e) => log(format!("  ! {id} 삭제 못 함(이미 지웠을 수 있음): {e}")),
                    }
                }
            }
        }
        match f.remove_records() {
            Ok(n) => {
                log(format!("  올림 기록 {n}개 지움"));
                json!({"ok": true, "message": "기록을 지웠습니다. 이제 다시 올릴 수 있습니다."})
            }
            Err(e) => json!({"ok": false, "message": e}),
        }
    })
}

// ---------------- 파일 열기 ----------------
fn open_with_system(app: &AppHandle, p: &Path) {
    let _ = app.opener().open_path(p.to_string_lossy(), None::<&str>);
}

fn open_in_editor(app: &AppHandle, p: &Path) {
    #[cfg(windows)]
    {
        let _ = app;
        let _ = std::process::Command::new("notepad.exe").arg(p).spawn();
    }
    #[cfg(not(windows))]
    open_with_system(app, p);
}

#[tauri::command]
fn open_text(path: String, platform: String, app: AppHandle) -> Value {
    match PostFolder::load(&path, &platform) {
        Ok(f) => {
            open_in_editor(&app, &f.path.join(f.text_source.split(" [").next().unwrap_or("")));
            json!({"ok": true})
        }
        Err(e) => err(e),
    }
}

#[tauri::command]
fn open_folder(path: String, app: AppHandle, state: State<'_, AppState>) -> Value {
    if state.allowed(Path::new(&path)) {
        open_with_system(&app, Path::new(&path));
    }
    json!({"ok": true})
}

#[tauri::command]
fn open_url(url: String, app: AppHandle) -> Value {
    if url.starts_with("https://") {
        let _ = app.opener().open_url(url, None::<&str>);
    }
    json!({"ok": true})
}

// ---------------- 계정 ----------------
#[tauri::command]
async fn credits() -> Result<Value, ()> {
    Ok(blocking(|| match xapi::credits() {
        Ok(c) => {
            let mut v = json!({"ok": true});
            if let (Value::Object(m), Value::Object(c)) = (&mut v, c) {
                m.extend(c);
            }
            v
        }
        Err(e) => err(e),
    })
    .await)
}

#[tauri::command]
fn x_check(state: State<'_, AppState>) -> Value {
    state.spawn(|| match xapi::whoami() {
        Ok(me) => json!({"ok": true, "message": format!("X 연결됨: @{}", me["username"].as_str().unwrap_or("?"))}),
        Err(e) => json!({"ok": false, "message": e}),
    })
}

#[tauri::command]
fn x_status() -> Value {
    json!({"client": xapi::has_client_id(), "logged_in": secrets::get("x", "access_token2").is_some(),
           "scope": secrets::get("x", "scope").unwrap_or_default()})
}

#[tauri::command]
fn x_save_client(client_id: String, client_secret: String) -> Value {
    match xapi::save_client(&client_id, &client_secret) {
        Ok(()) => json!({"ok": true}),
        Err(e) => err(e),
    }
}

#[tauri::command]
fn x_login(app: AppHandle, state: State<'_, AppState>) -> Value {
    let log = state.logger();
    state.spawn(move || {
        let open = |u: &str| {
            let _ = app.opener().open_url(u, None::<&str>);
        };
        match xapi::login(&log, &open).and_then(|_| xapi::whoami()) {
            Ok(me) => json!({"ok": true, "message": format!("X 로그인 완료: @{}", me["username"].as_str().unwrap_or("?"))}),
            Err(e) => json!({"ok": false, "message": e}),
        }
    })
}

#[tauri::command]
fn ig_login(state: State<'_, AppState>) -> Value {
    let log = state.logger();
    let slot = state.child.clone();
    state.spawn(move || match ig::run(&["ig".into(), "login".into()], &slot, &log) {
        Ok((true, _)) => json!({"ok": true, "message": "인스타 로그인되어 있습니다."}),
        Ok(_) => json!({"ok": false, "message": "로그인을 확인하지 못했습니다."}),
        Err(e) => json!({"ok": false, "message": e}),
    })
}

// ---------------- DM ----------------
fn dm_detail_impl(path: Option<String>) -> Value {
    let Some(path) = path else { return json!({"ok": true, "path": null}) };
    match dm::check(Path::new(&path)) {
        Ok(c) => {
            let rows: Vec<Value> = c
                .rows
                .iter()
                .map(|r| json!({"idx": r["idx"], "name": r["name"], "username": r["username"], "display": r["display"],
                                "text": r["text"], "status": r["status"], "note": r["note"]}))
                .collect();
            json!({"ok": true, "path": path, "rows": rows, "count": c.send.len(), "cost": c.cost, "code": c.code, "problems": c.problems})
        }
        Err(e) => json!({"ok": false, "path": path, "error": e}),
    }
}

fn dm_path(state: &AppState) -> Option<String> {
    state.settings.lock().unwrap()["dm_list"].as_str().map(String::from)
}

#[tauri::command]
async fn dm_detail(state: State<'_, AppState>) -> Result<Value, ()> {
    let p = dm_path(&state);
    Ok(blocking(move || dm_detail_impl(p)).await)
}

#[tauri::command]
async fn dm_pick(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || {
        app.dialog()
            .file()
            .set_title("DM 목록 CSV를 고르세요 (열: 이름, 아이디, 문구)")
            .add_filter("CSV", &["csv"])
            .blocking_pick_file()
    })
    .await;
    if let Some(p) = picked.and_then(|p| p.into_path().ok()) {
        let mut s = state.settings.lock().unwrap();
        s["dm_list"] = json!(p.to_string_lossy());
        save_settings(&s);
    }
    let p = dm_path(&state);
    Ok(blocking(move || dm_detail_impl(p)).await)
}

#[tauri::command]
async fn dm_edit(idx: usize, text: String, state: State<'_, AppState>) -> Result<Value, ()> {
    let p = dm_path(&state);
    Ok(blocking(move || match p.as_deref().map(|p| dm::set_text(Path::new(p), idx, &text)) {
        Some(Ok(())) => dm_detail_impl(p),
        Some(Err(e)) => json!({"ok": false, "path": p, "error": format!("문구를 저장하지 못했습니다: {e}")}),
        None => err("목록 파일을 먼저 골라 주세요."),
    })
    .await)
}

#[tauri::command]
async fn dm_remove(idx: usize, state: State<'_, AppState>) -> Result<Value, ()> {
    let p = dm_path(&state);
    Ok(blocking(move || match p.as_deref().map(|p| dm::remove_row(Path::new(p), idx)) {
        Some(Ok(())) => dm_detail_impl(p),
        Some(Err(e)) => json!({"ok": false, "path": p, "error": format!("빼지 못했습니다: {e}")}),
        None => err("목록 파일을 먼저 골라 주세요."),
    })
    .await)
}

#[tauri::command]
async fn dm_new(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || {
        app.dialog().file().set_title("새 DM 목록을 저장할 곳과 이름").set_file_name("DM목록.csv").add_filter("CSV", &["csv"]).blocking_save_file()
    })
    .await;
    let Some(p) = picked.and_then(|p| p.into_path().ok()) else { return Ok(json!({"ok": true, "cancel": true})) };
    let p = if p.extension().is_none() { p.with_extension("csv") } else { p };
    if let Err(e) = dm::create_list(&p) {
        return Ok(err(e));
    }
    {
        let mut s = state.settings.lock().unwrap();
        s["dm_list"] = json!(p.to_string_lossy());
        save_settings(&s);
    }
    let path = dm_path(&state);
    Ok(blocking(move || dm_detail_impl(path)).await)
}

#[tauri::command]
async fn dm_add(rows: Vec<Value>, state: State<'_, AppState>) -> Result<Value, ()> {
    let Some(p) = dm_path(&state) else { return Ok(err("목록 파일을 먼저 골라 주세요.")) };
    let rows: Vec<(String, String, String)> = rows
        .iter()
        .map(|r| (r["name"].as_str().unwrap_or("").into(), r["username"].as_str().unwrap_or("").into(), r["text"].as_str().unwrap_or("").into()))
        .collect();
    Ok(blocking(move || match dm::add_rows(Path::new(&p), &rows) {
        Ok(_) => dm_detail_impl(Some(p)),
        Err(e) => json!({"ok": false, "path": p, "error": e}),
    })
    .await)
}

#[tauri::command]
fn dm_open(state: State<'_, AppState>, app: AppHandle) -> Value {
    if let Some(p) = dm_path(&state) {
        open_in_editor(&app, Path::new(&p));
    }
    json!({"ok": true})
}

#[tauri::command]
async fn dm_send(code: String, state: State<'_, AppState>) -> Result<Value, ()> {
    let Some(p) = dm_path(&state) else { return Ok(err("목록 파일을 먼저 골라 주세요.")) };
    let c = match blocking(move || dm::check(Path::new(&p))).await {
        Ok(c) => c,
        Err(e) => return Ok(err(e)),
    };
    if !c.problems.is_empty() {
        return Ok(err(format!("문제가 있어 보내지 않습니다: {}", c.problems.join(", "))));
    }
    if c.send.is_empty() {
        return Ok(err("보낼 사람이 없습니다(모두 이미 보냄)."));
    }
    if c.code != code {
        return Ok(json!({"ok": false, "error": "화면을 본 뒤에 목록이 바뀌었습니다. 새로 보고 다시 눌러 주세요.", "changed": true}));
    }
    let log = state.logger();
    Ok(state.spawn(move || {
        log(format!("{}명에게 보냅니다.", c.send.len()));
        let (ok, failed) = dm::send_all(&c.send, &log);
        let mut msg = format!("{ok}명에게 보냈습니다.");
        if !failed.is_empty() {
            msg += &format!(" 못 보냄 {}명: {}", failed.len(), failed.join(", "));
        }
        json!({"ok": failed.is_empty(), "message": msg})
    }))
}

// ---------------- 새 게시물 ----------------
#[tauri::command]
fn new_post_info(state: State<'_, AppState>) -> Value {
    match state.root() {
        Some(r) => json!({"ok": true, "root": r.to_string_lossy(), "groups": newpost::groups(&r)}),
        None => err("먼저 왼쪽 위 '변경'으로 게시물 폴더를 골라 주세요."),
    }
}

fn stage(state: &AppState, paths: Vec<String>) -> Value {
    let imgs = newpost::expand_images(&paths);
    let mut st = state.staged.lock().unwrap();
    let list: Vec<Value> = imgs
        .iter()
        .filter_map(|p| folder::resolve(p).ok())
        .map(|p| {
            st.insert(p.clone());
            let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            json!({"path": p.to_string_lossy(), "name": folder::file_name(&p), "size": size})
        })
        .collect();
    json!({"ok": true, "images": list, "none": !paths.is_empty() && list.is_empty()})
}

#[tauri::command]
async fn stage_images(paths: Vec<String>, state: State<'_, AppState>) -> Result<Value, ()> {
    Ok(stage(&state, paths))
}

#[tauri::command]
async fn pick_images(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || {
        app.dialog()
            .file()
            .set_title("올릴 사진을 고르세요 (여러 장 가능)")
            .add_filter("사진", &["jpg", "jpeg", "png", "webp", "JPG", "JPEG", "PNG"])
            .blocking_pick_files()
    })
    .await;
    let paths: Vec<String> =
        picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect();
    Ok(stage(&state, paths))
}

fn stage_groups_impl(state: &AppState, paths: Vec<String>) -> Value {
    let groups = newpost::split_groups(&paths);
    let mut st = state.staged.lock().unwrap();
    let list: Vec<Value> = groups
        .into_iter()
        .map(|(name, imgs)| {
            let ims: Vec<Value> = imgs
                .iter()
                .filter_map(|p| folder::resolve(p).ok())
                .map(|p| {
                    st.insert(p.clone());
                    json!({"path": p.to_string_lossy(), "name": folder::file_name(&p)})
                })
                .collect();
            json!({"name": name, "images": ims})
        })
        .collect();
    json!({"ok": true, "groups": list})
}

#[tauri::command]
async fn stage_groups(paths: Vec<String>, state: State<'_, AppState>) -> Result<Value, ()> {
    Ok(stage_groups_impl(&state, paths))
}

#[tauri::command]
async fn pick_groups(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || app.dialog().file().set_title("사진 폴더를 고르세요 (여러 개 가능, 폴더 하나 = 게시물 하나)").blocking_pick_folders()).await;
    let paths: Vec<String> = picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect();
    Ok(stage_groups_impl(&state, paths))
}

#[tauri::command]
async fn create_post(group: String, name: String, images: Vec<String>, text: String, state: State<'_, AppState>) -> Result<Value, ()> {
    let Some(root) = state.root() else { return Ok(err("게시물 폴더를 먼저 골라 주세요.")) };
    let (Ok(g), Ok(r)) = (folder::resolve(Path::new(&group)), folder::resolve(&root)) else { return Ok(err("넣을 폴더를 찾지 못했습니다.")) };
    if !g.starts_with(&r) {
        return Ok(err("게시물 폴더 밖에는 만들 수 없습니다."));
    }
    let imgs: Vec<PathBuf> = images.iter().map(PathBuf::from).collect();
    if let Some(bad) = imgs.iter().find(|p| !state.allowed(p)) {
        return Ok(err(format!("고르지 않은 사진이 섞여 있습니다: {}", folder::file_name(bad))));
    }
    Ok(blocking(move || match newpost::create(&g, &name, &imgs, &text) {
        Ok(d) => json!({"ok": true, "path": d.to_string_lossy()}),
        Err(e) => err(e),
    })
    .await)
}

// ---------------- 게시물 관리 ----------------
fn resolved_str(p: &Path) -> String {
    folder::resolve(p).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string())
}

/// 다른 곳의 게시물 폴더를 목록에 불러온다(폴더를 옮기지 않음). 행사 폴더를 고르면 안의 게시물을 모두.
fn add_posts(state: &AppState, paths: Vec<String>) -> Value {
    let root = state.root().and_then(|r| folder::resolve(&r).ok());
    let mut added = Vec::new();
    for p in paths {
        let p = PathBuf::from(p);
        if !p.is_dir() {
            continue;
        }
        for (_, post) in scan_posts(&p) {
            let ps = resolved_str(&post);
            if root.as_ref().map(|r| Path::new(&ps).starts_with(r)).unwrap_or(false) {
                state.edit_list("hidden_posts", |v| v.retain(|x| x != &ps)); // 숨겼던 것이면 다시 보이게
            } else {
                state.edit_list("extra_posts", |v| if !v.contains(&ps) { v.push(ps.clone()) });
            }
            added.push(ps);
        }
    }
    let (root, ex, hi) = state.lib_args();
    let mut v = list_posts_full(root, ex, hi);
    v["added"] = json!(added);
    v
}

#[tauri::command]
async fn posts_add(paths: Vec<String>, state: State<'_, AppState>) -> Result<Value, ()> {
    Ok(add_posts(&state, paths))
}

#[tauri::command]
async fn posts_pick(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    let picked = blocking(move || app.dialog().file().set_title("불러올 게시물 폴더(또는 행사 폴더)를 고르세요").blocking_pick_folders()).await;
    let paths: Vec<String> = picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect();
    Ok(add_posts(&state, paths))
}

/// 목록에서만 뺀다(폴더는 그대로)
#[tauri::command]
fn post_hide(path: String, state: State<'_, AppState>) -> Value {
    let ps = resolved_str(Path::new(&path));
    let extra = str_list(&state.settings.lock().unwrap()["extra_posts"]).contains(&ps);
    if extra {
        state.edit_list("extra_posts", |v| v.retain(|x| x != &ps));
    } else {
        state.edit_list("hidden_posts", |v| if !v.contains(&ps) { v.push(ps.clone()) });
    }
    json!({"ok": true})
}

#[tauri::command]
fn posts_unhide_all(state: State<'_, AppState>) -> Value {
    state.edit_list("hidden_posts", |v| v.clear());
    json!({"ok": true})
}

#[tauri::command]
fn post_rename(path: String, name: String, state: State<'_, AppState>) -> Value {
    let p = PathBuf::from(&path);
    if !state.allowed(&p) || !p.is_dir() {
        return err("허용되지 않은 폴더입니다.");
    }
    if state.job.lock().unwrap().running {
        return err("올리는 중에는 바꿀 수 없습니다.");
    }
    let old = resolved_str(&p);
    match manage::rename_post(Path::new(&old), &name) {
        Ok(n) => {
            let ns = n.to_string_lossy().to_string();
            state.path_changed(&old, Some(&ns));
            json!({"ok": true, "path": ns})
        }
        Err(e) => err(e),
    }
}

#[tauri::command]
fn post_trash(path: String, state: State<'_, AppState>) -> Value {
    let p = PathBuf::from(&path);
    if !state.allowed(&p) || !p.is_dir() {
        return err("허용되지 않은 폴더입니다.");
    }
    if state.job.lock().unwrap().running {
        return err("올리는 중에는 지울 수 없습니다.");
    }
    let old = resolved_str(&p);
    if let Some(r) = state.root().and_then(|r| folder::resolve(&r).ok()) {
        if Path::new(&old) == r {
            return err("게시물 폴더 전체는 지울 수 없습니다.");
        }
    }
    match manage::to_trash(Path::new(&old)) {
        Ok(()) => {
            state.path_changed(&old, None);
            json!({"ok": true})
        }
        Err(e) => err(e),
    }
}

fn post_dir(state: &AppState, path: &str) -> Result<PathBuf, String> {
    let p = folder::resolve(Path::new(path))?;
    if !state.allowed(&p) || !p.is_dir() {
        return Err("허용되지 않은 폴더입니다.".into());
    }
    if state.job.lock().unwrap().running {
        return Err("올리는 중에는 바꿀 수 없습니다.".into());
    }
    Ok(p)
}

#[tauri::command]
async fn photos_reorder(path: String, names: Vec<String>, state: State<'_, AppState>) -> Result<Value, ()> {
    let d = match post_dir(&state, &path) {
        Ok(d) => d,
        Err(e) => return Ok(err(e)),
    };
    Ok(blocking(move || match manage::reorder_photos(&d, &names) {
        Ok(()) => json!({"ok": true}),
        Err(e) => err(e),
    })
    .await)
}

#[tauri::command]
async fn photos_add(path: String, images: Vec<String>, state: State<'_, AppState>) -> Result<Value, ()> {
    let d = match post_dir(&state, &path) {
        Ok(d) => d,
        Err(e) => return Ok(err(e)),
    };
    let imgs: Vec<PathBuf> = images.iter().map(PathBuf::from).collect();
    if let Some(bad) = imgs.iter().find(|p| !state.allowed(p)) {
        return Ok(err(format!("고르지 않은 사진입니다: {}", folder::file_name(bad))));
    }
    Ok(blocking(move || match manage::add_photos(&d, &imgs) {
        Ok(n) => json!({"ok": true, "added": n}),
        Err(e) => err(e),
    })
    .await)
}

#[tauri::command]
async fn photo_trash(path: String, name: String, state: State<'_, AppState>) -> Result<Value, ()> {
    let d = match post_dir(&state, &path) {
        Ok(d) => d,
        Err(e) => return Ok(err(e)),
    };
    Ok(blocking(move || {
        let f = d.join(&name);
        if name.contains(['/', '\\']) || !f.is_file() || !folder::is_image(&f) {
            return err("사진을 찾지 못했습니다.");
        }
        if let Err(e) = manage::to_trash(&f) {
            return err(e);
        }
        let rest: Vec<String> = folder::list_images(&d).iter().map(|p| folder::file_name(p)).collect();
        match manage::reorder_photos(&d, &rest) {
            Ok(()) => json!({"ok": true}),
            Err(e) => err(e),
        }
    })
    .await)
}

#[tauri::command]
fn text_get(path: String, platform: String, state: State<'_, AppState>) -> Value {
    let d = match post_dir(&state, &path) {
        Ok(d) => d,
        Err(e) => return err(e),
    };
    let f = manage::text_file(&d, &platform).unwrap_or_else(|| d.join("글.txt"));
    let text = folder::read_text(&f).unwrap_or_default();
    json!({"ok": true, "file": folder::file_name(&f), "text": text, "exists": f.is_file()})
}

#[tauri::command]
fn text_save(path: String, platform: String, text: String, state: State<'_, AppState>) -> Value {
    let d = match post_dir(&state, &path) {
        Ok(d) => d,
        Err(e) => return err(e),
    };
    let f = manage::text_file(&d, &platform).unwrap_or_else(|| d.join("글.txt"));
    match manage::write_text(&f, &text) {
        Ok(()) => json!({"ok": true}),
        Err(e) => err(e),
    }
}

#[tauri::command]
fn group_create(name: String, state: State<'_, AppState>) -> Value {
    let Some(r) = state.root() else { return err("게시물 폴더를 먼저 골라 주세요.") };
    // 지금 고른 폴더가 행사 폴더(게시물이 바로 들어 있음)면, 새 행사 폴더는 그 옆에 만들고 위 폴더를 보도록 바꾼다
    let is_event = sorted_dirs(&r).iter().any(|d| is_post_folder(d));
    let base = match (is_event, r.parent()) {
        (true, Some(p)) => p.to_path_buf(),
        _ => r.clone(),
    };
    match manage::create_group(&base, &name) {
        Ok(d) => {
            if base != r {
                let mut s = state.settings.lock().unwrap();
                s["root"] = json!(base.to_string_lossy());
                save_settings(&s);
            }
            json!({"ok": true, "path": d.to_string_lossy(), "root_changed": base != r, "root": base.to_string_lossy()})
        }
        Err(e) => err(e),
    }
}

/// 올릴 목록(대기열): 앱을 껐다 켜도 남게 설정에 저장
// ---------------- 업로드 작업 ----------------
fn work_info_one(p: &Path) -> Value {
    let imgs = folder::list_images(p);
    let tf = manage::text_file(p, "x");
    let text = tf.as_ref().and_then(|f| folder::read_text(f).ok()).unwrap_or_default();
    let posted: serde_json::Map<String, Value> = ["x", "instagram"]
        .iter()
        .map(|plat| (plat.to_string(), json!(PostFolder::bare(p, plat).map(|f| !f.already_posted().is_empty()).unwrap_or(false))))
        .collect();
    json!({"path": p.to_string_lossy(), "name": folder::file_name(p), "exists": p.is_dir(), "count": imgs.len(),
           "images": imgs.iter().map(|i| json!({"path": i.to_string_lossy(), "name": folder::file_name(i)})).collect::<Vec<_>>(),
           "text": text, "has_text": !text.trim().is_empty(), "posted": posted})
}

/// 놓거나 고른 폴더에서 사진이 든 폴더를 찾는다(하위 2단계까지). 폴더 하나 = 게시물 하나.
#[tauri::command]
async fn work_scan(paths: Vec<String>) -> Result<Value, ()> {
    Ok(blocking(move || {
        fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
            if !folder::list_images(dir).is_empty() {
                out.push(dir.to_path_buf());
            }
            if depth == 0 {
                return;
            }
            let mut subs: Vec<PathBuf> = fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
            subs.sort_by(|a, b| folder::natural_cmp(&folder::file_name(a), &folder::file_name(b)));
            for s in subs {
                walk(&s, depth - 1, out);
            }
        }
        let mut dirs = Vec::new();
        let mut loose = 0;
        for p in &paths {
            let p = PathBuf::from(p);
            if p.is_dir() {
                walk(&p, 2, &mut dirs);
            } else if p.is_file() {
                loose += 1;
            }
        }
        let items: Vec<Value> = dirs.iter().filter_map(|d| folder::resolve(d).ok()).map(|d| work_info_one(&d)).collect();
        json!({"ok": true, "items": items, "loose": loose})
    })
    .await)
}

#[tauri::command]
async fn work_pick(app: AppHandle) -> Result<Value, ()> {
    let picked = blocking(move || app.dialog().file().set_title("사진 폴더를 고르세요 (여러 개 가능, 폴더 하나 = 게시물 하나)").blocking_pick_folders()).await;
    let paths: Vec<String> = picked.unwrap_or_default().into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()).collect();
    work_scan(paths).await
}

#[tauri::command]
async fn work_info(paths: Vec<String>) -> Result<Value, ()> {
    Ok(blocking(move || json!({"ok": true, "items": paths.iter().map(|p| work_info_one(Path::new(p))).collect::<Vec<_>>()})).await)
}

#[tauri::command]
fn work_get(state: State<'_, AppState>) -> Value {
    json!({"ok": true, "items": state.settings.lock().unwrap()["work"].clone()})
}

#[tauri::command]
fn work_set(items: Vec<Value>, state: State<'_, AppState>) -> Value {
    let keep = ["path", "coser", "coserName", "charKo", "charEn", "jp", "kr", "xtags", "igtags", "plats", "edited", "ai"];
    let clean: Vec<Value> = items
        .into_iter()
        .filter(|i| i["path"].is_string())
        .map(|i| Value::Object(keep.iter().filter_map(|k| i.get(*k).map(|v| (k.to_string(), v.clone()))).collect()))
        .collect();
    let mut s = state.settings.lock().unwrap();
    s["work"] = json!(clean);
    save_settings(&s);
    json!({"ok": true})
}

#[tauri::command]
fn queue_get(state: State<'_, AppState>) -> Value {
    json!({"ok": true, "items": state.settings.lock().unwrap()["queue"].clone()})
}

#[tauri::command]
fn queue_set(items: Vec<Value>, state: State<'_, AppState>) -> Value {
    let clean: Vec<Value> = items
        .into_iter()
        .filter(|i| i["path"].is_string() && ["x", "instagram"].contains(&i["platform"].as_str().unwrap_or("")))
        .map(|i| json!({"path": i["path"], "platform": i["platform"]}))
        .collect();
    let mut s = state.settings.lock().unwrap();
    s["queue"] = json!(clean);
    save_settings(&s);
    json!({"ok": true})
}

// ---------------- 문구 재료(Claude) ----------------
#[tauri::command]
async fn caption_find(input: Value) -> Result<Value, ()> {
    Ok(blocking(move || match caption::find(&input) {
        Ok(r) => json!({"ok": true, "result": r}),
        Err(e) => err(e),
    })
    .await)
}

#[tauri::command]
fn caption_ready() -> Value {
    json!({"ok": caption::claude_exe().is_some()})
}

// ---------------- 코스어 주소록 ----------------
#[tauri::command]
fn cosers_list() -> Value {
    json!({"ok": true, "cosers": cosers::load()})
}

#[tauri::command]
fn coser_save(coser: cosers::Coser) -> Value {
    match cosers::upsert(coser) {
        Ok(v) => json!({"ok": true, "cosers": v}),
        Err(e) => err(e),
    }
}

#[tauri::command]
fn coser_delete(id: String) -> Value {
    match cosers::delete(&id) {
        Ok(v) => json!({"ok": true, "cosers": v}),
        Err(e) => err(e),
    }
}

// ---------------- 자동 업데이트 ----------------
#[tauri::command]
async fn update_check(app: AppHandle) -> Result<Value, ()> {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let r = match app.updater() {
        Ok(u) => u.check().await,
        Err(e) => return Ok(json!({"ok": false, "error": e.to_string(), "current": current})),
    };
    Ok(match r {
        Ok(Some(u)) => json!({"ok": true, "available": true, "version": u.version, "notes": u.body, "current": current}),
        Ok(None) => json!({"ok": true, "available": false, "current": current}),
        Err(e) => json!({"ok": false, "error": e.to_string(), "current": current}),
    })
}

#[tauri::command]
async fn update_install(app: AppHandle, state: State<'_, AppState>) -> Result<Value, ()> {
    use tauri_plugin_updater::UpdaterExt;
    if state.job.lock().unwrap().running {
        return Ok(err("올리는 중에는 업데이트할 수 없습니다. 끝난 뒤에 눌러 주세요."));
    }
    let update = match app.updater().map_err(|e| e.to_string()) {
        Ok(u) => u.check().await.map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    match update {
        Ok(Some(u)) => match u.download_and_install(|_, _| {}, || {}).await {
            Ok(()) => {
                app.restart();
            }
            Err(e) => Ok(err(format!("업데이트를 설치하지 못했습니다: {e}"))),
        },
        Ok(None) => Ok(err("이미 최신 버전입니다.")),
        Err(e) => Ok(err(format!("업데이트를 확인하지 못했습니다: {e}"))),
    }
}

// ---------------- 썸네일(thumb://) ----------------
fn thumb_response(app: &AppHandle, uri: &str) -> tauri::http::Response<Vec<u8>> {
    let bad = |code: u16| tauri::http::Response::builder().status(code).body(Vec::new()).unwrap();
    let Ok(u) = url::Url::parse(uri) else { return bad(400) };
    let mut path = None;
    let mut w = 600u32;
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "p" => path = Some(v.to_string()),
            "w" => w = v.parse().unwrap_or(600).clamp(32, 2400),
            _ => {}
        }
    }
    let Some(path) = path else { return bad(400) };
    let first; // 폴더를 주면 그 안 첫 사진
    let p = if Path::new(&path).is_dir() {
        first = folder::list_images(Path::new(&path)).into_iter().next();
        match &first {
            Some(f) => f.as_path(),
            None => return bad(404),
        }
    } else {
        Path::new(&path)
    };
    let state = app.state::<AppState>();
    if !folder::is_image(p) || !state.allowed(p) {
        return bad(403);
    }
    match imgutil::thumbnail(p, w) {
        Ok(b) => tauri::http::Response::builder()
            .header("Content-Type", "image/jpeg")
            .header("Cache-Control", "no-store")
            .body(b)
            .unwrap(),
        Err(_) => bad(500),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(AppState {
            settings: Mutex::new(load_settings()),
            job: Arc::new(Mutex::new(Job::default())),
            stop: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(None)),
            staged: Mutex::new(Default::default()),
            cancel: Arc::new(AtomicBool::new(false)),
            resume: Arc::new(AtomicBool::new(false)),
        })
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let uri = request.uri().to_string();
            std::thread::spawn(move || responder.respond(thumb_response(&app, &uri)));
        })
        .invoke_handler(tauri::generate_handler![
            list_posts, post_detail, pick_root, publish, job, job_stop, mark_posted, unmark, open_text, open_folder,
            open_url, credits, x_check, x_status, x_save_client, x_login, ig_login, dm_detail, dm_pick, dm_edit,
            dm_remove, dm_open, dm_send, update_check, update_install,
            cosers_list, coser_save, coser_delete, new_post_info, stage_images, pick_images, create_post,
            queue_start, queue_resume, queue_cancel, caption_find, caption_ready,
            posts_add, posts_pick, post_hide, posts_unhide_all, post_rename, post_trash, photos_reorder, photos_add, photo_trash,
            text_get, text_save, group_create, queue_get, queue_set, dm_new, dm_add, stage_groups, pick_groups, work_scan, work_pick, work_info, work_get, work_set
        ])
        .run(tauri::generate_context!())
        .expect("SNS 업로드 앱을 시작하지 못했습니다");
}

#[cfg(test)]
mod compat {
    /// SNSPOST_COMPAT_DIR 의 게시물마다 X·인스타 확인 코드와 글자 수를 출력(파이썬과 비교용).
    #[test]
    #[ignore]
    fn print_details() {
        let root = std::env::var("SNSPOST_COMPAT_DIR").unwrap();
        let posts = super::list_posts_impl(Some(root.into()));
        for p in posts["posts"].as_array().unwrap() {
            let path = p["path"].as_str().unwrap();
            for (plat, fit) in [("x", "original"), ("instagram", "original"), ("instagram", "4:5")] {
                let d = super::post_detail_impl(path, plat, fit, "");
                println!("COMPAT|{}|{plat}|{fit}|{}|{}|{}|{}|{}", p["name"].as_str().unwrap(), d["code"], d["count"]["n"], d["first_ratio"], d["posted"].as_array().map(|a| a.len()).unwrap_or(0), d["problems"]);
            }
        }
    }
}
