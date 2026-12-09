//! 사진: EXIF 회전 반영, 미리보기 썸네일, X용 5MB 줄이기. 원본 파일은 절대 바꾸지 않는다.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::{imageops::FilterType, DynamicImage, ImageDecoder, ImageReader};

/// EXIF 방향(1~8). 없으면 1.
pub fn orientation(path: &Path) -> u32 {
    let Ok(f) = std::fs::File::open(path) else { return 1 };
    let mut r = std::io::BufReader::new(f);
    exif::Reader::new()
        .read_from_container(&mut r)
        .ok()
        .and_then(|ex| ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)))
        .unwrap_or(1)
}

fn apply_orientation(img: DynamicImage, o: u32) -> DynamicImage {
    match o {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

pub fn open_oriented(path: &Path) -> Result<DynamicImage, String> {
    let img = ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("사진을 열지 못했습니다: {} ({e})", path.display()))?
        .decode()
        .map_err(|e| format!("사진을 읽지 못했습니다: {} ({e})", path.display()))?;
    Ok(apply_orientation(img, orientation(path)))
}

/// 회전을 반영한 (가로, 세로). 디코딩 없이 머리만 읽는다.
pub fn oriented_size(path: &Path) -> Result<(u32, u32), String> {
    let (w, h) = image::image_dimensions(path).map_err(|e| format!("사진 크기를 읽지 못했습니다: {e}"))?;
    Ok(if (5..=8).contains(&orientation(path)) { (h, w) } else { (w, h) })
}

fn encode_jpeg(img: &DynamicImage, quality: u8, icc: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let rgb = img.to_rgb8();
    let mut buf = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    if let Some(icc) = icc {
        let _ = image::ImageEncoder::set_icc_profile(&mut enc, icc.to_vec());
    }
    enc.encode_image(&rgb).map_err(|e| e.to_string())?;
    Ok(buf)
}

type ThumbKey = (String, u32, u128);
fn cache() -> &'static Mutex<HashMap<ThumbKey, Vec<u8>>> {
    static C: OnceLock<Mutex<HashMap<ThumbKey, Vec<u8>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 가로 width, 세로 width*2 안에 들어오게 줄인 JPEG. (Pillow thumbnail 과 같이 키우지는 않음)
pub fn thumbnail(path: &Path, width: u32) -> Result<Vec<u8>, String> {
    let mtime = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = (path.to_string_lossy().to_string(), width, mtime);
    if let Some(b) = cache().lock().unwrap().get(&key) {
        return Ok(b.clone());
    }
    let img = open_oriented(path)?;
    let (w, h) = (img.width(), img.height());
    let (bw, bh) = (width.max(1), width.max(1) * 2);
    let img = if w > bw || h > bh {
        let s = (bw as f64 / w as f64).min(bh as f64 / h as f64);
        let (nw, nh) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
        img.resize_exact(nw, nh, FilterType::Triangle)
    } else {
        img
    };
    let out = encode_jpeg(&img, 85, None)?;
    let mut c = cache().lock().unwrap();
    if c.len() > 400 {
        c.clear();
    }
    c.insert(key, out.clone());
    Ok(out)
}

pub const MAX_X_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

/// X 업로드용: 5MB 이하면 원본 바이트 그대로, 넘으면 메모리에서만 줄인다. (바이트, 파일명, 설명)
pub fn prepare_for_x(path: &Path) -> Result<(Vec<u8>, String, String), String> {
    let data = std::fs::read(path).map_err(|e| format!("사진을 읽지 못했습니다: {e}"))?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mb = |n: usize| n as f64 / 1048576.0;
    if data.len() as u64 <= MAX_X_IMAGE_BYTES {
        return Ok((data.clone(), name, format!("{:.1}MB", mb(data.len()))));
    }
    let icc = JpegDecoder::new(Cursor::new(&data)).ok().and_then(|mut d| d.icc_profile().ok().flatten());
    let img = open_oriented(path)?;
    let (mut quality, mut scale) = (92u8, 1.0f64);
    loop {
        let (w, h) = ((img.width() as f64 * scale) as u32, (img.height() as f64 * scale) as u32);
        let im = if scale == 1.0 { img.clone() } else { img.resize_exact(w, h, FilterType::Lanczos3) };
        let out = encode_jpeg(&im, quality, icc.as_deref())?;
        if out.len() as u64 <= MAX_X_IMAGE_BYTES {
            let stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let note = format!("{:.1}MB → {:.1}MB ({w}x{h}, 화질 {quality})", mb(data.len()), mb(out.len()));
            return Ok((out, format!("{stem}.jpg"), note));
        }
        if quality > 85 {
            quality -= 3;
        } else {
            scale *= 0.9;
        }
    }
}
