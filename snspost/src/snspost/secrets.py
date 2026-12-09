"""API 키 보관: 윈도우 자격 증명 관리자 / 맥 키체인(keyring). 파일에 평문으로 남기지 않는다."""

from __future__ import annotations

import keyring

SERVICE = "snspost"


def get(platform: str, key: str) -> str | None:
    return keyring.get_password(SERVICE, f"{platform}.{key}")


def set(platform: str, key: str, value: str) -> None:  # noqa: A001
    keyring.set_password(SERVICE, f"{platform}.{key}", value)


def delete(platform: str, key: str) -> None:
    try:
        keyring.delete_password(SERVICE, f"{platform}.{key}")
    except keyring.errors.PasswordDeleteError:
        pass
