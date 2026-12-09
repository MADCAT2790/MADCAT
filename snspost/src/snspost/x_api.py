"""X(트위터) 공식 API로 사진 + 글 게시. OAuth 1.0a 사용자 토큰(본인 계정 1개용)."""

from __future__ import annotations

import io
import unicodedata
from pathlib import Path

from . import secrets

API = "https://api.x.com/2"
MAX_IMAGES = 4                 # docs.x.com media best practices: 한 게시물 사진 4장
MAX_IMAGE_BYTES = 5 * 1024 * 1024  # 사진 5MB
MAX_WEIGHT = 280               # 일반 계정 기준(가중 글자 수)
KEYS = ["api_key", "api_secret", "access_token", "access_secret"]
KEY_LABELS = {
    "api_key": "API Key (Consumer Key)",
    "api_secret": "API Key Secret (Consumer Secret)",
    "access_token": "Access Token",
    "access_secret": "Access Token Secret",
}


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
    """4장씩 나눈다. 첫 묶음은 본 게시물, 나머지는 답글(타래)."""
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


# ---- API 호출 ----
def _session():
    from requests_oauthlib import OAuth1Session

    vals = {k: secrets.get("x", k) for k in KEYS}
    missing = [KEY_LABELS[k] for k, v in vals.items() if not v]
    if missing:
        raise RuntimeError("X 키가 없습니다. 먼저 `snspost x setup` 을 실행해 주세요. 없는 값: " + ", ".join(missing))
    return OAuth1Session(vals["api_key"], vals["api_secret"], vals["access_token"], vals["access_secret"])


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
    """첫 게시물(글 + 사진 4장) 뒤에 남은 사진을 4장씩 답글로 단다.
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
