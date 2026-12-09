"""인스타그램 웹을 전용 브라우저 프로필로 조작해서 사진 + 글을 올린다.

- 로그인은 `snspost ig login` 으로 뜬 창에서 사용자가 직접 한다. 이 프로필은 snspost 전용이다.
- 화면 문구는 한국어/영어 둘 다 찾는다. 인스타 화면이 바뀌면 여기 선택자만 고치면 된다.
"""

from __future__ import annotations

import os
import random
import hashlib
import re
import time
from pathlib import Path

HOME = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost"))
PROFILE_DIR = HOME / "browser-profile"   # X·인스타 공용 snspost 전용 프로필
SHOT_DIR = HOME / "screenshots"
MAX_IMAGES = 20          # 인스타 캐러셀 최대 장수(앱 기준 20장, 웹은 다를 수 있음)
MAX_CAPTION = 2200
MAX_HASHTAGS = 30

WHALE_CANDIDATES = [
    r"C:\Program Files\Naver\Naver Whale\Application\whale.exe",
    r"C:\Program Files (x86)\Naver\Naver Whale\Application\whale.exe",
    os.path.expandvars(r"%LOCALAPPDATA%\Naver\Naver Whale\Application\whale.exe"),
]


def _pause(a: float = 0.8, b: float = 1.8) -> None:
    time.sleep(random.uniform(a, b))


def _any_text(*words: str) -> re.Pattern:
    return re.compile(r"^\s*(" + "|".join(re.escape(w) for w in words) + r")\s*$", re.I)


def launch(p, browser: str = "auto", headless: bool = False):
    """snspost 전용 프로필로 브라우저를 연다. auto = 웨일(실패하면 엣지로 넘어가지 않고 오류). 엣지는 --browser edge 로만.
    Application\\whale.exe 는 런처라서 바로 끝나므로, 버전 폴더의 whale.exe 를 쓴다.
    브라우저마다 프로필 폴더를 따로 둔다."""
    def _kwargs(name):
        d = PROFILE_DIR.with_name(f"{PROFILE_DIR.name}-{name}")
        d.mkdir(parents=True, exist_ok=True)
        return dict(user_data_dir=str(d), headless=headless, viewport={"width": 1280, "height": 900}, locale="ko-KR")

    errors = []
    if browser in ("auto", "whale"):
        exe = _whale_exe()
        if exe:
            try:
                return p.chromium.launch_persistent_context(executable_path=exe, **_kwargs("whale"))
            except Exception as e:
                errors.append(f"웨일: {str(e).splitlines()[0]} (snspost 웨일 창이 이미 열려 있으면 닫고 다시 해 주세요)")
        else:
            errors.append("웨일: 실행 파일을 찾지 못함")
    if browser == "edge":
        try:
            return p.chromium.launch_persistent_context(channel="msedge", **_kwargs("edge"))
        except Exception as e:
            errors.append(f"엣지: {str(e).splitlines()[0]}")
    if browser not in ("auto", "edge", "whale"):
        if Path(browser).is_file():
            return p.chromium.launch_persistent_context(executable_path=browser, **_kwargs("custom"))
        raise RuntimeError(f"알 수 없는 브라우저: {browser}")
    raise RuntimeError("브라우저를 열지 못했습니다. " + " / ".join(errors))


def _whale_exe() -> str | None:
    """Application\\<버전>\\whale.exe 중 가장 높은 버전."""
    for launcher in WHALE_CANDIDATES:
        app = Path(launcher).parent
        if not app.is_dir():
            continue
        found = []
        for d in app.iterdir():
            exe = d / "whale.exe"
            if d.is_dir() and exe.is_file() and re.fullmatch(r"[\d.]+", d.name):
                found.append((tuple(int(x) for x in d.name.split(".")), str(exe)))
        if found:
            return max(found)[1]
    return None


class _CdpContext:
    """웨일을 직접 띄우고 디버그 포트로 붙은 연결. close() 하면 웨일 창도 끈다."""

    def __init__(self, browser, proc):
        self._browser, self._proc = browser, proc
        self._ctx = browser.contexts[0] if browser.contexts else browser.new_context()

    def __getattr__(self, name):
        return getattr(self._ctx, name)

    def close(self):
        try:
            # 웨일 실행 파일이 다른 프로세스로 넘겨주고 먼저 끝나는 경우가 있어, 연결로 직접 종료한다
            self._browser.new_browser_cdp_session().send("Browser.close")
        except Exception:
            pass
        try:
            self._browser.close()
        except Exception:
            pass
        finally:
            if self._proc.poll() is None:
                self._proc.terminate()
                try:
                    self._proc.wait(10)
                except Exception:
                    self._proc.kill()


def _launch_cdp(p, exe: str, profile: Path):
    import socket
    import subprocess
    import urllib.request

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    proc = subprocess.Popen([exe, f"--user-data-dir={profile}", f"--remote-debugging-port={port}",
                             "--no-first-run", "--no-default-browser-check", "--new-window", "about:blank"])
    end = time.time() + 30
    while time.time() < end:
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/json/version", timeout=2).read()
            break
        except Exception:
            # 관리자 PowerShell 등에서는 웨일이 일반 권한으로 다시 실행되며 첫 프로세스가 바로 끝난다.
            # 그래도 새 웨일이 포트를 열 수 있으니 시간 안에는 계속 기다린다.
            time.sleep(0.5)
    else:
        if proc.poll() is None:
            proc.terminate()
        raise RuntimeError("웨일 디버그 포트에 연결하지 못했습니다. 관리자 권한이 아닌 일반 PowerShell에서 실행해 보세요.")
    browser = p.chromium.connect_over_cdp(f"http://127.0.0.1:{port}")
    return _CdpContext(browser, proc)


def _page(ctx):
    return ctx.pages[0] if ctx.pages else ctx.new_page()


def is_logged_in(page) -> bool:
    page.goto("https://www.instagram.com/", wait_until="domcontentloaded")
    _pause(3, 4)
    if page.locator('input[name="username"]').count():
        return False
    return page.locator('svg[aria-label="새로운 게시물"], svg[aria-label="New post"], svg[aria-label="만들기"], svg[aria-label="Create"]').count() > 0


def login(browser: str = "auto", wait_seconds: int = 600, log=print) -> bool:
    from playwright.sync_api import sync_playwright

    with sync_playwright() as p:
        ctx = launch(p, browser)
        page = _page(ctx)
        if is_logged_in(page):
            log("이미 로그인되어 있습니다.")
            ctx.close()
            return True
        log("열린 창에서 인스타그램에 직접 로그인해 주세요. 로그인되면 자동으로 닫힙니다.")
        end = time.time() + wait_seconds
        while time.time() < end:
            time.sleep(5)
            try:
                if page.locator('svg[aria-label="새로운 게시물"], svg[aria-label="New post"], svg[aria-label="만들기"], svg[aria-label="Create"]').count():
                    log("로그인 확인됐습니다.")
                    _pause(2, 3)
                    ctx.close()
                    return True
            except Exception:
                pass
        log("시간 안에 로그인을 확인하지 못했습니다.")
        ctx.close()
        return False


def _click_button(scope, *words: str, timeout: float = 15000) -> None:
    pat = _any_text(*words)
    loc = scope.get_by_role("button", name=pat)
    if not loc.count():
        loc = scope.locator('div[role="button"], button').filter(has_text=pat)
    loc.first.click(timeout=timeout)


# 인스타 '자르기 선택' 메뉴의 비율. 웹 화면에 없는 비율이면 원본으로 둔다.
RATIOS = {"original": ("원본", "Original"), "1:1": ("1:1",), "4:5": ("4:5",), "16:9": ("16:9",), "9:16": ("9:16",)}
UPLOAD_EXTS = {".jpg", ".jpeg", ".png"}


def browser_files(images: list[Path]) -> list[Path]:
    """웹 업로드용 파일. jpg/png 는 원본 그대로, 그 밖(webp 등)만 JPEG 으로 바꿔 ~/.snspost/prepared 에 둔다."""
    from PIL import Image, ImageOps
    out = []
    for p in images:
        if p.suffix.lower() in UPLOAD_EXTS:
            out.append(p)
            continue
        d = HOME / "prepared" / "browser"
        d.mkdir(parents=True, exist_ok=True)
        key = hashlib.sha256(f"{p}|{p.stat().st_mtime_ns}".encode()).hexdigest()[:10]
        dst = d / f"{p.stem}_{key}.jpg"
        if not dst.exists():
            im = ImageOps.exif_transpose(Image.open(p)).convert("RGB")
            im.save(dst, "JPEG", quality=95)
        out.append(dst)
    return out


def post(images: list[Path], caption: str, browser: str = "auto", share: bool = True,
         keep_open_seconds: int = 900, log=print, stop=None, ratio: str = "original") -> dict:
    """share=False 면 공유 직전 화면까지 채우고 창을 열어 둔다(사용자가 직접 공유)."""
    from playwright.sync_api import sync_playwright

    SHOT_DIR.mkdir(parents=True, exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    with sync_playwright() as p:
        ctx = launch(p, browser)
        page = _page(ctx)
        try:
            if not is_logged_in(page):
                raise RuntimeError("인스타그램에 로그인되어 있지 않습니다. `snspost ig login` 을 먼저 해 주세요.")

            log("  만들기 버튼 누르는 중")
            page.locator('svg[aria-label="새로운 게시물"], svg[aria-label="New post"], svg[aria-label="만들기"], svg[aria-label="Create"]').first.click()
            _pause()
            # 새 화면에서는 '게시물 / 릴스 / 라이브' 하위 메뉴가 한 번 더 뜬다.
            sub = page.locator('a, div[role="link"], div[role="button"], span').filter(has_text=_any_text("게시물", "Post"))
            if sub.count() and not page.locator('input[type="file"]').count():
                sub.first.click()
                _pause()

            log(f"  사진 {len(images)}장 넣는 중")
            page.locator('input[type="file"]').first.set_input_files([str(p) for p in images])
            _pause(3, 5)

            # 기본값은 1:1로 잘리므로 고른 비율(기본 원본)로 바꾼다.
            words = RATIOS.get(ratio, RATIOS["original"])
            log(f"  비율을 {words[0]}(으)로 바꾸는 중")
            try:
                page.locator('svg[aria-label="자르기 선택"], svg[aria-label="Select crop"], svg[aria-label="Select Crop"]').first.click(timeout=8000)
                _pause(0.5, 1)
                opts = page.locator('div[role="button"], button, span')
                want = opts.filter(has_text=_any_text(*words))
                if want.count():
                    want.first.click(timeout=8000)
                else:
                    log(f"  ! 인스타 화면에 {words[0]} 비율이 없어 원본으로 둡니다.")
                    opts.filter(has_text=_any_text(*RATIOS["original"])).first.click(timeout=8000)
                _pause()
            except Exception as e:  # 비율 버튼을 못 찾아도 계속 진행하되 알린다
                log(f"  ! 비율 버튼을 찾지 못했습니다(1:1로 잘릴 수 있음): {e.__class__.__name__}")

            dialog = page.locator('div[role="dialog"]').last
            _click_button(dialog, "다음", "Next")
            _pause(1.5, 2.5)
            _click_button(dialog, "다음", "Next")
            _pause(1.5, 2.5)

            log("  글 넣는 중")
            box = page.locator(
                'div[aria-label="문구를 입력하세요..."], div[aria-label="Write a caption..."], '
                'div[role="textbox"][contenteditable="true"]'
            ).first
            box.click()
            _pause(0.5, 1)
            lines = caption.split("\n")
            for i, line in enumerate(lines):
                if line:
                    page.keyboard.insert_text(line)
                if i < len(lines) - 1:
                    page.keyboard.press("Shift+Enter")
            _pause(1, 2)

            shot = SHOT_DIR / f"ig-before-share-{stamp}.png"
            page.screenshot(path=str(shot))
            log(f"  공유 직전 화면 저장: {shot}")

            if not share:
                log(f"  공유는 누르지 않았습니다. 창에서 확인 후 직접 '공유하기'를 눌러 주세요. ({keep_open_seconds // 60}분 뒤 창이 닫힙니다)")
                end = time.time() + keep_open_seconds
                shared_msg = page.get_by_text(_any_text("게시물이 공유되었습니다.", "게시물이 공유되었습니다",
                                                        "Your post has been shared.", "Your post has been shared"))
                while time.time() < end and ctx.pages:
                    if stop is not None and stop():
                        log("  '끝내기'를 눌러 창을 닫습니다.")
                        break
                    try:
                        if shared_msg.count():
                            log("  직접 공유된 것을 확인했습니다. 창을 닫습니다.")
                            return {"shared": True, "screenshot": str(shot)}
                    except Exception:
                        break  # 창이 닫힘
                    time.sleep(1)
                return {"shared": False, "screenshot": str(shot)}

            log("  공유하기 누르는 중")
            _click_button(dialog, "공유하기", "Share")
            page.get_by_text(_any_text("게시물이 공유되었습니다.", "게시물이 공유되었습니다", "Your post has been shared.", "Your post has been shared"))\
                .first.wait_for(timeout=180000)
            _pause(1, 2)
            done = SHOT_DIR / f"ig-shared-{stamp}.png"
            page.screenshot(path=str(done))
            log("  공유 완료")
            return {"shared": True, "screenshot": str(done)}
        except Exception:
            err = SHOT_DIR / f"ig-error-{stamp}.png"
            try:
                page.screenshot(path=str(err))
                log(f"  ! 오류 화면 저장: {err}")
            except Exception:
                pass
            raise
        finally:
            try:
                ctx.close()
            except Exception:
                pass
