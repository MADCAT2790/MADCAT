"""snspost 화면 앱: 이 PC 안에서만 열리는 작은 웹 서버 + 엣지 앱 창.

- 127.0.0.1 에만 열고, 실행할 때마다 바뀌는 비밀 토큰이 있어야 응답한다.
- 화면(앱 창)이 닫히면 서버도 스스로 끝난다.
"""

from __future__ import annotations

import io
import json
import os
import secrets as pysecrets
import shutil
import subprocess
import sys
import threading
import time
import urllib.parse
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib import resources
from pathlib import Path

from . import dm, instagram, instagram_api, x_api
from .post_folder import PostFolder

HOME = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost"))
SETTINGS = HOME / "gui.json"
DEFAULT_ROOT = Path(r"H:\사진 및 영상\SNS 업로드")  # 대준님 결정(2026-12-09): 게시물 폴더는 여기에 행사별로
IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp"}
NAMES = {"x": "X", "instagram": "인스타"}


def _load() -> dict:
    try:
        return json.loads(SETTINGS.read_text(encoding="utf-8"))
    except Exception:
        return {}


def _save(d: dict) -> None:
    HOME.mkdir(parents=True, exist_ok=True)
    SETTINGS.write_text(json.dumps(d, ensure_ascii=False, indent=2), encoding="utf-8")


def _is_post_folder(p: Path) -> bool:
    try:
        files = list(p.iterdir())
    except OSError:
        return False
    return any(f.suffix.lower() in IMAGE_EXTS for f in files) and any(f.suffix.lower() == ".txt" for f in files)


class State:
    def __init__(self):
        self.settings = _load()
        self.lock = threading.Lock()
        self.job: dict = {"running": False, "log": [], "result": None}
        self.stop = threading.Event()
        self.last_ping = time.time()
        self.closing = 0.0

    @property
    def root(self) -> Path | None:
        r = self.settings.get("root")
        if r and Path(r).is_dir():
            return Path(r)
        return DEFAULT_ROOT if DEFAULT_ROOT.is_dir() else None

    def allowed(self, path: Path) -> bool:
        path = path.resolve()
        roots = [instagram_api.PREPARED.resolve()]
        if self.root:
            roots.append(self.root.resolve())
        return any(path == r or r in path.parents for r in roots)

    def log(self, msg: str) -> None:
        with self.lock:
            self.job["log"].append(str(msg))


STATE = State()


# ---------------- 데이터 ----------------
def list_posts() -> dict:
    root = STATE.root
    if not root:
        return {"root": None, "posts": []}
    # 상위 폴더 바로 아래 게시물, 또는 행사 폴더 한 단계 더 아래 게시물까지 보여 준다
    found: list[tuple[str, Path]] = []
    if _is_post_folder(root):
        found.append(("", root))
    for d in sorted(root.iterdir()):
        if not d.is_dir():
            continue
        if _is_post_folder(d):
            found.append(("", d))
        else:
            for sub in sorted(d.iterdir()):
                if sub.is_dir() and _is_post_folder(sub):
                    found.append((d.name, sub))
    found.sort(key=lambda gp: (gp[0] != "", gp[0], gp[1].name))
    posts = []
    for group, p in found:
        posted = {}
        for plat in ("x", "instagram"):
            posted[plat] = bool(PostFolder(path=p.resolve(), platform=plat).already_posted())
        n = sum(1 for f in p.iterdir() if f.suffix.lower() in IMAGE_EXTS)
        posts.append({"name": p.name, "group": group, "path": str(p), "images": n, "posted": posted})
    return {"root": str(root), "posts": posts}


def _ig_original_ratio(p: Path) -> str:
    """인스타 '원본' 비율: 세로는 4:5, 가로는 1.91:1 까지만 허용된다."""
    from PIL import Image, ImageOps
    with Image.open(p) as im:
        w, h = ImageOps.exif_transpose(im).size
    r = min(max(w / h, 0.8), 1.91)
    return f"{r:.4f}/1"


def post_detail(path: str, plat: str, fit: str = "original", reply: str = "") -> dict:
    try:
        folder = PostFolder.load(path, plat)
    except Exception as e:
        return {"ok": False, "error": str(e)}
    problems, notes = [], []
    images = []
    first_ratio = None
    if plat == "x":
        groups = x_api.split_images(folder.images)
        for gi, g in enumerate(groups):
            for p in g:
                images.append({"path": str(p), "name": p.name, "group": gi})
        n = x_api.weighted_length(folder.text)
        count = {"n": n, "max": x_api.MAX_WEIGHT, "note": "한글·일본어·이모지는 2자로 셉니다"}
        if n > x_api.MAX_WEIGHT:
            problems.append(f"글이 {n - x_api.MAX_WEIGHT}자 넘칩니다")
        if len(groups) > 1:
            notes.append(f"사진 {len(folder.images)}장이라 {x_api.MAX_IMAGES}장씩 나눠 답글 {len(groups) - 1}개로 이어 올립니다")
            rn = x_api.weighted_length(reply)
            if rn > x_api.MAX_WEIGHT:
                problems.append("답글 글이 너무 깁니다")
        big = [p.name for p in folder.images if p.stat().st_size > x_api.MAX_IMAGE_BYTES]
        if big:
            notes.append(f"5MB 넘는 사진 {len(big)}장은 올릴 때만 줄입니다(원본 유지)")
        extra = f"reply:{reply}"
    else:
        if fit not in instagram.RATIOS:
            fit = "original"
        prepared = folder.images
        for p in prepared:
            images.append({"path": str(p), "name": p.name, "group": 0})
        first_ratio = _ig_original_ratio(prepared[0])
        notes.append("사진은 원본 그대로 올리고, 비율은 인스타 화면에서 고릅니다. 여러 장이면 첫 사진 비율로 모두 맞춰집니다."
                     if fit == "original" else f"인스타 화면에서 {fit} 비율로 맞춥니다(넘치는 부분은 잘림).")
        n = len(folder.text)
        count = {"n": n, "max": instagram.MAX_CAPTION, "note": ""}
        if n > instagram.MAX_CAPTION:
            problems.append("글이 너무 깁니다")
        if len(prepared) > instagram.MAX_IMAGES:
            problems.append(f"사진은 {instagram.MAX_IMAGES}장까지입니다")
        tags = folder.text.count("#")
        if tags > instagram.MAX_HASHTAGS:
            problems.append(f"해시태그가 {tags}개입니다(최대 {instagram.MAX_HASHTAGS})")
        extra = f"browser|{fit}"
    done = folder.already_posted()
    return {
        "ok": True, "platform": plat, "name": folder.path.name, "path": str(folder.path),
        "text": folder.text, "text_source": folder.text_source, "images": images,
        "count": count, "notes": notes, "problems": problems,
        "posted": [{"time": r.get("time"), "url": r.get("url"), "ids": r.get("ids") or []} for r in done],
        "code": folder.confirm_code(extra), "first_ratio": first_ratio,
    }


def thumbnail(path: str, width: int) -> bytes:
    from PIL import Image, ImageOps

    im = ImageOps.exif_transpose(Image.open(path))
    im.thumbnail((width, width * 2))
    if im.mode not in ("RGB", "L"):
        im = im.convert("RGB")
    buf = io.BytesIO()
    im.save(buf, "JPEG", quality=85)
    return buf.getvalue()


def publish(body: dict) -> dict:
    with STATE.lock:
        if STATE.job["running"]:
            return {"ok": False, "error": "다른 작업이 진행 중입니다."}
    plat, path = body["platform"], body["path"]
    fit, reply = body.get("fit", "original"), body.get("reply", "")
    detail = post_detail(path, plat, fit, reply)
    if not detail.get("ok"):
        return detail
    if detail["problems"]:
        return {"ok": False, "error": "문제가 있어 올리지 않습니다: " + ", ".join(detail["problems"])}
    if detail["code"] != body.get("code"):
        return {"ok": False, "error": "미리보기 뒤에 사진이나 글이 바뀌었습니다. 화면을 새로 보고 다시 눌러 주세요.", "changed": True}
    if detail["posted"] and not body.get("force"):
        return {"ok": False, "error": "이미 올린 게시물입니다.", "already": True}
    with STATE.lock:
        STATE.job = {"running": True, "log": [], "result": None, "stoppable": plat == "instagram" and bool(body.get("manual"))}
        STATE.stop.clear()
    threading.Thread(target=_run, args=(plat, path, fit, reply, bool(body.get("manual"))), daemon=True).start()
    return {"ok": True}


def _run(plat: str, path: str, fit: str, reply: str, manual: bool) -> None:
    folder = PostFolder.load(path, plat)
    result: dict
    try:
        if plat == "x":
            ids: list[str] = []
            try:
                x_api.post_thread(folder.images, folder.text, reply, log=STATE.log, ids=ids)
            finally:
                if ids:
                    folder.add_record({"via": "api", "ids": ids, "url": f"https://x.com/i/status/{ids[0]}",
                                       "complete": len(ids) == len(x_api.split_images(folder.images))})
            result = {"ok": True, "message": "X에 올렸습니다.", "url": f"https://x.com/i/status/{ids[0]}"}
        else:
            files = instagram.browser_files(folder.images)
            r = instagram.post(files, folder.text, share=not manual, log=STATE.log, stop=STATE.stop.is_set,
                               ratio=fit if fit in instagram.RATIOS else "original")
            if r.get("shared"):
                folder.add_record({"via": "browser", "screenshot": r["screenshot"]})
                result = {"ok": True, "message": "인스타에 공유했습니다."}
            elif STATE.stop.is_set():
                result = {"ok": True, "message": "창을 닫고 끝냈습니다.", "ask_mark": True}
            else:
                result = {"ok": True, "message": "공유 직전 화면을 닫았습니다.", "ask_mark": True}
    except Exception as e:
        STATE.log(f"오류: {e}")
        result = {"ok": False, "message": str(e)}
    with STATE.lock:
        STATE.job["running"] = False
        STATE.job["result"] = result


def _bg(fn) -> dict:
    with STATE.lock:
        if STATE.job["running"]:
            return {"ok": False, "error": "다른 작업이 진행 중입니다."}
        STATE.job = {"running": True, "log": [], "result": None}

    def run():
        try:
            result = fn()
        except Exception as e:
            STATE.log(f"오류: {e}")
            result = {"ok": False, "message": str(e)}
        with STATE.lock:
            STATE.job["running"] = False
            STATE.job["result"] = result
    threading.Thread(target=run, daemon=True).start()
    return {"ok": True}


def unmark(path: Path, plat: str, delete_x: bool) -> dict:
    folder = PostFolder(path=path.resolve(), platform=plat)
    if plat == "x" and delete_x:
        for r in folder.already_posted():
            for pid in r.get("ids") or []:
                try:
                    x_api.delete_post(pid)
                    STATE.log(f"  X 글 삭제: {pid}")
                except Exception as e:  # 이미 지운 글이면 넘어간다
                    STATE.log(f"  ! {pid} 삭제 못 함(이미 지웠을 수 있음): {e}")
    n = len(folder.remove_records())
    STATE.log(f"  올림 기록 {n}개 지움")
    return {"ok": True, "message": "기록을 지웠습니다. 이제 다시 올릴 수 있습니다."}


def x_check() -> dict:
    me = x_api.whoami()
    return {"ok": True, "message": f"X 연결됨: @{me.get('username')}"}


def ig_login() -> dict:
    ok = instagram.login(log=STATE.log)
    return {"ok": ok, "message": "인스타 로그인되어 있습니다." if ok else "로그인을 확인하지 못했습니다."}


# ---------------- DM(글만) ----------------
def dm_detail() -> dict:
    path = STATE.settings.get("dm_list")
    if not path:
        return {"ok": True, "path": None}
    try:
        c = dm.check(path)
    except Exception as e:
        return {"ok": False, "path": path, "error": str(e)}
    rows = [{k: r.get(k, "") for k in ("idx", "name", "username", "display", "text", "status", "note")} for r in c["rows"]]
    return {"ok": True, "path": path, "rows": rows, "count": len(c["send"]), "cost": c["cost"],
            "code": c["code"], "problems": c["problems"]}


def dm_send(body: dict) -> dict:
    path = STATE.settings.get("dm_list")
    if not path:
        return {"ok": False, "error": "목록 파일을 먼저 골라 주세요."}
    c = dm.check(path)
    if c["problems"]:
        return {"ok": False, "error": "문제가 있어 보내지 않습니다: " + ", ".join(c["problems"])}
    if not c["send"]:
        return {"ok": False, "error": "보낼 사람이 없습니다(모두 이미 보냄)."}
    if c["code"] != body.get("code"):
        return {"ok": False, "error": "화면을 본 뒤에 목록이 바뀌었습니다. 새로 보고 다시 눌러 주세요.", "changed": True}

    def run():
        STATE.log(f"{len(c['send'])}명에게 보냅니다.")
        ok, failed = dm.send_all(c["send"], log=STATE.log)
        msg = f"{ok}명에게 보냈습니다." + (f" 못 보냄 {len(failed)}명: {', '.join(failed)}" if failed else "")
        return {"ok": not failed, "message": msg}
    return _bg(run)


def pick_dm_list() -> str | None:
    code = ("import tkinter as tk; from tkinter import filedialog; r=tk.Tk(); r.withdraw(); "
            "r.attributes('-topmost', True); "
            "print(filedialog.askopenfilename(title='DM 목록 CSV를 고르세요 (열: 이름, 아이디, 문구)', "
            "filetypes=[('CSV', '*.csv'), ('모든 파일', '*.*')]) or '')")
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, encoding="utf-8")
    return out.stdout.strip() or None


def pick_root() -> str | None:
    code = ("import tkinter as tk; from tkinter import filedialog; r=tk.Tk(); r.withdraw(); "
            "r.attributes('-topmost', True); "
            "print(filedialog.askdirectory(title='게시물 폴더들이 들어 있는 폴더를 고르세요') or '')")
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, encoding="utf-8")
    p = out.stdout.strip()
    return p or None


# ---------------- 서버 ----------------
TOKEN = pysecrets.token_urlsafe(16)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code: int, body: bytes, ctype: str) -> None:
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def _json(self, obj, code: int = 200) -> None:
        self._send(code, json.dumps(obj, ensure_ascii=False).encode(), "application/json; charset=utf-8")

    def _auth(self, q: dict) -> bool:
        if q.get("t", [""])[0] == TOKEN or self.headers.get("X-Token") == TOKEN:
            return True
        self._send(403, b"forbidden", "text/plain")
        return False

    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(u.query)
        if u.path == "/favicon.ico":
            self._send(200, resources.files("snspost").joinpath("icon.ico").read_bytes(), "image/x-icon")
            return
        if not self._auth(q):
            return
        STATE.last_ping = time.time()
        if u.path == "/":
            html = resources.files("snspost").joinpath("app.html").read_text(encoding="utf-8")
            self._send(200, html.replace("__TOKEN__", TOKEN).encode(), "text/html; charset=utf-8")
        elif u.path == "/api/posts":
            self._json(list_posts())
        elif u.path == "/api/post":
            self._json(post_detail(q["path"][0], q["platform"][0], q.get("fit", ["original"])[0], q.get("reply", [""])[0]))
        elif u.path == "/api/dm":
            self._json(dm_detail())
        elif u.path == "/api/credits":
            try:
                self._json({"ok": True, **x_api.credits()})
            except Exception as e:
                self._json({"ok": False, "error": str(e)})
        elif u.path == "/api/job":
            with STATE.lock:
                self._json(dict(STATE.job))
        elif u.path == "/img":
            p = Path(q["path"][0])
            if not STATE.allowed(p) or p.suffix.lower() not in IMAGE_EXTS:
                self._send(403, b"forbidden", "text/plain")
                return
            self._send(200, thumbnail(str(p), int(q.get("w", ["600"])[0])), "image/jpeg")
        else:
            self._send(404, b"not found", "text/plain")

    def do_POST(self):
        u = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(u.query)
        if not self._auth(q):
            return
        n = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(n) or b"{}")
        if u.path == "/api/bye":
            STATE.closing = time.time()
            self._json({"ok": True})
            return
        if u.path == "/api/pick-root":
            p = pick_root()
            if p:
                STATE.settings["root"] = p
                _save(STATE.settings)
            self._json(list_posts())
        elif u.path == "/api/dm-pick":
            p = pick_dm_list()
            if p:
                STATE.settings["dm_list"] = p
                _save(STATE.settings)
            self._json(dm_detail())
        elif u.path == "/api/dm-edit":
            p = STATE.settings.get("dm_list")
            try:
                dm.set_text(p, int(body["idx"]), str(body["text"]))
                self._json(dm_detail())
            except Exception as e:
                self._json({"ok": False, "path": p, "error": f"문구를 저장하지 못했습니다: {e}"})
        elif u.path == "/api/dm-remove":
            p = STATE.settings.get("dm_list")
            try:
                dm.remove_row(p, int(body["idx"]))
                self._json(dm_detail())
            except Exception as e:
                self._json({"ok": False, "path": p, "error": f"빼지 못했습니다: {e}"})
        elif u.path == "/api/dm-send":
            self._json(dm_send(body))
        elif u.path == "/api/dm-open":
            p = STATE.settings.get("dm_list")
            if p and sys.platform == "win32":
                subprocess.Popen(["notepad.exe", p])
            self._json({"ok": True})
        elif u.path == "/api/publish":
            self._json(publish(body))
        elif u.path == "/api/open-text":
            folder = PostFolder.load(body["path"], body["platform"])
            f = folder.path / folder.text_source.split(" [")[0]
            if sys.platform == "win32":
                subprocess.Popen(["notepad.exe", str(f)])
            self._json({"ok": True})
        elif u.path == "/api/open-folder":
            p = Path(body["path"])
            if STATE.allowed(p) and sys.platform == "win32":
                subprocess.Popen(["explorer", str(p)])
            self._json({"ok": True})
        elif u.path == "/api/job-stop":
            STATE.stop.set()
            self._json({"ok": True})
        elif u.path == "/api/mark-posted":
            p = Path(body["path"])
            if not STATE.allowed(p) or body.get("platform") not in ("x", "instagram"):
                self._json({"ok": False, "error": "허용되지 않은 폴더입니다."})
            else:
                PostFolder.load(str(p), body["platform"]).add_record({"via": "manual"})
                self._json({"ok": True})
        elif u.path == "/api/unmark":
            p = Path(body["path"])
            if not STATE.allowed(p) or body.get("platform") not in ("x", "instagram"):
                self._json({"ok": False, "error": "허용되지 않은 폴더입니다."})
            else:
                self._json(_bg(lambda: unmark(p, body["platform"], bool(body.get("delete_x")))))
        elif u.path == "/api/x-check":
            self._json(_bg(x_check))
        elif u.path == "/api/ig-login":
            self._json(_bg(ig_login))
        else:
            self._send(404, b"not found", "text/plain")


def _open_window(url: str) -> None:
    """엣지 '앱' 창(주소창 없는 창)으로 연다. 없으면 기본 브라우저."""
    if sys.platform == "win32":
        for exe in (shutil.which("msedge"),
                    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"):
            if exe and Path(exe).is_file():
                prof = HOME / "app-window"
                subprocess.Popen([exe, f"--app={url}", f"--user-data-dir={prof}", "--window-size=1400,900",
                                  "--no-first-run", "--no-default-browser-check"])
                return
    webbrowser.open(url)


def main(open_window: bool = True, port: int = 0) -> None:
    srv = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    url = f"http://127.0.0.1:{srv.server_address[1]}/?t={TOKEN}"
    print(f"snspost 앱: {url}")
    if open_window:
        _open_window(url)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    # 화면이 1분 넘게 신호를 안 보내고, 작업도 없으면 끝낸다
    while True:
        time.sleep(2)
        with STATE.lock:
            busy = STATE.job["running"]
        idle = time.time() - STATE.last_ping
        # 창을 닫으면(bye) 몇 초 안에, 신호가 끊기면 40초 뒤에 끝낸다(재설치할 때 파일이 잠기지 않게)
        if not busy and ((STATE.closing and STATE.closing >= STATE.last_ping and idle > 3) or idle > 40):
            break
    srv.shutdown()


if __name__ == "__main__":
    main()
