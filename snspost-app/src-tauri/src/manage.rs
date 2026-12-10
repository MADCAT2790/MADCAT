//! 게시물 관리: 이름 바꾸기, 휴지통으로 보내기, 사진 넣기·빼기·순서 바꾸기, 글 고치기, 행사 폴더 만들기.
//! 지우는 것은 모두 휴지통으로 보낸다(되돌릴 수 있게).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{folder, newpost};

/// 게시 기록에 남은 폴더 주소를 새 주소로 바꾼다(이름을 바꿔도 "올림" 표시가 유지되게).
pub fn move_records(old: &Path, new: &Path) -> Result<usize, String> {
    let (o, n) = (old.to_string_lossy().to_string(), new.to_string_lossy().to_string());
    let mut recs = folder::all_records();
    let mut moved = 0;
    for r in recs.iter_mut() {
        if r.get("folder").and_then(|v| v.as_str()) == Some(o.as_str()) {
            r["folder"] = Value::String(n.clone());
            moved += 1;
        }
    }
    if moved > 0 {
        folder::write_records(&recs)?;
    }
    Ok(moved)
}

pub fn rename_post(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let name = newpost::check_name(new_name)?;
    let parent = path.parent().ok_or("상위 폴더가 없습니다.")?;
    let dst = parent.join(&name);
    if dst == path {
        return Ok(dst);
    }
    if dst.exists() && !folder::file_name(&dst).eq_ignore_ascii_case(&folder::file_name(path)) {
        return Err(format!("'{name}' 폴더가 이미 있습니다."));
    }
    fs::rename(path, &dst).map_err(|e| format!("이름을 바꾸지 못했습니다(열려 있는 창이 있으면 닫아 주세요): {e}"))?;
    let dst = folder::resolve(&dst)?;
    move_records(path, &dst)?;
    Ok(dst)
}

pub fn to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| format!("휴지통으로 보내지 못했습니다: {e}"))
}

/// 사진 순서를 names 순서대로 01_, 02_ … 로 다시 붙인다. 두 번에 나눠 이름을 바꿔서 겹치지 않게 한다.
pub fn reorder_photos(dir: &Path, names: &[String]) -> Result<(), String> {
    let now: Vec<String> = folder::list_images(dir).iter().map(|p| folder::file_name(p)).collect();
    let mut a = now.clone();
    let mut b = names.to_vec();
    a.sort();
    b.sort();
    if a != b {
        return Err("사진 목록이 바뀌었습니다. 새로 보고 다시 해 주세요.".into());
    }
    let tmp: Vec<PathBuf> = names.iter().enumerate().map(|(i, _)| dir.join(format!(".snspost-tmp-{i}"))).collect();
    for (n, t) in names.iter().zip(&tmp) {
        fs::rename(dir.join(n), t).map_err(|e| format!("{n} 이름 바꾸기 실패: {e}"))?;
    }
    for (i, (n, t)) in names.iter().zip(&tmp).enumerate() {
        let target = dir.join(newpost::numbered(i, Path::new(n)));
        fs::rename(t, &target).map_err(|e| format!("{n} 이름 바꾸기 실패: {e}"))?;
    }
    Ok(())
}

/// 사진을 뒤에 복사해 넣는다(원본 유지). 넣은 뒤 번호를 다시 붙인다.
pub fn add_photos(dir: &Path, srcs: &[PathBuf]) -> Result<usize, String> {
    let mut names: Vec<String> = folder::list_images(dir).iter().map(|p| folder::file_name(p)).collect();
    for (k, src) in srcs.iter().enumerate() {
        let name = format!("zz{:03}_{}", k, newpost::strip_number(&folder::file_name(src)));
        fs::copy(src, dir.join(&name)).map_err(|e| format!("{} 복사 실패: {e}", folder::file_name(src)))?;
        names.push(name);
    }
    reorder_photos(dir, &names)?;
    Ok(srcs.len())
}

/// 글 파일(전체) 위치: 공통 글 파일 → 플랫폼 글 파일 순
pub fn text_file(dir: &Path, platform: &str) -> Option<PathBuf> {
    PostFolderSource::find(dir, platform)
}

struct PostFolderSource;
impl PostFolderSource {
    fn find(dir: &Path, platform: &str) -> Option<PathBuf> {
        match folder::PostFolder::load(&dir.to_string_lossy(), platform) {
            Ok(f) => Some(dir.join(f.text_source.split(" [").next().unwrap_or(""))),
            Err(_) => ["글.txt", "text.txt", "caption.txt"].iter().map(|n| dir.join(n)).find(|p| p.is_file()),
        }
    }
}

pub fn write_text(file: &Path, text: &str) -> Result<(), String> {
    let body = text.trim_end().replace("\r\n", "\n").replace('\n', "\r\n");
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(body.as_bytes());
    bytes.extend_from_slice(b"\r\n");
    if file.exists() {
        let _ = fs::copy(file, file.with_extension("txt.bak"));
    }
    fs::write(file, bytes).map_err(|e| format!("글을 저장하지 못했습니다: {e}"))
}

pub fn create_group(root: &Path, name: &str) -> Result<PathBuf, String> {
    let name = newpost::check_name(name)?;
    let d = root.join(&name);
    if d.exists() {
        return Err(format!("'{name}' 폴더가 이미 있습니다."));
    }
    fs::create_dir(&d).map_err(|e| format!("폴더를 만들지 못했습니다: {e}"))?;
    folder::resolve(&d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos() {
        let base = std::env::temp_dir().join(format!("snspost-mg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let d = base.join("post");
        fs::create_dir_all(&d).unwrap();
        for (n, b) in [("01_a.jpg", "A"), ("02_b.jpg", "B"), ("03_c.jpg", "C")] {
            fs::write(d.join(n), b).unwrap();
        }
        reorder_photos(&d, &["03_c.jpg".into(), "01_a.jpg".into(), "02_b.jpg".into()]).unwrap();
        let names: Vec<String> = folder::list_images(&d).iter().map(|p| folder::file_name(p)).collect();
        assert_eq!(names, vec!["01_c.jpg", "02_a.jpg", "03_b.jpg"]);
        assert_eq!(fs::read_to_string(d.join("01_c.jpg")).unwrap(), "C");
        fs::write(base.join("new.png"), "N").unwrap();
        add_photos(&d, &[base.join("new.png")]).unwrap();
        let names: Vec<String> = folder::list_images(&d).iter().map(|p| folder::file_name(p)).collect();
        assert_eq!(names, vec!["01_c.jpg", "02_a.jpg", "03_b.jpg", "04_new.png"]);
        assert!(reorder_photos(&d, &["01_c.jpg".into()]).is_err());
        write_text(&d.join("글.txt"), "a\nb").unwrap();
        assert_eq!(fs::read(d.join("글.txt")).unwrap(), "\u{feff}a\r\nb\r\n".as_bytes());
        let r = rename_post(&d, "post2").unwrap();
        assert!(r.ends_with("post2") && !d.exists());
        let g = create_group(&base, "행사").unwrap();
        assert!(g.is_dir());
        let _ = fs::remove_dir_all(&base);
    }
}
