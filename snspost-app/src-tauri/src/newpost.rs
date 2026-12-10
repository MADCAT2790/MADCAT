//! 새 게시물 폴더 만들기: 사진을 번호 붙여 복사하고 글.txt 를 쓴다. 원본 사진은 건드리지 않는다.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::folder;

/// 폴더·파일 이름에 못 쓰는 글자
const BAD: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

fn leading_number(name: &str) -> Option<u32> {
    let d: String = name.chars().take_while(|c| c.is_ascii_digit()).collect();
    d.parse().ok()
}

fn is_post_dir(p: &Path) -> bool {
    let Ok(rd) = fs::read_dir(p) else { return false };
    let files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.iter().any(|f| folder::is_image(f))
}

/// 게시물 폴더를 넣을 수 있는 곳들(상위 폴더와 그 아래 행사 폴더)과 다음 번호
pub fn groups(root: &Path) -> Value {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut subs: Vec<PathBuf> =
        fs::read_dir(root).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !is_post_dir(p)).collect()).unwrap_or_default();
    subs.sort();
    dirs.extend(subs);
    for d in dirs {
        let mut posts = 0;
        let mut max = 0;
        let mut last: Option<(u32, PathBuf)> = None;
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten().filter(|e| e.path().is_dir()) {
                let n = folder::file_name(&e.path());
                let num = leading_number(&n).unwrap_or(0);
                if is_post_dir(&e.path()) {
                    posts += 1;
                    if last.as_ref().map(|(m, _)| num >= *m).unwrap_or(true) {
                        last = Some((num, e.path()));
                    }
                }
                max = max.max(num);
            }
        }
        // 가장 최근(번호가 큰) 게시물의 글: 행사·작품·해시태그를 미리 채우는 데 쓴다
        let sample = |plat: &str| {
            last.as_ref().and_then(|(_, p)| folder::PostFolder::load(&p.to_string_lossy(), plat).ok()).map(|f| f.text).unwrap_or_default()
        };
        let name = if d == root { format!("{} (지금 폴더)", folder::file_name(&d)) } else { folder::file_name(&d) };
        out.push(json!({"path": d.to_string_lossy(), "name": name, "next": max + 1, "posts": posts,
                        "last_x": sample("x"), "last_ig": sample("instagram")}));
    }
    json!(out)
}

/// 끌어다 놓거나 고른 파일·폴더에서 사진만 골라 이름순으로
pub fn expand_images(paths: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        let p = PathBuf::from(p);
        if p.is_dir() {
            out.extend(folder::list_images(&p));
        } else if folder::is_image(&p) && p.is_file() {
            out.push(p);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.clone()));
    out
}

/// 여러 개 한꺼번에: 놓은 것들을 게시물 단위로 나눈다.
/// 폴더 하나 = 게시물 하나(사진이 바로 들어 있으면), 하위 폴더도 각각(2단계까지). 낱장 사진들은 한 묶음.
pub fn split_groups(paths: &[String]) -> Vec<(String, Vec<PathBuf>)> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<(String, Vec<PathBuf>)>) {
        let imgs = folder::list_images(dir);
        if !imgs.is_empty() {
            out.push((folder::file_name(dir), imgs));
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
    let mut out = Vec::new();
    let mut loose = Vec::new();
    for p in paths {
        let p = PathBuf::from(p);
        if p.is_dir() {
            walk(&p, 2, &mut out);
        } else if p.is_file() && folder::is_image(&p) {
            loose.push(p);
        }
    }
    if !loose.is_empty() {
        loose.sort_by(|a, b| folder::natural_cmp(&folder::file_name(a), &folder::file_name(b)));
        out.push(("낱장 사진".into(), loose));
    }
    let mut seen = std::collections::HashSet::new();
    for g in out.iter_mut() {
        g.1.retain(|p| seen.insert(p.clone()));
    }
    out.retain(|g| !g.1.is_empty());
    out
}

pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim().trim_end_matches('.').to_string();
    if n.is_empty() {
        return Err("폴더 이름을 적어 주세요.".into());
    }
    if let Some(c) = n.chars().find(|c| BAD.contains(c)) {
        return Err(format!("폴더 이름에 '{c}'는 쓸 수 없습니다."));
    }
    Ok(n)
}

/// 앞에 붙은 "01_" 같은 번호(또는 임시 표시 zz000_)를 뗀 이름
pub fn strip_number(name: &str) -> String {
    match name.split_once('_') {
        Some((a, b)) if (!a.is_empty() && a.len() <= 3 && a.chars().all(|c| c.is_ascii_digit())) || (a.len() == 5 && a.starts_with("zz") && a[2..].chars().all(|c| c.is_ascii_digit())) => b.to_string(),
        _ => name.to_string(),
    }
}

/// i 번째(0부터) 사진의 새 이름: 01_원래이름
pub fn numbered(i: usize, src: &Path) -> String {
    format!("{:02}_{}", i + 1, strip_number(&folder::file_name(src)))
}

/// 폴더를 새로 만들고 사진을 복사, 글.txt 를 쓴다. 중간에 실패하면 만든 폴더를 지운다.
pub fn create(group: &Path, name: &str, images: &[PathBuf], text: &str) -> Result<PathBuf, String> {
    let name = check_name(name)?;
    if images.is_empty() {
        return Err("사진을 한 장 이상 넣어 주세요.".into());
    }
    if text.trim().is_empty() {
        return Err("글이 비어 있습니다.".into());
    }
    if !group.is_dir() {
        return Err("넣을 폴더가 없습니다.".into());
    }
    let dir = group.join(&name);
    if dir.exists() {
        return Err(format!("'{name}' 폴더가 이미 있습니다. 이름을 바꿔 주세요."));
    }
    fs::create_dir(&dir).map_err(|e| format!("폴더를 만들지 못했습니다: {e}"))?;
    let result = (|| -> Result<(), String> {
        for (i, src) in images.iter().enumerate() {
            let dst = dir.join(numbered(i, src));
            fs::copy(src, &dst).map_err(|e| format!("{} 복사 실패: {e}", folder::file_name(src)))?;
            let (a, b) = (fs::metadata(src).map(|m| m.len()), fs::metadata(&dst).map(|m| m.len()));
            if a.ok() != b.ok() {
                return Err(format!("{} 복사 크기가 다릅니다", folder::file_name(src)));
            }
        }
        let body = text.trim().replace("\r\n", "\n").replace('\n', "\r\n");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(body.as_bytes());
        bytes.extend_from_slice(b"\r\n");
        fs::write(dir.join("글.txt"), bytes).map_err(|e| format!("글.txt 를 쓰지 못했습니다: {e}"))
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&dir); // 방금 만든 폴더(복사본만 있음)
        return Err(e);
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(numbered(0, Path::new("a/KakaoTalk_1.jpg")), "01_KakaoTalk_1.jpg");
        assert_eq!(numbered(9, Path::new("a/03_KakaoTalk_1.jpg")), "10_KakaoTalk_1.jpg");
        assert_eq!(numbered(1, Path::new("a/2026_x.jpg")), "02_2026_x.jpg");
        assert!(check_name("7_사메_호쿠사이").is_ok());
        assert!(check_name("a/b").is_err());
        assert_eq!(leading_number("12_abc"), Some(12));
    }

    #[test]
    fn create_folder() {
        let base = std::env::temp_dir().join(format!("snspost-np-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let grp = base.join("행사");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(grp.join("1_기존")).unwrap();
        fs::write(grp.join("1_기존").join("a.jpg"), b"x").unwrap();
        fs::write(src.join("b.jpg"), b"bbb").unwrap();
        fs::write(src.join("a.png"), b"aa").unwrap();
        fs::write(src.join("note.txt"), b"t").unwrap();
        let imgs = expand_images(&[src.to_string_lossy().into()]);
        assert_eq!(imgs.len(), 2);
        let g = groups(&base);
        assert_eq!(g[1]["next"], 2);
        let d = create(&grp, "2_새", &imgs, "[X]\n글\n").unwrap();
        assert!(d.join("01_a.png").exists() && d.join("02_b.jpg").exists());
        assert_eq!(fs::read(d.join("글.txt")).unwrap(), "\u{feff}[X]\r\n글\r\n".as_bytes());
        assert!(create(&grp, "2_새", &imgs, "x").is_err());
        assert!(src.join("b.jpg").exists());
        let _ = fs::remove_dir_all(&base);
    }
}
