#!/usr/bin/env python3
"""校验 local-models.json 的结构、字段类型、安全仓库/文件名、可选 SHA-256 与显存推荐区间。"""

from __future__ import annotations

import datetime
import json
import re
import sys
from pathlib import Path

SUPPORTED_SCHEMA_VERSION = 1
MAX_FILE_BYTES = 1024 * 1024
ID_PATTERN = re.compile(r"^[a-z0-9][a-z0-9._-]*$")
REPO_SEG_PATTERN = re.compile(r"^[A-Za-z0-9._-]+$")
SHA256_PATTERN = re.compile(r"^[0-9a-fA-F]{64}$")
BAD_FILENAME_CHARS = set('/\\:*?"<>|#')


def fail(message: str) -> None:
    print(f"ERROR: {message}", file=sys.stderr)
    sys.exit(1)


def is_safe_repo(repo: str) -> bool:
    if not isinstance(repo, str) or repo != repo.strip():
        return False
    parts = repo.split("/")
    if len(parts) != 2:
        return False
    for seg in parts:
        if not seg or seg in (".", "..") or ".." in seg or not REPO_SEG_PATTERN.fullmatch(seg):
            return False
    return True


def is_safe_filename(filename: str) -> bool:
    if not isinstance(filename, str) or not filename or filename != filename.strip():
        return False
    if filename in (".", "..") or ".." in filename:
        return False
    return not any(ch in BAD_FILENAME_CHARS or ord(ch) < 32 for ch in filename)


def validate_local_models(path: Path) -> int:
    if not path.is_file():
        fail(f"找不到本地模型清单文件: {path}")
    raw = path.read_bytes()
    if len(raw) > MAX_FILE_BYTES:
        fail(f"本地模型清单超过大小限制 ({MAX_FILE_BYTES} 字节)")
    try:
        data = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        fail(f"JSON 解析失败: {exc}")

    if not isinstance(data, dict):
        fail("顶层必须是 JSON 对象")

    schema_version = data.get("schema_version")
    if type(schema_version) is not int or schema_version != SUPPORTED_SCHEMA_VERSION:
        fail(f"schema_version 必须为整数 {SUPPORTED_SCHEMA_VERSION}，当前为 {schema_version!r}")

    updated_at = data.get("updated_at")
    if not isinstance(updated_at, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", updated_at):
        fail(f"updated_at 必须为 YYYY-MM-DD 日期字符串，当前为 {updated_at!r}")
    try:
        datetime.date.fromisoformat(updated_at)
    except ValueError as exc:
        fail(f"updated_at 不是有效日期 ({updated_at}): {exc}")

    models = data.get("models")
    if not isinstance(models, list) or len(models) == 0:
        fail("models 必须是非空数组")

    seen_ids: set[str] = set()
    seen_filenames: set[str] = set()

    for idx, item in enumerate(models):
        prefix = f"models[{idx}]"
        if not isinstance(item, dict):
            fail(f"{prefix} 必须是 JSON 对象")

        mid = item.get("id")
        if not isinstance(mid, str) or not ID_PATTERN.fullmatch(mid):
            fail(f"{prefix}.id 格式无效: {mid!r}")
        if mid.lower() in seen_ids:
            fail(f"{prefix}.id 重复: {mid}")
        seen_ids.add(mid.lower())

        for str_field in ("name", "quant", "tier", "description"):
            val = item.get(str_field)
            if not isinstance(val, str) or not val.strip():
                fail(f"{prefix} ({mid}).{str_field} 必须是非空字符串")

        repo = item.get("repo")
        if not is_safe_repo(repo):
            fail(f"{prefix} ({mid}).repo 格式不安全或无效: {repo!r}")

        filename = item.get("filename")
        if not is_safe_filename(filename) or not filename.lower().endswith(".gguf"):
            fail(f"{prefix} ({mid}).filename 格式不安全或非 .gguf 文件: {filename!r}")
        if filename.lower() in seen_filenames:
            fail(f"{prefix} ({mid}).filename 重复: {filename}")
        seen_filenames.add(filename.lower())

        sha256 = item.get("sha256", "")
        if not isinstance(sha256, str):
            fail(f"{prefix} ({mid}).sha256 必须是字符串")
        if sha256.strip() and not SHA256_PATTERN.fullmatch(sha256.strip()):
            fail(f"{prefix} ({mid}).sha256 必须为 64 位十六进制或空串: {sha256!r}")

        for int_field in (
            "size_bytes",
            "min_vram_mb",
            "recommended_vram_min_mb",
            "recommended_vram_max_mb",
            "min_ram_mb",
            "recommended_batch_size",
        ):
            val = item.get(int_field)
            if type(val) is not int or val < 0:
                fail(f"{prefix} ({mid}).{int_field} 必须是非负整数: {val!r}")

        if item["size_bytes"] < 100_000_000:
            fail(f"{prefix} ({mid}).size_bytes 过小: {item['size_bytes']}")
        if item["recommended_vram_min_mb"] >= item["recommended_vram_max_mb"]:
            fail(
                f"{prefix} ({mid}) 推荐显存区间无效（min 必须严格小于 max）: "
                f"{item['recommended_vram_min_mb']}..{item['recommended_vram_max_mb']}"
            )
        if not (1 <= item["recommended_batch_size"] <= 20):
            fail(f"{prefix} ({mid}).recommended_batch_size 应在 1..=20 之间")

        for bool_field in ("uncensored", "disable_thinking"):
            if type(item.get(bool_field)) is not bool:
                fail(f"{prefix} ({mid}).{bool_field} 必须是布尔值")

    print(
        f"OK: {path.name} 校验通过（schema v{schema_version}, updated_at={updated_at}, "
        f"{len(models)} 个本地模型预设）"
    )
    return len(models)


def main() -> None:
    repo_root = Path(__file__).resolve().parent.parent
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else repo_root / "local-models.json"
    validate_local_models(target)


if __name__ == "__main__":
    main()
