"""snspost: 게시물 폴더를 미리보기 → 확인 코드 → 게시.

  snspost x setup                 X Client ID·Secret 입력(사용자가 직접, 화면에 안 보임)
  snspost x login                 브라우저에서 X 계정 승인(토큰은 자동 갱신)
  snspost x check                 키가 맞는지 계정 이름 확인
  snspost x credits               남은 X API 크레딧(달러)
  snspost x test                  회색 테스트 사진을 올리고, 확인 후 Enter 누르면 삭제
  snspost x delete --id 번호      게시물 삭제
  snspost x browser-login         (브라우저 방식) 전용 창에서 X 직접 로그인
  snspost x <폴더> --via browser --confirm 코드   API 대신 전용 브라우저 창으로 게시(무료)
  snspost x <폴더>                 미리보기만(게시 안 함) + 확인 코드 출력
  snspost x <폴더> --confirm 코드   미리보기와 내용이 같을 때만 게시

  snspost ig setup                인스타 API 토큰 입력(사용자가 직접, 화면에 안 보임)
  snspost ig check                토큰이 맞는지 계정 이름·게시 한도 확인
  snspost ig refresh              토큰 기간 연장(60일)
  snspost ig login                (브라우저 방식) 전용 창을 띄워 사용자가 직접 로그인
  snspost ig <폴더>                미리보기만 (올릴 사진을 ~/.snspost/prepared 에 만들어 둠)
  snspost ig <폴더> --confirm 코드  게시. 토큰이 있으면 API, 없으면 브라우저(--via 로 지정)

  snspost preview <폴더>           X·인스타 미리보기를 한 번에

  snspost dm <목록.csv>            X DM(글만) 미리보기 + 확인 코드 (열: 이름, 아이디, 문구)
  snspost dm <목록.csv> --confirm 코드   목록대로 한 명씩 발송(이미 보낸 사람은 건너뜀)
"""

from __future__ import annotations

import argparse
import getpass
from pathlib import Path
import sys

from . import dm, instagram, instagram_api, secrets, x_api, x_browser
from .post_folder import PostFolder

PLATFORM_NAMES = {"x": "X(트위터)", "instagram": "인스타그램"}


def _mb(path) -> str:
    return f"{path.stat().st_size / 1048576:.1f}MB"


def preview(folder: PostFolder, extra: str = "", reply_text: str = "") -> tuple[str, list[str]]:
    """미리보기를 출력하고 (확인 코드, 막는 문제 목록)을 돌려준다."""
    problems: list[str] = []
    warnings: list[str] = []
    print("=" * 60)
    print(f"[{PLATFORM_NAMES[folder.platform]}] 미리보기 — 아직 게시하지 않았습니다")
    print(f"폴더: {folder.path}")
    print(f"글 파일: {folder.text_source}")
    print("-" * 60)

    if folder.platform == "x":
        groups = x_api.split_images(folder.images)
        for i, g in enumerate(groups):
            label = "본 게시물" if i == 0 else f"답글 {i}"
            print(f"{label}: " + ", ".join(f"{p.name}({_mb(p)})" for p in g))
        if len(groups) > 1:
            warnings.append(f"사진이 {len(folder.images)}장이라 {x_api.MAX_IMAGES}장씩 나눠 답글 {len(groups) - 1}개로 이어 올립니다.")
            print(f"답글 글: {reply_text or '(없음)'}")
            rn = x_api.weighted_length(reply_text)
            if rn > x_api.MAX_WEIGHT:
                problems.append(f"답글 글이 너무 깁니다: {rn}/{x_api.MAX_WEIGHT}")
        big = [p.name for p in folder.images if p.stat().st_size > x_api.MAX_IMAGE_BYTES]
        if big:
            warnings.append("5MB 넘는 사진은 올릴 때만 줄입니다(원본 그대로): " + ", ".join(big))
        n = x_api.weighted_length(folder.text)
        limit_note = f"{n}/{x_api.MAX_WEIGHT} (한글·일본어는 2자로 계산)"
        if n > x_api.MAX_WEIGHT:
            problems.append(f"글이 너무 깁니다: {limit_note}")
    else:
        via = ig_via(getattr(_ARGS, "via", "auto"))
        print(f"방식: {'공식 API' if via == 'api' else '브라우저'}")
        if via == "api":
            out_dir, _, notes = instagram_api.prepare_images(folder.images, _ARGS.fit, _ARGS.pad_color)
            for n_ in notes:
                print("  " + n_)
            print(f"올릴 사진 확인 폴더: {out_dir}")
        else:
            print(f"  사진은 원본 그대로, 인스타 화면 비율: {getattr(_ARGS, 'ratio', 'original')}")
        limit = instagram_api.MAX_IMAGES if via == "api" else instagram.MAX_IMAGES
        if len(folder.images) > limit:
            problems.append(f"인스타는 한 게시물에 {limit}장까지입니다(지금 {len(folder.images)}장).")
        n = len(folder.text)
        limit_note = f"{n}/{instagram.MAX_CAPTION}자"
        if n > instagram.MAX_CAPTION:
            problems.append(f"글이 너무 깁니다: {limit_note}")
        tags = folder.text.count("#")
        if tags > instagram.MAX_HASHTAGS:
            problems.append(f"해시태그가 {tags}개입니다(최대 {instagram.MAX_HASHTAGS}).")

    print("-" * 60)
    print(folder.text)
    print("-" * 60)
    print(f"글자 수: {limit_note}")

    done = folder.already_posted()
    if done:
        warnings.append(f"이 폴더는 이미 {PLATFORM_NAMES[folder.platform]}에 {len(done)}번 올렸습니다(~/.snspost/게시기록.json). 다시 올리려면 --force.")
    for w in warnings:
        print(f"! {w}")
    for pr in problems:
        print(f"X {pr}")

    code = folder.confirm_code(extra)
    if not problems:
        print(f"확인 코드: {code}")
        opts = f' --reply-text "{reply_text}"' if reply_text else ""
        if folder.platform == "x" and getattr(_XARGS, "via", "api") == "browser":
            opts += " --via browser"
        if folder.platform == "instagram":
            opts = (f" --via api --fit {_ARGS.fit}" + (f" --pad-color {_ARGS.pad_color}" if _ARGS.pad_color != "white" else "")
                    if ig_via(_ARGS.via) == "api" else f" --via browser --ratio {getattr(_ARGS, 'ratio', 'original')}")
        print(f"올리려면: snspost {'x' if folder.platform == 'x' else 'ig'} \"{folder.path}\"{opts} --confirm {code}")
    print("=" * 60)
    return code, problems


def _check_confirm(folder: PostFolder, args, extra: str = "", reply_text: str = "") -> bool:
    code, problems = preview(folder, extra, reply_text)
    if problems:
        if args.confirm:
            print("문제가 있어 게시하지 않습니다.")
        return False
    if not args.confirm:
        return False
    if args.confirm.strip().upper() != code:
        print("확인 코드가 다릅니다. 미리보기 뒤에 폴더 내용이 바뀌었을 수 있습니다. 다시 미리보기 해 주세요.")
        return False
    if folder.already_posted() and not args.force:
        print("이미 올린 폴더라서 멈춥니다. 정말 다시 올리려면 --force 를 붙여 주세요.")
        return False
    return True


# ---------------- X ----------------
_XARGS = argparse.Namespace(via="api")


def cmd_x(args) -> int:
    global _XARGS
    _XARGS = args
    if args.target == "setup":
        print("X 콘솔 > Keys and tokens > 'OAuth 2.0 키'의 Client ID와 Client Secret을 붙여 넣어 주세요.")
        print("화면에는 보이지 않습니다. 붙여 넣기는 마우스 오른쪽 클릭으로 해 주세요.")
        for k in x_api.KEYS:
            v = getpass.getpass(f"{x_api.KEY_LABELS[k]}: ").strip()
            if any(ord(c) < 32 for c in v):
                print("붙여넣기가 제대로 안 됐습니다(Ctrl+V 대신 마우스 오른쪽 클릭으로 붙여 넣어 주세요).")
                return 1
            if not v:
                if k == "client_id":
                    print("빈 값이라 멈춥니다.")
                    return 1
                secrets.delete("x", k)
                continue
            print(f"  → {len(v)}자, 끝 4자리 …{v[-4:]}")
            secrets.set("x", k, v)
        print("저장했습니다. 이어서 `snspost x login` 으로 계정 승인을 해 주세요.")
        return 0
    if args.target == "login":
        x_api.login(args.redirect_uri)
        me = x_api.whoami()
        print(f"연결된 계정: @{me.get('username')} ({me.get('name')})")
        return 0
    if args.target == "check":
        me = x_api.whoami()
        print(f"연결된 계정: @{me.get('username')} ({me.get('name')})")
        return 0
    if args.target == "credits":
        c = x_api.credits()
        print(f"남은 크레딧: ${c.get('total_balance', 0):.2f} (충전 ${c.get('prepaid_balance', 0):.2f} + 무료 ${c.get('free_balance', 0):.2f})")
        for g in c.get("free_grants", []):
            print(f"  무료 ${g.get('amount', 0):.2f} 만료 {g.get('expires_at', '없음')}")
        return 0
    if args.target == "browser-login":
        return 0 if x_browser.login(args.browser) else 1
    if args.target == "test":
        x_api.test_post()
        print("테스트 성공: 사진 업로드·게시·삭제가 모두 됩니다.")
        return 0
    if args.target == "delete":
        if not args.post_id:
            print("지울 게시물 번호를 --id 로 주세요.")
            return 1
        x_api.delete_post(args.post_id)
        print("삭제했습니다.")
        return 0
    if args.target == "forget":
        for k in x_api.ALL_STORED + ["api_key", "api_secret", "access_token", "access_secret"]:
            secrets.delete("x", k)
        print("저장된 X 키를 지웠습니다.")
        return 0

    folder = PostFolder.load(args.target, "x")
    extra = f"reply:{args.reply_text}" + ("|browser" if args.via == "browser" else "")
    if not _check_confirm(folder, args, extra, args.reply_text):
        return 0 if not args.confirm else 1
    if args.via == "browser":
        result = x_browser.post(folder.images, folder.text, args.reply_text, browser=args.browser, share=not args.manual)
        if result.get("shared"):
            folder.add_record({"via": "browser", "url": result.get("url"), "screenshot": result["screenshot"]})
            print("완료: X에 게시했습니다." + (f" {result['url']}" if result.get("url") else ""))
        return 0
    ids: list[str] = []
    try:
        x_api.post_thread(folder.images, folder.text, args.reply_text, ids=ids)
    finally:
        if ids:
            folder.add_record({"ids": ids, "url": f"https://x.com/i/status/{ids[0]}",
                               "complete": len(ids) == len(x_api.split_images(folder.images))})
    print(f"완료: https://x.com/i/status/{ids[0]}")
    return 0


# ---------------- 인스타그램 ----------------
_ARGS = argparse.Namespace(via="auto", fit="pad", pad_color="white", ratio="original")


def ig_via(via: str) -> str:
    if via != "auto":
        return via
    return "api" if secrets.get("instagram", "access_token") else "browser"


def cmd_ig(args) -> int:
    global _ARGS
    _ARGS = args
    if args.target == "setup":
        print("Meta 개발자 앱 > Instagram > 'Instagram 로그인으로 API 설정' 에서 만든 액세스 토큰을 붙여 넣어 주세요.")
        print("화면에는 보이지 않습니다.")
        t = getpass.getpass("Instagram 액세스 토큰: ").strip()
        if not t:
            print("빈 값이라 멈춥니다.")
            return 1
        me = instagram_api.whoami(t)
        secrets.set("instagram", "access_token", t)
        print(f"저장했습니다. 연결된 계정: @{me.get('username')} ({me.get('account_type')})")
        return 0
    if args.target == "check":
        me = instagram_api.whoami()
        print(f"연결된 계정: @{me.get('username')} ({me.get('account_type')})")
        lim = instagram_api.publishing_limit(me.get("user_id") or me.get("id"))
        print(f"게시 한도: {lim.get('data')}")
        return 0
    if args.target == "refresh":
        body = instagram_api.refresh_token()
        print(f"토큰을 연장했습니다. 남은 기간: {int(body.get('expires_in', 0)) // 86400}일")
        return 0
    if args.target == "forget":
        secrets.delete("instagram", "access_token")
        print("저장된 인스타 토큰을 지웠습니다.")
        return 0
    if args.target == "login":
        return 0 if instagram.login(args.browser) else 1

    folder = PostFolder.load(args.target, "instagram")
    via = ig_via(args.via)
    extra = f"{via}|{args.fit}|{args.pad_color}" if via == "api" else f"browser|{args.ratio}"
    if not _check_confirm(folder, args, extra):
        return 0 if not args.confirm else 1
    if via == "api":
        _, prepared, _ = instagram_api.prepare_images(folder.images, args.fit, args.pad_color)
        result = instagram_api.post(prepared, folder.text, args.image_base_url)
        folder.add_record({"via": "api", **result})
        print(f"완료: {result.get('url') or result['media_id']}")
        return 0
    result = instagram.post(instagram.browser_files(folder.images), folder.text, browser=args.browser,
                            share=not args.manual, ratio=args.ratio)
    if result.get("shared"):
        folder.add_record({"via": "browser", "screenshot": result["screenshot"]})
        print("완료: 인스타그램에 공유했습니다.")
    return 0


def cmd_preview(args) -> int:
    for platform in ("x", "instagram"):
        try:
            extra = "reply:" if platform == "x" else ("api|pad|white" if ig_via('auto') == "api" else "browser|original")
            preview(PostFolder.load(args.folder, platform), extra)
        except (ValueError, FileNotFoundError) as e:
            print(f"[{PLATFORM_NAMES[platform]}] 건너뜀: {e}")
    return 0


def cmd_dm(args) -> int:
    rows, code, problems = dm.preview(args.list, args.force)
    if problems or not rows or not args.confirm:
        return 1 if args.confirm else 0
    if args.confirm.strip().upper() != code:
        print("확인 코드가 다릅니다. 목록이 바뀌었을 수 있습니다. 다시 미리보기 해 주세요.")
        return 1
    print(f"{len(rows)}명에게 보냅니다.")
    ok, failed = dm.send_all(rows, args.gap, args.force)
    print(f"완료: {ok}명 보냄" + (f", 못 보냄 {len(failed)}명: {', '.join(failed)}" if failed else ""))
    print(f"기록: {dm.RECORD_FILE}")
    return 0 if not failed else 1


def cmd_app(args) -> int:
    from . import webapp

    webapp.main()
    return 0


def cmd_shortcut(args) -> int:
    """바탕화면에 'SNS 업로드' 바로가기를 만든다(윈도우)."""
    import os
    import shutil
    import subprocess

    exe = shutil.which("snspost-app")
    if not exe:
        print("snspost-app 실행 파일을 찾지 못했습니다. uv tool install 을 다시 해 주세요.")
        return 1
    if sys.platform != "win32":
        print(f"윈도우 전용입니다. 실행 파일: {exe}")
        return 1
    from importlib import resources

    # 패키지 안 아이콘을 사용자 폴더로 복사해 바로가기 아이콘으로 쓴다(재설치해도 경로 유지)
    icon_dir = Path(os.path.expanduser("~")) / ".snspost"
    icon_dir.mkdir(parents=True, exist_ok=True)
    icon = icon_dir / "snspost.ico"
    icon.write_bytes(resources.files("snspost").joinpath("icon.ico").read_bytes())
    ps = (
        "$d=[Environment]::GetFolderPath('Desktop');"
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $d 'SNS 업로드.lnk'));"
        f"$s.TargetPath='{exe}';$s.WorkingDirectory='{os.path.expanduser('~')}';"
        f"$s.IconLocation='{icon},0';$s.Save()"
    )
    subprocess.run(["powershell", "-NoProfile", "-Command", ps], check=True)
    print("바탕화면에 'SNS 업로드' 바로가기를 만들었습니다.")
    return 0


def main(argv: list[str] | None = None) -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8")
        except Exception:
            pass

    ap = argparse.ArgumentParser(prog="snspost", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    px = sub.add_parser("x", help="X(트위터)")
    px.add_argument("target", help="setup | login | check | credits | test | delete | forget | 게시물 폴더")
    px.add_argument("--id", dest="post_id", help="delete 할 게시물 번호")
    px.add_argument("--via", choices=["api", "browser"], default="api", help="api(유료, 안정) / browser(무료, 전용 창 조작)")
    px.add_argument("--manual", action="store_true", help="(브라우저) 게시 직전까지만 채우고 게시는 직접 누름")
    px.add_argument("--browser", default="auto", help="auto | whale | edge | 실행 파일 경로")
    px.add_argument("--redirect-uri", default=x_api.REDIRECT_URI, help="X 앱에 등록한 콜백 주소")
    px.add_argument("--confirm", help="미리보기에서 받은 확인 코드")
    px.add_argument("--force", action="store_true", help="이미 올린 폴더도 다시 올림")
    px.add_argument("--reply-text", default="", help="사진 5장 이상일 때 답글에 붙일 글(기본: 없음)")
    px.set_defaults(func=cmd_x)

    pi = sub.add_parser("ig", help="인스타그램")
    pi.add_argument("target", help="setup | check | refresh | forget | login | 게시물 폴더")
    pi.add_argument("--confirm", help="미리보기에서 받은 확인 코드")
    pi.add_argument("--force", action="store_true")
    pi.add_argument("--via", choices=["auto", "api", "browser"], default="auto", help="auto: 토큰 있으면 API")
    pi.add_argument("--fit", choices=["pad", "crop"], default="pad", help="(API 방식) 비율 맞추기: pad 여백(기본) / crop 가운데 자르기")
    pi.add_argument("--ratio", choices=list(instagram.RATIOS), default="original",
                    help="(브라우저 방식) 인스타 화면에서 고를 비율. 기본 original(원본, 사진은 그대로 올림)")
    pi.add_argument("--pad-color", default="white", help="여백 색(white, black, #RRGGBB)")
    pi.add_argument("--image-base-url", help="(API) cloudflared 대신 쓸, 사진이 이미 올라가 있는 공개 주소")
    pi.add_argument("--manual", action="store_true", help="(브라우저) 공유 직전까지만 채우고 공유는 직접 누름")
    pi.add_argument("--browser", default="auto", help="auto | whale | edge | 실행 파일 경로")
    pi.set_defaults(func=cmd_ig)

    pp = sub.add_parser("preview", help="X·인스타 미리보기를 한 번에")
    pp.add_argument("folder")
    pp.set_defaults(func=cmd_preview)

    pd = sub.add_parser("dm", help="X DM(글만) 여러 명에게")
    pd.add_argument("list", help="목록 CSV (열: 이름, 아이디, 문구)")
    pd.add_argument("--confirm", help="미리보기에서 받은 확인 코드")
    pd.add_argument("--force", action="store_true", help="이미 보낸 사람에게도 다시 보냄")
    pd.add_argument("--gap", type=float, default=3.0, help="한 통 보내고 쉬는 초(기본 3)")
    pd.set_defaults(func=cmd_dm)

    sub.add_parser("app", help="화면 앱 열기").set_defaults(func=cmd_app)
    sub.add_parser("shortcut", help="바탕화면에 앱 바로가기 만들기").set_defaults(func=cmd_shortcut)

    args = ap.parse_args(argv)
    try:
        return args.func(args)
    except (RuntimeError, ValueError, FileNotFoundError) as e:
        print(f"오류: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
