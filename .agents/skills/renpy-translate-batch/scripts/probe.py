"""Exercise both translation filters in a disposable Windows Ren'Py 8 project."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from batch import ROOT, translations


# The bundled interpreter runs with -O. Explicit failures must survive optimization.
PROBE = """init 999 python hide:
    import io, json, os
    def check_pack():
        if _live_translator_runtime_api_ready() or _live_translator_pretranslated_count != EXPECTED:
            raise RuntimeError("model enabled or wrong translation count")
        with io.open(os.path.join(config.gamedir, "live_translator", "pretranslated.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(line) for line in f]
        for i, row in enumerate(rows, 1):
            for method in (config.say_menu_text_filter, config.replace_text):
                if method(row["source"]) != row["translation"]:
                    raise RuntimeError("translation mismatch at row %s in %s" % (i, method.__name__))
        sample = "Untranslated fixture for local pack verification."
        if config.say_menu_text_filter(sample) != sample:
            raise RuntimeError("fallback failed")
        for field in _live_translator_game_rules.get("persistent_name_lists", ()):
            sample = next(r["source"] for r in rows if r["source"].isalpha() and r["source"] != r["translation"])
            setattr(persistent, field, [sample])
            if config.replace_text(sample) != sample:
                raise RuntimeError("save protection failed")
    check_pack()
    open(os.path.join(config.basedir, "verified"), "w").close()

label start:
    return
"""


def run(engine, profile, folder):
    pack = profile["id"]
    rows = translations(folder, pack)
    if not rows:
        raise ValueError(f"{folder}/{pack} 为空")
    launchers = list(engine.glob("*.py"))
    if len(launchers) != 1:
        raise ValueError("需要游戏根目录下唯一的 Ren'Py 启动脚本")
    platform = next(p for p in (engine / "lib").glob("py3-windows-*") if (p / "python.exe").is_file())
    with TemporaryDirectory(prefix="renpy-batch-") as tmp:
        root = Path(tmp)
        data = root / "game/live_translator"
        data.mkdir(parents=True)
        shutil.copytree(engine / "renpy", root / "renpy")
        for directory in [platform, *(engine / "lib").glob("python3*")]:
            if directory.is_dir():
                shutil.copytree(directory, root / "lib" / directory.name)
        launcher = Path(shutil.copy2(launchers[0], root))
        for script in ["zz_live_translator.rpy", *profile.get("extra_scripts", [])]:
            shutil.copy2(ROOT / "game" / script, data.parent)
        names = json.loads((ROOT / "translations" / pack / "protected-names.json").read_bytes())
        config = dict(enabled=True, model="", use_magpie=False, protected_names=[],
                      pack_protected_names=names, game_compatibility=profile.get("runtime", {}))
        (data / "config.json").write_text(json.dumps(config), encoding="utf-8")
        with (data / "pretranslated.jsonl").open("w", encoding="utf-8") as output:
            for source, translation in rows.items():
                print(json.dumps(dict(source=source, translation=translation), ensure_ascii=False), file=output)
        (data.parent / "zzzz_batch_probe.rpy").write_text(
            PROBE.replace("EXPECTED", str(len(rows))), encoding="utf-8")
        env = dict(os.environ, APPDATA=tmp, LOCALAPPDATA=tmp, RENPY_PATH_TO_SAVES=tmp,
                   SDL_AUDIODRIVER="dummy", SDL_VIDEODRIVER="dummy")
        proc = subprocess.run([root / "lib" / platform.name / "python.exe", "-O", launcher.name, ".", "lint"],
                              cwd=root, env=env, capture_output=True, timeout=100)
        for name in ("traceback.txt", "errors.txt"):
            if (root / name).is_file():
                raise RuntimeError((root / name).read_text(encoding="utf-8", errors="replace"))
        if proc.returncode or not (root / "verified").is_file():
            raise RuntimeError((proc.stdout + proc.stderr).decode("utf-8", errors="replace"))
        print(f"PASS {folder}/{pack} {len(rows)}")


if __name__ == "__main__":
    packs = {p["id"]: p for p in json.loads((ROOT / "translations/packs.json").read_bytes())["packs"]}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pack", choices=packs)
    parser.add_argument("game", type=Path)
    args = parser.parse_args()
    for folder in ("translations", "translations-full"):
        run(args.game.resolve(), packs[args.pack], folder)
