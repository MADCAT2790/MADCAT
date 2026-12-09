//! 인스타그램(브라우저 방식): 지금은 이미 검증된 파이썬 snspost 명령을 불러서 쓴다.
//! (Playwright 로 웨일 전용 창을 조작. Rust 로 옮기는 건 다음 단계)

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const MAX_IMAGES: usize = 20;
pub const MAX_CAPTION: usize = 2200;
pub const MAX_HASHTAGS: usize = 30;
pub const RATIOS: [&str; 5] = ["original", "1:1", "4:5", "16:9", "9:16"];

fn snspost_exe() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "snspost.exe" } else { "snspost" };
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths) {
            let p = d.join(name);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    let p = dirs::home_dir().unwrap_or_default().join(".local").join("bin").join(name);
    if p.is_file() {
        return Ok(p);
    }
    Err("인스타 게시에 쓰는 snspost 명령을 찾지 못했습니다(파이썬 snspost 설치 필요).".into())
}

pub type ChildSlot = Arc<Mutex<Option<Child>>>;

/// 명령을 돌리며 출력 줄을 log 로 넘긴다. 미리보기 묶음(==== 사이)은 건너뛴다. 끝나면 전체 출력.
pub fn run(args: &[String], slot: &ChildSlot, log: &dyn Fn(String)) -> Result<(bool, String), String> {
    let mut cmd = Command::new(snspost_exe()?);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).env("PYTHONIOENCODING", "utf-8").env("PYTHONUNBUFFERED", "1");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(|e| format!("snspost 를 실행하지 못했습니다: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    *slot.lock().unwrap() = Some(child);
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            s.push_str(&l);
            s.push('\n');
        }
        s
    });
    let mut all = String::new();
    let mut rules = 0;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        all.push_str(&line);
        all.push('\n');
        if line.starts_with("=====") {
            rules += 1;
            continue;
        }
        if rules == 1 {
            continue; // 미리보기 안쪽
        }
        log(line);
    }
    let err = err_thread.join().unwrap_or_default();
    let status = slot.lock().unwrap().take().map(|mut c| c.wait());
    let ok = matches!(status, Some(Ok(s)) if s.success());
    if !err.trim().is_empty() {
        for l in err.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev() {
            log(format!("  ! {l}"));
        }
    }
    Ok((ok, all))
}

/// 창(웨일)까지 통째로 닫는다.
pub fn kill(slot: &ChildSlot) {
    if let Some(c) = slot.lock().unwrap().as_mut() {
        let pid = c.id();
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .creation_flags(0x0800_0000)
                .status();
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            let _ = c.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    /// 틀린 확인 코드로 불러서(게시 안 됨) 출력이 잘 넘어오는지 본다.
    #[test]
    #[ignore]
    fn wrong_code_is_refused() {
        let dir = std::env::var("SNSPOST_COMPAT_POST").unwrap();
        let slot = super::ChildSlot::default();
        let lines = std::sync::Mutex::new(Vec::new());
        let args: Vec<String> = ["ig", &dir, "--via", "browser", "--ratio", "original", "--confirm", "WRONG0"].iter().map(|s| s.to_string()).collect();
        let (ok, out) = super::run(&args, &slot, &|l| lines.lock().unwrap().push(l)).unwrap();
        println!("ok={ok}\nLOG={:?}", lines.lock().unwrap());
        assert!(out.contains("확인 코드가 다릅니다"));
    }
}
