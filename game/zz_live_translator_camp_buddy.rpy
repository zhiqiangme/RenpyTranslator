# 仅由管理器在 Camp Buddy Scoutmaster Season 专属模式安装。
# 收拢该游戏专属的字体/样式、存档元数据钩子、旧版聊天记录滚动补丁与确认屏幕。

init 1000 python:
    # 1. 注册 Camp Buddy 专属字体替换与自定义界面样式（确保大小写路径与独立样式可靠命中）。
    if "_live_translator_register_font_replacements" in globals():
        _live_translator_register_font_replacements([
            "Fonts/EnterCommand.ttf",
            "Fonts/Overspray.ttf",
            "fonts/TT2020StyleE-Regular.ttf",
        ])

    if "_live_translator_register_style_fonts" in globals():
        _live_translator_register_style_fonts([
            # Camp Buddy 的四块木牌选项使用独立样式和 Overspray 字体。
            "choice_button_text1",
            "choice_button_text2",
            "choice_button_text3",
            "choice_button_text4",
            # Camp Buddy 的确认框与聊天记录使用独立字体样式。
            "text_confirm",
            "readback_text",
            "readback_button_text",
        ])

    # 2. 注册 Camp Buddy 专属存档重命名屏幕与 persistent.save_name 列表检查。
    if "_live_translator_input_screen_names" in globals():
        _live_translator_input_screen_names.add(u"save_name")
        _live_translator_input_screen_names.add(u"load_name")

    def _live_translator_cb_is_saved_custom_name(stripped):
        try:
            for saved_name in getattr(persistent, "save_name", []):
                if (
                    saved_name
                    and stripped == _live_translator_to_text(saved_name).strip()
                ):
                    return True
        except Exception:
            pass
        return False

    if "_live_translator_save_metadata_checkers" in globals():
        _live_translator_save_metadata_checkers.append(
            _live_translator_cb_is_saved_custom_name
        )

    # 3. 修复 Camp Buddy 旧版聊天记录 NewAdj 未接收 Ren'Py 7.8 惯性滚动新增的 end_animation 参数。
    def _live_translator_readback_adjustment_change(
        self, value, *args, **kwargs
    ):
        return renpy.display.behavior.Adjustment.change(
            self, value, *args, **kwargs
        )

    def _live_translator_accepts_end_animation(function):
        import inspect
        try:
            get_spec = inspect.getfullargspec
        except AttributeError:
            get_spec = inspect.getargspec
        spec = get_spec(function)
        # 下标 2 在两种实现中都是 **kwargs 参数名。
        return "end_animation" in spec[0] or spec[2] is not None

    def _live_translator_patch_readback_adjustment():
        readback_adjustment_class = globals().get("NewAdj")
        if readback_adjustment_class is None:
            return
        try:
            if not issubclass(
                readback_adjustment_class,
                renpy.display.behavior.Adjustment
            ):
                return
        except TypeError:
            return
        try:
            if _live_translator_accepts_end_animation(
                getattr(readback_adjustment_class, "change")
            ):
                return
        except Exception:
            # 无法检查签名时沿用原补丁行为，保证 Camp Buddy 聊天记录不会因此崩溃。
            pass
        readback_adjustment_class.change = (
            _live_translator_readback_adjustment_change
        )
        if "_live_translator_log" in globals():
            _live_translator_log(
                "LiveTranslator: patched Camp Buddy readback adjustment for Ren'Py 7.8"
            )

    _live_translator_patch_readback_adjustment()


# 游戏原确认屏幕将正文绑定到不含中文字形的 TT2020 字体。
# 在模组文件中重定义同名屏幕，并为正文直接指定已配置的中文字体。
screen confirm(message, yes_action, no_action):
    modal True
    zorder 1002
    style_prefix "confirm"

    add "images/interface/dark_overlay.png"
    add "images/interface/confirm/confirm_box.png" xalign 0.5 yalign 0.5

    text _live_translator_confirm_message(message):
        style "text_confirm"
        font _live_translator_font_path("fonts/TT2020StyleE-Regular.ttf")
        xalign 0.5
        yalign 0.5
        xmaximum 800
        yoffset -65

    hbox:
        xalign 0.5
        yalign 0.5
        yoffset 180
        spacing 150

        imagebutton:
            xmaximum 295
            ymaximum 121
            activate_sound "Audio/Buttons/button_accept.ogg"
            idle "images/interface/confirm/confirm_button_yes_idle.png"
            hover "images/interface/confirm/confirm_button_yes_hover.png"
            action [Function(sendCommandToActiveToy, {"command":"Stop"}), yes_action]

        imagebutton:
            xmaximum 295
            ymaximum 121
            activate_sound "Audio/Buttons/button_back.ogg"
            idle "images/interface/confirm/confirm_button_no_idle.png"
            hover "images/interface/confirm/confirm_button_no_hover.png"
            action no_action

    key "game_menu" action no_action
