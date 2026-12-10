//! 게시물 폴더 읽기: 사진 목록, 플랫폼별 글, 미리보기 확인 코드, 게시 기록.
//! 파이썬 snspost(post_folder.py)와 같은 규칙·같은 확인 코드·같은 기록 파일을 쓴다.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::paths;

pub const IMAGE_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

const X_TEXT_FILES: [&str; 4] = ["x.txt", "트위터.txt", "트위터글.txt", "X글.txt"];
const IG_TEXT_FILES: [&str; 4] = ["인스타.txt", "인스타글.txt", "인스타그램.txt", "instagram.txt"];
const COMMON_TEXT_FILES: [&str; 3] = ["글.txt", "text.txt", "caption.txt"];

pub fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

/// 윈도우 canonicalize 가 붙이는 \\?\ 를 떼어 파이썬 Path.resolve() 와 같은 모양으로 만든다.
pub fn resolve(p: &Path) -> Result<PathBuf, String> {
    let c = fs::canonicalize(p).map_err(|_| format!("폴더가 없습니다: {}", p.display()))?;
    let s = c.to_string_lossy().to_string();
    let s = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    };
    Ok(PathBuf::from(s))
}

// ---- 이름 순서: 숫자는 숫자로 비교(2 < 10) ----
#[derive(PartialEq, Eq)]
enum Part {
    S(String),
    N(String),
}

fn natural_parts(name: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut digit = false;
    for ch in name.chars() {
        let d = ch.is_ascii_digit();
        if d != digit {
            out.push(if digit { Part::N(cur.clone()) } else { Part::S(cur.to_lowercase()) });
            cur.clear();
            digit = d;
        }
        cur.push(ch);
    }
    out.push(if digit { Part::N(cur) } else { Part::S(cur.to_lowercase()) });
    out
}

fn cmp_num(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (pa, pb) = (natural_parts(a), natural_parts(b));
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x, y) {
            (Part::S(x), Part::S(y)) => x.cmp(y),
            (Part::N(x), Part::N(y)) => cmp_num(x, y),
            (Part::S(_), Part::N(_)) => Ordering::Greater,
            (Part::N(_), Part::S(_)) => Ordering::Less,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

/// utf-8(BOM 포함) → 안 되면 cp949. 줄바꿈은 \n, 앞뒤 공백 제거.
pub fn read_text(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| format!("글 파일을 읽지 못했습니다: {} ({e})", path.display()))?;
    let body = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
    let text = match std::str::from_utf8(body) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (s, _, bad) = encoding_rs::EUC_KR.decode(&raw);
            if bad {
                return Err(format!("글 파일 인코딩을 읽을 수 없습니다: {}", path.display()));
            }
            s.into_owned()
        }
    };
    Ok(text.replace("\r\n", "\n").trim().to_string())
}

fn section_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*\[\s*(x|X|트위터|인스타그램|인스타|instagram|Instagram)(\s[^\]]*)?\]\s*$").unwrap())
}

/// [X] / [인스타] 머리줄로 나눠 쓴 글이면 플랫폼별로 나눈다. 없으면 빈 목록.
pub fn split_sections(text: &str) -> Vec<(String, String)> {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<String> = None;
    for line in text.split('\n') {
        if let Some(m) = section_re().captures(line) {
            let key = match m[1].to_lowercase().as_str() {
                "x" | "트위터" => "x",
                _ => "instagram",
            }
            .to_string();
            if !sections.iter().any(|(k, _)| *k == key) {
                sections.push((key.clone(), Vec::new()));
            }
            current = Some(key);
            continue;
        }
        if let Some(c) = &current {
            if let Some((_, v)) = sections.iter_mut().find(|(k, _)| k == c) {
                v.push(line.to_string());
            }
        }
    }
    sections.into_iter().map(|(k, v)| (k, v.join("\n").trim().to_string())).collect()
}

pub struct PostFolder {
    pub path: PathBuf,
    pub platform: String,
    pub images: Vec<PathBuf>,
    pub text: String,
    pub text_source: String,
}

pub fn list_images(path: &Path) -> Vec<PathBuf> {
    let mut images: Vec<PathBuf> = fs::read_dir(path)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_image(p)).collect())
        .unwrap_or_default();
    images.sort_by(|a, b| natural_cmp(&file_name(a), &file_name(b)));
    images
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

impl PostFolder {
    /// 기록만 볼 때(사진·글 없이)
    pub fn bare(path: &Path, platform: &str) -> Result<Self, String> {
        Ok(Self { path: resolve(path)?, platform: platform.into(), images: vec![], text: String::new(), text_source: String::new() })
    }

    pub fn load(folder: &str, platform: &str) -> Result<Self, String> {
        let path = resolve(Path::new(folder))?;
        if !path.is_dir() {
            return Err(format!("폴더가 없습니다: {}", path.display()));
        }
        let images = list_images(&path);
        if images.is_empty() {
            return Err(format!("사진이 없습니다: {}", path.display()));
        }
        let candidates: &[&str] = if platform == "x" { &X_TEXT_FILES } else { &IG_TEXT_FILES };
        let (mut text, mut source) = (String::new(), String::new());
        for name in candidates {
            if path.join(name).is_file() {
                text = read_text(&path.join(name))?;
                source = name.to_string();
                break;
            }
        }
        if source.is_empty() {
            for name in COMMON_TEXT_FILES {
                if path.join(name).is_file() {
                    let common = read_text(&path.join(name))?;
                    let sections = split_sections(&common);
                    if !sections.is_empty() {
                        text = sections.iter().find(|(k, _)| k == platform).map(|(_, v)| v.clone()).unwrap_or_default();
                        if !text.is_empty() {
                            source = format!("{name} [{platform}]");
                        }
                    } else {
                        text = common;
                        source = name.to_string();
                    }
                    break;
                }
            }
        }
        if source.is_empty() {
            return Err(format!("{platform}용 글 파일을 찾지 못했습니다: {}", path.display()));
        }
        Ok(Self { path, platform: platform.into(), images, text, text_source: source })
    }

    /// 미리보기에 보인 내용(사진 바이트 + 글 + 옵션)이 같을 때만 같은 코드가 나온다. 파이썬과 같은 계산.
    pub fn confirm_code(&self, extra: &str) -> Result<String, String> {
        let mut h = Sha256::new();
        h.update(self.platform.as_bytes());
        h.update(extra.as_bytes());
        h.update(self.text.as_bytes());
        for img in &self.images {
            h.update(file_name(img).as_bytes());
            let bytes = fs::read(img).map_err(|e| format!("사진을 읽지 못했습니다: {} ({e})", img.display()))?;
            h.update(Sha256::digest(&bytes));
        }
        Ok(hex::encode(h.finalize())[..6].to_uppercase())
    }

    fn folder_str(&self) -> String {
        self.path.to_string_lossy().to_string()
    }

    fn mine(&self, r: &Value) -> bool {
        r.get("platform").and_then(|v| v.as_str()) == Some(self.platform.as_str())
            && r.get("folder").and_then(|v| v.as_str()) == Some(self.folder_str().as_str())
    }

    pub fn already_posted(&self) -> Vec<Value> {
        all_records().into_iter().filter(|r| self.mine(r)).collect()
    }

    pub fn remove_records(&self) -> Result<usize, String> {
        let recs = all_records();
        let (removed, kept): (Vec<Value>, Vec<Value>) = recs.into_iter().partition(|r| self.mine(r));
        if !removed.is_empty() {
            write_records(&kept)?;
        }
        Ok(removed.len())
    }

    pub fn add_record(&self, info: Value) -> Result<(), String> {
        let mut recs = all_records();
        let mut m = Map::new();
        m.insert("platform".into(), json!(self.platform));
        m.insert("folder".into(), json!(self.folder_str()));
        m.insert("time".into(), json!(chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()));
        if let Value::Object(o) = info {
            m.extend(o);
        }
        recs.push(Value::Object(m));
        write_records(&recs)
    }
}

fn record_file() -> PathBuf {
    paths::home().join("게시기록.json")
}

pub fn all_records() -> Vec<Value> {
    fs::read_to_string(record_file())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .unwrap_or_default()
}

pub fn write_records(recs: &[Value]) -> Result<(), String> {
    let f = record_file();
    if let Some(d) = f.parent() {
        let _ = fs::create_dir_all(d);
    }
    let body = serde_json::to_string_pretty(recs).map_err(|e| e.to_string())?;
    fs::write(&f, body).map_err(|e| format!("게시 기록을 저장하지 못했습니다: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural() {
        let mut v = vec!["10.jpg", "2.jpg", "01_a.jpg", "B.jpg", "a.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["01_a.jpg", "2.jpg", "10.jpg", "a.jpg", "B.jpg"]);
    }

    #[test]
    fn sections() {
        let s = split_sections("[X @a]\nhello\n\n[인스타 @b]\nworld\n#tag");
        assert_eq!(s[0], ("x".into(), "hello".into()));
        assert_eq!(s[1], ("instagram".into(), "world\n#tag".into()));
        assert!(split_sections("no header").is_empty());
    }
}
