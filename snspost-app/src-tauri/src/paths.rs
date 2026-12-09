use std::path::PathBuf;

/// 설정·기록 폴더. 파이썬 snspost 와 같은 곳(~/.snspost, SNSPOST_HOME 으로 바꿀 수 있음).
pub fn home() -> PathBuf {
    if let Ok(h) = std::env::var("SNSPOST_HOME") {
        return PathBuf::from(h);
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".snspost")
}
