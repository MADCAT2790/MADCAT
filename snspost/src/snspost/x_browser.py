"""X 웹을 snspost 전용 브라우저 프로필로 조작해서 사진 + 글을 올린다(API 비용 없음).

- 로그인은 `snspost x browser-login` 으로 뜬 창에서 사용자가 직접 한다.
- 사진 4장 초과분은 같은 작성 창에서 '+'로 이어 붙여 타래(답글)로 한 번에 올린다.
- X 화면이 바뀌면 여기 data-testid 선택자만 고치면 된다.
"""

from __future__ import annotations

import time
from pathlib import Path

from .instagram import SHOT_DIR, _page, _pause, launch
from .x_api import split_images

COMPOSE = "https://x.com/compose/post"


def is_logged_in(page) -> bool:
    page.goto("https://x.com/home", wait_until="domcontentloaded")
    _pause(3, 5)
    if "/login" in page.url or "/i/flow" in page.url:
        return False
    return page.locator('[data-testid="SideNav_NewTweet_Button"], [data-testid="AppTabBar_Home_Link"]').count() > 0


def login(browser: str = "auto", wait_seconds: int = 600, log=print) -> bool:
    from playwright.sync_api import sync_playwright

    with sync_playwright() as p:
        ctx = launch(p, browser)
        page = _page(ctx)
        if is_logged_in(page):
            log("이미 로그인되어 있습니다.")
            ctx.close()
            return True
        page.goto("https://x.com/login")
        log("열린 창에서 X에 직접 로그인해 주세요. 로그인되면 자동으로 닫힙니다.")
        end = time.time() + wait_seconds
        while time.time() < end:
            time.sleep(5)
            try:
                if page.locator('[data-testid="SideNav_NewTweet_Button"], [data-testid="AppTabBar_Home_Link"]').count():
                    log("로그인 확인됐습니다.")
                    _pause(2, 3)
                    ctx.close()
                    return True
            except Exception:
                pass
        log("시간 안에 로그인을 확인하지 못했습니다.")
        ctx.close()
        return False


def _type(page, text: str) -> None:
    lines = text.split("\n")
    for i, line in enumerate(lines):
        if line:
            page.keyboard.insert_text(line)
            _pause(0.2, 0.5)
        if i < len(lines) - 1:
            page.keyboard.press("Enter")


def _wait_media(page, timeout: float = 120) -> None:
    """사진 업로드가 끝나 게시 버튼이 켜질 때까지 기다린다."""
    end = time.time() + timeout
    btn = page.locator('[data-testid="tweetButton"]').first
    while time.time() < end:
        if btn.count() and btn.get_attribute("aria-disabled") != "true" and btn.is_enabled():
            return
        time.sleep(1)
    raise RuntimeError("사진 업로드가 끝나지 않아 게시 버튼이 켜지지 않았습니다.")


def post(images: list[Path], text: str, reply_text: str = "", browser: str = "auto",
         share: bool = True, keep_open_seconds: int = 900, log=print) -> dict:
    from playwright.sync_api import sync_playwright

    SHOT_DIR.mkdir(parents=True, exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    groups = split_images(images)
    with sync_playwright() as p:
        ctx = launch(p, browser)
        page = _page(ctx)
        try:
            if not is_logged_in(page):
                raise RuntimeError("X에 로그인되어 있지 않습니다. `snspost x browser-login` 을 먼저 해 주세요.")
            page.goto(COMPOSE, wait_until="domcontentloaded")
            _pause(2, 3)
            for i, group in enumerate(groups):
                if i > 0:
                    page.locator('[data-testid="addButton"]').first.click()
                    _pause(1, 2)
                box = page.locator(f'[data-testid="tweetTextarea_{i}"]').first
                box.click()
                _pause(0.5, 1)
                body = text if i == 0 else reply_text
                if body:
                    log(f"  {'본 게시물' if i == 0 else f'답글 {i}'} 글 넣는 중")
                    _type(page, body)
                log(f"  사진 {len(group)}장 넣는 중")
                # 파일 입력은 현재 선택된(포커스된) 칸에 붙는다
                page.locator('input[data-testid="fileInput"]').first.set_input_files([str(x) for x in group])
                _pause(2, 4)
                _wait_media(page)
            _pause(1, 2)

            shot = SHOT_DIR / f"x-before-post-{stamp}.png"
            page.screenshot(path=str(shot))
            log(f"  게시 직전 화면 저장: {shot}")
            if not share:
                log(f"  게시 버튼은 누르지 않았습니다. 창에서 확인 후 직접 '게시하기'를 눌러 주세요. ({keep_open_seconds // 60}분 뒤 창이 닫힙니다)")
                end = time.time() + keep_open_seconds
                while time.time() < end and ctx.pages:
                    time.sleep(3)
                return {"shared": False, "screenshot": str(shot)}

            log("  게시 버튼 누르는 중")
            page.locator('[data-testid="tweetButton"]').first.click()
            # 작성 창이 닫히거나 '전송됨' 알림이 뜰 때까지
            end = time.time() + 120
            url = None
            while time.time() < end:
                link = page.locator('[data-testid="toast"] a[href*="/status/"]')
                if link.count():
                    url = "https://x.com" + link.first.get_attribute("href")
                    break
                if not page.locator('[data-testid="tweetTextarea_0"]').count():
                    break
                time.sleep(1)
            else:
                raise RuntimeError("게시가 끝났는지 확인하지 못했습니다. X에서 직접 확인해 주세요.")
            _pause(1, 2)
            done = SHOT_DIR / f"x-posted-{stamp}.png"
            page.screenshot(path=str(done))
            log("  게시 완료" + (f": {url}" if url else ""))
            return {"shared": True, "url": url, "screenshot": str(done)}
        except Exception:
            err = SHOT_DIR / f"x-error-{stamp}.png"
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
