"""Smoke-test this mod against a supplied Windows game engine, without loading the game."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

REPO = Path(__file__).resolve().parents[1]

class FixtureHandler(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"fixture":true}')

    def log_message(self, *args):
        pass

def run(engine, pack):
    manifests = json.loads((REPO / "translations/packs.json").read_text(encoding="utf-8"))
    profile = next((p for p in manifests["packs"] if p["id"] == pack), {})
    if pack and not profile:
        raise ValueError("Unknown pack id")
    with tempfile.TemporaryDirectory(prefix="renpy-engine-test-") as folder, HTTPServer(("127.0.0.1", 0), FixtureHandler) as server:
        root = Path(folder)
        game = root / "game"
        data = game / "live_translator"
        data.mkdir(parents=True)
        shutil.copytree(engine / "renpy", root / "renpy")
        targets = [p for p in (engine / "lib").iterdir() if "windows" in p.name and (p / "python.exe").is_file()]
        platform = max(targets, key=lambda p: "x86_64" in p.name)
        for directory in (engine / "lib").iterdir():
            if directory == platform or directory.name.startswith("python"):
                shutil.copytree(directory, root / "lib" / directory.name)
        launcher = next(engine.glob("*.py"))
        shutil.copy2(launcher, root / launcher.name)
        for script in ["zz_live_translator.rpy", *profile.get("extra_scripts", [])]:
            shutil.copy2(REPO / "game" / script, game / script)
        (data / "config.json").write_text(json.dumps({"enabled": True, "model": "", "use_magpie": True,
            "protected_names": [], "pack_protected_names": ["Max"], "game_compatibility": profile.get("runtime", {})}), encoding="utf-8")
        (data / "pretranslated.jsonl").write_text('{"source":"OK","translation":"确定"}\n', encoding="utf-8")
        # Only a canned loopback HTTP response. No translator or inference process is started.
        probe = """init 999 python hide:
    import os
    assert _live_translator_missing_names(u"Hi Max!", u"Hello") == ["Max"]
    assert _live_translator_replace_text(u"OK") == u"确定"
    for field in _live_translator_game_rules.get("persistent_name_lists", []):
        setattr(persistent, field, ["OK"])
        assert _live_translator_replace_text(u"OK") == u"OK"
    for font in _live_translator_game_rules.get("keep_fonts", []):
        assert not _live_translator_should_replace_font(font)
    reply = _live_translator_post(None, "http://127.0.0.1:PORT/test", True, data=b"test", headers={}, timeout=3)
    assert reply.json()["fixture"] and reply.status_code == 200
    open(os.path.join(config.basedir, "verified"), "w").close()

label start:
    return
"""
        (game / "zzzz_engine_probe.rpy").write_text(probe.replace("PORT", str(server.server_port)), encoding="utf-8")
        threading.Thread(target=server.serve_forever, daemon=True).start()
        local_lib = root / "lib" / platform.name
        env = dict(os.environ, APPDATA=folder, LOCALAPPDATA=folder, RENPY_PATH_TO_SAVES=folder, SDL_AUDIODRIVER="dummy", SDL_VIDEODRIVER="dummy")
        if (root / "lib/pythonlib2.7").is_dir():
            env["PYTHONPATH"] = os.pathsep.join(map(str, [root / "lib/pythonlib2.7", local_lib / "Lib"]))
        try:
            proc = subprocess.run([str(local_lib / "python.exe"), "-O", launcher.name, ".", "lint"], cwd=root, env=env, capture_output=True, timeout=100)
        finally:
            server.shutdown()
        diagnostics = [p.read_text(encoding="utf-8", errors="replace") for p in [root / "traceback.txt", root / "errors.txt"] if p.is_file()]
        if proc.returncode or diagnostics or not (root / "verified").is_file():
            raise RuntimeError("\n".join(diagnostics) or (proc.stdout + proc.stderr).decode("utf-8", "replace"))
        print("PASS", engine.name, platform.name, "runtime init, short text, protected names, font rules, stdlib HTTP")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    parser.add_argument("--pack", default="")
    args = parser.parse_args()
    run(args.engine.resolve(), args.pack)
