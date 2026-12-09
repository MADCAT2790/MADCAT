"""인스타그램 공식 API(Instagram Login 방식)로 사진 + 글 게시.

필요한 것
- 인스타 계정이 프로페셔널(크리에이터 또는 비즈니스) 계정일 것
- Meta 개발자 앱에서 만든 Instagram 사용자 액세스 토큰(장기, 60일) → `snspost ig setup`
- 사진이 인터넷 공개 주소에 있어야 함(메타 서버가 가져감).
  기본은 cloudflared 임시 터널로 이 PC의 사진을 게시하는 몇 분 동안만 공개하고 바로 닫는다.
"""

from __future__ import annotations

import hashlib
import http.server
import os
import re
import secrets as pysecrets
import shutil
import subprocess
import sys
import threading
import time
from functools import partial
from pathlib import Path

import requests

from . import secrets

GRAPH = "https://graph.instagram.com/v24.0"
HOME = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost"))
PREPARED = HOME / "prepared"
MAX_IMAGES = 10            # API 캐러셀 최대 10장
MIN_RATIO, MAX_RATIO = 4 / 5, 1.91  # 가로/세로 비율 허용 범위
MAX_WIDTH = 1440


# ---------------- 사진 준비(JPEG, 비율 맞추기) ----------------
def prepare_images(images: list[Path], fit: str = "pad", color: str = "white") -> tuple[Path, list[Path], list[str]]:
    """원본은 건드리지 않고 ~/.snspost/prepared/<해시>/ 에 올릴 JPEG를 만든다.
    캐러셀은 모든 사진이 첫 사진 비율로 잘리므로, 전부 같은 비율로 맞춘다.
    fit=pad: 여백을 붙여 사진 전체를 살림 / crop: 가운데를 잘라냄."""
    from PIL import Image, ImageOps

    opened = [ImageOps.exif_transpose(Image.open(p)) for p in images]
    ratios = [im.width / im.height for im in opened]
    target = min(max(ratios[0], MIN_RATIO), MAX_RATIO)
    if len(images) > 1:
        # 세로 사진이 하나라도 있으면 4:5, 모두 가로면 첫 사진 비율(최대 1.91)
        target = MIN_RATIO if min(ratios) < 1 else min(max(ratios[0], 1.0), MAX_RATIO)

    h = hashlib.sha256(f"{fit}{color}{target}".encode())
    for p in images:
        h.update(p.name.encode())
        h.update(str(p.stat().st_mtime_ns).encode())
    out_dir = PREPARED / h.hexdigest()[:12]
    notes: list[str] = []
    outs: list[Path] = []
    out_dir.mkdir(parents=True, exist_ok=True)
    for i, (p, im) in enumerate(zip(images, opened), 1):
        icc = im.info.get("icc_profile")
        im = im.convert("RGB")
        r = im.width / im.height
        note = "그대로"
        if abs(r - target) > 0.01:
            if fit == "crop":
                if r > target:
                    w = int(im.height * target)
                    x = (im.width - w) // 2
                    im = im.crop((x, 0, x + w, im.height))
                else:
                    hgt = int(im.width / target)
                    y = (im.height - hgt) // 2
                    im = im.crop((0, y, im.width, y + hgt))
                note = "가운데 자름"
            else:
                if r > target:
                    canvas = Image.new("RGB", (im.width, int(im.width / target)), color)
                else:
                    canvas = Image.new("RGB", (int(im.height * target), im.height), color)
                canvas.paste(im, ((canvas.width - im.width) // 2, (canvas.height - im.height) // 2))
                im = canvas
                note = "여백 추가"
        if im.width > MAX_WIDTH:
            im = im.resize((MAX_WIDTH, round(im.height * MAX_WIDTH / im.width)), Image.LANCZOS)
        out = out_dir / f"{i:02d}.jpg"
        im.save(out, "JPEG", quality=92, icc_profile=icc, optimize=True)
        outs.append(out)
        notes.append(f"{p.name} → {out.name} {im.width}x{im.height} ({note})")
    ratio_txt = "4:5" if abs(target - 0.8) < 0.01 else f"{target:.2f}:1"
    notes.insert(0, f"비율 {ratio_txt}로 맞춤({'여백' if fit == 'pad' else '자르기'})")
    return out_dir, outs, notes


# ---------------- 임시 공개 주소 ----------------
class _QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def list_directory(self, path):  # 폴더 목록은 보여주지 않는다
        self.send_error(404)
        return None


class TempPublicHost:
    """사진 폴더를 무작위 경로로 잠깐 공개한다. with 블록이 끝나면 바로 닫힌다."""

    def __init__(self, directory: Path, base_url: str | None = None, log=print):
        self.directory = directory
        self.base_url = base_url
        self.log = log
        self.proc = None
        self.httpd = None

    def __enter__(self):
        if self.base_url:
            return self
        exe = shutil.which("cloudflared")
        if not exe:
            how = "brew install cloudflared" if sys.platform == "darwin" else "winget install --id Cloudflare.cloudflared"
            raise RuntimeError(f"cloudflared 가 없습니다. 설치: {how} "
                               "(또는 --image-base-url 로 직접 올린 사진 주소를 주세요)")
        token = pysecrets.token_urlsafe(16)
        serve_root = self.directory.parent / f".serve-{token}"
        serve_root.mkdir()
        shutil.copytree(self.directory, serve_root / token)
        self._serve_root = serve_root
        handler = partial(_QuietHandler, directory=str(serve_root))
        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.log("  임시 공개 주소 여는 중(cloudflared)")
        self.proc = subprocess.Popen([exe, "tunnel", "--no-autoupdate", "--url", f"http://127.0.0.1:{port}"],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
        url = None
        end = time.time() + 60
        while time.time() < end and url is None:
            line = self.proc.stdout.readline()
            m = re.search(r"https://[a-z0-9-]+\.trycloudflare\.com", line or "")
            if m:
                url = m.group(0)
        if not url:
            self.__exit__(None, None, None)
            raise RuntimeError("cloudflared 임시 주소를 받지 못했습니다.")
        threading.Thread(target=lambda: [None for _ in self.proc.stdout], daemon=True).start()
        self.base_url = f"{url}/{token}"
        # 주소가 실제로 열릴 때까지 기다림
        first = sorted(self.directory.glob("*.jpg"))[0].name
        for _ in range(30):
            try:
                if requests.get(f"{self.base_url}/{first}", timeout=10).status_code == 200:
                    break
            except requests.RequestException:
                pass
            time.sleep(2)
        return self

    def url(self, path: Path) -> str:
        return f"{self.base_url.rstrip('/')}/{path.name}"

    def __exit__(self, *exc):
        if self.proc:
            self.proc.terminate()
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
            self.log("  임시 공개 주소 닫음")
        if self.httpd:
            self.httpd.shutdown()
        if getattr(self, "_serve_root", None):
            shutil.rmtree(self._serve_root, ignore_errors=True)
        return False


# ---------------- API ----------------
def _token() -> str:
    t = secrets.get("instagram", "access_token")
    if not t:
        raise RuntimeError("인스타 토큰이 없습니다. 먼저 `snspost ig setup` 을 실행해 주세요.")
    return t


def _check(resp, what: str) -> dict:
    try:
        body = resp.json()
    except ValueError:
        body = {"raw": resp.text[:500]}
    if resp.status_code >= 300 or "error" in body:
        err = body.get("error", body)
        raise RuntimeError(f"{what} 실패 (HTTP {resp.status_code}): {err}")
    return body


def whoami(token: str | None = None) -> dict:
    t = token or _token()
    return _check(requests.get(f"{GRAPH}/me", params={"fields": "user_id,username,account_type", "access_token": t}, timeout=30), "계정 확인")


def refresh_token() -> dict:
    body = _check(requests.get("https://graph.instagram.com/refresh_access_token",
                               params={"grant_type": "ig_refresh_token", "access_token": _token()}, timeout=30), "토큰 갱신")
    secrets.set("instagram", "access_token", body["access_token"])
    return body


def publishing_limit(user_id: str) -> dict:
    return _check(requests.get(f"{GRAPH}/{user_id}/content_publishing_limit",
                               params={"fields": "quota_usage,config", "access_token": _token()}, timeout=30), "게시 한도 확인")


def _wait_ready(container_id: str, log) -> None:
    for _ in range(30):
        body = _check(requests.get(f"{GRAPH}/{container_id}", params={"fields": "status_code,status", "access_token": _token()}, timeout=30), "상태 확인")
        st = body.get("status_code")
        if st == "FINISHED":
            return
        if st in ("ERROR", "EXPIRED"):
            raise RuntimeError(f"인스타가 사진 처리를 실패했습니다: {body}")
        time.sleep(10)
    raise RuntimeError("인스타 사진 처리가 5분 안에 끝나지 않았습니다.")


def post(prepared: list[Path], caption: str, image_base_url: str | None = None, log=print) -> dict:
    me = whoami()
    uid = me["user_id"] if "user_id" in me else me["id"]
    t = _token()
    with TempPublicHost(prepared[0].parent, image_base_url, log) as host:
        if len(prepared) == 1:
            log("  사진 등록 중")
            cid = _check(requests.post(f"{GRAPH}/{uid}/media", data={
                "image_url": host.url(prepared[0]), "caption": caption, "access_token": t}, timeout=120), "사진 등록")["id"]
        else:
            children = []
            for p in prepared:
                log(f"  사진 등록 중: {p.name}")
                children.append(_check(requests.post(f"{GRAPH}/{uid}/media", data={
                    "image_url": host.url(p), "is_carousel_item": "true", "access_token": t}, timeout=120), f"사진 등록({p.name})")["id"])
            for c in children:
                _wait_ready(c, log)
            log("  여러 장 게시물 묶는 중")
            cid = _check(requests.post(f"{GRAPH}/{uid}/media", data={
                "media_type": "CAROUSEL", "children": ",".join(children), "caption": caption, "access_token": t}, timeout=120), "묶음 만들기")["id"]
        _wait_ready(cid, log)
        log("  게시 중")
        media_id = _check(requests.post(f"{GRAPH}/{uid}/media_publish", data={"creation_id": cid, "access_token": t}, timeout=120), "게시")["id"]
    link = None
    try:
        link = _check(requests.get(f"{GRAPH}/{media_id}", params={"fields": "permalink", "access_token": t}, timeout=30), "링크 확인").get("permalink")
    except (RuntimeError, requests.RequestException):  # 게시는 이미 성공. 링크 조회 실패는 무시
        pass
    return {"media_id": media_id, "url": link, "username": me.get("username")}
