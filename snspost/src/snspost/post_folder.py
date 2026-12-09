"""게시물 폴더 읽기: 사진 목록, 플랫폼별 글, 미리보기 확인 코드, 게시 기록."""

from __future__ import annotations

import hashlib
import json
import os
import re
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp"}

# 플랫폼별 글 파일 후보(앞에 있을수록 우선). 없으면 공통 글(글.txt)을 쓴다.
TEXT_FILES = {
    "x": ["x.txt", "트위터.txt", "트위터글.txt", "X글.txt"],
    "instagram": ["인스타.txt", "인스타글.txt", "인스타그램.txt", "instagram.txt"],
}
COMMON_TEXT_FILES = ["글.txt", "text.txt", "caption.txt"]

# 글.txt 안에서 [X] / [인스타] 같은 머리줄로 나눠 쓴 경우도 읽는다.
# 예: [X], [X @madcat009], [인스타 @madcat135], [Instagram]
SECTION_RE = re.compile(r"^\s*\[\s*(x|X|트위터|인스타그램|인스타|instagram|Instagram)(\s[^\]]*)?\]\s*$")
SECTION_MAP = {"x": "x", "트위터": "x", "인스타": "instagram", "인스타그램": "instagram", "instagram": "instagram"}

# 게시 기록은 사진 폴더를 건드리지 않도록 사용자 폴더에 따로 둔다.
RECORD_FILE = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost")) / "게시기록.json"


def natural_key(p: Path):
    return [int(t) if t.isdigit() else t.lower() for t in re.split(r"(\d+)", p.name)]


def read_text(path: Path) -> str:
    raw = path.read_bytes()
    for enc in ("utf-8-sig", "cp949"):
        try:
            return raw.decode(enc).replace("\r\n", "\n").strip()
        except UnicodeDecodeError:
            continue
    raise ValueError(f"글 파일 인코딩을 읽을 수 없습니다: {path}")


def split_sections(text: str) -> dict[str, str]:
    """[X] / [인스타] 머리줄이 있으면 나눠서 돌려준다. 없으면 빈 dict."""
    sections: dict[str, list[str]] = {}
    current = None
    for line in text.split("\n"):
        m = SECTION_RE.match(line)
        if m:
            current = SECTION_MAP[m.group(1).lower()]
            sections.setdefault(current, [])
            continue
        if current:
            sections[current].append(line)
    return {k: "\n".join(v).strip() for k, v in sections.items()}


@dataclass
class PostFolder:
    path: Path
    platform: str
    images: list[Path] = field(default_factory=list)
    text: str = ""
    text_source: str = ""

    @classmethod
    def load(cls, folder: str | Path, platform: str) -> "PostFolder":
        path = Path(folder).expanduser().resolve()
        if not path.is_dir():
            raise FileNotFoundError(f"폴더가 없습니다: {path}")
        images = sorted((p for p in path.iterdir() if p.is_file() and p.suffix.lower() in IMAGE_EXTS), key=natural_key)
        if not images:
            raise ValueError(f"사진이 없습니다: {path}")

        text, source = "", ""
        for name in TEXT_FILES[platform]:
            if (path / name).is_file():
                text, source = read_text(path / name), name
                break
        if not source:
            for name in COMMON_TEXT_FILES:
                if (path / name).is_file():
                    common = read_text(path / name)
                    sections = split_sections(common)
                    if sections:
                        text = sections.get(platform, "")
                        source = f"{name} [{platform}]" if text else ""
                    else:
                        text, source = common, name
                    break
        if not source:
            raise ValueError(f"{platform}용 글 파일을 찾지 못했습니다: {path}")
        return cls(path=path, platform=platform, images=images, text=text, text_source=source)

    def confirm_code(self, extra: str = "") -> str:
        """미리보기에 보인 내용(사진 바이트 + 글 + 옵션)이 같을 때만 같은 코드가 나온다."""
        h = hashlib.sha256()
        h.update(self.platform.encode())
        h.update(extra.encode())
        h.update(self.text.encode())
        for img in self.images:
            h.update(img.name.encode())
            h.update(hashlib.sha256(img.read_bytes()).digest())
        return h.hexdigest()[:6].upper()

    # ---- 게시 기록 (같은 폴더 두 번 올리기 방지) ----
    @staticmethod
    def _all_records() -> list[dict]:
        if not RECORD_FILE.is_file():
            return []
        try:
            return json.loads(RECORD_FILE.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            return []

    def already_posted(self) -> list[dict]:
        return [r for r in self._all_records() if r.get("platform") == self.platform and r.get("folder") == str(self.path)]

    def remove_records(self) -> list[dict]:
        """이 폴더·플랫폼의 게시 기록을 지우고, 지운 기록을 돌려준다(삭제 후 다시 올릴 때)."""
        recs = self._all_records()
        mine = lambda r: r.get("platform") == self.platform and r.get("folder") == str(self.path)
        removed = [r for r in recs if mine(r)]
        if removed:
            RECORD_FILE.write_text(json.dumps([r for r in recs if not mine(r)], ensure_ascii=False, indent=2), encoding="utf-8")
        return removed

    def add_record(self, info: dict) -> None:
        recs = self._all_records()
        recs.append({"platform": self.platform, "folder": str(self.path),
                     "time": datetime.now().isoformat(timespec="seconds"), **info})
        RECORD_FILE.parent.mkdir(parents=True, exist_ok=True)
        RECORD_FILE.write_text(json.dumps(recs, ensure_ascii=False, indent=2), encoding="utf-8")
