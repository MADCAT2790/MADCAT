"""X DM(글만) 여러 명에게 보내기: 목록 CSV → 미리보기 → 확인 코드 → 발송.

목록 CSV 열(머리줄 이름으로 찾음, 순서 무관):
  이름(받는 분)  아이디(X 계정, @ 있어도 됨)  문구
문구 칸의 글을 그대로 보낸다. 덧붙이는 말 없음.
"""

from __future__ import annotations

import csv
import hashlib
import io
import json
import os
import time
from datetime import datetime
from pathlib import Path

from . import x_api
from .post_folder import read_text

RECORD_FILE = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost")) / "DM기록.json"
NAME_COLS = ["이름", "받는 분", "받는분", "name"]
ID_COLS = ["아이디", "X 계정", "X계정", "X 아이디", "username", "x"]
TEXT_COLS = ["문구", "DM 문구", "글", "text", "message"]


def _pick(row: dict, cols: list[str]) -> str:
    for c in cols:
        for k, v in row.items():
            if k and k.strip().lower() == c.lower():
                return (v or "").strip()
    return ""


def load_list(path: str | Path) -> list[dict]:
    path = Path(path)
    if not path.is_file():
        raise FileNotFoundError(f"목록 파일이 없습니다: {path}")
    rows = list(csv.DictReader(io.StringIO(read_text(path))))
    if not rows:
        raise ValueError("목록이 비어 있습니다.")
    heads = list(rows[0].keys())
    if not any(_pick({h: "x"}, ID_COLS) for h in heads) or not any(_pick({h: "x"}, TEXT_COLS) for h in heads):
        raise ValueError(f"'아이디'와 '문구' 열이 필요합니다. 지금 열: {heads}")
    out = []
    for r in rows:
        uname = _pick(r, ID_COLS).lstrip("@").strip()
        text = _pick(r, TEXT_COLS).replace("\r\n", "\n")
        if not uname and not text:
            continue
        out.append({"name": _pick(r, NAME_COLS) or uname, "username": uname, "text": text})
    return out


def load_records() -> list[dict]:
    try:
        return json.loads(RECORD_FILE.read_text(encoding="utf-8"))
    except Exception:
        return []


def add_record(rec: dict) -> None:
    recs = load_records()
    recs.append({"time": datetime.now().isoformat(timespec="seconds"), **rec})
    RECORD_FILE.parent.mkdir(parents=True, exist_ok=True)
    RECORD_FILE.write_text(json.dumps(recs, ensure_ascii=False, indent=2), encoding="utf-8")


def already_sent(user_id: str) -> list[dict]:
    """아이디는 바뀔 수 있어서 X 계정 번호(user_id)로 찾는다."""
    return [r for r in load_records() if r.get("user_id") == user_id and r.get("ok")]


def confirm_code(rows: list[dict]) -> str:
    h = hashlib.sha256()
    for r in rows:
        h.update(f"{r['username'].lower()}\x00{r['text']}\x01".encode())
    return h.hexdigest()[:6].upper()


def preview(path: str, force: bool = False, log=print) -> tuple[list[dict], str, list[str]]:
    """목록을 읽고 아이디를 X에서 확인해 보여 준다. (보낼 줄, 확인 코드, 막는 문제)"""
    rows = load_list(path)
    problems: list[str] = []
    scopes = x_api.granted_scopes()
    if scopes is not None and not {"dm.write", "dm.read"} <= scopes:
        problems.append("지금 X 로그인에 DM 권한이 없습니다. `snspost x login` 으로 다시 승인해 주세요.")
    users = x_api.lookup_users([r["username"] for r in rows if r["username"]])
    log("=" * 60)
    log(f"[X DM] 미리보기 — 아직 보내지 않았습니다  (목록: {path})")
    log("-" * 60)
    send: list[dict] = []
    queued: set[str] = set()
    for i, r in enumerate(rows, 1):
        u = users.get(r["username"].lower())
        mark = ""
        if not r["username"]:
            mark = "X 아이디 없음"
        elif not u:
            mark = "X 아이디를 찾지 못함"
        elif not r["text"]:
            mark = "X 문구 없음"
        elif len(r["text"]) > x_api.DM_MAX_CHARS:
            mark = "X 문구가 너무 김"
        elif u["id"] in queued:
            mark = "- 목록에 같은 계정이 또 있음(건너뜀)"
        elif already_sent(u["id"]) and not force:
            mark = "- 이미 보냄(건너뜀, 다시 보내려면 --force)"
        shown = f"@{u['username']} ({u['name']})" if u else f"@{r['username']}"
        log(f"{i:>2}. {r['name']}  →  {shown}" + (f"   [{mark}]" if mark else ""))
        log(f"    {r['text']}")
        if mark.startswith("X"):
            problems.append(f"{r['name']}: {mark[2:]}")
        elif not mark:
            send.append({**r, "user_id": u["id"], "username": u["username"]})
            queued.add(u["id"])
    log("-" * 60)
    log(f"보낼 사람: {len(send)}명, 예상 비용 약 ${len(send) * 0.015:.3f} (DM 1통 $0.015)")
    code = confirm_code(send)
    for p in problems:
        log(f"X {p}")
    if not problems and send:
        log(f"확인 코드: {code}")
        log(f'보내려면: snspost dm "{path}"' + (" --force" if force else "") + f" --confirm {code}")
    log("=" * 60)
    return send, code, problems


def send_all(rows: list[dict], gap: float = 3.0, force: bool = False, log=print) -> tuple[int, list[str]]:
    """한 명씩 보내고 바로 기록한다. 같은 실패가 3번 연속이면 멈춘다."""
    ok, failed, streak = 0, [], 0
    for i, r in enumerate(rows):
        if already_sent(r["user_id"]) and not force:
            log(f"  건너뜀(이미 보냄): {r['name']}")
            continue
        if i:
            time.sleep(gap)
        try:
            data = x_api.send_dm(r["user_id"], r["text"])
            add_record({"name": r["name"], "username": r["username"], "user_id": r["user_id"],
                        "text": r["text"], "ok": True, "dm_event_id": data.get("dm_event_id"),
                        "dm_conversation_id": data.get("dm_conversation_id")})
            log(f"  보냄: {r['name']} (@{r['username']})")
            ok += 1
            streak = 0
        except RuntimeError as e:
            add_record({"name": r["name"], "username": r["username"], "user_id": r["user_id"],
                        "text": r["text"], "ok": False, "error": str(e)[:500]})
            log(f"  실패: {r['name']} (@{r['username']}) — {e}")
            failed.append(r["name"])
            streak += 1
            if "HTTP 401" in str(e) or streak >= 3:
                log("  연속 실패라 멈춥니다. 남은 사람은 보내지 않았습니다.")
                failed += [x["name"] for x in rows[i + 1:]]
                break
    return ok, failed
