# snspost

PC에 있는 게시물 폴더(사진 01, 02… + 글.txt)를 X(트위터)·인스타그램에 올리는 명령줄 도구입니다.
Claude가 PC에서 이 명령을 실행하고, 사용자는 미리보기를 보고 확인만 합니다.

## 안전장치
- 폴더만 주면 **미리보기만** 합니다. 게시하지 않습니다.
- 미리보기 끝에 나오는 **확인 코드**를 `--confirm` 으로 줘야 게시됩니다. 미리보기 뒤에 사진이나 글이 바뀌면 코드가 달라져서 멈춥니다.
- 이미 올린 폴더는 다시 올리지 않습니다(`~/.snspost/게시기록.json`, 다시 올리려면 `--force`).
- 원본 사진과 사진 폴더는 건드리지 않습니다. 줄이거나 비율을 맞춘 사진은 `~/.snspost/prepared/` 에만 만듭니다.
- API 키·토큰은 사용자가 직접 입력하고, 윈도우 자격 증명 관리자에 저장됩니다(파일에 남지 않음).

## 설치 (윈도우)
```powershell
uv tool install "git+https://github.com/MADCAT2790/MADCAT.git@main#subdirectory=snspost"
```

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
한 게시물에 사진 20장까지라서(2026-11 X 변경), 21장 이상이면 20장씩 나눠 답글로 이어 올립니다(`--reply-text` 로 답글 글 지정). 5MB 넘는 사진은 올릴 때만 줄입니다.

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
API가 안 될 때 씁니다. snspost 전용 브라우저 프로필(웨일, 없으면 엣지)로 인스타 웹을 조작합니다.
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
1. 왼쪽 위 "변경"으로 게시물 폴더들이 있는 상위 폴더를 고르면 게시물 목록이 나옵니다(올린 것은 "올림" 표시).
2. 게시물을 누르면 실제 게시물 모양으로 미리보기가 나옵니다. 위쪽에서 X / 인스타그램을 바꿉니다. 인스타는 비율을 맞춘 실제 올라갈 사진을 보여 줍니다.
3. "X에 올리기" / "인스타에 올리기"를 누르면 확인 창이 한 번 더 뜨고, 거기서 눌러야 올라갑니다. 미리보기 뒤에 파일이 바뀌었으면 멈춥니다.
4. 인스타는 기본으로 "공유는 내가 직접 누름"이 켜져 있습니다.

X 연결(`snspost x setup`, `snspost x login`)과 인스타 로그인은 처음 한 번 해 둬야 합니다. 인스타 로그인은 앱의 "인스타 로그인 창" 버튼으로도 됩니다.


## X DM 여러 명에게 보내기 (글만)
`snspost x login` 을 한 번 다시 해서 DM 권한(dm.read, dm.write)을 승인받아야 합니다. X 앱 설정에서 DM 권한(Read and write and Direct message)이 켜져 있어야 합니다.
목록 CSV(UTF-8 또는 엑셀 CSV)에 `이름`, `아이디`, `문구` 열을 둡니다. 문구 칸의 글을 그대로 보냅니다.
```powershell
snspost dm "C:\...\목록.csv"                   # 아이디를 X에서 확인해 보여 주고 확인 코드 출력
snspost dm "C:\...\목록.csv" --confirm 1A2B3C  # 한 명씩 3초 간격으로 발송
```
- 비용: DM 1통 $0.015, 미리보기의 아이디 확인은 조회 비용이 조금 듭니다(docs.x.com 요금표).
- 이미 보낸 사람은 건너뜁니다(`~/.snspost/DM기록.json`, 다시 보내려면 `--force`).
- 받는 쪽이 모르는 사람 DM을 막아 두면 실패로 남습니다. 3번 연속 실패하면 멈춥니다.
