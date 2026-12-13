"""独立验证模组缓存函数；不启动 Ren'Py，也不创建网络线程。"""

import ast
import io
import json
import os
from pathlib import Path
import re
import tempfile
import textwrap
import unittest
import threading
import time
from collections import deque
from types import SimpleNamespace
from unittest.mock import MagicMock, Mock, patch


def load_functions():
    source = (Path(__file__).resolve().parents[1] / "game/zz_live_translator.rpy").read_text(encoding="utf-8")
    block = source.split("init 999 python:\n", 1)[1].split("\nscreen live_translator_hotkeys", 1)[0]
    tree = ast.parse(textwrap.dedent(block))
    names = {
        "_live_translator_clean_config",
        "_live_translator_format_ok", "_live_translator_vars",
        "_live_translator_to_text", "_live_translator_normalize_source_key",
        "_live_translator_index_normalized_source", "_live_translator_load_cache",
        "_live_translator_extract_json", "_live_translator_request_batch",
        "_live_translator_magpie_connection", "_live_translator_http_reply",
        "_live_translator_confirm_message", "_live_translator_enqueue",
        "_live_translator_worker", "_live_translator_api_host",
        "_live_translator_is_loopback", "_live_translator_local_exit_endpoint",
        "_live_translator_notify_local_exit", "_live_translator_runtime_api_ready", "_live_translator_post",
        "_live_translator_apply_provider_options", "_live_translator_config_number",
        "_live_translator_error_text", "_live_translator_fail_batch",
        "_live_translator_take_batch", "_live_translator_work_once", "_live_translator_split_batch",
        "_live_translator_toggle", "_live_translator_escape_renpy_text", "_live_translator_status_snapshot",
        "_live_translator_show_status", "_live_translator_toggle_hud", "_live_translator_process_batch",
        "_live_translator_finish_batch", "_LiveTranslatorContentError",
        "_live_translator_uses_anthropic",
        "_live_translator_anthropic_payload", "_live_translator_anthropic_text",
        "_live_translator_endpoint", "_live_translator_sanitize_error_detail",
        "_live_translator_is_content_block", "_live_translator_extract_api_error",
        "_live_translator_raise_http_error", "_live_translator_openai_text",
        "_live_translator_is_echo", "_live_translator_is_protected_name_text", "_live_translator_should_translate",
        "_LiveTranslatorRefusal", "_LiveTranslatorEcho", "_LiveTranslatorTemporaryError",
        "_live_translator_replace_text", "_live_translator_refresh", "_live_translator_lookup",
        "_live_translator_missing_names", "_live_translator_lookup_pretranslated", "_live_translator_schedule_refresh",
        "_live_translator_font_path", "_live_translator_hud_font_path",
        "_live_translator_should_replace_font", "_live_translator_discover_game_fonts",
        "_live_translator_register_font_replacements",
        "_live_translator_local_save_slot_translation", "_live_translator_is_save_metadata",
    }
    constants = {
        "_live_translator_tag_token", "_live_translator_paired_tags", "_live_translator_printf_token",
        "_live_translator_default_config",
        "_live_translator_thinking_hosts", "_live_translator_thinking_host_suffixes",
        "_live_translator_host_pattern", "_live_translator_english_pattern", "_live_translator_chinese_pattern",
        "_live_translator_name_punctuation_pattern", "_live_translator_text_tag_pattern",
        "_live_translator_anthropic_host", "_live_translator_anthropic_version",
        "_live_translator_translation_schema", "_live_translator_content_block_markers",
        "_live_translator_exit_notified",
        "_live_translator_weekday_re", "_live_translator_month_re",
        "_live_translator_save_date_pattern", "_live_translator_save_slot_pattern",
        "_live_translator_icon_font_pattern", "_live_translator_cjk_font_pattern",
        "_live_translator_input_screen_names", "_live_translator_save_metadata_checkers",
    }

    def wanted(node):
        if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
            return node.name in names
        # 服务商规则常量是纯数据，与函数一同从真实源码中取出。
        return isinstance(node, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id in constants for target in node.targets
        )

    # 仅执行实际源码中的纯函数，隔离顶层 Ren'Py 初始化和后台线程。
    selected = ast.Module(body=[node for node in tree.body if wanted(node)], type_ignores=[])
    scope = {
        "_live_translator_builtins_module": __import__("builtins"),
        "_live_translator_text_type": str,
        "_live_translator_re_module": re,
        "_live_translator_io_module": io,
        "_live_translator_os_module": os,
        "_live_translator_json_module": json,
        "_live_translator_log": lambda message: None,
        "_live_translator_plain_dict": dict,
        "_live_translator_plain_set": set,
        "_live_translator_protected_names": {"yoshinorinagira"},
        "_live_translator_name_matchers": [],
        "_live_translator_legacy_dispatch": False,
        "_live_translator_game_rules": {},
        "_live_translator_skip_patterns": [],
    }
    exec(compile(selected, "zz_live_translator.rpy", "exec"), scope)
    return scope


class CacheTests(unittest.TestCase):
    def test_format_matches_installer_and_preview(self):
        path = Path(__file__).with_name("translation-format-cases.json")
        for source, translation, valid in json.loads(path.read_text(encoding="utf-8")):
            with self.subTest(source=source, translation=translation):
                self.assertEqual(self.functions["_live_translator_format_ok"](source, translation), valid)

    def test_unsafe_entries_never_enter_either_cache(self):
        records = [
            ("A normal line.", "测试 [review_missing_name]"),
            ("Open [slot]", "读取 [other]"),
            ("{i}Hello{/i}", "{/i}你好{i}"),
            ("Score: %d", "得分 %s"),
            ("Next [player]", "继续 [player]"),
        ]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "data.jsonl"
            path.write_text("".join(json.dumps(dict(source=s, translation=t)) + "\n" for s, t in records), encoding="utf-8")
            for runtime in (False, True):
                exact, normalized = {}, {}
                count = self.functions["_live_translator_load_cache"](str(path), "test", exact, normalized, runtime)
                self.assertEqual(count, 1)
                self.assertEqual(exact, dict(records[-1:]))
                self.assertEqual(list(normalized), ["Next [player]"])

    def test_malformed_font_and_name_lists_degrade_independently(self):
        scope = load_functions()
        clean = scope["_live_translator_clean_config"]
        for invalid in (None, 7, "bad", {}):
            cfg = clean(dict(font=invalid if invalid != "bad" else "", font_replacements=invalid,
                             font_keep_patterns=invalid, pack_protected_names=invalid,
                             protected_names=["Max", None, {}, " "], skip_patterns=invalid,
                             game_compatibility=invalid))
            self.assertEqual(cfg["font"], scope["_live_translator_default_config"]["font"])
            self.assertEqual(cfg["protected_names"] + cfg["pack_protected_names"], ["Max"])
            self.assertEqual(cfg["game_compatibility"], {})
            for key in ("font_replacements", "font_keep_patterns", "skip_patterns"):
                self.assertEqual(cfg[key], [])
        cfg = clean(dict(font="keep.ttf", font_replacements=["body.ttf", None],
                         game_compatibility=dict(keep_fonts=[{}, "icon.ttf"], input_screens=None,
                                                 persistent_name_lists=["slots", []])))
        self.assertEqual(cfg["font"], "keep.ttf")
        self.assertEqual(cfg["font_replacements"], ["body.ttf"])
        self.assertEqual(cfg["game_compatibility"], dict(keep_fonts=["icon.ttf"], input_screens=[],
                                                         persistent_name_lists=["slots"]))

    def setUp(self):
        self.functions = load_functions()

    def test_only_runtime_cache_ignores_unchanged_sentences(self):
        sentence = "Please open the window."
        records = [
            (sentence, sentence), ("Stay with me!", "陪我！"), ("Stay with me!", "Stay with me!"),
            ("Yoshinori Nagira", "Yoshinori Nagira"), ("U.S.A.", "U.S.A."),
            ("Ludwig van Beethoven.", "Ludwig van Beethoven."),
            ("{b}[first_name] %(last_name)s{/b}", "{b}[first_name] %(last_name)s{/b}"),
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cache.jsonl"
            path.write_text("\n".join(json.dumps({"source": s, "translation": t}) for s, t in records), encoding="utf-8")
            exact, normalized = {}, {}
            load = self.functions["_live_translator_load_cache"]
            self.assertEqual(load(str(path), "runtime", exact, normalized, runtime=True), 5)
            self.assertNotIn(sentence, exact)
            self.assertNotIn(sentence, normalized)
            self.assertEqual(exact["Stay with me!"], "陪我！")
            for source, target in records[3:]:
                self.assertEqual(exact[source], target)
            load(str(path), "pretranslated", exact, normalized)
            self.assertEqual(exact[sentence], sentence)

    def test_short_choices_bypass_only_default_code_pattern(self):
        rule = self.functions["_live_translator_should_translate"]
        patterns = self.functions["_live_translator_skip_patterns"]
        patterns.extend(re.compile(p) for p in self.functions["_live_translator_default_config"]["skip_patterns"])
        for choice in ("YES", "NO", "OK"):
            self.assertTrue(rule(choice))
        self.assertFalse(rule("A_1"))
        patterns.append(re.compile("^OK$"))
        self.assertFalse(rule("OK"))

    def test_bad_bytes_and_truncated_tail_do_not_hide_good_rows(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cache.jsonl"
            content = ('\ufeff{"source":"Hello!", "translation":"你好"}\r\n'.encode()
                       + b'{"source":"\xff"}\nnot JSON\n'
                       + '{"source":"Bye!", "translation":"再见"}\n'.encode()
                       + b'{"source":"end","translation":"\xe4\xb8')
            path.write_bytes(content)
            for runtime in (True, False):
                exact, normalized = {}, {}
                log = self.functions["_live_translator_log"] = Mock()
                count = self.functions["_live_translator_load_cache"](str(path), "test", exact, normalized, runtime)
                self.assertEqual(count, 2)
                self.assertEqual(exact, {"Hello!": "你好", "Bye!": "再见"})
                self.assertEqual(len(normalized), 2)
                log.assert_called_once_with("LiveTranslator: test skipped 3 malformed rows (first at line 2)")
                self.assertEqual(path.read_bytes(), content)

    def test_invalid_disk_rows_do_not_hide_valid_text(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cache.jsonl"
            records = [{"source": "Hello!", "translation": t}
                       for t in ["你好", None, 12, False, [], {}, "", "  "]]
            records += [{"source": None, "translation": "无效"}]
            path.write_text("\n".join(map(json.dumps, records)), encoding="utf-8")
            for runtime in (True, False):
                exact = {}
                count = self.functions["_live_translator_load_cache"](str(path), "test", exact, {}, runtime)
                self.assertEqual(count, 1)
                self.assertEqual(exact, {"Hello!": "你好"})
        echo = self.functions["_live_translator_is_echo"]
        self.assertTrue(echo("I am", "I am"))
        self.assertFalse(echo("NORTH", "NORTH"))

    def test_conflicts_keep_first_fallback_and_exact_variants(self):
        records = [
            {"source": "Hello!", "translation": "你好"},
            {"source": "Hello！", "translation": "您好"},
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cache.jsonl"
            path.write_text("\n".join(json.dumps(record) for record in records), encoding="utf-8")
            exact, normalized = {}, {}
            count = self.functions["_live_translator_load_cache"](str(path), "test", exact, normalized)
        self.assertEqual(count, 2)
        self.assertEqual(exact, {"Hello!": "你好", "Hello！": "您好"})
        self.assertEqual(normalized["Hello!"], ("Hello!", "你好"))

    def test_same_source_updates_and_empty_source_is_ignored(self):
        index = self.functions["_live_translator_index_normalized_source"]
        cache = {}
        index("Hello!", "你好", cache)
        index("Hello!", "您好", cache)
        index(" \t", "空白", cache)
        self.assertEqual(cache, {"Hello!": ("Hello!", "您好")})


def load_camp_buddy_functions():
    source = (Path(__file__).resolve().parents[1] / "game/zz_live_translator_camp_buddy.rpy").read_text(encoding="utf-8")
    block = source.split("init 999 python:\n", 1)[1].split("\n# 游戏原确认屏幕", 1)[0]
    tree = ast.parse(textwrap.dedent(block))
    names = {
        "_live_translator_accepts_end_animation",
        "_live_translator_cb_is_saved_custom_name",
    }
    selected = ast.Module(
        body=[node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names],
        type_ignores=[],
    )
    scope = {
        "_live_translator_to_text": lambda v: v if isinstance(v, str) else str(v),
    }
    exec(compile(selected, "zz_live_translator_camp_buddy.rpy", "exec"), scope)
    return scope


class ReadbackPatchTests(unittest.TestCase):
    def test_signature_check_only_flags_incompatible_change(self):
        accepts = load_camp_buddy_functions()["_live_translator_accepts_end_animation"]
        def legacy(self, value):
            pass
        def modern(self, value, end_animation=True):
            pass
        def flexible(self, value, **kwargs):
            pass
        self.assertFalse(accepts(legacy))
        self.assertTrue(accepts(modern))
        self.assertTrue(accepts(flexible))

    def test_generic_mod_defaults_font_discovery_and_save_metadata(self):
        scope = load_functions()
        self.assertEqual(scope["_live_translator_default_config"]["protected_names"], [])

        scope["_live_translator_config"] = {"font_keep_patterns": [r"custom_symbol"]}
        should_replace = scope["_live_translator_should_replace_font"]
        for english_font in (
            "Fonts/EnterCommand.ttf",
            "fonts/Montserrat-Regular.ttf",
            "fonts/ScriptFont.ttf",
            "fonts/Sketch.otf",
            "gui/font/ArchitectsDaughter.ttf",
        ):
            with self.subTest(replace=english_font):
                self.assertTrue(should_replace(english_font, "C:/Windows/Fonts/msyh.ttc"))

        for kept_font in (
            "DejaVuSans.ttf",
            "live_translator/fonts/myfont.ttf",
            "fonts/controller_icons.ttf",
            "fonts/fontawesome-webfont.ttf",
            "gui/gamepad_prompts.otf",
            "fonts/NotoSansSC-Regular.otf",
            "fonts/SourceHanSansCN-Bold.otf",
            "fonts/HarmonyOS_Sans_SC.ttf",
            "fonts/custom_symbol_pack.ttf",
            "fonts/Target.ttf",
        ):
            with self.subTest(keep=kept_font):
                self.assertFalse(should_replace(kept_font, "fonts/Target.ttf"))

        scope["renpy"] = SimpleNamespace(
            list_files=lambda: [
                "fonts/Body.ttf",
                "fonts/controller_icons.ttf",
                "images/bg.png",
            ],
            style=SimpleNamespace(
                styles={
                    "custom_box": SimpleNamespace(font="Fonts/Body.ttf"),
                    "icon_btn": SimpleNamespace(font="fonts/gamepad_icons.ttf"),
                }
            ),
            get_screen=lambda name: object() if name == "input" else None,
        )
        scope["_live_translator_config"]["font_replacements"] = ["fonts/Forced.ttf"]
        discovered = scope["_live_translator_discover_game_fonts"]("C:/Windows/Fonts/msyh.ttc")
        self.assertEqual(discovered, ["fonts/Body.ttf", "Fonts/Body.ttf", "fonts/Forced.ttf"])

        slot_tr = scope["_live_translator_local_save_slot_translation"]
        self.assertEqual(slot_tr("Save Slot 12"), "存档位 12")
        self.assertEqual(slot_tr("Slot 3"), "存档位 3")
        self.assertEqual(slot_tr("Save Slot"), "存档位")
        self.assertIsNone(slot_tr("Slot Machine"))

        is_meta = scope["_live_translator_is_save_metadata"]
        self.assertTrue(is_meta("Monday, January 05 2026, 14:30"))
        self.assertTrue(is_meta("Mon, Jan 5, 2026 2:30 PM"))
        self.assertTrue(is_meta("05 Jan 2026, 14:30:09"))
        self.assertTrue(is_meta("Typing fragment"))

        scope["renpy"].get_screen = lambda name: None
        scope["save_name"] = "Chapter 2 - Beach"
        self.assertTrue(is_meta("Chapter 2 - Beach"))
        self.assertFalse(is_meta("Normal dialogue line."))

        cb_scope = load_camp_buddy_functions()
        cb_scope["persistent"] = SimpleNamespace(save_name=["My Custom Save"])
        scope["_live_translator_save_metadata_checkers"].append(
            cb_scope["_live_translator_cb_is_saved_custom_name"]
        )
        self.assertTrue(is_meta("My Custom Save"))


class RuntimeTests(unittest.TestCase):
    def test_format_failure_isolated_to_one_model_result(self):
        s = self.scope
        sources = ["A normal line.", "Hello [name]"]
        s["_live_translator_pending"].update(sources)
        s["_live_translator_finish_batch"](sources, ["测试 [review_missing_name]", "你好 [name]"])
        self.assertEqual(s["_live_translator_runtime_cache"], {"Hello [name]": "你好 [name]"})
        self.assertIn(sources[0], s["_live_translator_failures"])
        self.assertFalse(s["_live_translator_pending"])
        s["_live_translator_append_cache"].assert_called_once_with(sources[1], "你好 [name]")

    def test_normalization_must_not_change_expression(self):
        s = self.scope
        key = "Say [names['A B']]"
        record = (key, "说 [names['A B']]")
        s["_live_translator_pretranslated_normalized_cache"][key] = record
        s["_live_translator_runtime_normalized_cache"][key] = record
        for lookup in ("_live_translator_lookup_pretranslated", "_live_translator_lookup"):
            self.assertIsNone(s[lookup]("Say [names['A  B']]"))
            self.assertEqual(s[lookup]("Say  [names['A B']]"), record[1])

    def setUp(self):
        self.scope = load_functions()
        self.scope.update({
            "_live_translator_config": {"enabled": True, "model": "mock", "batch_size": 1},
            "_live_translator_default_config": {"system_prompt": "mock"},
            "_live_translator_name_prompt_rule": "names",
            "_live_translator_state": {"generation": 0, "request_count": 0, "success_count": 0},
            "_live_translator_failures": {},
            "_live_translator_isolated": set(),
            "_live_translator_pretranslated_count": 0,
            "_live_translator_runtime_cache_count": 0,
            "_live_translator_pretranslated_cache": {},
            "_live_translator_pretranslated_normalized_cache": {},
            "_live_translator_runtime_cache": {},
            "_live_translator_runtime_normalized_cache": {},
            "_live_translator_index_normalized_source": lambda source, translation, cache: None,
            "_live_translator_append_cache": Mock(),
            "renpy": Mock(is_init_phase=lambda: True),
            "_live_translator_api_key": lambda: "mock-key",
            "_live_translator_endpoint": lambda: "mock://no-network",
            "_live_translator_runtime_api_ready": lambda: True,
            "_live_translator_time_module": time,
            "_live_translator_queue": deque(),
            "_live_translator_lock": threading.Condition(),
            "_live_translator_pending": set(),
            "_live_translator_retry_after": {},
            "_live_translator_previous_replace_text": None,
            "_live_translator_local_weekday_translation": lambda source: None,
            "_live_translator_local_save_slot_translation": lambda source: None,
            "_live_translator_local_image_not_found_translation": lambda source: None,
            "_live_translator_is_save_metadata": lambda source: False,
        })
        self.requests = Mock()
        self.requests.exceptions.Timeout = TimeoutError
        self.requests.exceptions.ConnectionError = ConnectionError
        self.requests.Session.return_value = MagicMock()
        self.local_session = self.requests.Session.return_value.__enter__.return_value
        self.local_session.post.return_value = self.requests.post.return_value
        self.module_patch = patch.dict("sys.modules", {"requests": self.requests})
        self.module_patch.start()
        self.addCleanup(self.module_patch.stop)

    def response(self, payload):
        self.requests.post.return_value.json.return_value = {
            "choices": [{"message": {"content": json.dumps(payload)}}]
        }

    def test_hand_translation_precedes_code_filter_and_disallows_renamed_cache(self):
        self.scope["_live_translator_pretranslated_cache"]["OK"] = "确定"
        self.scope["_live_translator_skip_patterns"] = [re.compile("^[A-Z]+$")]
        self.assertEqual(self.scope["_live_translator_replace_text"]("OK"), "确定")
        with patch.dict(self.scope, {"_live_translator_is_save_metadata": lambda source: True}):
            self.assertEqual(self.scope["_live_translator_replace_text"]("OK"), "OK")
        self.scope["_live_translator_name_matchers"] = [("Max", re.compile(r"(?<![A-Za-z0-9])Max(?![A-Za-z0-9])", re.I))]
        self.response({"translations": ["他来了。"]})
        self.scope["_live_translator_process_batch"](["Max arrived."], 0)
        self.assertIn("Max", self.sent_payload()["messages"][0]["content"])
        self.scope["_live_translator_append_cache"].assert_not_called()
        self.assertNotIn("Max arrived.", self.scope["_live_translator_runtime_cache"])
        self.assertEqual(self.scope["_live_translator_missing_names"]("Maximum", "最大"), [])

    def test_style_variants_resolve_in_one_font_lookup(self):
        target = "fonts/Custom.ttf"
        body = "fonts/Body.ttf"
        variants = {(False, True): "Italic", (True, False): "Bold", (True, True): "BoldItalic"}
        fonts = [body] + ["fonts/%s.ttf" % name for name in variants.values()]
        mappings = {(body, b, i): ("fonts/%s.ttf" % name, False, False)
                    for (b, i), name in variants.items()}
        self.scope["config"] = SimpleNamespace(font_replacement_map=mappings)
        register = self.scope["_live_translator_register_font_replacements"]
        for _ in range(2):
            register(fonts, target)
            for bold, italic in [(False, False), *variants]:
                self.assertEqual(mappings[body, bold, italic], (target, bold, italic))

    def test_keep_special_font_mappings(self):
        self.scope["_live_translator_game_rules"] = {"keep_fonts": ["Paraluman_baybayin_font-Rg-edit.ttf"]}
        self.scope["_live_translator_config"]["font_keep_patterns"] = [r"Handwritten"]
        target = "fonts/Custom.ttf"
        body = "fonts/Body.ttf"
        special = ["fonts/Paraluman_baybayin_font-Rg-edit.ttf", "fonts/Icons.ttf",
                   "fonts/SourceHanSans.otf", "fonts/Handwritten.ttf", target, "image_font", object()]
        for font in special:
            with self.subTest(font=font):
                self.assertFalse(self.scope["_live_translator_should_replace_font"](font, target))
                mappings = {(body, False, True): (font, False, False),
                            (body, True, False): ("fonts/Unknown.ttf", False, False),
                            (body, False, False): ("fonts/Other.ttf", False, False)}
                candidates = [body, "fonts/Other.ttf"]
                if isinstance(font, str):
                    # 显式补充的路径可能绕过自动发现，仍需保护已有映射的两端。
                    candidates.append(font)
                    mappings[font, True, True] = (body, False, False)
                original = mappings.copy()
                self.scope["config"] = SimpleNamespace(font_replacement_map=mappings)
                self.scope["_live_translator_register_font_replacements"](candidates, target)
                for key, value in original.items():
                    self.assertEqual(mappings[key], value)

    def test_invalid_translations_are_rejected(self):
        for payload in ({"translations": [None]}, {"translations": [123]},
                        {"translations": [True]}, {"translations": [{}]},
                        {"translations": {"wrong": "value"}}, [],
                        {"translations": [""]}, {"translations": []}):
            with self.subTest(payload=payload):
                self.response(payload)
                with self.assertRaises(ValueError):
                    self.scope["_live_translator_request_batch"](["Hello"])

    def sent_payload(self):
        return json.loads(self.requests.post.call_args.kwargs["data"].decode("utf-8"))

    def test_strict_provider_payload_omits_thinking(self):
        self.scope["_live_translator_config"]["base_url"] = "https://api.openai.com/v1"
        self.response({"translations": ["你好"]})
        self.scope["_live_translator_request_batch"](["Hello"])
        payload = self.sent_payload()
        self.assertNotIn("thinking", payload)
        self.assertNotIn("temperature", payload)
        self.assertNotIn("max_tokens", payload)
        self.assertEqual(payload["max_completion_tokens"], 2400)

    def test_openai_ignores_thinking_enabled_and_omits_temperature(self):
        self.scope["_live_translator_config"].update(
            {"base_url": "https://api.openai.com/v1", "thinking_enabled": True}
        )
        self.response({"translations": ["你好"]})
        self.scope["_live_translator_request_batch"](["Hello"])
        payload = self.sent_payload()
        self.assertNotIn("thinking", payload)
        self.assertNotIn("temperature", payload)
        self.assertNotIn("max_tokens", payload)
        self.assertEqual(payload["max_completion_tokens"], 2400)

    def test_known_provider_payload_disables_thinking(self):
        self.scope["_live_translator_config"]["base_url"] = "https://API.deepseek.com"
        self.response({"translations": ["你好"]})
        self.scope["_live_translator_request_batch"](["Hello"])
        payload = self.sent_payload()
        self.assertEqual(payload["thinking"], {"type": "disabled"})
        self.assertIn("temperature", payload)

    def test_provider_options_match_manager_rules(self):
        apply = self.scope["_live_translator_apply_provider_options"]
        self.assertNotIn("thinking", apply({"max_tokens": 1, "temperature": 0.1}, "generativelanguage.googleapis.com", False))
        self.assertIn("thinking", apply({"max_tokens": 1, "temperature": 0.1}, "ark.cn-beijing.volces.com", False))
        self.assertEqual(apply({"max_tokens": 1, "temperature": 0.1}, "127.0.0.1", True)["thinking"], {"type": "enabled"})
        openai_enabled = apply({"max_tokens": 1, "temperature": 0.1}, "api.openai.com", True)
        self.assertEqual(openai_enabled, {"max_completion_tokens": 1})

    def http_error_response(self, status_code, body):
        resp = Mock()
        resp.status_code = status_code
        resp.text = body
        resp.raise_for_status.side_effect = RuntimeError("HTTP %d" % status_code)
        self.requests.post.return_value = resp

    def test_http_400_content_risk_is_content_error_and_isolates_batch(self):
        self.scope["_live_translator_config"]["batch_size"] = 2
        self.http_error_response(
            400,
            json.dumps({"error": {"message": "Content Exists Risk", "type": "invalid_request_error"}})
        )
        self.scope["_live_translator_enqueue"]("Normal line")
        self.scope["_live_translator_enqueue"]("Blocked line")
        self.run_one_batch()
        self.assertEqual(self.scope["_live_translator_isolated"], {"Normal line", "Blocked line"})
        for attempts, kind, message in self.scope["_live_translator_failures"].values():
            self.assertEqual((attempts, kind), ({}, "split"))
            self.assertIn("内容审查", message)
            self.assertIn("Content Exists Risk", message)

    def test_http_400_parameter_error_preserves_detail_without_auto_retry(self):
        self.http_error_response(400, json.dumps({"error": {"message": "Unsupported value: temperature"}}))
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()
        self.assertFalse(self.scope["_live_translator_retry_after"])
        self.assertIn("HTTP 400", self.status())
        self.assertIn("temperature", self.status())

    def test_http_error_detail_redacts_api_key(self):
        self.http_error_response(
            401,
            json.dumps({"error": {"message": "Incorrect API key provided: mock-key"}})
        )
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()
        last_error = self.status()
        self.assertIn("***", last_error)
        self.assertNotIn("mock-key", last_error)

    def test_openai_content_filter_refusal_and_blank_content_are_content_errors(self):
        content_error = self.scope["_LiveTranslatorContentError"]
        self.requests.post.return_value.json.return_value = {
            "choices": [{"finish_reason": "content_filter", "message": {"content": ""}}]
        }
        with self.assertRaises(content_error) as ctx_filter:
            self.scope["_live_translator_request_batch"](["Hello"])
        self.assertIn("内容审查", str(ctx_filter.exception))

        self.requests.post.return_value.json.return_value = {
            "choices": [{"finish_reason": "stop", "message": {"content": None, "refusal": "Policy refusal"}}]
        }
        with self.assertRaises(content_error) as ctx_refusal:
            self.scope["_live_translator_request_batch"](["Hello"])
        self.assertIn("拒绝", str(ctx_refusal.exception))

        self.requests.post.return_value.json.return_value = {
            "choices": [{"finish_reason": "stop", "message": {"content": "   "}}]
        }
        with self.assertRaises(content_error):
            self.scope["_live_translator_request_batch"](["Hello"])

    def use_claude(self):
        self.scope["_live_translator_config"].update(
            {"base_url": "https://api.anthropic.com/v1", "model": "claude-haiku-5-5"}
        )
        self.use_real_endpoint()

    def use_real_endpoint(self):
        # setUp 用桩替换了地址函数，请求协议用例直接验证真实的地址拼接规则。
        self.scope["_live_translator_endpoint"] = load_functions()["_live_translator_endpoint"]
        self.scope["_live_translator_endpoint"].__globals__.update(self.scope)

    def claude_response(self, content, stop_reason="end_turn"):
        self.requests.post.return_value.json.return_value = {
            "type": "message", "role": "assistant", "content": content, "stop_reason": stop_reason,
        }

    def test_claude_request_uses_messages_api(self):
        self.use_claude()
        self.claude_response([
            {"type": "thinking", "thinking": "", "signature": "sig"},
            {"type": "text", "text": json.dumps({"translations": ["你好"]})},
        ])
        self.assertEqual(self.scope["_live_translator_request_batch"](["Hello"]), ["你好"])
        call = self.requests.post.call_args
        self.assertEqual(call.args[0], "https://api.anthropic.com/v1/messages")
        self.assertEqual(call.kwargs["headers"]["x-api-key"], "mock-key")
        self.assertEqual(call.kwargs["headers"]["anthropic-version"], "2023-06-01")
        self.assertNotIn("Authorization", call.kwargs["headers"])
        payload = self.sent_payload()
        self.assertEqual(payload["model"], "claude-haiku-5-5")
        self.assertEqual(payload["system"], "mock names")
        self.assertEqual(payload["messages"], [{"role": "user", "content": '{"texts": ["Hello"]}'}])
        self.assertEqual(payload["max_tokens"], 2400)
        # 当前 Claude 模型拒绝非默认采样参数与 thinking 关闭写法，均不得发送。
        for forbidden in ("temperature", "thinking", "response_format"):
            self.assertNotIn(forbidden, payload)
        self.assertEqual(payload["output_config"]["effort"], "low")
        schema = payload["output_config"]["format"]["schema"]
        self.assertEqual(payload["output_config"]["format"]["type"], "json_schema")
        self.assertFalse(schema["additionalProperties"])
        self.assertEqual(schema["required"], ["translations"])

    def test_claude_thinking_and_format_switches(self):
        self.use_claude()
        self.scope["_live_translator_config"].update({"thinking_enabled": True, "json_response_format": False})
        self.claude_response([{"type": "text", "text": '{"translations":["你好"]}'}])
        self.scope["_live_translator_request_batch"](["Hello"])
        self.assertNotIn("output_config", self.sent_payload())

    def test_claude_endpoint_accepts_full_messages_url(self):
        self.use_claude()
        self.scope["_live_translator_config"]["base_url"] = "https://api.anthropic.com/v1/messages/"
        self.assertEqual(self.scope["_live_translator_endpoint"](), "https://api.anthropic.com/v1/messages")

    def test_claude_refusal_is_content_error(self):
        self.use_claude()
        self.claude_response([], stop_reason="refusal")
        with self.assertRaises(self.scope["_LiveTranslatorContentError"]):
            self.scope["_live_translator_request_batch"](["Hello"])

    def test_valid_translations_are_accepted(self):
        self.response({"translations": ["  你好  "]})
        self.assertEqual(self.scope["_live_translator_request_batch"](["Hello"]), ["你好"])

    def test_disabled_confirm_preserves_source_without_queueing(self):
        self.scope["_live_translator_config"]["enabled"] = False
        self.assertEqual(self.scope["_live_translator_confirm_message"]("Hello"), "Hello")
        self.scope["_live_translator_lookup"] = lambda text: None
        self.assertEqual(self.scope["_live_translator_confirm_message"]("Uncached"), "Uncached")
        self.scope["_live_translator_enqueue"]("Direct enqueue")
        self.assertFalse(self.scope["_live_translator_queue"])
        self.assertFalse(self.scope["_live_translator_pending"])

    def test_disable_before_send_skips_network(self):
        # 在读取密钥时模拟 F9，覆盖组批完成到发送之间再次检查开关的分支。
        def key():
            self.scope["_live_translator_config"]["enabled"] = False
            return "mock-key"
        self.scope["_live_translator_api_key"] = key
        self.assertIsNone(self.scope["_live_translator_request_batch"](["Hello"]))
        self.requests.post.assert_not_called()

    def run_one_batch(self):
        self.scope["_live_translator_work_once"]()

    def status(self):
        self.scope["_live_translator_show_status"]()
        return self.scope["renpy"].notify.call_args.args[0]

    def test_disabled_batch_releases_pending_and_can_be_requeued(self):
        self.scope["_live_translator_enqueue"]("Hello")
        self.scope["_live_translator_config"]["enabled"] = False
        self.run_one_batch()
        self.requests.post.assert_not_called()
        self.assertFalse(self.scope["_live_translator_pending"])
        self.scope["_live_translator_config"]["enabled"] = True
        self.scope["_live_translator_enqueue"]("Hello")
        self.response({"translations": ["你好"]})
        finish = Mock()
        self.scope["_live_translator_finish_batch"] = finish
        self.run_one_batch()
        finish.assert_called_once_with(["Hello"], ["你好"])

    def test_invalid_config_numbers_do_not_stop_worker(self):
        self.scope["_live_translator_config"].update(
            {"batch_size": "abc", "batch_wait_ms": None, "retry_cooldown_seconds": "x"}
        )
        self.scope["_live_translator_enqueue"]("Hello")
        self.response({"translations": [None]})
        self.run_one_batch()
        self.assertFalse(self.scope["_live_translator_pending"])
        self.assertGreater(self.scope["_live_translator_retry_after"]["Hello"], time.time())
        self.assertIn("API", self.scope["_live_translator_failures"]["Hello"][2])

    def test_failure_handler_error_still_releases_pending(self):
        self.scope["_live_translator_enqueue"]("Hello")
        self.requests.post.side_effect = RuntimeError("network down")
        self.scope["_live_translator_fail_batch"] = Mock(side_effect=UnicodeDecodeError("ascii", b"\xe6", 0, 1, "bad"))
        self.run_one_batch()
        self.assertFalse(self.scope["_live_translator_pending"])
        # 线程仍可继续处理后续批次。
        self.requests.post.side_effect = None
        self.response({"translations": ["你好"]})
        finish = Mock()
        self.scope["_live_translator_finish_batch"] = finish
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()
        finish.assert_called_once_with(["Hello"], ["你好"])

    def test_error_text_survives_unprintable_exception(self):
        class Unprintable(Exception):
            def __str__(self):
                raise UnicodeDecodeError("ascii", b"\xe6", 0, 1, "bad")
        self.assertIn("Unprintable", self.scope["_live_translator_error_text"](Unprintable()))
        self.assertEqual(self.scope["_live_translator_error_text"](RuntimeError("中文")), "中文")

    def simulate_cooldown(self):
        # 等待时推进虚拟时钟，由真实调度器自行取出到期任务。
        clock = Mock(return_value=1000.0)
        self.scope["_live_translator_time_module"] = Mock(time=clock)
        def advance(seconds):
            self.assertIsNotNone(seconds, "没有待处理任务，工作线程将永久等待")
            clock.return_value += seconds
        self.scope["_live_translator_lock"].wait = Mock(side_effect=advance)

    def test_repeated_invalid_content_is_abandoned(self):
        self.simulate_cooldown()
        self.response({"translations": []})
        self.scope["_live_translator_enqueue"]("Bad")
        for _ in range(3):
            self.run_one_batch()
        self.assertFalse(self.scope["_live_translator_enqueue"]("Bad"))
        self.assertIn("其他失败 1 条", self.status())
        self.assertEqual(self.requests.post.call_count, 3)

    def test_timeout_and_rate_limit_retry_with_cooldown_and_stop(self):
        self.simulate_cooldown()
        self.http_error_response(429, json.dumps({"error": "rate limited"}))
        self.requests.post.return_value.headers = {"Retry-After": "45"}
        self.requests.post.side_effect = [TimeoutError("timeout"), self.requests.post.return_value, self.requests.post.return_value]
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()
        self.assertIn("等待重试 1 条", self.status())
        self.run_one_batch()
        self.run_one_batch()
        self.assertEqual(self.scope["_live_translator_time_module"].time(), 1075)
        self.assertFalse(self.scope["_live_translator_enqueue"]("Hello"))
        self.assertIn("HTTP 429", self.status())
        self.assertNotIn("服务商拒绝", self.status())

    def test_invalid_multi_batch_isolates_sources(self):
        self.scope["_live_translator_config"]["batch_size"] = 2
        self.response({"translations": ["只有一条"]})
        self.scope["_live_translator_enqueue"]("A")
        self.scope["_live_translator_enqueue"]("B")
        self.run_one_batch()
        self.assertEqual(self.scope["_live_translator_isolated"], {"A", "B"})
        split = self.scope["_live_translator_split_batch"]
        self.assertEqual(split(["A", "C", "B", "D"]), [["A"], ["B"], ["C", "D"]])

    def test_success_clears_error_and_failure_state(self):
        self.scope["_live_translator_failures"]["Hello"] = ({"invalid": 2}, "invalid", "old error")
        self.scope["_live_translator_isolated"].add("Hello")
        self.scope["_live_translator_finish_batch"](["Hello"], ["你好"])
        self.assertNotIn("Hello", self.scope["_live_translator_failures"])
        self.assertNotIn("Hello", self.scope["_live_translator_isolated"])
        self.assertEqual(self.scope["_live_translator_runtime_cache"]["Hello"], "你好")

    def test_static_screen_recovers_without_user_input_and_retains_refusal(self):
        self.scope["_live_translator_config"].update(batch_size=2, pending_text="…")
        render = self.scope["_live_translator_replace_text"]
        blocked, good = "This line was refused.", "Where is the station?"
        self.assertEqual([render(blocked), render(good)], ["…", "…"])
        self.http_error_response(400, json.dumps({"error": "Content Exists Risk"}))
        refused = self.requests.post.return_value
        translated = Mock(status_code=200)
        translated.json.return_value = {"choices": [{"message": {"content": json.dumps({"translations": ["车站在哪里？"]})}}]}
        self.requests.post.side_effect = [refused, refused, translated]
        self.scope["renpy"].is_init_phase = lambda: False
        self.run_one_batch()
        self.run_one_batch()
        batches = [json.loads(json.loads(call.kwargs["data"])["messages"][-1]["content"])["texts"]
                   for call in self.requests.post.call_args_list]
        self.assertEqual(batches, [[blocked, good], [blocked], [good]])
        self.assertEqual([render(blocked), render(good)], [blocked, "车站在哪里？"])
        self.assertIn("服务商拒绝 1 条", self.status())
        self.assertNotIn("等待重试", self.status())
        self.assertFalse(self.scope["_live_translator_queue"])
        self.scope["renpy"].invoke_in_main_thread.assert_called_with(self.scope["_live_translator_refresh"], [good])

    def test_refresh_invalidates_only_widgets_containing_changed_text(self):
        class TextWidget:
            def __init__(self, text):
                self.text = [text]
                self.dirty = False

        changed = TextWidget("{i}Where is the station?{/i}")
        other = TextWidget("Settings")
        screen = Mock()
        def visit(callback):
            for widget in (screen, changed, other):
                callback(widget)
        screen.visit_all.side_effect = visit
        api = self.scope["renpy"]
        api.is_init_phase = lambda: False
        api.get_showing_tags.return_value = ["fixture"]
        api.get_screen.return_value = screen
        self.scope.update(config=SimpleNamespace(layers=["screens"]), _live_translator_text_displayable=TextWidget)
        self.scope["_live_translator_refresh"](["Where is the station?"])
        self.assertTrue(changed.dirty)
        self.assertFalse(other.dirty)
        api.redraw.assert_called_once_with(changed, 0)
        api.restart_interaction.assert_called_once()

    def test_echo_retries_only_echoed_line_once_after_a_timeout(self):
        self.simulate_cooldown()
        self.scope["_live_translator_config"]["batch_size"] = 2
        sentence, good = "Please open the window.", "Good morning!"
        for source in (sentence, good):
            self.scope["_live_translator_enqueue"](source)
        self.requests.post.side_effect = TimeoutError("timeout")
        self.run_one_batch()
        self.requests.post.side_effect = None
        self.response({"translations": [sentence, "早安！"]})
        self.run_one_batch()
        self.assertEqual(self.scope["_live_translator_runtime_cache"], {good: "早安！"})
        self.response({"translations": [sentence]})
        self.run_one_batch()
        self.assertEqual(json.loads(self.sent_payload()["messages"][-1]["content"])["texts"], [sentence])
        self.assertFalse(self.scope["_live_translator_enqueue"](sentence))
        self.assertIn("模型返回原文 1 条", self.status())
        self.scope["_live_translator_append_cache"].assert_called_once_with(good, "早安！")

    def test_f9_cancels_cooldown_and_discards_inflight_reply_after_reenable(self):
        self.simulate_cooldown()
        enqueue = self.scope["_live_translator_enqueue"]
        toggle = self.scope["_live_translator_toggle"]
        enqueue("Old")
        self.requests.post.side_effect = TimeoutError("timeout")
        self.run_one_batch()
        enqueue("Hello")
        self.response({"translations": ["旧回复"]})
        def toggle_during_request(*args, **kwargs):
            toggle()
            toggle()
            enqueue("Hello")
            return self.requests.post.return_value
        self.requests.post.side_effect = toggle_during_request
        self.run_one_batch()
        self.assertFalse(self.scope["_live_translator_retry_after"])
        self.assertFalse(self.scope["_live_translator_runtime_cache"])
        self.assertEqual(self.scope["_live_translator_pending"], {"Hello"})
        self.requests.post.side_effect = None
        self.response({"translations": ["新回复"]})
        self.run_one_batch()
        self.assertEqual(self.scope["_live_translator_runtime_cache"], {"Hello": "新回复"})

    def test_invalid_batch_never_reaches_cache_writer(self):
        self.scope["_live_translator_enqueue"]("Hello")
        self.response({"translations": [None]})
        finish, fail = Mock(), Mock()
        self.scope["_live_translator_finish_batch"] = finish
        self.scope["_live_translator_fail_batch"] = fail
        self.run_one_batch()
        finish.assert_not_called()
        fail.assert_called_once()

    def test_hud_snapshot_escapes_renpy_markup_and_toggles_cleanly(self):
        self.scope["renpy"].is_init_phase = lambda: False
        self.scope["_live_translator_config"]["model"] = "gpt-test-[v1]"
        self.http_error_response(
            400,
            json.dumps({"error": {"message": 'Bad JSON {"field": [1]}'}})
        )
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()

        snap = self.scope["_live_translator_status_snapshot"]()
        self.assertTrue(snap["ready"])
        self.assertEqual(snap["headline"], "运行中")
        self.assertEqual(snap["model"], "gpt-test-[[v1]")
        self.assertIn('{{"field": [[1]}', snap["detail"])

        toggle_hud = self.scope["_live_translator_toggle_hud"]
        self.assertIsNone(toggle_hud())
        self.assertTrue(self.scope["_live_translator_state"]["hud_visible"])
        self.assertIsNone(toggle_hud())
        self.assertFalse(self.scope["_live_translator_state"]["hud_visible"])

    def test_hud_font_uses_a_loadable_fallback(self):
        self.scope["_live_translator_config"]["font"] = "custom.ttf"
        self.scope["_live_translator_default_config"]["font"] = "system.ttc"
        available_fonts = {"custom.ttf", "system.ttc"}
        self.scope["_live_translator_font_available"] = available_fonts.__contains__
        select_font = self.scope["_live_translator_hud_font_path"]

        self.assertEqual(select_font(), "custom.ttf")
        available_fonts.remove("custom.ttf")
        self.assertEqual(select_font(), "system.ttc")
        available_fonts.remove("system.ttc")
        self.assertEqual(select_font(), "DejaVuSans.ttf")

    def test_loopback_allows_empty_api_key_and_sends_pid_header(self):
        self.scope["_live_translator_config"]["base_url"] = "http://127.0.0.1:18321/v1"
        self.scope["_live_translator_config"]["model"] = "local-managed"
        self.scope["_live_translator_api_key"] = lambda: ""
        self.assertTrue(self.scope["_live_translator_is_loopback"]())
        self.assertTrue(self.scope["_live_translator_runtime_api_ready"]())

        snap = self.scope["_live_translator_status_snapshot"]()
        self.assertTrue(snap["ready"])
        self.assertEqual(snap["headline"], "运行中")

        self.response({"translations": ["你好"]})
        self.scope["_live_translator_enqueue"]("Hello")
        self.run_one_batch()

        headers = self.local_session.post.call_args.kwargs["headers"]
        self.assertEqual(self.local_session.post.call_args.kwargs["timeout"], 630)
        self.assertNotIn("Authorization", headers)
        self.assertEqual(headers.get("X-Renpy-Pid"), str(os.getpid()))
        self.assertIs(self.local_session.trust_env, False)
        self.requests.post.assert_not_called()
        self.assertEqual(self.scope["_live_translator_runtime_cache"], {"Hello": "你好"})

    def setup_magpie(self):
        self.scope["_live_translator_config"].update(
            base_url="http://127.0.0.1:3425/v1",
            use_magpie=True,
            model="group/translation",
        )
        self.scope["_live_translator_api_key"] = lambda: ""
        self.use_real_endpoint()

    @patch("http.client.HTTPConnection")
    def test_magpie_sends_its_client_label_and_the_selected_routing_group(self, connect):
        self.setup_magpie()
        conn = connect.return_value
        hello = Mock(status=200)
        hello.read.return_value = b'{"name":"magpie","version":"1"}'
        reply = Mock(status=200)
        reply.read.return_value = json.dumps({
            "choices": [{"message": {"content": json.dumps({"translations": ["你好"]})}}]
        }).encode()
        conn.getresponse.side_effect = [hello, reply, Mock(status=302)]
        translate = self.scope["_live_translator_request_batch"]
        self.assertEqual(translate(["Hello"]), ["你好"])
        connect.assert_called_once_with("127.0.0.1", 3425, timeout=2)
        self.assertEqual(conn.request.call_args_list[0].args, ("GET", "/api/hello"))
        self.assertEqual(conn.auto_open, 0)
        method, path, data, headers = conn.request.call_args.args
        self.assertEqual((method, path), ("POST", "/v1/chat/completions"))
        self.assertEqual(headers["Authorization"], "Bearer magpie-renpytranslator")
        self.assertEqual(json.loads(data)["model"], "group/translation")
        with self.assertRaisesRegex(RuntimeError, "Magpie"):
            translate(["Again"])
        self.assertEqual(conn.request.call_args.args, ("GET", "/api/hello"))
        self.assertEqual(conn.request.call_count, 3)
        self.assertEqual(self.scope["_live_translator_state"]["request_count"], 1)
        self.scope["_live_translator_notify_local_exit"]()
        self.local_session.post.assert_not_called()

    @patch("http.client.HTTPConnection")
    def test_magpie_refuses_wrong_service_without_sending_content(self, connect):
        self.setup_magpie()
        translate = self.scope["_live_translator_request_batch"]
        for address in ("http://example.org/v1", "http://localhost@elsewhere/v1",
                        "http://127.0.0.1:0/v1", "http://127.0.0.1:3425/other"):
            self.scope["_live_translator_config"]["base_url"] = address
            with self.assertRaisesRegex(RuntimeError, "Magpie"):
                translate(["Hello"])
        connect.assert_not_called()
        self.scope["_live_translator_config"]["base_url"] = "http://[::1]:3425/v1/chat/completions"
        conn = connect.return_value
        response = conn.getresponse.return_value
        response.status = 200
        for raw in (b'{"name":"other","version":"1"}', b'{"name":"magpie","version":" "}',
                    b'{"name":"magpie","version":1}', b'invalid', b' ' * 4096 + b'{}'):
            conn.reset_mock()
            response.read.return_value = raw
            with self.assertRaisesRegex(RuntimeError, "Magpie"):
                translate(["Hello"])
            conn.request.assert_called_once_with("GET", "/api/hello")
            response.read.assert_called_once_with(4097)
            conn.close.assert_called_once()
        conn.reset_mock()
        response.read.return_value = b'{"name":"magpie","version":"1"}'
        self.assertIsNone(self.scope["_live_translator_request_batch"](["Hello"], generation=1))
        conn.request.assert_called_once_with("GET", "/api/hello")
        self.assertEqual(self.scope["_live_translator_state"]["request_count"], 0)
        self.requests.post.assert_not_called()
        self.local_session.post.assert_not_called()

    def test_loopback_exit_uses_direct_session(self):
        self.scope["_live_translator_config"]["base_url"] = "http://[::1]:18321/v1/chat/completions"
        self.scope["_live_translator_notify_local_exit"]()
        self.scope["_live_translator_notify_local_exit"]()

        self.assertIs(self.local_session.trust_env, False)
        self.local_session.post.assert_called_once()
        call = self.local_session.post.call_args
        self.assertEqual(call.args[0], "http://[::1]:18321/v1/session/exit")
        self.assertEqual(json.loads(call.kwargs["data"]), {"pid": os.getpid()})
        self.requests.post.assert_not_called()

    def test_custom_apis_keep_the_configured_request_timeout(self):
        config = self.scope["_live_translator_config"]
        config["request_timeout_seconds"] = 15
        self.response({"translations": ["你好"]})
        for base, model, post in [
            ("https://example.org/v1", "local-managed", self.requests.post),
            ("http://localhost:11434/v1", "other-local-model", self.local_session.post),
        ]:
            with self.subTest(base=base):
                config.update(base_url=base, model=model)
                self.scope["_live_translator_request_batch"](["Hello"])
                self.assertEqual(post.call_args.kwargs["timeout"], 15)

    def test_ipv6_loopback_and_think_block_stripping(self):
        self.scope["_live_translator_config"]["base_url"] = "http://[::1]:18321/v1"
        self.assertEqual(self.scope["_live_translator_api_host"](), "[::1]")
        self.assertTrue(self.scope["_live_translator_is_loopback"]())

        extracted = self.scope["_live_translator_extract_json"](
            '<think>考虑一下 {"draft": 1}</think>\n{"translations": ["你好"]}'
        )
        self.assertEqual(extracted, {"translations": ["你好"]})


if __name__ == "__main__":
    unittest.main()
