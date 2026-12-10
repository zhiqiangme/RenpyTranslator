# -*- coding: utf-8 -*-
"""提取 RPA-3.0 封包，支持通过参数指定游戏自定义 XOR 密钥。"""

from __future__ import print_function

import argparse
import codecs
import io
import json
from pathlib import Path
import os
import pickle
import zlib


class _IndexUnpickler(pickle.Unpickler):
    """只还原索引需要的基础类型，拒绝封包中引用任意可调用对象。

    pickle 能在加载时执行任意代码，来源不明的 RPA 不能直接 pickle.loads。
    Python 3 以协议 2 写出的 bytes 会经 _codecs.encode 或 bytes 构造还原，
    只放行这两类无副作用的全局对象。
    """

    _allowed = {
        ("_codecs", "encode"): codecs.encode,
        ("__builtin__", "bytes"): bytes,
        ("builtins", "bytes"): bytes,
    }

    def find_class(self, module, name):
        if (module, name) in self._allowed:
            return self._allowed[(module, name)]
        raise pickle.UnpicklingError(
            "RPA 索引包含不允许的对象：%s.%s" % (module, name)
        )


def load_pickle(data):
    return _IndexUnpickler(io.BytesIO(data)).load()


def parse_arguments():
    parser = argparse.ArgumentParser(description="提取 Ren'Py RPA-3.0 封包")
    parser.add_argument("archive", help="RPA 封包路径")
    parser.add_argument("output", help="输出目录")
    key_group = parser.add_mutually_exclusive_group()
    key_group.add_argument("--pack", help="使用 translations/packs.json 中该游戏包声明的归档格式")
    key_group.add_argument(
        "--xor-key",
        type=int,
        default=None,
        help="自定义索引 XOR 密钥；省略时使用 RPA 头部密钥",
    )
    parser.add_argument(
        "--suffix",
        action="append",
        default=[],
        help="仅提取指定后缀，可重复，例如 --suffix .rpy",
    )
    return parser.parse_args()


def load_index(archive_file):
    header = archive_file.readline(256)
    fields = header.split()
    if len(fields) < 3 or fields[0] != b"RPA-3.0" or not header.endswith(b"\n"):
        raise RuntimeError("不支持的 RPA 文件头")

    index_offset = int(fields[1], 16)
    header_key = 0
    for part in fields[2:]:
        header_key ^= int(part, 16)
    archive_file.seek(index_offset)
    compressed_index = archive_file.read()
    index = load_pickle(zlib.decompress(compressed_index))
    return index, header_key


def safe_target_path(output_directory, archive_name):
    normalized_name = archive_name.replace("\\", "/").lstrip("/")
    normalized_name = os.path.normpath(normalized_name)
    if normalized_name == ".." or normalized_name.startswith("../"):
        raise RuntimeError("封包条目包含越界路径：%r" % archive_name)

    output_root = os.path.abspath(output_directory)
    target_path = os.path.abspath(
        os.path.join(output_root, normalized_name)
    )
    if not (
        target_path == output_root
        or target_path.startswith(output_root + os.sep)
    ):
        raise RuntimeError("封包条目越过输出目录：%r" % archive_name)
    return target_path


def pack_layouts(pack):
    if not pack:
        return {}
    manifest = Path(__file__).resolve().parents[1] / "translations/packs.json"
    packs = json.loads(manifest.read_text(encoding="utf-8"))["packs"]
    profile = next((p for p in packs if p["id"] == pack), None)
    if profile is None:
        raise ValueError("找不到内置包 %s" % pack)
    return {p["header_xor"]: p["index_xor"]
            for p in profile.get("extraction", {}).get("archive_layouts", [])}


def extract_archive(archive_path, output_directory, xor_key, suffixes, layouts=None):
    extracted_count = 0
    extracted_bytes = 0
    with open(archive_path, "rb") as archive_file:
        index, header_key = load_index(archive_file)
        effective_key = (layouts or {}).get(header_key, header_key) if xor_key is None else xor_key

        for archive_name in sorted(index):
            if suffixes and not any(
                archive_name.lower().endswith(suffix.lower())
                for suffix in suffixes
            ):
                continue

            target_path = safe_target_path(
                output_directory, archive_name
            )
            target_directory = os.path.dirname(target_path)
            if not os.path.isdir(target_directory):
                os.makedirs(target_directory)

            file_size = 0
            with open(target_path, "wb") as output_file:
                for segment in index[archive_name]:
                    offset = segment[0] ^ effective_key
                    length = segment[1] ^ effective_key
                    prefix = segment[2] if len(segment) >= 3 else b""
                    if prefix:
                        output_file.write(prefix)
                        file_size += len(prefix)
                    archive_file.seek(offset)
                    content = archive_file.read(length)
                    if len(content) != length:
                        raise RuntimeError(
                            "条目读取不完整：%s" % archive_name
                        )
                    output_file.write(content)
                    file_size += len(content)

            extracted_count += 1
            extracted_bytes += file_size

    print(
        "提取完成：%d 个文件，共 %d 字节，输出到 %s"
        % (extracted_count, extracted_bytes, output_directory)
    )


def main():
    arguments = parse_arguments()
    extract_archive(
        arguments.archive,
        arguments.output,
        arguments.xor_key,
        arguments.suffix,
        pack_layouts(arguments.pack),
    )


if __name__ == "__main__":
    main()
