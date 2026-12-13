# Ren'Py 7 / 8 通用实时翻译模组（兼容 Python 2.7 / 3.x）。
# 所有网络请求都在后台线程执行，避免阻塞游戏渲染。

init 999 python:
    # Ren'Py 的 Python 块共享游戏 store，必须使用独有别名避免被剧情变量覆盖。
    import io as _live_translator_io_module
    import json as _live_translator_json_module
    import os as _live_translator_os_module
    import re as _live_translator_re_module
    import threading as _live_translator_threading_module
    import time as _live_translator_time_module

    from collections import deque as _live_translator_deque
    from renpy.text.text import Text as _live_translator_text_displayable

    try:
        import __builtin__ as _live_translator_builtins_module
    except ImportError:
        import builtins as _live_translator_builtins_module

    # Ren'Py 把脚本里的 dict/set 及字面量替换成可回滚容器，修改时会写入回滚日志
    # 并复制整个容器；缓存会在后台线程频繁修改，因此一律使用 Python 原生容器。
    _live_translator_plain_dict = _live_translator_builtins_module.dict
    _live_translator_plain_set = _live_translator_builtins_module.set

    try:
        _live_translator_text_type = unicode
    except NameError:
        _live_translator_text_type = str

    _live_translator_directory = _live_translator_os_module.path.join(
        renpy.config.gamedir, "live_translator"
    )
    _live_translator_config_path = _live_translator_os_module.path.join(
        _live_translator_directory, "config.json"
    )
    _live_translator_cache_path = _live_translator_os_module.path.join(
        _live_translator_directory, "cache.jsonl"
    )
    _live_translator_pretranslated_path = (
        _live_translator_os_module.path.join(
            _live_translator_directory, "pretranslated.jsonl"
        )
    )

    _live_translator_name_prompt_rule = (
        u"所有人物姓名必须保持英文原样，不得翻译、音译或改写。"
    )

    _live_translator_default_config = {
        "enabled": True,
        "base_url": "https://api.openai.com/v1",
        "api_key": "",
        "api_key_encrypted": "",
        "model": "your-model-name",
        "font": "C:/Windows/Fonts/msyh.ttc",
        "batch_size": 8,
        "batch_wait_ms": 180,
        "request_timeout_seconds": 60,
        "retry_cooldown_seconds": 30,
        "temperature": 0.1,
        "max_output_tokens": 2400,
        "thinking_enabled": False,
        "json_response_format": True,
        "pending_text": "",
        "system_prompt": (
            "你是视觉小说本地化译者。把输入数组中的英文逐条翻译成自然、简洁的"
            "简体中文，保持人物语气、称谓、情绪和原意，不审查、不解释。"
            "所有人物姓名必须保持英文原样，不得翻译、音译或改写。"
            "原样保留 Ren'Py 文本标签、方括号变量、printf 占位符、转义符和专有名词。"
            "只返回严格 JSON 对象，格式为 {\"translations\":[\"译文1\",\"译文2\"]}，"
            "数组长度和顺序必须与输入一致。"
        ),
        "protected_names": [],
        "skip_patterns": [
            "^https?://",
            "^[A-Za-z]:[\\\\/]",
            "^[A-Z0-9_+.-]{1,4}$"
        ]
    }

    def _live_translator_to_text(value):
        if isinstance(value, _live_translator_text_type):
            return value
        try:
            return value.decode("utf-8", "replace")
        except AttributeError:
            return _live_translator_text_type(value)

    def _live_translator_log(message):
        # 某些命令行启动方式没有可刷新的控制台句柄，日志失败不能中断游戏。
        try:
            print(message)
        except Exception:
            pass

    def _live_translator_clean_config(merged):
        # 旧配置可能由玩家手动编辑。只清理模组要遍历的字段，不能把字符串当成字符列表。
        def clean_list(mapping, key):
            if key not in mapping:
                return
            values = mapping[key]
            if not isinstance(values, _live_translator_builtins_module.list):
                _live_translator_log("LiveTranslator: ignored invalid list: %s" % key)
                mapping[key] = []
                return
            mapping[key] = [v for v in values if isinstance(v, (_live_translator_text_type, str)) and v.strip()]
            if len(mapping[key]) != len(values):
                _live_translator_log("LiveTranslator: ignored invalid entries: %s" % key)

        for key in ("font_keep_patterns", "font_replacements", "protected_names",
                    "pack_protected_names", "skip_patterns"):
            clean_list(merged, key)
        rules = merged.get("game_compatibility", {})
        if not hasattr(rules, "items"):
            _live_translator_log("LiveTranslator: ignored invalid game_compatibility")
            rules = {}
        for key in ("input_screens", "keep_fonts", "persistent_name_lists"):
            clean_list(rules, key)
        merged["game_compatibility"] = rules
        font = merged.get("font")
        if not isinstance(font, (_live_translator_text_type, str)) or not font.strip() or u"\0" in font:
            merged["font"] = _live_translator_default_config["font"]
        return merged

    def _live_translator_load_config():
        loaded = {}
        try:
            with _live_translator_io_module.open(
                _live_translator_config_path, "r", encoding="utf-8"
            ) as config_file:
                loaded = _live_translator_json_module.load(config_file)
        except Exception as error:
            _live_translator_log(
                "LiveTranslator: config load failed: %s" % error
            )

        merged = _live_translator_plain_dict(_live_translator_default_config)
        # Ren'Py 会替换脚本环境中的 dict 类型，不能用 isinstance 判断。
        if hasattr(loaded, "items"):
            merged.update(loaded)
        else:
            _live_translator_log(
                "LiveTranslator: config root must be a JSON object"
            )
        return _live_translator_clean_config(merged)

    _live_translator_config = _live_translator_load_config()
    _live_translator_log(
        "LiveTranslator: loaded config path=%s model=%s key_present=%s"
        % (
            _live_translator_config_path,
            _live_translator_config.get("model", ""),
            bool(_live_translator_config.get("api_key", ""))
        )
    )
    _live_translator_pretranslated_cache = _live_translator_plain_dict()
    _live_translator_runtime_cache = _live_translator_plain_dict()
    _live_translator_pretranslated_normalized_cache = (
        _live_translator_plain_dict()
    )
    _live_translator_runtime_normalized_cache = _live_translator_plain_dict()
    _live_translator_pending = _live_translator_plain_set()
    _live_translator_retry_after = _live_translator_plain_dict()
    # 原文 -> (各类失败次数，当前原因，诊断)。网络超时不能耗掉单句原样返回的重试机会。
    _live_translator_failures = _live_translator_plain_dict()
    # 曾在多条批次中出错的原文改为单独请求，避免一条坏文本拖累整批。
    _live_translator_isolated = _live_translator_plain_set()
    _live_translator_queue = _live_translator_deque()
    _live_translator_lock = _live_translator_threading_module.Condition()
    # 运行状态放在原生字典中原地修改：重新赋值 store 变量会让 Ren'Py 把它写进存档并参与回滚。
    _live_translator_state = _live_translator_plain_dict(
        generation=0,
        request_count=0,
        success_count=0,
        hud_visible=False
    )
    _live_translator_previous_replace_text = config.replace_text
    _live_translator_previous_say_menu_text_filter = (
        config.say_menu_text_filter
    )

    def _live_translator_normalize_source_key(source):
        # 仅规范化查找键，不修改实际显示文本或发送给 API 的原文。
        source_text = _live_translator_to_text(source)
        # Ren'Py 会移除弯引号前用于脚本解析的反斜杠。
        source_text = source_text.replace(u"\\“", u"“")
        source_text = source_text.replace(u"\\”", u"”")
        source_text = source_text.replace(u"\\‘", u"‘")
        source_text = source_text.replace(u"\\’", u"’")
        # 脚本中的 \% 在不同文本阶段可能变成 % 或 %%。
        source_text = source_text.replace(u"\\%", u"%")
        source_text = source_text.replace(u"%%", u"%")
        # Ren'Py 运行时可能把标点换成全角形式，统一映射为半角以便兜底命中。
        source_text = source_text.replace(u"！", u"!")
        source_text = source_text.replace(u"？", u"?")
        source_text = source_text.replace(u"，", u",")
        source_text = source_text.replace(u"。", u".")
        source_text = source_text.replace(u"：", u":")
        source_text = source_text.replace(u"；", u";")
        source_text = source_text.replace(u"（", u"(")
        source_text = source_text.replace(u"）", u")")
        source_text = source_text.replace(u"～", u"~")
        source_text = source_text.replace(u"“", u'"')
        source_text = source_text.replace(u"”", u'"')
        source_text = source_text.replace(u"‘", u"'")
        source_text = source_text.replace(u"’", u"'")
        source_text = source_text.replace(u"\u3000", u" ")
        # 中文习惯用两个省略号，英文用一个；折叠成单个便于匹配。
        source_text = _live_translator_re_module.sub(
            u"…+", u"…", source_text
        )
        return _live_translator_re_module.sub(
            u"[ \\t\\r\\n]+", u" ", source_text
        ).strip()

    def _live_translator_index_normalized_source(
        source,
        translation,
        normalized_cache
    ):
        normalized_key = _live_translator_normalize_source_key(source)
        if not normalized_key:
            return

        indexed_record = normalized_cache.get(normalized_key)
        if indexed_record is None:
            normalized_cache[normalized_key] = (source, translation)
            return

        indexed_source, indexed_translation = indexed_record
        if indexed_source == source or indexed_translation == translation:
            normalized_cache[normalized_key] = (source, translation)
            return

        # 归一化后同一键但译文不同的冲突：保留第一条用于兜底，避免
        # 运行时空白/标点变体因无精确命中而白白调用 API。若运行时文本
        # 精确命中库中某条变体，仍走精确匹配，不受此兜底影响。
        pass

    # say/menu 在 Ren'Py 展开变量前替换整句。对磁盘记录和模型结果执行同一检查，
    # 不求值游戏表达式，避免不存在的变量或非法标签使当前对话中断。
    def _live_translator_vars(text):
        values = []
        i = 0
        while True:
            start = text.find(u"[", i)
            if start < 0:
                return sorted(values)
            if text.startswith(u"[[", start):
                i = start + 2
                continue
            i = start + 1
            depth = 1
            quote = None
            while i < len(text) and depth:
                c = text[i]
                i += 1
                if quote:
                    if c == u"\\":
                        i += 1
                    elif c == quote:
                        quote = None
                elif c in (u'"', u"'"):
                    quote = c
                elif c == u"[":
                    depth += 1
                elif c == u"]":
                    depth -= 1
            if depth:
                return None
            values.append(text[start:i])

    _live_translator_tag_token = _live_translator_re_module.compile(r"\{\{|\{[^{}]*\}|\{")
    _live_translator_printf_token = _live_translator_re_module.compile(
        r"%(?:\([A-Za-z_]\w*\))?[#0\-+]?(?:\d+|\*)?(?:\.(?:\d+|\*))?[diouxXeEfFgGcrs%]"
    )
    _live_translator_paired_tags = (
        "b", "i", "u", "s", "a", "k", "color", "size", "font", "alpha",
        "outlinecolor", "cps", "rt", "rb", "plain"
    )

    def _live_translator_format_ok(source, translation):
        if u"[" in source or u"[" in translation:
            actual = _live_translator_vars(translation)
            if actual is None or actual != _live_translator_vars(source):
                return False
        if u"%" in source or u"%" in translation:
            def placeholders(text):
                return sorted(v for v in _live_translator_printf_token.findall(text) if v != u"%%")
            if placeholders(source) != placeholders(translation):
                return False
        if u"{" in source or u"{" in translation:
            def tags(text):
                return [v for v in _live_translator_tag_token.findall(text) if v != u"{{"]
            original = tags(source)
            actual = tags(translation)
            if u"{" in actual or sorted(original) != sorted(actual):
                return False
            # 片段可沿用原文省略结束标签的写法。重排标签时检查配对和嵌套。
            if original != actual:
                stack = []
                for tag in actual:
                    inner = tag[1:-1].strip()
                    closing = inner.startswith(u"/")
                    base = (inner[1:] if closing else inner).split(u"=", 1)[0].strip().lower()
                    if base in _live_translator_paired_tags:
                        if closing:
                            if not stack or stack.pop() != base:
                                return False
                        else:
                            stack.append(base)
                if stack:
                    return False
        return True

    def _live_translator_load_cache(
        cache_path,
        cache_name,
        target_cache,
        target_normalized_cache,
        runtime=False
    ):
        if not _live_translator_os_module.path.isfile(cache_path):
            return 0

        loaded_count = 0
        bad_count = 0
        first_bad_line = None
        try:
            # 文本流会预先解码整个缓冲区，一个坏字节就可能连带丢掉前后的正常行。
            with _live_translator_io_module.open(cache_path, "rb") as cache_file:
                for line_no, raw_line in enumerate(cache_file, 1):
                    try:
                        line = raw_line.decode("utf-8").lstrip(u"\ufeff").strip()
                        if not line:
                            continue
                        record = _live_translator_json_module.loads(line)
                        source = record["source"]
                        translation = record["translation"]
                        # JSON 字符串在 Python 2 中解码为 unicode。禁止把 null、数字等强转为可显示译文。
                        if (not isinstance(source, _live_translator_text_type)
                                or not isinstance(translation, _live_translator_text_type)
                                or not source.strip() or not translation.strip()):
                            continue
                        if (not _live_translator_format_ok(source, translation)
                                or _live_translator_missing_names(source, translation)):
                            continue
                        if runtime and _live_translator_is_echo(source, translation):
                            continue
                        target_cache[source] = translation
                        _live_translator_index_normalized_source(
                            source,
                            translation,
                            target_normalized_cache
                        )
                        loaded_count += 1
                    except Exception:
                        bad_count += 1
                        if first_bad_line is None:
                            first_bad_line = line_no
        except Exception as error:
            _live_translator_log(
                "LiveTranslator: %s load failed: %s"
                % (cache_name, error)
            )
        if bad_count:
            _live_translator_log(
                "LiveTranslator: %s skipped %d malformed rows (first at line %d)"
                % (cache_name, bad_count, first_bad_line)
            )
        return loaded_count

    def _live_translator_append_cache(source, translation):
        try:
            record = {
                "source": source,
                "translation": translation
            }
            serialized = _live_translator_json_module.dumps(
                record, ensure_ascii=False
            )
            with _live_translator_io_module.open(
                _live_translator_cache_path, "a", encoding="utf-8"
            ) as cache_file:
                cache_file.write(serialized)
                cache_file.write(u"\n")
        except Exception as error:
            _live_translator_log(
                "LiveTranslator: cache write failed: %s" % error
            )

    _live_translator_english_pattern = _live_translator_re_module.compile(
        r"[A-Za-z]"
    )
    _live_translator_chinese_pattern = _live_translator_re_module.compile(
        u"[\u3400-\u9fff]"
    )
    _live_translator_weekday_re = (
        r"(?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday|"
        r"Mon|Tue|Wed|Thu|Fri|Sat|Sun)"
    )
    _live_translator_month_re = (
        r"(?:January|February|March|April|May|June|July|August|"
        r"September|October|November|December|"
        r"Jan|Feb|Mar|Apr|Jun|Jul|Aug|Sep|Sept|Oct|Nov|Dec)"
    )
    # 覆盖 Ren'Py 常见英文存档时间戳（完整/缩写星期与月份、月在前或在后、可选秒与 AM/PM）。
    _live_translator_save_date_pattern = _live_translator_re_module.compile(
        r"^(?:" + _live_translator_weekday_re + r",?\s+)?"
        r"(?:" + _live_translator_month_re + r"\.?\s+\d{1,2},?\s+\d{4}"
        r"|\d{1,2}\s+" + _live_translator_month_re + r"\.?,?\s+\d{4})"
        r",?\s+\d{1,2}:\d{2}(?::\d{2})?(?:\s*[AP]M)?$",
        _live_translator_re_module.IGNORECASE
    )
    _live_translator_save_slot_pattern = _live_translator_re_module.compile(
        r"^(?:Save\s+Slot(?:\s+([1-9]\d{0,2}))?|Slot\s+([1-9]\d{0,2}))\s*$"
    )
    _live_translator_weekday_pattern = _live_translator_re_module.compile(
        r"^(Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)"
        r"(,)?\s*$"
    )
    _live_translator_weekday_translations = {
        "Monday": u"星期一",
        "Tuesday": u"星期二",
        "Wednesday": u"星期三",
        "Thursday": u"星期四",
        "Friday": u"星期五",
        "Saturday": u"星期六",
        "Sunday": u"星期日"
    }
    # 引擎找不到图片时的运行时错误提示，图名是动态的，需本地确定性翻译，
    # 避免每张缺失图都触发一次 API 调用；兼容直引号/弯引号及有无句号。
    _live_translator_image_not_found_pattern = (
        _live_translator_re_module.compile(
            u"^Image\\s+[\u0027\u2018\u2019]"
            u"([^\u0027\u2018\u2019]+)"
            u"[\u0027\u2018\u2019]\\s+not found\\.?\\s*$"
        )
    )
    _live_translator_text_tag_pattern = _live_translator_re_module.compile(
        u"\\{[^{}]*\\}"
    )
    _live_translator_name_punctuation_pattern = (
        _live_translator_re_module.compile(
            u"[\\s\\.,!?…，。！？、~:;：；'\"“”‘’()（）\\[\\]<>《》【】—–-]+"
        )
    )
    _live_translator_protected_names = set()
    _live_translator_all_names = sorted(set(_live_translator_config.get("protected_names", []) + _live_translator_config.get("pack_protected_names", [])))
    for configured_name in _live_translator_all_names:
        normalized_name = _live_translator_name_punctuation_pattern.sub(
            u"",
            _live_translator_to_text(configured_name)
        ).lower()
        if normalized_name:
            _live_translator_protected_names.add(normalized_name)
    # 名单来自游戏包。ASCII 单词边界也能匹配夹在中文之间的原名。
    _live_translator_name_matchers = []
    for _lt_name in _live_translator_all_names:
        _lt_name = _live_translator_to_text(_lt_name).strip()
        if _lt_name:
            _live_translator_name_matchers.append((_lt_name, _live_translator_re_module.compile(
                u"(?<![A-Za-z0-9])" + _live_translator_re_module.escape(_lt_name)
                + u"(?![A-Za-z0-9])", _live_translator_re_module.IGNORECASE)))

    def _live_translator_missing_names(source, translation):
        return [name for name, pattern in _live_translator_name_matchers
                if pattern.search(source) and not pattern.search(translation)]

    _live_translator_skip_patterns = []
    for configured_pattern in _live_translator_config.get(
        "skip_patterns", []
    ):
        try:
            _live_translator_skip_patterns.append(
                _live_translator_re_module.compile(configured_pattern)
            )
        except Exception as error:
            _live_translator_log(
                "LiveTranslator: invalid skip pattern: %s" % error
            )

    def _live_translator_is_protected_name_text(source):
        # 纯人名及其标点属于显示文本，直接保留英文且不占用 API。
        without_tags = _live_translator_text_tag_pattern.sub(u"", source)
        normalized_name = _live_translator_name_punctuation_pattern.sub(
            u"", without_tags
        ).lower()
        return normalized_name in _live_translator_protected_names

    def _live_translator_local_save_slot_translation(source):
        # 存档位编号是动态元数据，本地确定性翻译，避免 999 条缓存和 API 调用。
        slot_match = _live_translator_save_slot_pattern.match(source)
        if slot_match is None:
            return None
        slot_number = slot_match.group(1) or slot_match.group(2)
        if slot_number:
            return u"存档位 %s" % slot_number
        return u"存档位"

    def _live_translator_local_weekday_translation(source):
        # 存档界面可能把星期单独传入；本地转换，完整日期仍保持原文。
        weekday_match = _live_translator_weekday_pattern.match(source)
        if weekday_match is None:
            return None
        translated_weekday = _live_translator_weekday_translations.get(
            weekday_match.group(1)
        )
        if translated_weekday is None:
            return None
        if weekday_match.group(2):
            return translated_weekday + u"，"
        return translated_weekday

    def _live_translator_local_image_not_found_translation(source):
        # 引擎报错 "Image 'xxx' not found." 时按动态图名本地直译，
        # 不查询翻译库也不调用 API。
        image_match = _live_translator_image_not_found_pattern.match(source)
        if image_match is None:
            return None
        return u"找不到图片 '%s'" % image_match.group(1)

    def _live_translator_should_translate(source):
        stripped = source.strip()
        if len(stripped) < 2:
            return False
        # 中文译文会保留英文人名，不能因此再次送入 API 反向翻译。
        if _live_translator_chinese_pattern.search(stripped):
            return False
        if _live_translator_is_protected_name_text(stripped):
            return False
        if not _live_translator_english_pattern.search(stripped):
            return False
        for skip_pattern in _live_translator_skip_patterns:
            # 仅豁免默认的短代码规则；用户另设的规则仍然生效。
            if (skip_pattern.pattern == "^[A-Z0-9_+.-]{1,4}$"
                    and stripped in ('OK', 'YES', 'NO', 'ON', 'OFF', 'SAVE', 'LOAD', 'QUIT', 'BACK', 'NEXT', 'EXIT', 'SKIP', 'AUTO', 'HELP', 'PLAY', 'MENU', 'HIDE', 'SHOW', 'STOP', 'GO', 'RUN', 'WAIT', 'OPEN')):
                continue
            if skip_pattern.search(stripped):
                return False
        return True

    def _live_translator_is_echo(source, translation):
        if source.strip() != translation.strip() or not _live_translator_should_translate(source):
            return False
        # 标签、插值和 printf 占位符不参与判断。只拦截有普通小写词的英文句子，
        # 让姓名、全大写缩写和短标签仍可原样返回。
        visible = _live_translator_re_module.sub(
            r"\{[^{}]*\}|\[[^\]]*\]|%(?:\([^)]+\))?[-+#0-9.*]*[a-zA-Z%]", " ", source
        ).strip()
        if _live_translator_is_protected_name_text(visible):
            return False
        words = _live_translator_re_module.findall(r"[A-Za-z]+(?:'[A-Za-z]+)?", visible)
        if len(words) < 2 or not any(word.islower() for word in words):
            return False
        if words[0][0].isupper() and words[-1][0].isupper() and all(
            word[0].isupper() or word in ("de", "del", "der", "van", "von", "of", "the", "and")
            for word in words
        ):
            return False
        if visible.rstrip(u"\"'”’)").endswith((u".", u"?", u"!", u"…", u"。", u"？", u"！")):
            return True
        return any(word.lower() in ("i", "we", "you", "they", "the", "this", "that", "please")
                   for word in words)

    # 人工预译文优先。旧缓存只在读入时过滤，已有的有效译文和磁盘文件均可保留。
    _live_translator_pretranslated_count = _live_translator_load_cache(
        _live_translator_pretranslated_path, "pretranslated cache",
        _live_translator_pretranslated_cache, _live_translator_pretranslated_normalized_cache
    )
    _live_translator_runtime_cache_count = _live_translator_load_cache(
        _live_translator_cache_path, "runtime cache",
        _live_translator_runtime_cache, _live_translator_runtime_normalized_cache, runtime=True
    )
    _live_translator_log("LiveTranslator: loaded pretranslated=%d runtime_cache=%d" % (
        _live_translator_pretranslated_count, _live_translator_runtime_cache_count
    ))

    # 通用输入屏幕集合与存档元数据判断钩子；默认涵盖 Ren'Py 标准 input 屏幕，
    # 各游戏专属脚本可在 init 999 python 中按需注册额外屏幕或检查函数。
    _live_translator_input_screen_names = _live_translator_plain_set([u"input"])
    _live_translator_save_metadata_checkers = []
    _live_translator_game_rules = _live_translator_config.get("game_compatibility") or {}
    _live_translator_input_screen_names.update(_live_translator_game_rules.get("input_screens", ()))

    def _live_translator_is_save_metadata(source):
        stripped = source.strip()
        if _live_translator_save_date_pattern.match(stripped):
            return True

        # 标准 Ren'Py 通过 store.save_name 保存当前存档描述；该动态名称不送往实时 API。
        try:
            current_save_name = globals().get("save_name")
            if (
                isinstance(current_save_name, (_live_translator_text_type, str))
                and current_save_name
                and stripped == _live_translator_to_text(current_save_name).strip()
            ):
                return True
        except Exception:
            pass

        for field in _live_translator_game_rules.get("persistent_name_lists", ()):
            values = getattr(persistent, field, None)
            if isinstance(values, (_live_translator_builtins_module.list, _live_translator_builtins_module.tuple, _live_translator_plain_set)) and stripped in values:
                return True

        # 游戏专属脚本注册的存档元数据判定（如自定义 persistent 存档名列表）。
        for checker in _live_translator_save_metadata_checkers:
            try:
                if checker(stripped):
                    return True
            except Exception:
                continue

        # 文本输入屏幕打开时 Input 控件会把光标两侧片段送入 replace_text，避免触发实时请求。
        for screen_name in _live_translator_input_screen_names:
            try:
                if renpy.get_screen(screen_name) is not None:
                    return True
            except Exception:
                continue
        return False

    def _live_translator_decrypt_api_key(encrypted_text):
        # 使用 Windows DPAPI 解密安装脚本写入的 API Key，
        # 密钥绑定当前 Windows 用户，仅本机本用户可解密。
        try:
            import ctypes as _ctypes_module
            from ctypes import wintypes as _wintypes_module
            import base64 as _base64_module

            class _LiveTranslatorBlob(_ctypes_module.Structure):
                _fields_ = [
                    ("cbData", _wintypes_module.DWORD),
                    ("pbData", _ctypes_module.c_void_p)
                ]

            encrypted_bytes = _base64_module.b64decode(
                encrypted_text.encode("ascii")
            )
            buffer = _ctypes_module.create_string_buffer(
                encrypted_bytes, len(encrypted_bytes)
            )
            blob_in = _LiveTranslatorBlob(
                len(encrypted_bytes),
                _ctypes_module.cast(
                    buffer, _ctypes_module.c_void_p
                )
            )
            blob_out = _LiveTranslatorBlob(0, None)
            crypt32 = _ctypes_module.windll.crypt32
            # 显式声明签名，保证 64 位指针按引用正确传递。
            _CryptUnprotectData = crypt32.CryptUnprotectData
            _CryptUnprotectData.argtypes = [
                _ctypes_module.POINTER(_LiveTranslatorBlob),
                _ctypes_module.c_void_p,
                _ctypes_module.c_void_p,
                _ctypes_module.c_void_p,
                _ctypes_module.c_void_p,
                _wintypes_module.DWORD,
                _ctypes_module.POINTER(_LiveTranslatorBlob)
            ]
            _CryptUnprotectData.restype = _wintypes_module.BOOL
            if not _CryptUnprotectData(
                _ctypes_module.byref(blob_in),
                None,
                None,
                None,
                None,
                0,
                _ctypes_module.byref(blob_out)
            ):
                return u""
            try:
                data_size = int(blob_out.cbData)
                decrypted_bytes = _ctypes_module.string_at(
                    blob_out.pbData, data_size
                )
                return decrypted_bytes.decode("utf-8", "replace")
            finally:
                if blob_out.pbData:
                    # 显式声明参数类型，避免 64 位指针被当作 int 截断。
                    _LocalFree = _ctypes_module.windll.kernel32.LocalFree
                    _LocalFree.argtypes = [_wintypes_module.HLOCAL]
                    _LocalFree.restype = _wintypes_module.HLOCAL
                    _LocalFree(blob_out.pbData)
        except Exception:
            return u""

    def _live_translator_resolve_api_key():
        # 优先读取 DPAPI 加密的密钥；明文 api_key 字段仅作兼容回退。
        encrypted_key = _live_translator_to_text(
            _live_translator_config.get("api_key_encrypted", "")
        ).strip()
        if encrypted_key:
            decrypted_key = _live_translator_decrypt_api_key(encrypted_key)
            if decrypted_key:
                return decrypted_key
            _live_translator_log(
                u"LiveTranslator: DPAPI 解密 API Key 失败，"
                u"请在汉化管理器中重新填写密钥"
            )
            return u""
        configured_key = _live_translator_to_text(
            _live_translator_config.get("api_key", "")
        ).strip()
        if configured_key and u"这里填写" not in configured_key:
            return configured_key
        return u""

    # 只缓存在原生字典中，绝不写入 store 变量，避免明文密钥进入存档。
    _live_translator_api_key_cache = _live_translator_plain_dict()

    def _live_translator_api_key():
        # 主线程渲染每条未命中文本都会检查密钥；配置只在启动时读取，解密一次即可复用，
        # 避免反复调用 DPAPI 拖慢渲染，解密失败时也只记录一次日志。
        if "value" not in _live_translator_api_key_cache:
            _live_translator_api_key_cache["value"] = (
                _live_translator_resolve_api_key()
            )
        return _live_translator_api_key_cache["value"]

    def _live_translator_runtime_api_ready():
        model = _live_translator_to_text(
            _live_translator_config.get("model", "")
        ).strip()
        auth_ok = bool(_live_translator_api_key()) or _live_translator_is_loopback()
        return bool(
            auth_ok
            and model
            and model != "your-model-name"
        )

    # Claude 官方地址走 Anthropic Messages API，其余地址按 OpenAI 兼容接口处理。
    _live_translator_anthropic_host = "api.anthropic.com"
    _live_translator_anthropic_version = "2023-06-01"
    # Claude 结构化输出的 JSON Schema，保证返回体一定是 {"translations": [...]}。
    _live_translator_translation_schema = {
        "type": "object",
        "properties": {
            "translations": {"type": "array", "items": {"type": "string"}}
        },
        "required": ["translations"],
        "additionalProperties": False
    }

    def _live_translator_uses_anthropic():
        return _live_translator_api_host() == _live_translator_anthropic_host

    def _live_translator_endpoint():
        base_url = _live_translator_config.get("base_url", "").rstrip("/")
        suffix = (
            "/messages" if _live_translator_uses_anthropic()
            else "/chat/completions"
        )
        if base_url.endswith(suffix):
            return base_url
        return base_url + suffix

    def _live_translator_anthropic_payload(
        model, system_prompt, user_content, thinking_enabled
    ):
        # 与管理器 Api.AnthropicPayload 保持同一规则。
        # 当前 Claude 模型拒绝非默认 temperature，因此不发送；思考深度改用 effort 控制：
        # Opus 5.5、Sonnet 5.5 不接受关闭思考，low 是所有当前模型都接受的最省方式。
        payload = _live_translator_plain_dict({
            "model": model,
            "max_tokens": int(
                _live_translator_config.get("max_output_tokens", 2400)
            ),
            "system": system_prompt,
            "messages": [{"role": "user", "content": user_content}]
        })
        output_config = _live_translator_plain_dict()
        if not thinking_enabled:
            output_config["effort"] = "low"
        if _live_translator_config.get("json_response_format", True):
            output_config["format"] = {
                "type": "json_schema",
                "schema": _live_translator_translation_schema
            }
        if output_config:
            payload["output_config"] = output_config
        return payload

    def _live_translator_anthropic_text(response_data):
        # 单句明确拒绝后停止；回复可能以 thinking 块开头，只取 text 块。
        if response_data.get("stop_reason") == "refusal":
            raise _LiveTranslatorRefusal(u"Claude 拒绝翻译这批文本")
        return u"".join(
            _live_translator_to_text(block.get("text", u""))
            for block in response_data.get("content") or []
            if hasattr(block, "get") and block.get("type") == "text"
        )

    # 已确认接受 thinking 字段的服务商主机；OpenAI、Gemini 等严格接口
    # 遇到未知参数会直接返回 HTTP 400，因此不能无条件发送。
    _live_translator_thinking_hosts = (
        "api.deepseek.com",
        "open.bigmodel.cn"
    )
    _live_translator_thinking_host_suffixes = (".volces.com",)
    _live_translator_host_pattern = _live_translator_re_module.compile(
        r"^[A-Za-z][A-Za-z0-9+.-]*://(?:[^/@]*@)?(\[[0-9A-Fa-f:.]+\]|[^/:?#]+)"
    )

    def _live_translator_api_host():
        host_match = _live_translator_host_pattern.match(
            _live_translator_to_text(
                _live_translator_config.get("base_url", "")
            ).strip()
        )
        if host_match is None:
            return u""
        return host_match.group(1).lower()

    def _live_translator_is_loopback():
        host = _live_translator_api_host()
        return host in (u"127.0.0.1", u"localhost", u"::1", u"[::1]")

    def _live_translator_magpie_connection(url):
        # Ren'Py 7 可能只有 Python 2 标准库。直接连接，不使用代理，不跟随重定向。
        try:
            import http.client as client
        except ImportError:
            import httplib as client
        match = _live_translator_re_module.match(
            r"(?i)^http://(127\.0\.0\.1|localhost|\[::1\])(?::([0-9]{1,5}))?/v1/chat/completions\Z",
            url.strip()
        )
        if not match or not 0 < int(match.group(2) or 80) <= 65535:
            raise RuntimeError(u"请检查本机 Magpie 网关地址和端口。")
        host = str(match.group(1).strip("[]").lower())
        conn = client.HTTPConnection(host, int(match.group(2) or 80), timeout=2)
        try:
            conn.request("GET", "/api/hello")
            response = conn.getresponse()
            if not 200 <= response.status < 300:
                raise ValueError()
            raw = response.read(4097)
            if len(raw) > 4096:
                raise ValueError()
            hello = _live_translator_json_module.loads(raw.decode("utf-8"))
            if (hello.get("name") != "magpie"
                    or not isinstance(hello.get("version"), _live_translator_text_type)
                    or not hello["version"].strip() or conn.sock is None):
                raise ValueError()
            # 只允许在已识别的同一连接上发正文，断线由下一批重新探测。
            conn.auto_open = 0
            return conn
        except Exception:
            conn.close()
            raise _LiveTranslatorTemporaryError(u"无法确认 Magpie 网关，请检查服务和端口。")

    def _live_translator_http_reply(status, body):
        class Reply(object):
            status_code = status
            text = body
            def json(self):
                return _live_translator_json_module.loads(self.text)
            def raise_for_status(self):
                if self.status_code >= 400:
                    raise RuntimeError("HTTP %s" % self.status_code)
        return Reply()

    def _live_translator_post(requests, url, is_loopback, **kwargs):
        if requests is None:
            # 部分 Ren'Py 7 游戏只分发 Python 2 的标准库。
            try:
                import urllib.request as http
                from urllib.error import HTTPError, URLError
            except ImportError:
                import urllib2 as http
                from urllib2 import HTTPError, URLError
            import socket
            class NoRedirect(http.HTTPRedirectHandler):
                def redirect_request(self, *args):
                    return None
            handlers = [NoRedirect()]
            if is_loopback:
                handlers.append(http.ProxyHandler({}))
            request = http.Request(url, data=kwargs["data"], headers=kwargs["headers"])
            try:
                stream = http.build_opener(*handlers).open(request, timeout=kwargs["timeout"])
            except HTTPError as error:
                stream = error
            except (URLError, socket.timeout) as error:
                raise _LiveTranslatorTemporaryError(_live_translator_error_text(error))
            try:
                body = stream.read().decode("utf-8", "replace")
                status = stream.getcode()
            finally:
                stream.close()
            return _live_translator_http_reply(status, body)
        if not is_loopback:
            return requests.post(url, **kwargs)
        # proxies 中的 http/https 空值仍可能回退到 ALL_PROXY。
        with requests.Session() as session:
            session.trust_env = False
            return session.post(url, **kwargs)

    def _live_translator_local_exit_endpoint():
        base_url = _live_translator_to_text(
            _live_translator_config.get("base_url", "")
        ).strip().rstrip(u"/")
        for suffix in (u"/chat/completions", u"/messages"):
            if base_url.lower().endswith(suffix):
                base_url = base_url[:-len(suffix)].rstrip(u"/")
                break
        if not base_url:
            return u""
        return base_url + u"/session/exit"

    _live_translator_exit_notified = _live_translator_plain_dict()

    def _live_translator_notify_local_exit():
        # 游戏退出时通知本机托管网关立刻开始显存释放倒计时；超时极短且吞掉异常，绝不拖慢游戏退出。
        if _live_translator_exit_notified.get("done"):
            return
        _live_translator_exit_notified["done"] = True
        if (
            not _live_translator_is_loopback()
            or _live_translator_config.get("use_magpie") is True
        ):
            return
        url = _live_translator_local_exit_endpoint()
        if not url:
            return
        try:
            try:
                import requests
            except ImportError:
                requests = None
            pid = _live_translator_os_module.getpid()
            _live_translator_post(
                requests,
                url,
                True,
                data=_live_translator_json_module.dumps({"pid": pid}).encode("utf-8"),
                headers={
                    "Content-Type": "application/json",
                    "X-Renpy-Pid": str(pid)
                },
                timeout=0.4
            )
        except Exception:
            pass

    def _live_translator_apply_provider_options(payload, host, thinking_enabled):
        # 与管理器 Api.ApplyProviderOptions 保持同一规则。
        if host == "api.openai.com":
            # OpenAI 推理模型（GPT-5/6、o 系列等）拒绝已弃用的 max_tokens、非默认
            # temperature 与扩展字段 thinking；省略 temperature 与 thinking 并改用
            # max_completion_tokens 可兼容全部 OpenAI 新旧模型。
            if "max_tokens" in payload:
                payload["max_completion_tokens"] = payload.pop("max_tokens")
            payload.pop("temperature", None)
            return payload
        supports_thinking = host in _live_translator_thinking_hosts or any(
            host.endswith(suffix)
            for suffix in _live_translator_thinking_host_suffixes
        )
        # 已知服务商显式关闭思考以降低延迟；其他接口仅在用户主动开启时发送。
        # 文档：https://api-docs.deepseek.com/zh-cn/guides/thinking_mode
        if supports_thinking or thinking_enabled:
            payload["thinking"] = {
                "type": "enabled" if thinking_enabled else "disabled"
            }
        return payload

    # 服务商内容风控常见特征词（小写比对）：用于将 HTTP 400/422 的内容拦截归类为
    # _LiveTranslatorContentError，从而触发自动拆批隔离并避免单条敏感文本拖累整批。
    _live_translator_content_block_markers = (
        u"content exists risk",
        u"content_policy_violation",
        u"content policy",
        u"content_filter",
        u"datainspectionfailed",
        u"inappropriate content",
        u"sensitive content",
        u"敏感内容",
        u"内容安全",
        u"违规内容",
        u"审核未通过"
    )

    def _live_translator_sanitize_error_detail(text, api_key=u""):
        cleaned = _live_translator_re_module.sub(
            u"[\\r\\n\\t ]+", u" ", _live_translator_to_text(text)
        ).strip()
        if api_key:
            key_text = _live_translator_to_text(api_key).strip()
            if key_text and key_text in cleaned:
                cleaned = cleaned.replace(key_text, u"***")
        if len(cleaned) > 200:
            cleaned = cleaned[:200].rstrip() + u"…"
        return cleaned

    def _live_translator_is_content_block(text):
        lowered = _live_translator_to_text(text).lower()
        for marker in _live_translator_content_block_markers:
            if marker in lowered:
                return True
        return False

    def _live_translator_extract_api_error(response_text, api_key=u""):
        # 仅解析结构化 JSON 错误字段，避免把 HTML 错误页或长响应正文直接展示给用户。
        raw = _live_translator_to_text(response_text or u"").strip()
        if not raw:
            return u"", False
        try:
            parsed = _live_translator_json_module.loads(raw)
        except Exception:
            return u"", False
        if not hasattr(parsed, "get"):
            return u"", False

        parts = []
        message = u""
        error_field = parsed.get("error")
        if hasattr(error_field, "get"):
            for key in ("code", "type", "message"):
                val = error_field.get(key)
                if isinstance(val, (_live_translator_text_type, str)):
                    val_text = _live_translator_to_text(val).strip()
                    if val_text:
                        parts.append(val_text)
                        if key == "message":
                            message = val_text
        elif isinstance(error_field, (_live_translator_text_type, str)):
            message = _live_translator_to_text(error_field).strip()
            if message:
                parts.append(message)

        if not message:
            for key in ("message", "detail"):
                val = parsed.get(key)
                if isinstance(val, (_live_translator_text_type, str)):
                    val_text = _live_translator_to_text(val).strip()
                    if val_text:
                        message = val_text
                        parts.append(val_text)
                        break

        combined = u" ".join(parts)
        detail = _live_translator_sanitize_error_detail(
            message or combined, api_key
        )
        return detail, _live_translator_is_content_block(combined)

    def _live_translator_raise_http_error(response, status_code, api_key=u""):
        response_text = u""
        try:
            raw_text = getattr(response, "text", u"")
            if isinstance(raw_text, (_live_translator_text_type, str)):
                response_text = raw_text
        except Exception:
            response_text = u""
        detail, is_content_blocked = _live_translator_extract_api_error(
            response_text, api_key
        )
        # 仅在 400/422 上归类为内容风控，避免把 401/403/404/429/5xx 误判为文本内容问题。
        if status_code in (400, 422) and is_content_blocked:
            if detail:
                raise _LiveTranslatorRefusal(
                    u"触发服务商内容审查（HTTP %d：%s）"
                    % (status_code, detail)
                )
            raise _LiveTranslatorRefusal(
                u"触发服务商内容审查（HTTP %d）" % status_code
            )
        if status_code in (408, 429) or 500 <= status_code < 600:
            message = u"HTTP %d" % status_code
            if detail:
                message += u"：%s" % detail
            error = _LiveTranslatorTemporaryError(message)
            # 服务商给出等待秒数时，采用它和本地冷却时间中的较大值。
            value = getattr(response, "headers", {}).get("Retry-After", "")
            if isinstance(value, (_live_translator_text_type, str)) and value.strip().isdigit():
                error.retry_seconds = int(value)
            raise error
        if detail:
            raise RuntimeError(u"HTTP %d：%s" % (status_code, detail))
        response.raise_for_status()
        raise RuntimeError(u"HTTP %d" % status_code)

    def _live_translator_openai_text(response_data):
        choices = (
            response_data.get("choices")
            if hasattr(response_data, "get")
            else None
        )
        if not choices or not hasattr(choices, "__getitem__"):
            raise _LiveTranslatorContentError(u"API 返回缺少 choices 结果")
        choice = choices[0]
        if not hasattr(choice, "get"):
            raise _LiveTranslatorContentError(u"API 返回缺少 choices 结果")
        # 命中内容审查或显式拒答时优先给出明确原因，按内容错误计次以便拆批隔离。
        if choice.get("finish_reason") == "content_filter":
            raise _LiveTranslatorRefusal(
                u"触发服务商内容审查（content_filter）"
            )
        message = choice.get("message")
        if not hasattr(message, "get"):
            raise _LiveTranslatorContentError(u"API 返回缺少 message 内容")
        refusal = message.get("refusal")
        if isinstance(refusal, (_live_translator_text_type, str)):
            refusal_text = _live_translator_sanitize_error_detail(refusal)
            if refusal_text:
                raise _LiveTranslatorRefusal(
                    u"模型拒绝翻译这批文本：%s" % refusal_text[:80]
                )
        message_content = message.get("content")
        # 兼容部分 OpenAI 兼容接口返回内容块数组的形式。
        if (
            not isinstance(message_content, _live_translator_text_type)
            and hasattr(message_content, "append")
        ):
            content_parts = []
            for content_block in message_content:
                if hasattr(content_block, "get"):
                    content_parts.append(content_block.get("text", u""))
                else:
                    content_parts.append(_live_translator_to_text(content_block))
            message_content = u"".join(content_parts)
        if message_content is None:
            raise _LiveTranslatorContentError(u"API 返回了空内容")
        text = _live_translator_to_text(message_content)
        if not text.strip():
            raise _LiveTranslatorContentError(u"API 返回了空内容")
        return text

    def _live_translator_extract_json(content):
        cleaned = _live_translator_to_text(content).strip()
        # 剥离本地推理模型在旧版引擎下可能输出的 <think>...</think> 段，避免其中花括号干扰 JSON 解析。
        cleaned = _live_translator_re_module.sub(
            r"(?is)<think>.*?</think>", u"", cleaned
        ).strip()
        if cleaned.startswith(u"```"):
            first_newline = cleaned.find(u"\n")
            last_fence = cleaned.rfind(u"```")
            if first_newline >= 0 and last_fence > first_newline:
                cleaned = cleaned[first_newline + 1:last_fence].strip()

        object_start = cleaned.find(u"{")
        object_end = cleaned.rfind(u"}")
        if object_start >= 0 and object_end >= object_start:
            cleaned = cleaned[object_start:object_end + 1]
        return _live_translator_json_module.loads(cleaned)

    class _LiveTranslatorContentError(ValueError):
        kind = "invalid"
        max_attempts = 3

    class _LiveTranslatorRefusal(_LiveTranslatorContentError):
        kind = "refused"
        max_attempts = 1

    class _LiveTranslatorEcho(_LiveTranslatorContentError):
        kind = "echo"
        max_attempts = 2

    class _LiveTranslatorTemporaryError(RuntimeError):
        kind = "temporary"
        max_attempts = 3

    def _live_translator_request_batch(sources, generation=None):
        if not _live_translator_config.get("enabled", True):
            return None

        try:
            import requests
        except ImportError:
            requests = None

        model = _live_translator_config.get("model", "")
        api_key = _live_translator_api_key()
        is_loopback = _live_translator_is_loopback()
        uses_magpie = _live_translator_config.get("use_magpie") is True
        if uses_magpie and not is_loopback:
            raise RuntimeError(u"请填写本机 Magpie 网关地址。")
        if is_loopback and not api_key and uses_magpie:
            # Magpie 按应用标记统计用量，上游供应商密钥由 Magpie 保管。
            api_key = "magpie-renpytranslator"
        if not model or model == "your-model-name":
            raise RuntimeError(u"config.json 尚未填写 model")
        if not api_key and not is_loopback:
            raise RuntimeError(u"config.json 尚未填写 api_key")

        user_content = _live_translator_json_module.dumps(
            {"texts": sources},
            ensure_ascii=False
        )
        system_prompt = _live_translator_to_text(
            _live_translator_config.get(
                "system_prompt",
                _live_translator_default_config["system_prompt"]
            )
        ).strip()
        # 即使用户沿用旧配置，也强制附加人名规则；这不会新增 API 请求。
        if _live_translator_name_prompt_rule not in system_prompt:
            system_prompt = (
                system_prompt + u" " + _live_translator_name_prompt_rule
            ).strip()

        mentioned = [name for name, pattern in _live_translator_name_matchers
                     if any(pattern.search(source) for source in sources)]
        if mentioned:
            system_prompt += u"\n本批原文中必须保留的人名：" + u"、".join(mentioned)

        thinking_enabled = bool(
            _live_translator_config.get("thinking_enabled", False)
        )
        anthropic = _live_translator_uses_anthropic()
        if anthropic:
            payload = _live_translator_anthropic_payload(
                model, system_prompt, user_content, thinking_enabled
            )
            headers = {
                "x-api-key": api_key,
                "anthropic-version": _live_translator_anthropic_version,
                "Content-Type": "application/json"
            }
        else:
            payload = _live_translator_plain_dict({
                "model": model,
                "messages": [
                    {
                        "role": "system",
                        "content": system_prompt
                    },
                    {
                        "role": "user",
                        "content": user_content
                    }
                ],
                "temperature": float(
                    _live_translator_config.get("temperature", 0.1)
                ),
                "max_tokens": int(
                    _live_translator_config.get("max_output_tokens", 2400)
                )
            })
            if _live_translator_config.get("json_response_format", True):
                payload["response_format"] = {"type": "json_object"}
            _live_translator_apply_provider_options(
                payload,
                _live_translator_api_host(),
                thinking_enabled
            )
            headers = {
                "Content-Type": "application/json"
            }
            if api_key:
                headers["Authorization"] = "Bearer " + api_key
            if is_loopback and not uses_magpie:
                # 向本机托管网关上报当前游戏 PID，供退出游戏后自动释放显存。
                headers["X-Renpy-Pid"] = str(_live_translator_os_module.getpid())
        timeout_seconds = float(
            _live_translator_config.get("request_timeout_seconds", 60)
        )
        if is_loopback and model == "local-managed":
            # 与桌面网关一致：冷启动 300 秒，首批推理 300 秒，另留 30 秒给进程探测与通信。
            timeout_seconds = max(timeout_seconds, 630)

        url = _live_translator_endpoint()
        conn = _live_translator_magpie_connection(url) if uses_magpie else None
        try:
            # 组批和探测期间可能按 F9 关闭，发送前再次检查。
            with _live_translator_lock:
                if (not _live_translator_config.get("enabled", True)
                        or (generation is not None and generation != _live_translator_state["generation"])):
                    return None
                _live_translator_state["request_count"] += 1
            data = _live_translator_json_module.dumps(payload, ensure_ascii=False).encode("utf-8")
            if conn is not None:
                conn.sock.settimeout(timeout_seconds)
                conn.request("POST", "/v1/chat/completions", data, headers)
                reply = conn.getresponse()
                response = _live_translator_http_reply(reply.status, reply.read().decode("utf-8", "replace"))
            else:
                response = _live_translator_post(
                    requests, url, is_loopback, data=data, headers=headers, timeout=timeout_seconds
                )
        except Exception as error:
            if conn is not None or (requests is not None and isinstance(error, (requests.exceptions.Timeout, requests.exceptions.ConnectionError))):
                raise _LiveTranslatorTemporaryError(_live_translator_error_text(error))
            raise
        finally:
            if conn is not None:
                conn.close()
        status_code = getattr(response, "status_code", None)
        if (
            isinstance(status_code, int)
            and not isinstance(status_code, bool)
            and status_code >= 400
        ):
            _live_translator_raise_http_error(response, status_code, api_key)
        response.raise_for_status()
        response_data = response.json()
        if anthropic:
            message_content = _live_translator_anthropic_text(response_data)
        else:
            message_content = _live_translator_openai_text(response_data)

        try:
            translated_data = _live_translator_extract_json(message_content)
        except ValueError:
            raise _LiveTranslatorContentError(u"API 返回的内容不是有效 JSON")
        # JSON 解码的数组必须是列表；不能把对象键或非字符串元素当作译文缓存。
        # 从 JSON 解码器取得容器类型，避免 Ren'Py 对脚本 dict/list 类型的替换。
        object_type = type(_live_translator_json_module.loads("{}"))
        array_type = type(_live_translator_json_module.loads("[]"))
        translations = translated_data.get("translations") if isinstance(translated_data, object_type) else None
        if not isinstance(translations, array_type):
            raise _LiveTranslatorContentError(u"API 返回缺少 translations 数组")
        if len(translations) != len(sources):
            raise _LiveTranslatorContentError(u"API 返回的译文数量与原文不一致")

        normalized = []
        for translation in translations:
            if not isinstance(translation, _live_translator_text_type):
                raise _LiveTranslatorContentError(u"API 返回的译文必须是字符串")
            normalized_translation = _live_translator_to_text(
                translation
            ).strip()
            if not normalized_translation:
                raise _LiveTranslatorContentError(u"API 返回了空译文")
            normalized.append(normalized_translation)
        return normalized

    # 旧引擎没有主线程调度接口，交给 overlay 定时器在 UI 线程合并刷新。
    _live_translator_legacy_dispatch = not callable(getattr(renpy, "invoke_in_main_thread", None))
    _live_translator_deferred_sources = _live_translator_plain_set()
    _live_translator_refresh_pending = False

    def _live_translator_schedule_refresh(sources=None):
        global _live_translator_refresh_pending
        if getattr(renpy, "is_init_phase", lambda: False)():
            return
        if not _live_translator_legacy_dispatch:
            if sources is None:
                renpy.invoke_in_main_thread(renpy.restart_interaction)
            else:
                renpy.invoke_in_main_thread(_live_translator_refresh, sources)
            return
        with _live_translator_lock:
            _live_translator_refresh_pending = True
            _live_translator_deferred_sources.update(sources or ())

    def _live_translator_drain_refresh():
        global _live_translator_refresh_pending
        with _live_translator_lock:
            if not _live_translator_refresh_pending:
                return
            parts = tuple(_live_translator_deferred_sources)
            _live_translator_deferred_sources.clear()
            _live_translator_refresh_pending = False
        _live_translator_refresh(parts or None)

    def _live_translator_refresh(sources=None):
        if getattr(renpy, "is_init_phase", lambda: False)():
            return

        def invalidate(widget):
            if not isinstance(widget, _live_translator_text_displayable):
                return
            if sources is not None:
                parts = (part for part in (widget.text or ()) if isinstance(part, (_live_translator_text_type, str)))
                if not any(source in part for part in parts for source in sources):
                    return
            # Ren'Py 会复用 Text 和已分词的排版结果。仅重启交互不会再次调用
            # config.replace_text，需要让受影响的可见控件在主线程重新分词。
            widget.dirty = True
            renpy.redraw(widget, 0)

        for layer in config.layers:
            for tag in renpy.get_showing_tags(layer=layer, sort=True):
                root = renpy.get_screen(tag, layer=layer)
                if root is not None:
                    root.visit_all(invalidate)
        renpy.restart_interaction()

    def _live_translator_finish_batch(sources, translations):
        with _live_translator_lock:
            for source, translation in zip(sources, translations):
                if not _live_translator_format_ok(source, translation):
                    _live_translator_isolated.add(source)
                    _live_translator_fail_batch([source], _LiveTranslatorContentError(u"译文改变了原文的变量、标签或占位符"))
                    continue
                if _live_translator_missing_names(source, translation):
                    _live_translator_isolated.add(source)
                    _live_translator_fail_batch([source], _LiveTranslatorContentError(u"译文未保留原文中的角色姓名"))
                    continue
                if _live_translator_is_echo(source, translation):
                    # translations 已按位置校验，其他成功句可以直接交付。
                    _live_translator_isolated.add(source)
                    _live_translator_fail_batch([source], _LiveTranslatorEcho(u"模型返回原文"))
                    continue
                _live_translator_runtime_cache[source] = translation
                _live_translator_index_normalized_source(
                    source,
                    translation,
                    _live_translator_runtime_normalized_cache
                )
                _live_translator_pending.discard(source)
                _live_translator_retry_after.pop(source, None)
                _live_translator_failures.pop(source, None)
                _live_translator_isolated.discard(source)
                _live_translator_append_cache(source, translation)
                _live_translator_state["success_count"] += 1

    def _live_translator_config_number(key, default, convert):
        # 配置可能被手工改成错误类型；回退默认值，不能让后台线程因此退出。
        try:
            return convert(_live_translator_config.get(key, default))
        except Exception:
            return default

    def _live_translator_error_text(error):
        # Python 2 中含中文字节串的异常直接转 unicode 会抛 UnicodeDecodeError，
        # 失败处理本身不能再抛异常，因此逐级退回到 str/repr。
        for describe in (
            lambda: _live_translator_text_type(error),
            lambda: _live_translator_to_text(str(error)),
            lambda: _live_translator_to_text(repr(error))
        ):
            try:
                return describe()
            except Exception:
                continue
        return u"未知错误"

    def _live_translator_fail_batch(sources, error):
        message = _live_translator_error_text(error)
        kind = getattr(error, "kind", "error")
        limit = getattr(error, "max_attempts", 1)
        split = isinstance(error, _LiveTranslatorContentError) and len(sources) > 1
        cooldown = max(5.0, _live_translator_config_number("retry_cooldown_seconds", 30.0, float))
        deadline = _live_translator_time_module.time() + max(cooldown, getattr(error, "retry_seconds", 0))
        with _live_translator_lock:
            for source in sources:
                previous = _live_translator_failures.get(source)
                attempts = previous[0] if previous else _live_translator_plain_dict()
                if split:
                    # 整批被拒时还不能判断是哪句触发；保留 pending，立即逐句验证。
                    _live_translator_isolated.add(source)
                    _live_translator_failures[source] = (attempts, "split", message)
                    _live_translator_queue.append(source)
                    continue
                attempts[kind] = attempts.get(kind, 0) + 1
                _live_translator_pending.discard(source)
                _live_translator_failures[source] = (attempts, kind, message)
                if attempts[kind] < limit:
                    _live_translator_retry_after[source] = deadline
                else:
                    _live_translator_isolated.discard(source)
        _live_translator_log(u"LiveTranslator: request failed: %s" % message)

    def _live_translator_take_batch():
        # 新文本入队或最近一次冷却到期都会唤醒同一个工作线程；没有任务时一直阻塞。
        with _live_translator_lock:
            while True:
                now = _live_translator_time_module.time()
                for source, due in list(_live_translator_retry_after.items()):
                    if due <= now:
                        del _live_translator_retry_after[source]
                        _live_translator_pending.add(source)
                        _live_translator_queue.append(source)
                if _live_translator_queue:
                    break
                timeout = min(_live_translator_retry_after.values()) - now if _live_translator_retry_after else None
                _live_translator_lock.wait(timeout)

            generation = _live_translator_state["generation"]
            size = max(1, _live_translator_config_number("batch_size", 8, int))
            wait_ms = _live_translator_config_number("batch_wait_ms", 180.0, float)
            deadline = now + max(0.0, wait_ms / 1000.0)
            while len(_live_translator_queue) < size:
                remaining = deadline - _live_translator_time_module.time()
                if remaining <= 0:
                    break
                _live_translator_lock.wait(remaining)
                if generation != _live_translator_state["generation"]:
                    return generation, []
            return generation, [
                _live_translator_queue.popleft() for _ in range(min(size, len(_live_translator_queue)))
            ]

    def _live_translator_work_once():
        generation, batch = _live_translator_take_batch()
        try:
            for group in _live_translator_split_batch(batch):
                _live_translator_process_batch(group, generation)
        except Exception as error:
            # 失败处理本身出错时也要释放任务；已经拆批重新排队的原文仍属于 pending。
            with _live_translator_lock:
                if generation == _live_translator_state["generation"]:
                    for source in batch:
                        if source in _live_translator_pending and source not in _live_translator_queue:
                            _live_translator_pending.discard(source)
                            _live_translator_failures.pop(source, None)
                            _live_translator_isolated.discard(source)
            _live_translator_log(u"LiveTranslator: batch error: %s" % _live_translator_error_text(error))

    def _live_translator_worker():
        while True:
            try:
                _live_translator_work_once()
            except Exception as error:
                _live_translator_log(u"LiveTranslator: worker error: %s" % _live_translator_error_text(error))

    def _live_translator_split_batch(batch):
        # 曾在多条批次中出错的原文单独请求，其余仍合并成一批。
        with _live_translator_lock:
            isolated = [
                source for source in batch
                if source in _live_translator_isolated
            ]
        groups = [[source] for source in isolated]
        remaining = [source for source in batch if source not in isolated]
        if remaining:
            groups.append(remaining)
        return groups

    def _live_translator_process_batch(batch, generation):
        try:
            translations = _live_translator_request_batch(batch, generation)
        except Exception as error:
            with _live_translator_lock:
                if generation != _live_translator_state["generation"]:
                    return
                _live_translator_fail_batch(batch, error)
                still_waiting = all(
                    source in _live_translator_pending or source in _live_translator_retry_after
                    for source in batch
                )
                need_hud_refresh = (
                    not _live_translator_pending
                    or _live_translator_state.get("hud_visible", False)
                )
            if still_waiting:
                if need_hud_refresh:
                    _live_translator_schedule_refresh()
                return
        else:
            with _live_translator_lock:
                if generation != _live_translator_state["generation"]:
                    return
                if translations is None:
                    _live_translator_pending.difference_update(batch)
                    return
                _live_translator_finish_batch(batch, translations)
        _live_translator_schedule_refresh(batch)

    def _live_translator_enqueue(source):
        with _live_translator_lock:
            if not _live_translator_config.get("enabled", True) or not _live_translator_runtime_api_ready():
                return False
            if source in _live_translator_pending or source in _live_translator_retry_after:
                return True
            if source in _live_translator_failures or source in _live_translator_runtime_cache:
                return False
            _live_translator_pending.add(source)
            _live_translator_queue.append(source)
            _live_translator_lock.notify()
            return True

    def _live_translator_lookup(source):
        # 预制译文优先，确保旧 API 缓存不能覆盖已校对文案。
        with _live_translator_lock:
            cached_translation = _live_translator_pretranslated_cache.get(
                source
            )
            if cached_translation is not None:
                return cached_translation

            # Ren'Py 可能折叠空格或移除引号转义，使用规范化键安全兜底。
            normalized_key = _live_translator_normalize_source_key(source)
            normalized_record = (
                _live_translator_pretranslated_normalized_cache.get(
                    normalized_key
                )
            )
            # 归一化可合并表达式内部的空格和标点，须用实际显示的原文复核。
            if normalized_record is not None and _live_translator_format_ok(source, normalized_record[1]):
                return normalized_record[1]

            cached_translation = _live_translator_runtime_cache.get(source)
            if cached_translation is not None:
                return cached_translation

            normalized_record = (
                _live_translator_runtime_normalized_cache.get(normalized_key)
            )
            if normalized_record is not None and _live_translator_format_ok(source, normalized_record[1]):
                return normalized_record[1]
        return None

    def _live_translator_lookup_pretranslated(source):
        # 存档界面只允许固定文案命中预制库，不读取动态名称的 API 缓存。
        with _live_translator_lock:
            cached_translation = (
                _live_translator_pretranslated_cache.get(source)
            )
            if cached_translation is not None:
                return cached_translation

            normalized_key = _live_translator_normalize_source_key(source)
            normalized_record = (
                _live_translator_pretranslated_normalized_cache.get(
                    normalized_key
                )
            )
            if normalized_record is not None and _live_translator_format_ok(source, normalized_record[1]):
                return normalized_record[1]
        return None

    def _live_translator_font_available(font_path):
        # 绝对路径走真实文件检查；相对路径视为 Ren'Py 虚拟文件系统路径，
        # 以游戏 game 目录为基准拼接后检查真实文件是否存在。
        if not font_path:
            return False
        if _live_translator_os_module.path.isabs(font_path):
            return _live_translator_os_module.path.isfile(font_path)
        candidate = _live_translator_os_module.path.join(
            renpy.config.gamedir, font_path
        )
        return _live_translator_os_module.path.isfile(candidate)

    def _live_translator_font_path(fallback):
        font_path = _live_translator_config.get("font", "")
        if font_path and _live_translator_font_available(font_path):
            return font_path
        return fallback

    def _live_translator_hud_font_path():
        font_path = _live_translator_font_path("")
        if font_path:
            return font_path
        default_font = _live_translator_default_config["font"]
        if _live_translator_font_available(default_font):
            return default_font
        # Ren'Py 自带此字体，字体文件丢失后仍可渲染面板。
        return "DejaVuSans.ttf"

    def _live_translator_confirm_message(message):
        # Ren'Py 的内置确认文本可能先逐句翻译，再用换行拼成完整消息。
        message_text = _live_translator_to_text(message)
        if not _live_translator_config.get("enabled", True):
            return message_text
        translated_parts = []
        for part in _live_translator_re_module.split(u"(\n)", message_text):
            if not part or part == u"\n":
                translated_parts.append(part)
                continue

            manual = _live_translator_lookup_pretranslated(part)
            if manual is not None:
                translated_parts.append(manual)
                continue
            if not _live_translator_should_translate(part):
                translated_parts.append(part)
                continue

            cached_translation = _live_translator_lookup(part)
            if cached_translation is not None:
                translated_parts.append(cached_translation)
                continue

            translated_parts.append(part)
            if _live_translator_should_translate(part):
                _live_translator_enqueue(part)

        return u"".join(translated_parts)

    def _live_translator_replace_say_menu_text(value):
        # 此过滤器在文本标签和 [变量] 展开前运行，保证整句精确命中。
        original_value = value
        if (
            _live_translator_previous_say_menu_text_filter is not None
            and _live_translator_previous_say_menu_text_filter
            is not _live_translator_replace_say_menu_text
        ):
            try:
                original_value = (
                    _live_translator_previous_say_menu_text_filter(value)
                )
            except Exception as error:
                _live_translator_log(
                    "LiveTranslator: previous say/menu filter failed: %s"
                    % error
                )
        if not _live_translator_config.get("enabled", True):
            return original_value
        source = _live_translator_to_text(original_value)
        manual = _live_translator_lookup_pretranslated(source)
        if manual is not None:
            return manual
        local_weekday = _live_translator_local_weekday_translation(source)
        if local_weekday is not None:
            return local_weekday
        local_save_slot = _live_translator_local_save_slot_translation(
            source
        )
        if local_save_slot is not None:
            return local_save_slot
        local_image_not_found = (
            _live_translator_local_image_not_found_translation(source)
        )
        if local_image_not_found is not None:
            return local_image_not_found
        if not _live_translator_should_translate(source):
            return original_value
        cached_translation = _live_translator_lookup(source)
        if cached_translation is not None:
            return cached_translation
        return original_value

    def _live_translator_replace_text(value):
        original_value = value
        if (
            _live_translator_previous_replace_text is not None
            and _live_translator_previous_replace_text
            is not _live_translator_replace_text
        ):
            try:
                original_value = _live_translator_previous_replace_text(value)
            except Exception as error:
                _live_translator_log(
                    "LiveTranslator: previous text hook failed: %s" % error
                )

        if not _live_translator_config.get("enabled", True):
            return original_value

        source = _live_translator_to_text(original_value)
        # 存档描述或输入片段即使碰巧等于某条预译文，也应保持玩家输入。
        if _live_translator_is_save_metadata(source):
            return original_value
        manual = _live_translator_lookup_pretranslated(source)
        if manual is not None:
            return manual
        local_weekday = _live_translator_local_weekday_translation(source)
        if local_weekday is not None:
            return local_weekday
        local_save_slot = _live_translator_local_save_slot_translation(
            source
        )
        if local_save_slot is not None:
            return local_save_slot
        local_image_not_found = (
            _live_translator_local_image_not_found_translation(source)
        )
        if local_image_not_found is not None:
            return local_image_not_found
        if not _live_translator_should_translate(source):
            return original_value


        cached_translation = _live_translator_lookup(source)
        if cached_translation is not None:
            return cached_translation

        waiting = _live_translator_enqueue(source)
        pending_text = _live_translator_config.get("pending_text", "")
        if waiting and pending_text:
            return _live_translator_to_text(pending_text)
        return original_value

    def _live_translator_toggle():
        with _live_translator_lock:
            enabled = not _live_translator_config.get("enabled", True)
            _live_translator_config["enabled"] = enabled
            if not enabled:
                # F9 取消已排队的重试。代号让开关前已发出的响应不能覆盖新任务。
                _live_translator_state["generation"] += 1
                _live_translator_queue.clear()
                _live_translator_pending.clear()
                _live_translator_retry_after.clear()
                _live_translator_isolated.clear()
                _live_translator_failures.clear()
                _live_translator_lock.notify()
        renpy.notify(u"实时翻译：已开启" if enabled else u"实时翻译：已关闭")
        _live_translator_refresh()

    def _live_translator_escape_renpy_text(value):
        # 转义花括号与方括号，避免报错 JSON 或模型名称触发 Ren'Py 文本标签与变量插值异常。
        return (
            _live_translator_to_text(value)
            .replace(u"{", u"{{")
            .replace(u"[", u"[[")
        )

    def _live_translator_status_snapshot():
        enabled = bool(_live_translator_config.get("enabled", True))
        is_loopback = _live_translator_is_loopback()
        has_key = bool(_live_translator_api_key()) or is_loopback
        api_ready = bool(_live_translator_runtime_api_ready()) if (enabled and has_key) else False
        raw_model = _live_translator_to_text(_live_translator_config.get("model", "") or u"—")

        if not enabled:
            headline = u"已关闭"
            summary = u"实时翻译已关闭"
        elif not has_key:
            headline = u"缺少密钥"
            summary = u"实时翻译：请填写 API Key"
        elif not api_ready:
            headline = u"缺少模型"
            summary = u"实时翻译：请填写模型名称"
        else:
            headline = u"运行中"
            summary = u""

        with _live_translator_lock:
            pretranslated_total = _live_translator_pretranslated_count
            cache_total = (
                _live_translator_runtime_cache_count
                + _live_translator_state.get("success_count", 0)
            )
            request_total = _live_translator_state.get("request_count", 0)
            pending_count = len(_live_translator_pending)
            retry_count = len(_live_translator_retry_after)
            counts = _live_translator_plain_dict()
            counts[u"处理中"] = pending_count
            counts[u"等待重试"] = retry_count
            summary_detail = u""
            hud_detail = u""
            for source, (_, kind, message) in _live_translator_failures.items():
                msg_text = _live_translator_to_text(message)
                if not summary_detail and kind in ("temporary", "invalid", "error"):
                    summary_detail = msg_text
                if not hud_detail and msg_text:
                    hud_detail = msg_text
                if source in _live_translator_pending or source in _live_translator_retry_after:
                    continue
                label = {"refused": u"服务商拒绝", "echo": u"模型返回原文"}.get(kind, u"其他失败")
                counts[label] = counts.get(label, 0) + 1

        extra_parts = []
        for label in (u"处理中", u"等待重试", u"服务商拒绝", u"模型返回原文", u"其他失败"):
            if counts.get(label):
                extra_parts.append(u"%s %d 条" % (label, counts[label]))

        if not summary:
            summary = u"实时翻译：预翻译 %d 条，缓存 %d 条，请求 %d 次" % (
                pretranslated_total,
                cache_total,
                request_total
            )
            for item in extra_parts:
                summary += u"，" + item
            if summary_detail:
                summary += u"（%s）" % summary_detail[:120]

        active_detail = summary_detail or hud_detail
        return _live_translator_plain_dict(
            enabled=enabled,
            ready=bool(enabled and has_key and api_ready),
            headline=headline,
            model=_live_translator_escape_renpy_text(raw_model),
            pretranslated=pretranslated_total,
            cached=cache_total,
            requests=request_total,
            pending=pending_count,
            retrying=retry_count,
            extra_text=_live_translator_escape_renpy_text(u" · ".join(extra_parts)),
            detail=_live_translator_escape_renpy_text(active_detail[:280]) if active_detail else u"",
            summary=summary
        )

    def _live_translator_show_status():
        renpy.notify(_live_translator_status_snapshot()["summary"])

    def _live_translator_toggle_hud():
        # Ren'Py 的 Function 会将非 None 返回值作为当前对话或菜单的结果。
        with _live_translator_lock:
            _live_translator_state["hud_visible"] = not _live_translator_state.get("hud_visible", False)
        # 所有入口都使用 Function，动作完成后引擎会刷新屏幕。

    # 排除图标/手柄按键/表情字体，避免替换后把 UI 符号或手柄提示渲染成方块。
    _live_translator_icon_font_pattern = _live_translator_re_module.compile(
        r"(?:icon|glyph|symbol|emoji|awesome|icomoon|controller|gamepad|"
        r"prompt|dingbat|wingding|webding|keycap|marlett|feather|"
        r"bootstrap|remixicon|lucide|codicon|octicons|entypo|foundation)",
        _live_translator_re_module.IGNORECASE
    )
    # 排除游戏自带的中/日/韩字体；两字母后缀（sc/tc/cn）严格要求分隔符边界，避免误伤 Script/Sketch 等英文字体。
    _live_translator_cjk_font_pattern = _live_translator_re_module.compile(
        r"(?:^|[/\\._\-\s])(?:cjk|hans|hant|sc|tc|cn)(?:[/\\._\-\s]|$)|"
        r"(?:notosans(?:cjk|sc|tc|jp|kr)|notoserif(?:cjk|sc|tc|jp|kr)|"
        r"sourcehan|harmonyos|pingfang|yahei|simsun|simhei|simkai|msyh|msjh|"
        r"wenquanyi|wqy|sarasa|kaiti|fangsong|dengxian|alibaba|meiryo|"
        r"yugothic|yumincho)",
        _live_translator_re_module.IGNORECASE
    )

    def _live_translator_should_replace_font(font_ref, target_font=u""):
        if not isinstance(font_ref, (_live_translator_text_type, str)):
            return False
        norm = _live_translator_to_text(font_ref).strip().replace(u"\\", u"/")
        if not norm:
            return False
        lower = norm.lower()
        if not (lower.endswith(u".ttf") or lower.endswith(u".otf") or lower.endswith(u".ttc")):
            return False
        if lower == u"dejavusans.ttf" or lower.startswith(u"live_translator/"):
            return False
        target_norm = _live_translator_to_text(target_font or u"").strip().replace(u"\\", u"/").lower()
        if target_norm and lower == target_norm:
            return False
        if _live_translator_icon_font_pattern.search(norm):
            return False
        if _live_translator_cjk_font_pattern.search(norm):
            return False
        for keep in _live_translator_game_rules.get("keep_fonts", ()):
            if lower == keep.lower() or lower.rsplit(u"/", 1)[-1] == keep.lower():
                return False
        for keep_pattern in _live_translator_config.get("font_keep_patterns", []):
            try:
                if _live_translator_re_module.search(keep_pattern, norm):
                    return False
            except Exception:
                continue
        return True

    def _live_translator_register_font_replacements(font_names, target_font=None):
        resolved = target_font or _live_translator_font_path("")
        if not resolved:
            return
        candidates = _live_translator_plain_set(font_names)
        replacements = config.font_replacement_map
        for source_font in candidates:
            if not source_font:
                continue
            for bold in (False, True):
                for italics in (False, True):
                    key = (source_font, bold, italics)
                    if key in replacements:
                        # Ren'Py 只查一次表。游戏用独立字体文件实现粗斜体时，
                        # 仅在两端都是可替换的候选字体时直达目标，并恢复原请求的字形。
                        variant = replacements[key]
                        if not (
                            (bold or italics)
                            and isinstance(variant, (tuple, list)) and len(variant) == 3
                            and _live_translator_should_replace_font(source_font, resolved)
                            and _live_translator_should_replace_font(variant[0], resolved)
                            and variant[0] in candidates
                        ):
                            continue
                    replacements[key] = (resolved, bold, italics)

    def _live_translator_register_style_fonts(style_names, target_font=None):
        resolved = target_font or _live_translator_font_path("")
        if not resolved:
            return
        for style_name in style_names:
            try:
                getattr(style, style_name).font = resolved
            except Exception:
                continue

    def _live_translator_discover_game_fonts(target_font):
        discovered = []
        seen = _live_translator_plain_set()

        def add_candidate(raw_font):
            if not _live_translator_should_replace_font(raw_font, target_font):
                return
            key = _live_translator_to_text(raw_font).strip()
            if key and key not in seen:
                seen.add(key)
                discovered.append(key)

        # 1. 自动发现游戏内（含 RPA 封包内）的所有非图标/非 CJK 字体文件。
        try:
            for rel_path in renpy.list_files():
                add_candidate(rel_path)
        except Exception:
            pass

        # 2. 扫描游戏已定义样式上的字体引用，补齐大小写差异或直接引用的英文字体名。
        try:
            style_map = getattr(renpy.style, "styles", None)
            if hasattr(style_map, "values"):
                for style_obj in style_map.values():
                    try:
                        font_val = getattr(style_obj, "font", None)
                    except Exception:
                        continue
                    add_candidate(font_val)
        except Exception:
            pass

        # 3. 支持用户在 config.json 的 font_replacements 中显式补充待替换字体路径。
        for configured_font in _live_translator_config.get("font_replacements", []):
            if isinstance(configured_font, (_live_translator_text_type, str)):
                key = _live_translator_to_text(configured_font).strip()
                if key and key not in seen:
                    seen.add(key)
                    discovered.append(key)

        return discovered

    def _live_translator_apply_font():
        font_path = _live_translator_config.get("font", "")
        if (
            not font_path
            or not _live_translator_font_available(font_path)
        ):
            _live_translator_log(
                "LiveTranslator: configured font not found: %s" % font_path
            )
            return

        # 同时覆盖常见 GUI 变量和通用样式，兼容 Ren'Py 默认及多数定制界面。
        for gui_attr in (
            "text_font",
            "name_text_font",
            "interface_text_font",
            "system_font",
        ):
            try:
                setattr(gui, gui_attr, font_path)
            except Exception:
                pass

        # 字体替换在字形加载阶段生效，可覆盖任意游戏屏幕中硬编码的英文字体，
        # 不会像动态文本标签那样污染对话、存档名和截图正文。
        _live_translator_register_font_replacements(
            _live_translator_discover_game_fonts(font_path),
            font_path
        )

        common_style_names = [
            "default",
            "say_dialogue",
            "say_label",
            "say_thought",
            "input",
            "choice_button_text",
            "button_text",
            "label_text",
            "interface_text",
            "navigation_button_text",
            "game_menu_label_text",
            "pref_label_text",
            "pref_button_text",
            "help_button_text",
            "quick_button_text",
            "slot_button_text",
            "slot_time_text",
            "slot_name_text",
            "notify_text",
            "confirm_prompt_text",
            "history_text",
            "history_name_text",
            "nvl_dialogue",
            "nvl_label",
            "nvl_button_text",
            "check_button_text",
            "radio_button_text",
            "about_text",
            "help_text",
        ]
        _live_translator_register_style_fonts(common_style_names, font_path)

    _live_translator_apply_font()
    config.say_menu_text_filter = _live_translator_replace_say_menu_text
    config.replace_text = _live_translator_replace_text

    if "live_translator_hotkeys" not in config.overlay_screens:
        config.overlay_screens.append("live_translator_hotkeys")

    try:
        if _live_translator_notify_local_exit not in config.quit_callbacks:
            config.quit_callbacks.append(_live_translator_notify_local_exit)
    except Exception:
        pass
    try:
        import atexit as _live_translator_atexit_module
        _live_translator_atexit_module.register(_live_translator_notify_local_exit)
    except Exception:
        pass

    _live_translator_thread = _live_translator_threading_module.Thread(
        target=_live_translator_worker,
        name="RenPyLiveTranslator"
    )
    _live_translator_thread.daemon = True
    _live_translator_thread.start()


screen live_translator_hotkeys():
    zorder 200
    style_prefix "empty"
    if _live_translator_legacy_dispatch:
        timer 0.25 repeat True action _live_translator_drain_refresh
    key _live_translator_config.get("toggle_key", "K_F9") action Function(_live_translator_toggle)
    key _live_translator_config.get("hud_key", "K_F10") action Function(_live_translator_toggle_hud)

    $ _lt_toggle_label = _live_translator_config.get("toggle_key", "K_F9").replace("K_", "")
    $ _lt_hud_label = _live_translator_config.get("hud_key", "K_F10").replace("K_", "")
    $ _lt_hud_open = _live_translator_state.get("hud_visible", False)
    $ _lt_hud_font = _live_translator_hud_font_path()

    if _lt_hud_open:
        $ _lt_snap = _live_translator_status_snapshot()
        $ _lt_badge_color = "#34d399" if _lt_snap["ready"] else ("#9ca3af" if not _lt_snap["enabled"] else "#fbbf24")
        frame:
            xalign 0.985
            yalign 0.025
            xmaximum 430
            background Solid("#14171fe8")
            xpadding 16
            ypadding 14
            vbox:
                spacing 8
                hbox:
                    xfill True
                    hbox:
                        spacing 8
                        yalign 0.5
                        text u"实时翻译状态" font _lt_hud_font size 16 bold True color "#f3f4f6"
                        text _lt_snap["headline"] font _lt_hud_font size 13 bold True color _lt_badge_color yalign 0.5
                    hbox:
                        xalign 1.0
                        spacing 6
                        yalign 0.5
                        button:
                            background Solid("#262b38")
                            hover_background Solid("#343b4d")
                            xpadding 8
                            ypadding 3
                            action Function(_live_translator_toggle)
                            text ((u"关闭 " if _lt_snap["enabled"] else u"开启 ") + _lt_toggle_label) font _lt_hud_font size 12 color "#d1d5db"
                        button:
                            background Solid("#262b38")
                            hover_background Solid("#343b4d")
                            xpadding 8
                            ypadding 3
                            action Function(_live_translator_toggle_hud)
                            text (u"收起 " + _lt_hud_label) font _lt_hud_font size 12 color "#d1d5db"

                text (u"模型：" + _lt_snap["model"]) font _lt_hud_font size 13 color "#cbd5e1"
                text (u"预翻译 %d 条 · 缓存 %d 条 · 请求 %d 次" % (_lt_snap["pretranslated"], _lt_snap["cached"], _lt_snap["requests"])) font _lt_hud_font size 13 color "#e2e8f0"

                if _lt_snap["extra_text"]:
                    text (u"队列：" + _lt_snap["extra_text"]) font _lt_hud_font size 13 color "#fcd34d"

                if _lt_snap["detail"]:
                    frame:
                        xfill True
                        background Solid("#0b0d13d9")
                        xpadding 10
                        ypadding 8
                        text (u"最近诊断：" + _lt_snap["detail"]) font _lt_hud_font size 12 color "#fca5a5"

                text (u"%s 切换实时翻译 · %s 显示或隐藏此面板" % (_lt_toggle_label, _lt_hud_label)) font _lt_hud_font size 11 color "#94a3b8"
    elif _live_translator_config.get("enabled", True) and len(_live_translator_pending) > 0:
        button:
            xalign 0.985
            yalign 0.02
            background Solid("#14171fcc")
            hover_background Solid("#1f2433e6")
            xpadding 10
            ypadding 5
            action Function(_live_translator_toggle_hud)
            text (u"翻译中 · %d" % len(_live_translator_pending)) font _lt_hud_font size 13 color "#93c5fd"
