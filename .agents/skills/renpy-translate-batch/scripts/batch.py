"""Compare a complete workbench queue and an optional individual script to the two source packs."""
import argparse
from collections import Counter
import json
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
WORK = ROOT / "work"
TAURI = ROOT / "desktop/src-tauri"
sys.path.insert(0, str(ROOT / "tools"))
from extract_rpa import load_index, pack_layouts, safe_target_path


def extract(temp, roots):
    # Reuse the workspace lock and build cache without adding a target to the desktop app.
    manifest = temp / "Cargo.toml"
    manifest.write_text(f"""[package]
name = "renpy-batch-queue"
version = "0.1.0"
edition = "2024"
[workspace]
[dependencies]
renpy-translator-core = {{ path = {json.dumps((TAURI / 'crates/core').as_posix(), ensure_ascii=False)} }}
serde_json = "1"
""", encoding="utf-8")
    shutil.copyfile(TAURI / "Cargo.lock", temp / "Cargo.lock")
    (temp / "src").mkdir()
    shutil.copyfile(HERE / "queue.rs", temp / "src/main.rs")
    raw = subprocess.check_output([
        "cargo", "run", "--quiet", "--offline", "--manifest-path", manifest,
        "--target-dir", TAURI / "target", "--", *roots,
    ], cwd=temp)
    return [json.loads(line) for line in raw.splitlines()]


def isolated_script(temp, args):
    # Only copy a selected script into the temporary root, never execute game code.
    root = temp / "isolated"
    (root / "renpy").mkdir(parents=True)
    data = root / "game/live_translator"
    data.mkdir(parents=True)
    (data / "installation.json").write_text(json.dumps({"pack": args.pack}), encoding="utf-8")
    dest = Path(safe_target_path(root / "game", args.script))
    dest.parent.mkdir(parents=True, exist_ok=True)
    game = args.game / "game"
    if not args.archive:
        shutil.copyfile(safe_target_path(game, args.script), dest)
        return root
    archive = safe_target_path(game, args.archive)
    with open(archive, "rb") as stream, dest.open("xb") as out:
        index, key = load_index(stream)
        key = pack_layouts(args.pack).get(key, key)
        if args.script not in index:
            raise ValueError(f"{archive} 中没有 {args.script}")
        for offset, size, *prefix in index[args.script]:
            stream.seek(offset ^ key)
            size ^= key
            if prefix and prefix[0]:
                out.write(prefix[0])
            if size < 0 or out.tell() + size > 16 * 1024 * 1024:
                raise ValueError("分卷过大，请核对归档和密钥")
            chunk = stream.read(size)
            if len(chunk) != size:
                raise ValueError("分卷读取不完整")
            out.write(chunk)
    return root


def translations(folder, pack):
    result = {}
    for path in (ROOT / folder / pack).rglob("*.jsonl"):
        for line in path.read_text(encoding="utf-8-sig").splitlines():
            if not line.strip():
                continue
            row = json.loads(line)
            key = row["source"]
            if key in result or not key.strip() or not row["translation"].strip():
                raise ValueError(f"{path} 中有重复或空条目")
            result[key] = row["translation"]
    return result


def main():
    packs = json.loads((ROOT / "translations/packs.json").read_bytes())["packs"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pack", choices=[p["id"] for p in packs])
    parser.add_argument("game", type=Path)
    parser.add_argument("--script", help="脚本相对路径，使用 / 分隔")
    parser.add_argument("--archive", help="脚本所在 RPA 相对 game 的路径，散装脚本省略")
    parser.add_argument("--check", action="store_true", help="核对生成包，指定分卷有缺项时返回非零")
    args = parser.parse_args()
    args.game = args.game.resolve(strict=True)
    if args.archive and not args.script:
        parser.error("--archive 需要 --script")
    if args.script and not args.script.endswith((".rpy", ".rpyc")):
        parser.error("请选择 .rpy 或 .rpyc 文件")
    public = translations("translations", args.pack)
    private = translations("translations-private", args.pack)
    if public.keys() & private.keys():
        parser.error("公开包与私有增量存在相同 source")
    known = public | private
    if args.check and (not known or known != translations("translations-full", args.pack)):
        parser.error("完整版与源文件不一致，请检查增量并重新合并")

    WORK.mkdir(exist_ok=True)
    with TemporaryDirectory(dir=WORK) as folder:
        temp = Path(folder)
        roots = [args.game]
        if args.script:
            roots.append(isolated_script(temp, args))
        queue, *scope = extract(temp, roots)
    if not queue:
        parser.error("游戏队列为空")
    by_source = {row["source"]: row for row in queue}
    print(f"公开 {len(public)}，私有 {len(private)}，队列命中 "
          f"{len(known.keys() & by_source.keys())}/{len(queue)}", file=sys.stderr)
    if not args.script:
        total = Counter(r["file"] for r in queue)
        missing = Counter(r["file"] for r in queue if r["source"] not in known)
        for name in sorted(total):
            print(f"{name}\t{missing[name]}/{total[name]}")
        return

    # An isolated script can miss variables referenced by other screens.
    # Keep the original queue entries as well, including their exact whitespace.
    selected = {r["source"]: r for r in scope[0]}
    for row in queue:
        if row["file"] == args.script:
            selected.setdefault(row["source"], row)
    if not selected:
        parser.error("所选脚本未提取到候选文本，请核对路径与内容")
    missing = shared = 0
    for source, row in sorted(selected.items(), key=lambda pair: pair[1]["line"]):
        if source in known:
            continue
        original = by_source.get(source)
        record = dict(row, index=original["index"] if original else None,
                      first_file=original["file"] if original else None)
        if original and original["file"] != args.script:
            shared += 1
        missing += 1
        print(json.dumps(record, ensure_ascii=False))
    print(f"{args.script} 共 {len(selected)} 条，缺 {missing} 条，其中跨卷 {shared} 条", file=sys.stderr)
    if args.check and missing:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
