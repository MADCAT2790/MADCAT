# snspost

PC에 있는 게시물 폴더(사진 01, 02… + 글.txt)를 X(트위터)·인스타그램에 올리는 명령줄 도구입니다.
Claude가 PC에서 이 명령을 실행하고, 사용자는 미리보기를 보고 확인만 합니다.

## 안전장치
- 폴더만 주면 **미리보기만** 합니다. 게시하지 않습니다.
- 미리보기 끝에 나오는 **확인 코드**를 `--confirm` 으로 줘야 게시됩니다. 미리보기 뒤에 사진이나 글이 바뀌면 코드가 달라져서 멈춥니다.
- 이미 올린 폴더는 다시 올리지 않습니다(`~/.snspost/게시기록.json`, 다시 올리려면 `--force`).
- 원본 사진과 사진 폴더는 건드리지 않습니다. 줄이거나 비율을 맞춘 사진은 `~/.snspost/prepared/` 에만 만듭니다.
- API 키·토큰은 사용자가 직접 입력하고, 윈도우 자격 증명 관리자 또는 맥 키체인에 저장됩니다(파일에 남지 않음).

## 설치 (윈도우)
```powershell
uv tool install "git+https://github.com/MADCAT2790/MADCAT.git@main#subdirectory=snspost"
```

## 설치 (맥)
터미널 앱에서 실행합니다. uv가 파이썬까지 알아서 받습니다.
```bash
curl -LsSf https://astral.sh/uv/install.sh | sh      # uv 설치(이미 있으면 생략), 끝나면 터미널을 새로 엽니다
uv tool install "git+https://github.com/MADCAT2790/MADCAT.git@main#subdirectory=snspost"
```
- 웨일: `/Applications` 또는 `~/Applications` 의 웨일 앱을 자동으로 찾습니다. 다른 곳에 있으면 `export SNSPOST_WHALE="/경로/Naver Whale.app/Contents/MacOS/Naver Whale"`.
- 웨일을 한 번도 안 켰다면 먼저 직접 한 번 실행해 둡니다(맥 보안 확인 창 때문).
- 키·토큰은 맥 키체인에 저장됩니다. 처음 저장·읽을 때 "키체인 접근 허용" 창이 뜨면 **항상 허용**을 누릅니다.
- 키 붙여 넣기는 Cmd+V. 화면에는 보이지 않습니다.
- 윈도우 PC의 로그인·토큰은 맥으로 옮겨지지 않습니다. 맥에서 `snspost x setup` → `snspost x login`, `snspost ig login` 을 한 번씩 다시 합니다.
- 인스타 API 방식의 cloudflared는 `brew install cloudflared`.
- 폴더 경로는 Finder에서 폴더를 터미널 창으로 끌어다 놓으면 들어갑니다. 글.txt는 텍스트 편집기에서 **포맷 → 일반 텍스트로 만들기** 후 저장합니다(.rtf 는 못 읽음).

## 게시물 폴더 형식
- 사진: jpg, jpeg, png, webp. 파일 이름 순서(01, 02 …)대로 올라갑니다.
- 글: `글.txt` 하나면 X와 인스타 공통. 따로 쓰려면 `x.txt`·`인스타.txt`, 또는 `글.txt` 안에 `[X]` / `[인스타]` 줄로 나눕니다.

## X (공식 API, OAuth 2.0)
2026-12-01 이후 만든 X 앱은 OAuth 1.0a를 쓸 수 없어서 OAuth 2.0 로그인을 씁니다.
1. console.x.com 앱 설정의 사용자 인증 설정에서 권한 **Read and write**, 앱 유형 **Web App, Automated App or Bot**, Callback URI에 `http://127.0.0.1:8765/callback` 을 넣고 저장합니다.
2. 크레딧을 충전합니다. 게시물 1개당 $0.015 (docs.x.com 요금표 기준).
3. `snspost x setup` → Keys and tokens의 OAuth 2.0 Client ID·Client Secret 붙여 넣기(마우스 오른쪽 클릭).
4. `snspost x login` → 브라우저에서 계정 승인. 토큰은 자동으로 갱신됩니다.

```powershell
snspost x "C:\...\게시물폴더"                  # 미리보기 + 확인 코드
snspost x "C:\...\게시물폴더" --confirm 1A2B3C  # 게시
```
API 비용 없이 올리려면 브라우저 방식을 씁니다(X 화면 변경에 약하고, 자동화로 계정 제한 위험이 있습니다).
```powershell
snspost x browser-login                                   # 전용 창에서 직접 로그인(최초 1회)
snspost x "C:\...\게시물폴더" --via browser               # 미리보기
snspost x "C:\...\게시물폴더" --via browser --confirm 코드  # 게시(--manual: 게시 버튼은 직접)
```
한 게시물에 사진 4장까지라서, 5장 이상이면 4장씩 나눠 답글로 이어 올립니다(`--reply-text` 로 답글 글 지정). 5MB 넘는 사진은 올릴 때만 줄입니다.

## 인스타그램 (공식 API)
필요한 것: 프로페셔널(크리에이터) 계정, Meta 개발자 앱의 Instagram 토큰, cloudflared.
1. 인스타 앱 설정 → 계정 유형 → 프로페셔널 계정으로 전환(크리에이터).
2. developers.facebook.com 에서 앱 만들기 → Instagram → "Instagram 로그인으로 API 설정" → 계정 추가 후 액세스 토큰 생성.
3. `snspost ig setup` → 토큰 붙여 넣기, `snspost ig check`.
4. `winget install --id Cloudflare.cloudflared` (사진을 게시하는 몇 분 동안만 임시 주소로 공개하고 바로 닫습니다. 인스타 API는 공개 주소의 사진만 받습니다.)

```powershell
snspost ig "C:\...\폴더"                       # 미리보기 + 확인 코드
snspost ig "C:\...\폴더" --via api --fit pad --confirm 1A2B3C
```
- API는 한 게시물 10장까지, JPEG만 받습니다. 자동으로 JPEG로 바꿉니다.
- 여러 장 게시물은 모든 사진이 같은 비율로 잘리므로, 세로 사진이 있으면 4:5로 맞춥니다. 기본은 여백 추가(`--fit pad`, `--pad-color black` 가능), 잘라도 되면 `--fit crop`.
- 토큰은 60일짜리입니다. `snspost ig refresh` 로 연장합니다.

## 인스타그램 (예비: 브라우저 방식)
API가 안 될 때 씁니다. snspost 전용 브라우저 프로필(기본 웨일, `--browser edge` 로 엣지)로 인스타 웹을 조작합니다.
```powershell
snspost ig login                                  # 뜬 창에서 사용자가 직접 로그인
snspost ig "C:\...\폴더" --via browser --manual --confirm 1A2B3C   # 공유 직전까지만 채움
```
`--manual` 을 빼면 공유까지 누릅니다. 인스타 화면이 바뀌면 동작하지 않을 수 있고, 자동화로 계정이 제한될 위험이 있습니다.

## 화면 앱
```powershell
snspost shortcut   # 바탕화면에 'SNS 업로드' 바로가기 만들기(최초 1회)
snspost app        # 또는 바로가기 더블클릭
```
앱은 이 PC 안에서만 열리는 화면(엣지 앱 창)으로 뜹니다.
맥은 `snspost shortcut` 이 `~/Applications/SNS 업로드.app` 을 만들고 바탕화면에도 둡니다. 화면은 웨일(없으면 크롬·엣지) 앱 창으로 뜨고, 폴더 고르기는 Finder 창, 글 고치기는 텍스트 편집기로 열립니다. 처음 열 때 "확인되지 않은 개발자" 경고가 나오면 앱을 Control+클릭 → 열기를 누릅니다.
1. 왼쪽 위 "변경"으로 게시물 폴더들이 있는 상위 폴더를 고르면 게시물 목록이 나옵니다(올린 것은 "올림" 표시).
2. 게시물을 누르면 실제 게시물 모양으로 미리보기가 나옵니다. 위쪽에서 X / 인스타그램을 바꿉니다. 인스타는 비율을 맞춘 실제 올라갈 사진을 보여 줍니다.
3. "X에 올리기" / "인스타에 올리기"를 누르면 확인 창이 한 번 더 뜨고, 거기서 눌러야 올라갑니다. 미리보기 뒤에 파일이 바뀌었으면 멈춥니다.
4. 인스타는 기본으로 "공유는 내가 직접 누름"이 켜져 있습니다.

X 연결(`snspost x setup`, `snspost x login`)과 인스타 로그인은 처음 한 번 해 둬야 합니다. 인스타 로그인은 앱의 "인스타 로그인 창" 버튼으로도 됩니다.
