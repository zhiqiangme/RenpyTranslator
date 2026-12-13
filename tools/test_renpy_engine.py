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
    protocol_version = "HTTP/1.1"

    def reply(self, body):
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.verified = self.path == "/api/hello" and "Authorization" not in self.headers
        self.reply(b'{"name":"magpie","version":"fixture"}')

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if self.path == "/v1/chat/completions" and getattr(self, "verified", False):
            content = json.dumps({"translations": ["你好"]})
            self.reply(json.dumps({"choices": [{"message": {"content": content}}]}).encode())
        else:
            self.reply(b'{"fixture":true}')

    def log_message(self, *args):
        pass


def install_font_probe(game, fonts):
    # Use local Latin fonts only in the disposable game. Load the game's style
    # redirects before the translator discovers the fonts at priority 999.
    for source, name in zip(fonts, ("Body.ttf", "Variant.ttf")):
        shutil.copy2(source, game / name)
    (game / "zzzz_font_probe.rpy").write_text("""init 998 python hide:
    for bold, italic in ((False, True), (True, False), (True, True)):
        config.font_replacement_map["Body.ttf", bold, italic] = ("Variant.ttf", False, False)

init 999 python hide:
    import pygame_sdl2 as pygame
    from renpy.text.font import get_font
    for bold, italic in ((False, False), (False, True), (True, False), (True, True)):
        args = (32, bold, italic, 0, True, False, True, 1.0, "harfbuzz", None, None, None)
        face = get_font("Body.ttf", *args)
        surface = pygame.Surface((96, 96), pygame.SRCALPHA)
        for char in u"走左右边":
            surface.fill((0, 0, 0, 0))
            glyphs = face.glyphs(char, 0)
            face.draw(surface, 24, 48, (255, 255, 255, 255), glyphs, False, False, None)
            if not surface.get_bounding_rect().width:
                raise RuntimeError("Blank glyph: %r" % ((char, bold, italic),))
        if face is not get_font(_live_translator_config["font"], *args):
            raise RuntimeError("Wrong font or style: %r" % ((bold, italic),))
""", encoding="utf-8")


def run(engine, pack, font_probe=None):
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
        if font_probe:
            install_font_probe(game, font_probe)
        (data / "config.json").write_text(json.dumps({"enabled": True, "model": "", "use_magpie": True,
            "font_replacements": None, "font_keep_patterns": [None, {}],
            "protected_names": [], "pack_protected_names": ["Max", None],
            "game_compatibility": profile.get("runtime", {})}), encoding="utf-8")
        (data / "pretranslated.jsonl").write_text(
            '{"source":"OK","translation":"确定"}\n'
            '{"source":"A normal line.","translation":"测试 [review_missing_name]"}\n', encoding="utf-8")
        (data / "cache.jsonl").write_bytes(
            '\ufeff{"source":"Left!","translation":"向左"}\n'.encode() + b'\xff\n'
            + '{"source":"Right!","translation":"向右"}\n'.encode() + b'\xe4')
        # Only a canned loopback HTTP response. No translator or inference process is started.
        probe = """init 999 python hide:
    import os
    assert _live_translator_missing_names(u"Hi Max!", u"Hello") == ["Max"]
    assert _live_translator_replace_text(u"OK") == u"确定"
    if _live_translator_runtime_cache != {u"Left!": u"向左", u"Right!": u"向右"}:
        raise RuntimeError("Corrupt cache rows hid good translations")
    if config.say_menu_text_filter(u"A normal line.") != u"A normal line.":
        raise RuntimeError("Unsafe interpolation reached the dialogue filter")
    if not _live_translator_format_ok(u"Score [stats[0]:03d]", u"得分 [stats[0]:03d]"):
        raise RuntimeError("Valid nested interpolation rejected")
    for field in _live_translator_game_rules.get("persistent_name_lists", []):
        setattr(persistent, field, ["OK"])
        assert _live_translator_replace_text(u"OK") == u"OK"
    for font in _live_translator_game_rules.get("keep_fonts", []):
        assert not _live_translator_should_replace_font(font)
    reply = _live_translator_post(None, "http://127.0.0.1:PORT/test", True, data=b"test", headers={}, timeout=3)
    assert reply.json()["fixture"] and reply.status_code == 200
    _live_translator_config.update(base_url="http://127.0.0.1:PORT/v1", model="group/fixture")
    if _live_translator_request_batch([u"Hello"]) != [u"你好"]:
        raise RuntimeError("Magpie handshake and request failed")
    _live_translator_config["model"] = ""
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
        print("PASS", engine.name, platform.name, "runtime init, short text, protected names, font rules, stdlib HTTP",
              "and Chinese glyph rendering" if font_probe else "")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    parser.add_argument("--pack", default="")
    parser.add_argument("--font-probe", nargs=2, type=Path, metavar=("REGULAR", "VARIANT"),
                        help="Render Chinese with two local Latin TTFs and the default Chinese font (Ren'Py 8.5)")
    args = parser.parse_args()
    run(args.engine.resolve(), args.pack, args.font_probe)
