//! API 키·토큰 보관. 윈도우는 자격 증명 관리자, 맥은 키체인.
//! 파이썬 keyring 과 같은 자리를 써서, 예전 앱·명령줄과 로그인 정보를 같이 쓴다.
//! 파이썬 keyring(윈도우)은 대상 이름 "snspost"(처음 저장한 키) 또는 "<키>@snspost" 를 쓴다.

const SERVICE: &str = "snspost";

fn key(platform: &str, k: &str) -> String {
    format!("{platform}.{k}")
}

pub fn get(platform: &str, k: &str) -> Option<String> {
    imp::get(&key(platform, k)).filter(|v| !v.is_empty())
}

pub fn set(platform: &str, k: &str, value: &str) -> Result<(), String> {
    imp::set(&key(platform, k), value)
}

pub fn delete(platform: &str, k: &str) {
    imp::delete(&key(platform, k));
}

#[cfg(windows)]
mod imp {
    use super::SERVICE;
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn from_wide_ptr(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }

    /// (사용자 이름, 값)
    fn read(target: &str) -> Option<(String, String)> {
        let t = wide(target);
        let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut pcred) == 0 {
                return None;
            }
            let c = &*pcred;
            let user = from_wide_ptr(c.UserName);
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let value = String::from_utf16_lossy(&units);
            CredFree(pcred as *const _);
            Some((user, value))
        }
    }

    fn write(target: &str, user: &str, value: &str) -> Result<(), String> {
        let mut t = wide(target);
        let mut u = wide(user);
        let mut comment = wide("Stored using python-keyring");
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: t.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_ENTERPRISE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: u.as_mut_ptr(),
        };
        if unsafe { CredWriteW(&cred, 0) } == 0 {
            return Err(format!("자격 증명 저장 실패: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn compound(user: &str) -> String {
        format!("{user}@{SERVICE}")
    }

    pub fn get(user: &str) -> Option<String> {
        if let Some((u, v)) = read(SERVICE) {
            if u == user {
                return Some(v);
            }
        }
        read(&compound(user)).map(|(_, v)| v)
    }

    pub fn set(user: &str, value: &str) -> Result<(), String> {
        // 파이썬과 같이: "snspost" 자리를 이 키가 쓰고 있으면 거기도 바꾼다(파이썬이 거기를 먼저 읽음)
        if let Some((u, _)) = read(SERVICE) {
            if u == user {
                write(SERVICE, user, value)?;
            }
        }
        write(&compound(user), user, value)
    }

    pub fn delete(user: &str) {
        for target in [SERVICE.to_string(), compound(user)] {
            if let Some((u, _)) = read(&target) {
                if u == user {
                    let t = wide(&target);
                    unsafe {
                        CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0);
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    //! 맥: security 명령으로 로그인 키체인에 저장(서비스 snspost, 계정 <키>).
    use super::SERVICE;
    use std::process::Command;

    pub fn get(user: &str) -> Option<String> {
        let out = Command::new("security").args(["find-generic-password", "-s", SERVICE, "-a", user, "-w"]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
    }

    pub fn set(user: &str, value: &str) -> Result<(), String> {
        let st = Command::new("security")
            .args(["add-generic-password", "-U", "-s", SERVICE, "-a", user, "-w", value])
            .status()
            .map_err(|e| e.to_string())?;
        if st.success() { Ok(()) } else { Err("키체인 저장 실패".into()) }
    }

    pub fn delete(user: &str) {
        let _ = Command::new("security").args(["delete-generic-password", "-s", SERVICE, "-a", user]).status();
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn get(_: &str) -> Option<String> {
        None
    }
    pub fn set(_: &str, _: &str) -> Result<(), String> {
        Err("이 운영체제는 아직 지원하지 않습니다".into())
    }
    pub fn delete(_: &str) {}
}
