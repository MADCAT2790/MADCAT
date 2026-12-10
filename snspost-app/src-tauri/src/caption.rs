//! 문구 재료 찾기: 이 PC의 Claude Code(구독 로그인)를 불러서 영문 표기·실제 대사 후보·해시태그를 받는다.
//! API 키를 쓰지 않는다. 웹 검색·읽기 도구만 허용하고, 사용자 설정·MCP 는 불러오지 않는다.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::paths;

const TIMEOUT: Duration = Duration::from_secs(300);

const SCHEMA: &str = r#"{"type":"object","properties":{
 "work_en":{"type":"string"},"char_en":{"type":"string"},
 "lines":{"type":"array","items":{"type":"object","properties":{
   "jp":{"type":"string"},"kr":{"type":"string"},"source_url":{"type":"string"},"source_title":{"type":"string"},
   "confidence":{"type":"string","enum":["확인됨","비슷함","지어냄"]}},"required":["jp","kr","source_url","confidence"]}},
 "xtags":{"type":"string"},"igtags":{"type":"string"},"note":{"type":"string"}},
 "required":["work_en","char_en","lines","xtags","igtags"]}"#;

/// Claude Code 실행 파일 찾기
pub fn claude_exe() -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut c: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        c.push(home.join(".local/bin/claude.exe"));
        if let Some(app) = dirs::data_dir() {
            c.push(app.join(r"npm\node_modules\@anthropic-ai\claude-code\bin\claude.exe"));
        }
    }
    #[cfg(not(windows))]
    {
        c.push(home.join(".local/bin/claude"));
        c.push(home.join(".claude/local/claude"));
        c.push(PathBuf::from("/opt/homebrew/bin/claude"));
        c.push(PathBuf::from("/usr/local/bin/claude"));
    }
    if let Some(p) = c.into_iter().find(|p| p.is_file()) {
        return Some(p);
    }
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file()))
}

fn prompt(i: &Value) -> String {
    let g = |k: &str| i[k].as_str().unwrap_or("").trim().to_string();
    let mut who = vec![];
    for (k, label) in [("work", "작품"), ("char_ko", "캐릭터(한국어)"), ("char_en", "캐릭터(영문, 확실하지 않음)"), ("event", "행사")] {
        if !g(k).is_empty() {
            who.push(format!("- {label}: {}", g(k)));
        }
    }
    let mut p = format!(
        "코스프레 사진을 X와 인스타그램에 올릴 문구 재료를 찾아 주세요.\n{}\n\n\
         1) 작품과 캐릭터의 공식 영문 표기(work_en, char_en). 캐릭터 이름만, 클래스 등 덧붙이지 말 것.\n\
         2) 그 캐릭터의 실제 게임(또는 원작) 대사 후보 3~5개: 일본어 원문(jp), 자연스러운 한국어 번역(kr), 대사를 직접 확인한 웹페이지 주소(source_url)와 제목.\n\
         - 웹페이지에서 원문을 실제로 확인한 대사만 confidence '확인됨'. 확인 못 했으면 '비슷함'이나 '지어냄'으로 솔직하게 표시하고, 지어낸 대사는 source_url 을 빈 칸으로.\n\
         - X 는 280자(한글·일본어 2자) 제한이라 한 줄짜리 짧은 대사를 앞에 둘 것. 『』 같은 괄호는 붙이지 말 것.\n\
         3) 해시태그: xtags 는 3~4개 한 줄(행사 태그 + 작품 코스프레 태그 + 캐릭터 일본어 태그), igtags 는 한국어·일본어·영어를 섞어 3줄(15개 안팎).\n\
         4) note 에 확인하지 못한 것, 주의할 점을 짧게.",
        who.join("\n")
    );
    let style = g("style");
    if !style.is_empty() {
        p += &format!("\n\n지난 게시물 해시태그(형식 참고):\n{style}");
    }
    let wish = g("wish");
    if !wish.is_empty() {
        p += &format!("\n\n요청: {wish}");
    }
    p
}

/// 실행해서 결과(JSON)를 돌려준다. 오래 걸리면(5분) 끊는다.
pub fn find(input: &Value) -> Result<Value, String> {
    let exe = claude_exe().ok_or("이 PC에서 Claude Code를 찾지 못했습니다. Claude Code가 설치돼 있어야 합니다.")?;
    let work = paths::home().join("claude-work"); // 설정 파일이 없는 빈 폴더에서 실행
    let _ = std::fs::create_dir_all(&work);
    let mut cmd = Command::new(&exe);
    cmd.args(["-p", "--output-format", "json", "--json-schema", SCHEMA, "--tools", "WebSearch", "WebFetch", "--allowedTools", "WebSearch", "WebFetch"])
        .args(["--no-session-persistence", "--strict-mcp-config", "--setting-sources", ""])
        .current_dir(&work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("Claude Code를 실행하지 못했습니다: {e}"))?;
    child.stdin.take().unwrap().write_all(prompt(input).as_bytes()).map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    let mut errp = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = errp.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            return Err("5분이 지나도 끝나지 않아 멈췄습니다. 다시 눌러 주세요.".into());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let stdout = reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let v: Value = stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object()))
        .ok_or_else(|| {
            let msg = format!("{stdout}\n{stderr}");
            let msg = msg.trim();
            if msg.contains("login") || msg.contains("auth") {
                "Claude Code에 로그인돼 있지 않은 것 같습니다. 터미널에서 claude 를 한 번 실행해 로그인해 주세요.".to_string()
            } else {
                format!("Claude 답을 읽지 못했습니다: {}", msg.chars().take(300).collect::<String>())
            }
        })?;
    if v["is_error"] == json!(true) {
        return Err(format!("Claude 오류: {}", v["result"].as_str().unwrap_or("알 수 없음")));
    }
    let r = match &v["structured_output"] {
        Value::Object(_) => v["structured_output"].clone(),
        _ => v["result"].as_str().and_then(|s| serde_json::from_str(s).ok()).ok_or("Claude 답의 형식이 다릅니다.")?,
    };
    Ok(r)
}

#[cfg(test)]
mod tests {
    #[test]
    fn prompt_has_fields() {
        let p = super::prompt(&serde_json::json!({"work": "Fate/Grand Order", "char_ko": "세이버 릴리", "wish": "짧게"}));
        assert!(p.contains("세이버 릴리") && p.contains("요청: 짧게") && !p.contains("행사:"));
    }

    #[test]
    #[ignore]
    fn real_run() {
        let r = super::find(&serde_json::json!({"work": "Fate/Grand Order", "char_ko": "빛의 코얀스카야", "event": "AGF 2026"})).unwrap();
        println!("{}", serde_json::to_string_pretty(&r).unwrap());
        assert!(r["lines"].as_array().map(|a| !a.is_empty()).unwrap_or(false));
    }
}
