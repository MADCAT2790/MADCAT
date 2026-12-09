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
    for i, r in enumerate(rows):
        uname = _pick(r, ID_COLS).lstrip("@").strip()
        text = _pick(r, TEXT_COLS).replace("\r\n", "\n")
        if not uname and not text:
            continue
        out.append({"idx": i, "name": _pick(r, NAME_COLS) or uname, "username": uname, "text": text})
    return out


def remove_row(path: str | Path, idx: int) -> Path:
    """목록 CSV에서 idx번째 줄(머리줄 제외)을 빼고, 뺀 줄은 옆 파일 '<이름>_뺀사람.csv'에 모아 둔다(되살릴 수 있게)."""
    path = Path(path)
    table = list(csv.reader(io.StringIO(read_text(path))))
    row = table.pop(idx + 1)
    side = path.with_name(path.stem + "_뺀사람.csv")
    old = list(csv.reader(io.StringIO(read_text(side)))) if side.is_file() else [table[0]]
    old.append(row)
    for f, t in ((side, old), (path, table)):
        buf = io.StringIO()
        csv.writer(buf, lineterminator="\r\n").writerows(t)
        f.write_text(buf.getvalue(), encoding="utf-8-sig")
    return side


def set_text(path: str | Path, idx: int, text: str) -> None:
    """목록 CSV의 idx번째 줄(머리줄 제외) 문구만 바꿔 저장한다. 다른 열·줄은 그대로."""
    path = Path(path)
    table = list(csv.reader(io.StringIO(read_text(path))))
    head = [h.strip().lower() for h in table[0]]
    col = next((head.index(c.lower()) for c in TEXT_COLS if c.lower() in head), None)
    if col is None:
        raise ValueError("'문구' 열을 찾지 못했습니다.")
    row = table[idx + 1]
    while len(row) <= col:
        row.append("")
    row[col] = text.strip()
    buf = io.StringIO()
    csv.writer(buf, lineterminator="\r\n").writerows(table)
    path.write_text(buf.getvalue(), encoding="utf-8-sig")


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


_USER_CACHE: dict[str, dict] = {}  # 앱을 켜 둔 동안 아이디 조회를 다시 하지 않는다(조회도 유료)


def check(path: str, force: bool = False) -> dict:
    """목록을 읽고 아이디를 X에서 확인한다. rows: 줄마다 상태(send/skip/bad)."""
    rows = load_list(path)
    problems: list[str] = []
    scopes = x_api.granted_scopes()
    if scopes is not None and not {"dm.write", "dm.read"} <= scopes:
        problems.append("지금 X 로그인에 DM 권한이 없습니다. `snspost x login` 으로 다시 승인해 주세요.")
    need = [r["username"] for r in rows if r["username"] and r["username"].lower() not in _USER_CACHE]
    if need:
        _USER_CACHE.update(x_api.lookup_users(need))
    out: list[dict] = []
    send: list[dict] = []
    queued: set[str] = set()
    for r in rows:
        u = _USER_CACHE.get(r["username"].lower()) if r["username"] else None
        status, note = "send", ""
        if not r["username"]:
            status, note = "bad", "X 아이디 없음"
        elif not u:
            status, note = "bad", "X 아이디를 찾지 못함"
        elif not r["text"]:
            status, note = "bad", "문구 없음"
        elif len(r["text"]) > x_api.DM_MAX_CHARS:
            status, note = "bad", "문구가 너무 김"
        elif u["id"] in queued:
            status, note = "skip", "목록에 같은 계정이 또 있음"
        elif already_sent(u["id"]) and not force:
            status, note = "skip", "이미 보냄"
        item = {**r, "display": u["name"] if u else "", "status": status, "note": note}
        if u:
            item.update(user_id=u["id"], username=u["username"])
        out.append(item)
        if status == "bad":
            problems.append(f"{r['name']}: {note}")
        elif status == "send":
            send.append(item)
            queued.add(u["id"])
    return {"rows": out, "send": send, "code": confirm_code(send), "problems": problems,
            "cost": round(len(send) * 0.015, 3)}


def preview(path: str, force: bool = False, log=print) -> tuple[list[dict], str, list[str]]:
    """명령줄용 미리보기. (보낼 줄, 확인 코드, 막는 문제)"""
    c = check(path, force)
    log("=" * 60)
    log(f"[X DM] 미리보기 — 아직 보내지 않았습니다  (목록: {path})")
    log("-" * 60)
    for i, r in enumerate(c["rows"], 1):
        shown = f"@{r['username']} ({r['display']})" if r["display"] else f"@{r['username']}"
        mark = {"bad": "X ", "skip": "- "}.get(r["status"], "") + r["note"]
        if r["note"] == "이미 보냄":
            mark += "(건너뜀, 다시 보내려면 --force)"
        log(f"{i:>2}. {r['name']}  →  {shown}" + (f"   [{mark}]" if r["note"] else ""))
        log(f"    {r['text']}")
    log("-" * 60)
    log(f"보낼 사람: {len(c['send'])}명, 예상 비용 약 ${c['cost']:.3f} (DM 1통 $0.015)")
    for p in c["problems"]:
        log(f"X {p}")
    if not c["problems"] and c["send"]:
        log(f"확인 코드: {c['code']}")
        log(f'보내려면: snspost dm "{path}"' + (" --force" if force else "") + f" --confirm {c['code']}")
    log("=" * 60)
    return c["send"], c["code"], c["problems"]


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
