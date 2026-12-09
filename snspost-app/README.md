# SNS 업로드 앱 (Tauri)

파이썬 `snspost` 화면 앱을 Rust(Tauri)로 옮긴 버전입니다. 같은 설정·게시기록·로그인 정보를 씁니다(`~/.snspost`, 자격 증명 관리자).

- 앱 창이 곧 앱입니다. 엣지 창을 따로 띄우지 않아서, 창만 남고 앱이 꺼지는 일이 없습니다.
- 새 버전이 나오면 왼쪽 아래에 "업데이트" 버튼이 뜹니다. 누르면 받아서 설치하고 다시 열립니다.
- X 게시·로그인·DM·미리보기는 Rust로 직접 합니다. 인스타(브라우저 방식)는 아직 설치된 파이썬 `snspost` 명령을 불러 씁니다.

## 개발
```powershell
cd snspost-app
npm install
npx tauri dev          # 개발 실행
npx tauri build        # 설치본(src-tauri/target/release/bundle)
```

## 새 버전 내기
1. `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `package.json` 의 version 을 올립니다.
2. `snspost-v<버전>` 태그를 올리면 GitHub Actions 가 윈도우·맥 설치본과 `latest.json` 을 릴리스에 올립니다.
3. 앱이 다음에 켜질 때 새 버전을 알려 줍니다.

업데이트 서명 키(비공개)는 저장소 비밀값 `TAURI_SIGNING_PRIVATE_KEY` 에 있어야 합니다.
