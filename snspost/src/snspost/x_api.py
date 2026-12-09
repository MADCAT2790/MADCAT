"""X(트위터) 공식 API로 사진 + 글 게시. OAuth 1.0a 사용자 토큰(본인 계정 1개용)."""

from __future__ import annotations

import io
import unicodedata
from pathlib import Path

from . import secrets

API = "https://api.x.com/2"
MAX_IMAGES = 20                # docs.x.com media best practices(2026-11 변경): 한 게시물 사진 20장
MAX_IMAGE_BYTES = 5 * 1024 * 1024  # 사진 5MB
MAX_WEIGHT = 280               # 일반 계정 기준(가중 글자 수)
KEYS = ["client_id", "client_secret"]
KEY_LABELS = {
    "client_id": "Client ID (OAuth 2.0)",
    "client_secret": "Client Secret (OAuth 2.0, 없으면 그냥 Enter)",
}
ALL_STORED = KEYS + ["access_token2", "refresh_token", "expires_at", "scope"]


# ---- 글자 수(트위터 규칙 근사: 라틴·기호 1, 한글·일본어·이모지 2, 링크 23) ----
def _char_weight(ch: str) -> int:
    cp = ord(ch)
    if 0 <= cp <= 4351 or 8192 <= cp <= 8205 or 8208 <= cp <= 8223 or 8242 <= cp <= 8247:
        return 1
    return 2


def weighted_length(text: str) -> int:
    import re

    text = unicodedata.normalize("NFC", text)
    total = 0
    url_re = re.compile(r"https?://\S+")
    pos = 0
    for m in url_re.finditer(text):
        total += sum(_char_weight(c) for c in text[pos:m.start()]) + 23
        pos = m.end()
    total += sum(_char_weight(c) for c in text[pos:])
    return total


def split_images(images: list[Path]) -> list[list[Path]]:
    """MAX_IMAGES장씩 나눈다. 첫 묶음은 본 게시물, 나머지는 답글(타래)."""
    return [images[i:i + MAX_IMAGES] for i in range(0, len(images), MAX_IMAGES)]


def prepare_image(path: Path) -> tuple[bytes, str, str]:
    """5MB 넘으면 원본은 그대로 두고 메모리에서만 줄인다. (바이트, 파일명, 설명)"""
    data = path.read_bytes()
    if len(data) <= MAX_IMAGE_BYTES:
        return data, path.name, f"{len(data) / 1048576:.1f}MB"
    from PIL import Image, ImageOps

    img = ImageOps.exif_transpose(Image.open(path))
    icc = img.info.get("icc_profile")
    if img.mode not in ("RGB", "L"):
        img = img.convert("RGB")
    quality, scale = 92, 1.0
    while True:
        w, h = int(img.width * scale), int(img.height * scale)
        im = img if scale == 1.0 else img.resize((w, h), Image.LANCZOS)
        buf = io.BytesIO()
        im.save(buf, "JPEG", quality=quality, icc_profile=icc, optimize=True)
        out = buf.getvalue()
        if len(out) <= MAX_IMAGE_BYTES:
            return out, path.stem + ".jpg", f"{len(data) / 1048576:.1f}MB → {len(out) / 1048576:.1f}MB ({w}x{h}, 화질 {quality})"
        if quality > 85:
            quality -= 3
        else:
            scale *= 0.9


# ---- 인증: OAuth 2.0 (PKCE). 2026-12-01 이후 만든 앱은 OAuth 1.0a를 못 쓴다 ----
AUTHORIZE_URL = "https://x.com/i/oauth2/authorize"
TOKEN_URL = f"{API}/oauth2/token"
REDIRECT_URI = "http://127.0.0.1:8765/callback"
SCOPES = "tweet.read tweet.write users.read media.write dm.read dm.write offline.access"


def _basic_auth():
    cid, csec = secrets.get("x", "client_id"), secrets.get("x", "client_secret")
    if not cid:
        raise RuntimeError("X Client ID가 없습니다. 먼저 `snspost x setup` 을 실행해 주세요.")
    return cid, csec


def _save_tokens(body: dict) -> None:
    import time as _t

    secrets.set("x", "access_token2", body["access_token"])
    if body.get("refresh_token"):
        secrets.set("x", "refresh_token", body["refresh_token"])
    secrets.set("x", "expires_at", str(int(_t.time()) + int(body.get("expires_in", 7200)) - 60))


def _token_request(data: dict) -> dict:
    import requests

    cid, csec = _basic_auth()
    if csec:
        resp = requests.post(TOKEN_URL, data=data, auth=(cid, csec), timeout=30)
    else:
        resp = requests.post(TOKEN_URL, data={**data, "client_id": cid}, timeout=30)
    return _check(resp, "X 토큰 발급")


def login(redirect_uri: str = REDIRECT_URI, log=print) -> None:
    """브라우저로 X 승인 화면을 열고, 이 PC로 돌아온 코드로 토큰을 받는다."""
    import base64
    import hashlib
    import http.server
    import secrets as pysecrets
    import urllib.parse
    import webbrowser

    cid, _ = _basic_auth()
    verifier = pysecrets.token_urlsafe(64)[:96]
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    state = pysecrets.token_urlsafe(16)
    url = AUTHORIZE_URL + "?" + urllib.parse.urlencode({
        "response_type": "code", "client_id": cid, "redirect_uri": redirect_uri, "scope": SCOPES,
        "state": state, "code_challenge": challenge, "code_challenge_method": "S256",
    }, quote_via=urllib.parse.quote)
    parsed = urllib.parse.urlparse(redirect_uri)
    result: dict = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            q = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
            if urllib.parse.urlparse(self.path).path != parsed.path:
                self.send_error(404)
                return
            result.update({k: v[0] for k, v in q.items()})
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write("<h2>snspost: 승인 완료. 이 창은 닫으셔도 됩니다.</h2>".encode())

    srv = http.server.HTTPServer((parsed.hostname, parsed.port or 80), Handler)
    srv.timeout = 300
    log("브라우저에서 X 승인 화면이 열립니다. @madcat009 계정인지 확인하고 '앱 승인'을 눌러 주세요.")
    log(f"(창이 안 열리면 이 주소를 브라우저에 붙여 넣으세요)\n{url}")
    webbrowser.open(url)
    srv.handle_request()
    srv.server_close()
    if not result:
        raise RuntimeError("5분 안에 승인 응답을 받지 못했습니다.")
    if result.get("error"):
        raise RuntimeError(f"승인 거부 또는 오류: {result}")
    if result.get("state") != state:
        raise RuntimeError("승인 응답이 맞지 않습니다(state 불일치). 다시 시도해 주세요.")
    body = _token_request({"code": result["code"], "grant_type": "authorization_code",
                           "redirect_uri": redirect_uri, "code_verifier": verifier})
    _save_tokens(body)
    secrets.set("x", "scope", body.get("scope") or "")
    log(f"로그인 완료. 받은 권한: {body.get('scope')}")


def _access_token() -> str:
    import time as _t

    tok = secrets.get("x", "access_token2")
    if not tok:
        raise RuntimeError("X 로그인이 필요합니다. `snspost x login` 을 실행해 주세요.")
    if int(secrets.get("x", "expires_at") or 0) <= _t.time():
        rt = secrets.get("x", "refresh_token")
        if not rt:
            raise RuntimeError("X 로그인이 만료됐습니다. `snspost x login` 을 다시 실행해 주세요.")
        _save_tokens(_token_request({"refresh_token": rt, "grant_type": "refresh_token"}))
        tok = secrets.get("x", "access_token2")
    return tok


def _session():
    import requests

    s = requests.Session()
    s.headers["Authorization"] = f"Bearer {_access_token()}"
    return s


def _check(resp, what: str) -> dict:
    try:
        body = resp.json()
    except ValueError:
        body = {"raw": resp.text[:500]}
    if resp.status_code >= 300:
        raise RuntimeError(f"{what} 실패 (HTTP {resp.status_code}): {body}")
    return body


def whoami() -> dict:
    s = _session()
    return _check(s.get(f"{API}/users/me"), "계정 확인")["data"]


def upload_image(s, data: bytes, filename: str) -> str:
    resp = s.post(
        f"{API}/media/upload",
        files={"media": (filename, data)},
        data={"media_category": "tweet_image"},
    )
    body = _check(resp, f"사진 업로드({filename})")
    return body["data"]["id"]


def create_post(s, text: str, media_ids: list[str], reply_to: str | None = None) -> str:
    payload: dict = {}
    if text:
        payload["text"] = text
    if media_ids:
        payload["media"] = {"media_ids": media_ids}
    if reply_to:
        payload["reply"] = {"in_reply_to_tweet_id": reply_to}
    body = _check(s.post(f"{API}/tweets", json=payload), "게시")
    return body["data"]["id"]


def post_thread(images: list[Path], text: str, reply_text: str = "", log=print, ids: list[str] | None = None) -> list[str]:
    """첫 게시물(글 + 사진 MAX_IMAGES장) 뒤에 남은 사진을 MAX_IMAGES장씩 답글로 단다.
    ids 에 게시된 ID를 바로바로 넣으므로, 중간에 실패해도 어디까지 올라갔는지 남는다."""
    s = _session()
    if ids is None:
        ids = []
    for i, group in enumerate(split_images(images)):
        media_ids = []
        for p in group:
            data, name, note = prepare_image(p)
            log(f"  사진 올리는 중: {p.name} ({note})")
            media_ids.append(upload_image(s, data, name))
        post_text = text if i == 0 else reply_text
        post_id = create_post(s, post_text, media_ids, reply_to=ids[-1] if ids else None)
        log(f"  {'게시' if i == 0 else '답글'} 완료: https://x.com/i/status/{post_id}")
        ids.append(post_id)
    return ids


def delete_post(post_id: str) -> None:
    _check(_session().delete(f"{API}/tweets/{post_id}"), "삭제")


def test_post(log=print) -> str:
    """작은 회색 사진 1장 + '테스트' 글을 올리고, 사용자가 확인한 뒤 Enter를 누르면 지운다."""
    import time as _t
    from PIL import Image

    buf = io.BytesIO()
    Image.new("RGB", (200, 200), (128, 128, 128)).save(buf, "JPEG")
    s = _session()
    log("  테스트 사진 업로드 중")
    mid = upload_image(s, buf.getvalue(), "test.jpg")
    pid = create_post(s, f"snspost test {_t.strftime('%H%M%S')}", [mid])
    log(f"  테스트 게시 완료: https://x.com/i/status/{pid}")
    input("  링크에서 게시물을 확인하신 뒤 Enter를 누르면 삭제합니다 (남기려면 Ctrl+C) ")
    delete_post(pid)
    log("  테스트 게시물 삭제 완료")
    return pid


def credits() -> dict:
    """남은 X API 크레딧(USD). GET /2/usage/credits"""
    return _check(_session().get(f"{API}/usage/credits"), "크레딧 확인").get("data", {})


# ---- DM(쪽지): POST /2/dm_conversations/with/:participant_id/messages ----
DM_MAX_CHARS = 10000


def granted_scopes() -> set[str] | None:
    """마지막 로그인 때 받은 권한. 예전 버전으로 로그인해서 기록이 없으면 None."""
    s = secrets.get("x", "scope")
    return set(s.split()) if s else None


def lookup_users(usernames: list[str]) -> dict[str, dict]:
    """아이디(@ 없이) → {id, name, username}. 없는 아이디는 빠진다. 100개씩."""
    s = _session()
    out: dict[str, dict] = {}
    for i in range(0, len(usernames), 100):
        chunk = usernames[i:i + 100]
        body = _check(s.get(f"{API}/users/by", params={"usernames": ",".join(chunk)}), "아이디 확인")
        for u in body.get("data", []):
            out[u["username"].lower()] = u
    return out


def send_dm(user_id: str, text: str) -> dict:
    """글만 보낸다. 돌려주는 값: {dm_conversation_id, dm_event_id}"""
    resp = _session().post(f"{API}/dm_conversations/with/{user_id}/messages", json={"text": text})
    return _check(resp, "DM 보내기").get("data", {})
