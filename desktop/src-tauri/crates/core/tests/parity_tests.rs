use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use renpy_translator_core::api::{
    anthropic_payload, anthropic_text, apply_provider_options, endpoint, extract_error_detail,
    fetch_models, is_fatal_batch_error, models_endpoint, openai_text, parse_models_response,
    resolve_api_key_for_url, set_api_credentials, test_connection, validate_api_base_url,
};
use renpy_translator_core::config::{
    AppPaths, AppThemeMode, CUSTOM_FONT_PRESET, INSTALL_SUCCESS_HINT, LEGACY_BUNDLED_FONT,
    SYSTEM_FONTS, THEME_SETTING_KEY, bundled_protected_names, default_config, default_font,
    font_preset, fonts_dir, game_data_dir, hint_hidden, load_game_config, manager_version,
    normalize_key, read_bool, read_setting, read_string, set_hint_hidden, system_font,
    validate_game_root, write_setting,
};
use renpy_translator_core::fs_guard::{
    atomic_write, is_inside, is_link, prune_backups, read_json_object, transaction,
    write_json_object,
};
use renpy_translator_core::install::{
    inspect_installation, install, merge_translations, uninstall,
};
use renpy_translator_core::process::game_launch_command;
use renpy_translator_core::regex_check::parse_string_array;
use renpy_translator_core::secret;
use renpy_translator_core::updates::{extract_zip_safe, prune_updates, select_release};
use renpy_translator_core::CoreError;
use serde_json::{Map, Value, json};
use uuid::Uuid;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "renpy-core-test-{prefix}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn test_paths(root: &Path) -> AppPaths {
    let mut detected = AppPaths::detect();
    detected.home = root.join("home");
    detected.backups = root.join("backups");
    fs::create_dir_all(&detected.home).unwrap();
    fs::create_dir_all(&detected.backups).unwrap();
    detected
}

fn release_fixture(version: &str, prerelease: bool, complete: bool) -> Value {
    let assets = if complete {
        json!([
            { "name": "RenpyTranslator-win-x64.zip", "browser_download_url": "https://example.com/release.zip" },
            { "name": "RenpyTranslator-win-x64.zip.sha256", "browser_download_url": "https://example.com/release.sha256" }
        ])
    } else {
        json!([])
    };
    json!({
        "tag_name": version,
        "body": "## 修复\n\n- **说明**",
        "prerelease": prerelease,
        "draft": false,
        "assets": assets
    })
}

fn assert_user_err<T: std::fmt::Debug>(res: Result<T, CoreError>, expected_substring: &str) {
    let err = res.expect_err("expected user error");
    let msg = err.explain();
    assert!(
        msg.contains(expected_substring),
        "expected error containing `{expected_substring}`, got `{msg}`"
    );
}

#[test]
fn release_selection_and_zip_traversal() {
    let tmp = TempDirGuard::new("release");
    for same in ["v26.9.11", "v26.9.11.0", "v26.9.10"] {
        let res = select_release(&[release_fixture(same, false, true)], "26.9.11");
        assert!(!res.available);
        assert!(res.zip_url.is_empty());
        assert!(res.status.contains("最新"));
        assert!(!res.notes.contains("## 修复"));
    }

    let newer = select_release(
        &[
            release_fixture("v26.9.10", false, true),
            release_fixture("v26.10.1", false, true),
            release_fixture("v27.1.1", true, true),
        ],
        "26.9.11",
    );
    assert!(newer.available);
    assert!(newer.notes.starts_with("# v26.10.1"));

    let missing_assets = select_release(&[release_fixture("v26.10.1", false, false)], "26.9.11");
    assert!(!missing_assets.available);

    // 路径穿越 ZIP 必须被拒绝
    let bad_zip = tmp.path().join("bad.zip");
    {
        let f = fs::File::create(&bad_zip).unwrap();
        let mut writer = zip::ZipWriter::new(f);
        writer
            .start_file("../escape.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"unsafe").unwrap();
        writer.finish().unwrap();
    }
    let extract_dir = tmp.path().join("extract");
    assert_user_err(extract_zip_safe(&bad_zip, &extract_dir), "非法路径");
    assert!(!tmp.path().join("escape.txt").exists());
}

#[test]
fn theme_and_settings_persistence() {
    let tmp = TempDirGuard::new("theme");
    assert_eq!(AppThemeMode::parse(None), AppThemeMode::System);
    assert_eq!(AppThemeMode::parse(Some("system")), AppThemeMode::System);
    assert_eq!(AppThemeMode::parse(Some("LIGHT")), AppThemeMode::Light);
    assert_eq!(AppThemeMode::parse(Some("dark")), AppThemeMode::Dark);
    assert_eq!(AppThemeMode::parse(Some("unknown")), AppThemeMode::System);

    assert!(!AppThemeMode::System.resolve_dark(false));
    assert!(AppThemeMode::System.resolve_dark(true));
    assert!(!AppThemeMode::Light.resolve_dark(true));
    assert!(AppThemeMode::Dark.resolve_dark(false));

    let settings = tmp.path().join("settings.json");
    assert!(!hint_hidden(&settings, INSTALL_SUCCESS_HINT));
    fs::write(&settings, "{broken").unwrap();
    assert!(!hint_hidden(&settings, INSTALL_SUCCESS_HINT));

    set_hint_hidden(&settings, INSTALL_SUCCESS_HINT, true).unwrap();
    assert!(hint_hidden(&settings, INSTALL_SUCCESS_HINT));
    assert!(!hint_hidden(&settings, "other"));
    assert_eq!(read_setting(&settings, THEME_SETTING_KEY, "system"), "system");

    write_setting(&settings, THEME_SETTING_KEY, "dark").unwrap();
    assert_eq!(read_setting(&settings, THEME_SETTING_KEY, "system"), "dark");
    assert!(hint_hidden(&settings, INSTALL_SUCCESS_HINT));
}

#[test]
fn path_containment_regex_and_fonts() {
    let tmp = TempDirGuard::new("paths");
    let root = tmp.path();
    fs::create_dir_all(root.join("game")).unwrap();
    fs::create_dir_all(root.join("renpy")).unwrap();

    assert_eq!(
        validate_game_root(&format!("{}\\", root.display())).unwrap(),
        root
    );
    assert_eq!(
        validate_game_root(&format!("{}/", root.display())).unwrap(),
        root
    );
    assert!(is_inside(Path::new(r"D:\"), Path::new(r"D:\game\test.exe")));
    assert!(!is_inside(
        root,
        Path::new(&format!("{}-other\\test.exe", root.display()))
    ));
    assert_user_err(validate_game_root(""), "请先选择");
    assert_user_err(
        validate_game_root(&root.join("missing-game").to_string_lossy()),
        "请选择包含",
    );

    // 正则与字符串数组校验
    for key in ["protected_names", "skip_patterns"] {
        let expected = if key == "skip_patterns" {
            "跳过规则"
        } else {
            "保护人名"
        };
        for invalid in ["[123]", "[null]", "{}", "["] {
            assert_user_err(parse_string_array(invalid, key), expected);
        }
        assert_eq!(parse_string_array("[\"valid\"]", key).unwrap().len(), 1);
    }
    assert_user_err(parse_string_array("[\"[\"]", "skip_patterns"), "正则表达式");
    for bad in [
        "(?<name>Hello)",
        "(?P<name>Hello)",
        r"\p{L}",
        r"(a)\1",
        "a{,3}",
    ] {
        let text = serde_json::to_string(&vec![bad]).unwrap();
        assert_user_err(parse_string_array(&text, "skip_patterns"), "跳过规则");
    }
    for good in [
        "^https?://",
        r"^[A-Za-z]:[\\/]",
        "^[A-Z0-9_+.-]{1,4}$",
        r"(?:Hello|World)\s+\d{2,}",
    ] {
        let text = serde_json::to_string(&vec![good]).unwrap();
        assert_eq!(parse_string_array(&text, "skip_patterns").unwrap().len(), 1);
    }

    // 字体预设与回退
    let font_dir = fonts_dir();
    assert_eq!(
        font_preset("live_translator/fonts/custom-msyh.ttf"),
        CUSTOM_FONT_PRESET
    );
    assert_eq!(font_preset("C:/custom/SIMSUN.ttf"), CUSTOM_FONT_PRESET);
    assert_eq!(font_preset(""), 0);
    assert_eq!(font_preset(LEGACY_BUNDLED_FONT), 0);
    assert_eq!(
        font_preset(&font_dir.join("SIMHEI.TTF").to_string_lossy()),
        0
    );
    assert_eq!(
        font_preset(&font_dir.join("MSYH.TTC").to_string_lossy()),
        0
    );
    assert_eq!(
        font_preset(&font_dir.join("SIMSUN.TTC").to_string_lossy()),
        1
    );
    assert_eq!(
        font_preset(&font_dir.join("Deng.ttf").to_string_lossy()),
        2
    );
    assert_eq!(
        font_preset(&font_dir.join("SIMKAI.TTF").to_string_lossy()),
        3
    );
    assert_eq!(
        system_font(1),
        font_dir
            .join("simsun.ttc")
            .to_string_lossy()
            .replace('\\', "/")
    );
    assert_eq!(system_font(99), default_font());
}

#[test]
fn full_install_repair_custom_pack_uninstall_and_dpapi() {
    let tmp = TempDirGuard::new("install");
    let root = tmp.path().join("game-root");
    fs::create_dir_all(root.join("game")).unwrap();
    fs::create_dir_all(root.join("renpy")).unwrap();
    let paths = test_paths(tmp.path());

    // 查找本机可用系统字体
    let font_dir = fonts_dir();
    let sys_font = SYSTEM_FONTS
        .iter()
        .chain(std::iter::once(&"segoeui.ttf"))
        .map(|n| font_dir.join(n))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(default_font);

    // DPAPI 往返加密
    let mut config = default_config(&paths).unwrap();
    normalize_key(&mut config, "test-secret-本机", false).unwrap();
    let enc = read_string(&config, "api_key_encrypted").unwrap();
    assert_eq!(secret::unprotect(&enc).unwrap(), "test-secret-本机");

    let data = game_data_dir(&root).unwrap();
    fs::create_dir_all(&data).unwrap();
    atomic_write(&root.join("game").join("story.rpy"), "original game").unwrap();
    atomic_write(&data.join("cache.jsonl"), "private cache").unwrap();

    // 通用安装
    let imported = install(&paths, &paths.backups, &root, config.clone(), None, &sys_font, None).unwrap();
    assert_eq!(imported, 0);
    let state = inspect_installation(&paths, &root).unwrap();
    assert!(state.status.contains("文件完整"));
    assert_eq!(state.pack, "custom");
    assert_eq!(state.detected_pack_id, None);
    assert!(!data.join("pretranslated.jsonl").exists());

    let installed_script = root.join("game").join("zz_live_translator.rpy");
    let confirm_script = root.join("game").join("zz_live_translator_camp_buddy.rpy");
    assert!(!fs::read_to_string(&installed_script).unwrap().contains("screen confirm("));
    assert!(!confirm_script.exists());

    // 损坏 manifest 仍可加载与修复
    let manifest = data.join("installation.json");
    let valid_manifest = fs::read_to_string(&manifest).unwrap();
    // 发布标签可以覆盖管理器版本，此夹具安装的资源仍来自源码目录。
    let installed = read_json_object(&manifest).unwrap();
    assert_eq!(installed["manager_version"], manager_version());
    assert_eq!(installed["resource_version"], paths.resource_version());
    for invalid in [
        "",
        "[]",
        "{",
        "{}",
        r#"{"files":{}}"#,
        r#"{"files":[]}"#,
        r#"{"files":{"zz_live_translator.rpy":123}}"#,
    ] {
        atomic_write(&manifest, invalid).unwrap();
        let st = inspect_installation(&paths, &root).unwrap();
        assert!(st.status.contains("可直接安装 / 修复"));
        assert!(!st.status.contains("文件完整"));
    }

    // 修复损坏 manifest 同时保留有效密钥
    let loaded = load_game_config(&paths, &root).unwrap();
    install(&paths, &paths.backups, &root, loaded, None, &sys_font, None).unwrap();
    assert!(inspect_installation(&paths, &root).unwrap().status.contains("文件完整"));
    let reloaded = load_game_config(&paths, &root).unwrap();
    assert_eq!(
        secret::unprotect(&read_string(&reloaded, "api_key_encrypted").unwrap()).unwrap(),
        "test-secret-本机"
    );

    // 缺少必要哈希项应报错需要修复
    let mut incomplete: Map<String, Value> = serde_json::from_str(&valid_manifest).unwrap();
    incomplete
        .get_mut("files")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("zz_live_translator.rpy");
    write_json_object(&manifest, &incomplete).unwrap();
    assert!(!inspect_installation(&paths, &root).unwrap().status.contains("文件完整"));
    atomic_write(&manifest, &valid_manifest).unwrap();

    // 无效 JSON 产生中文诊断
    let malformed = tmp.path().join("invalid.json");
    for invalid in ["", "[]", "null", "{"] {
        fs::write(&malformed, invalid).unwrap();
        assert_user_err(read_json_object(&malformed), "配置");
    }

    // 事务回滚精确恢复字节
    assert_eq!(fs::read_to_string(data.join("cache.jsonl")).unwrap(), "private cache");
    let before = fs::read(data.join("config.json")).unwrap();
    let _ = transaction(
        &paths.backups,
        &root,
        &[
            "live_translator/config.json".into(),
            "failure.txt".into(),
        ],
        || {
            fs::write(data.join("config.json"), "broken")?;
            fs::write(root.join("game").join("failure.txt"), "new")?;
            Err::<(), _>(CoreError::user("injected failure"))
        },
    );
    assert_eq!(fs::read(data.join("config.json")).unwrap(), before);
    assert!(!root.join("game").join("failure.txt").exists());

    // 内置专属译文安装（Camp Buddy Scoutmaster Season）
    let bundled_count = install(
        &paths,
        &paths.backups,
        &root,
        load_game_config(&paths, &root).unwrap(),
        Some("camp-buddy-scoutmaster"),
        &sys_font,
        None,
    )
    .unwrap();
    assert!(bundled_count > 0);
    assert!(fs::read_to_string(&confirm_script).unwrap().contains("screen confirm("));
    let cb_state = inspect_installation(&paths, &root).unwrap();
    assert!(cb_state.status.contains("文件完整"));
    assert_eq!(cb_state.bundled_pack_id.as_deref(), Some("camp-buddy-scoutmaster"));
    let names = bundled_protected_names(&paths, "camp-buddy-scoutmaster").unwrap();
    assert!(names.iter().any(|name| name == "Keitaro"));
    assert_eq!(
        load_game_config(&paths, &root).unwrap()["protected_names"],
        json!(names)
    );

    // 切换到另一内置专属译文（Union Max，含 backend 子目录分卷，无 CB 专属屏幕）
    fs::write(root.join("game").join("zz_live_translator_camp_buddy.rpyc"), "cb bytecode").unwrap();
    let union_count = install(
        &paths,
        &paths.backups,
        &root,
        load_game_config(&paths, &root).unwrap(),
        Some("union-max"),
        &sys_font,
        None,
    )
    .unwrap();
    assert!(union_count > 0);
    assert!(!confirm_script.exists());
    assert!(!root.join("game").join("zz_live_translator_camp_buddy.rpyc").exists());
    let union_state = inspect_installation(&paths, &root).unwrap();
    assert!(union_state.status.contains("文件完整"));
    assert!(union_state.bundled);
    assert_eq!(union_state.bundled_pack_id.as_deref(), Some("union-max"));
    assert_eq!(union_state.pack, "union-max");
    let union_names = bundled_protected_names(&paths, "union-max").unwrap();
    assert!(union_names.iter().any(|name| name == "Anwu"));
    assert_eq!(
        load_game_config(&paths, &root).unwrap()["protected_names"],
        json!(union_names)
    );
    // 同游戏包升级/修复应保留玩家额外追加的自定义人名，并继续包含包内人名
    let mut upgraded_union_cfg = load_game_config(&paths, &root).unwrap();
    upgraded_union_cfg
        .get_mut("protected_names")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(json!("ExtraDlcHero"));
    install(
        &paths,
        &paths.backups,
        &root,
        upgraded_union_cfg,
        Some("union-max"),
        &sys_font,
        None,
    )
    .unwrap();
    let after_same_pack_upgrade = load_game_config(&paths, &root).unwrap()["protected_names"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(after_same_pack_upgrade.iter().any(|n| n == "ExtraDlcHero"));
    assert!(after_same_pack_upgrade.iter().any(|n| n == "Anwu"));
    assert!(!after_same_pack_upgrade.iter().any(|n| n == "Keitaro"));
    // 确认递归包含 backend/*.jsonl 的条目
    let union_pretranslated = fs::read_to_string(data.join("pretranslated.jsonl")).unwrap();
    assert!(union_pretranslated.contains("Union Max"));
    let backend_sample = fs::read_to_string(
        paths
            .bundled_pack_dir("union-max")
            .join("backend")
            .join("controller_callbacks.jsonl"),
    )
    .unwrap();
    let first_backend_line = backend_sample.lines().find(|l| !l.trim().is_empty()).unwrap();
    assert!(union_pretranslated.contains(first_backend_line.trim()));

    // 第三个包沿用改名界面，但角色名单应随包切换。
    let nexus_count = install(
        &paths,
        &paths.backups,
        &root,
        load_game_config(&paths, &root).unwrap(),
        Some("seven-nexus"),
        &sys_font,
        None,
    )
    .unwrap();
    assert!(nexus_count > 0);
    let nexus = load_game_config(&paths, &root).unwrap();
    let names = nexus["protected_names"].as_array().unwrap();
    assert!(names.contains(&json!("Grey")));
    assert!(!names.contains(&json!("Anwu")));
    assert!(names.contains(&json!("ExtraDlcHero")));
    let rules = &nexus["game_compatibility"];
    assert_eq!(rules["input_screens"], json!(["rename"]));
    assert_eq!(rules["persistent_name_lists"], json!(["save_names"]));

    // 自定义汉化包递归导入与错误隔离
    let custom_pack = tmp.path().join("custom-pack");
    fs::create_dir_all(custom_pack.join("chapters")).unwrap();
    let first_part = custom_pack.join("a.jsonl");
    let second_part = custom_pack.join("chapters").join("b.jsonl");
    let first_line = r#"{"source":"Custom first","translation":"自定义一"}"#;
    let second_line = r#"{"source":"Custom second","translation":"自定义二"}"#;
    fs::write(&first_part, first_line).unwrap();
    fs::write(&second_part, second_line).unwrap();
    fs::write(custom_pack.join("README.txt"), "not a translation").unwrap();
    let names_path = custom_pack.join("protected-names.json");
    fs::write(&names_path, r#"["Max", "Anwu"]"#).unwrap();
    let mut custom_config = load_game_config(&paths, &root).unwrap();
    custom_config.insert("protected_names".into(), json!(["Player", "max"]));

    let custom_count = install(
        &paths,
        &paths.backups,
        &root,
        custom_config,
        None,
        &sys_font,
        Some(&custom_pack.to_string_lossy()),
    )
    .unwrap();
    assert_eq!(custom_count, 2);
    let custom_state = inspect_installation(&paths, &root).unwrap();
    assert!(custom_state.custom_pack);
    assert_eq!(custom_state.custom_directory, custom_pack.to_string_lossy());
    assert!(custom_state.status.contains("文件完整"));
    assert!(!confirm_script.exists());
    assert_eq!(
        load_game_config(&paths, &root).unwrap()["protected_names"],
        json!(["Player", "max", "Anwu"])
    );

    let config_before_invalid = fs::read(data.join("config.json")).unwrap();

    // 重复原文与畸形 JSON 拒绝且不破坏已安装译文
    let installed_before_invalid = fs::read(data.join("pretranslated.jsonl")).unwrap();
    fs::write(&second_part, first_line).unwrap();
    assert_user_err(
        install(
            &paths,
            &paths.backups,
            &root,
            load_game_config(&paths, &root).unwrap(),
            None,
            &sys_font,
            Some(&custom_pack.to_string_lossy()),
        ),
        "原文重复",
    );
    fs::write(&second_part, "{broken").unwrap();
    assert_user_err(
        install(
            &paths,
            &paths.backups,
            &root,
            load_game_config(&paths, &root).unwrap(),
            None,
            &sys_font,
            Some(&custom_pack.to_string_lossy()),
        ),
        "b.jsonl:1",
    );
    assert_eq!(
        fs::read(data.join("pretranslated.jsonl")).unwrap(),
        installed_before_invalid
    );
    fs::write(&second_part, second_line).unwrap();
    fs::write(&names_path, r#"["Anwu", 42]"#).unwrap();
    assert_user_err(
        install(
            &paths,
            &paths.backups,
            &root,
            load_game_config(&paths, &root).unwrap(),
            None,
            &sys_font,
            Some(&custom_pack.to_string_lossy()),
        ),
        "保护人名",
    );
    assert_eq!(
        fs::read(data.join("config.json")).unwrap(),
        config_before_invalid
    );
    assert_eq!(
        fs::read(data.join("pretranslated.jsonl")).unwrap(),
        installed_before_invalid
    );

    // 空目录/未选择/不存在拒绝
    let empty_pack = tmp.path().join("empty-pack");
    fs::create_dir_all(&empty_pack).unwrap();
    assert_user_err(merge_translations(&empty_pack, true), "没有可安装");
    assert_user_err(
        install(
            &paths,
            &paths.backups,
            &root,
            load_game_config(&paths, &root).unwrap(),
            None,
            &sys_font,
            Some(""),
        ),
        "请选择",
    );

    // 切回通用模式移除专属屏幕与编译缓存、清理旧版内置字体并保留预译文
    fs::write(root.join("game").join("zz_live_translator_camp_buddy.rpyc"), "compiled").unwrap();
    let legacy_font = root.join("game").join(LEGACY_BUNDLED_FONT);
    fs::create_dir_all(legacy_font.parent().unwrap()).unwrap();
    fs::write(&legacy_font, "legacy").unwrap();
    install(
        &paths,
        &paths.backups,
        &root,
        load_game_config(&paths, &root).unwrap(),
        None,
        &sys_font,
        None,
    )
    .unwrap();
    assert!(!confirm_script.exists());
    assert!(!root.join("game").join("zz_live_translator_camp_buddy.rpyc").exists());
    assert!(!legacy_font.exists());
    assert!(!legacy_font.parent().unwrap().exists());
    assert!(data.join("pretranslated.jsonl").is_file());

    // 自定义相对字体路径保留 + 常规卸载 vs 显式数据卸载
    let custom_font = "live_translator/fonts/custom-msyh.ttf";
    let custom_font_abs = root.join("game").join(custom_font);
    fs::create_dir_all(custom_font_abs.parent().unwrap()).unwrap();
    fs::write(&custom_font_abs, "font").unwrap();
    install(
        &paths,
        &paths.backups,
        &root,
        load_game_config(&paths, &root).unwrap(),
        None,
        custom_font,
        None,
    )
    .unwrap();
    assert_eq!(
        read_string(&load_game_config(&paths, &root).unwrap(), "font").unwrap(),
        custom_font
    );

    let notes = data.join("my-own-notes.txt");
    fs::write(&notes, "private notes").unwrap();

    uninstall(&paths.backups, &root, false).unwrap();
    assert!(!installed_script.exists());
    assert!(notes.is_file());
    assert!(data.join("config.json").is_file());
    assert!(data.join("cache.jsonl").is_file());
    assert_eq!(
        fs::read_to_string(root.join("game").join("story.rpy")).unwrap(),
        "original game"
    );

    uninstall(&paths.backups, &root, true).unwrap();
    assert!(!data.join("config.json").exists());
    assert!(!data.join("cache.jsonl").exists());
    assert!(!notes.exists());
}

#[test]
fn legacy_config_backfill_and_non_boolean_flag() {
    let tmp = TempDirGuard::new("legacy");
    let paths = test_paths(tmp.path());
    let game = tmp.path().join("legacy-game");
    fs::create_dir_all(game.join("game").join("live_translator")).unwrap();
    fs::create_dir_all(game.join("renpy")).unwrap();
    let config_path = game_data_dir(&game).unwrap().join("config.json");
    assert_eq!(
        load_game_config(&paths, &game).unwrap()["protected_names"],
        json!([])
    );

    fs::write(
        &config_path,
        r#"{"model":"legacy-model","enabled":false}"#,
    )
    .unwrap();

    let cfg = load_game_config(&paths, &game).unwrap();
    assert_eq!(read_string(&cfg, "model").unwrap(), "legacy-model");
    assert!(!read_bool(&cfg, "enabled").unwrap());
    assert!(read_bool(&cfg, "json_response_format").unwrap());
    assert_eq!(cfg["protected_names"], json!([]));
    assert!(!cfg.contains_key("api_key_encrypted"));

    let mut legacy_paths = paths.clone();
    legacy_paths.resources = tmp.path().join("legacy-resources");
    fs::create_dir_all(&legacy_paths.resources).unwrap();
    let mut legacy_defaults = read_json_object(&paths.default_config_path()).unwrap();
    legacy_defaults.insert("protected_names".into(), json!(["Keitaro"]));
    write_json_object(&legacy_paths.default_config_path(), &legacy_defaults).unwrap();
    assert_eq!(load_game_config(&legacy_paths, &game).unwrap(), cfg);

    fs::write(
        &config_path,
        r#"{"protected_names":["Player"],"api_key_encrypted":"stored-key"}"#,
    )
    .unwrap();
    let saved = load_game_config(&paths, &game).unwrap();
    assert_eq!(saved["protected_names"], json!(["Player"]));
    assert_eq!(saved["api_key_encrypted"], json!("stored-key"));

    let mut bad_bool = Map::new();
    bad_bool.insert("enabled".into(), Value::String("true".into()));
    assert_user_err(read_bool(&bad_bool, "enabled"), "true 或 false");
}

#[test]
fn launch_uses_only_a_unique_game_launcher_in_the_root() {
    let tmp = TempDirGuard::new("launcher");
    let root = tmp.path().join("游戏 1.0-pc");
    let input = root.to_string_lossy();
    fs::create_dir_all(root.join("game")).unwrap();
    assert_user_err(game_launch_command(&input), "game 和 renpy");
    fs::create_dir(root.join("renpy")).unwrap();
    for name in [
        "game/Nested.exe",
        "game/Nested.py",
        "unins000.exe",
        "unins000.py",
        "Patch.exe",
    ] {
        fs::write(root.join(name), []).unwrap();
    }
    assert_user_err(game_launch_command(&input), "未找到");

    fs::write(root.join("Novel.py"), []).unwrap();
    fs::write(root.join("Novel-32.exe"), []).unwrap();
    let fallback = game_launch_command(&input).unwrap();
    assert_eq!(fallback.get_program(), root.join("Novel-32.exe"));
    fs::write(root.join("Novel.exe"), []).unwrap();
    let cmd = game_launch_command(&input).unwrap();
    assert_eq!(cmd.get_program(), root.join("Novel.exe"));
    assert_eq!(cmd.get_current_dir(), Some(root.as_path()));
    assert_eq!(cmd.get_args().count(), 0);

    fs::write(root.join("Other.EXE"), []).unwrap();
    fs::write(root.join("Other.sh"), []).unwrap();
    assert_user_err(game_launch_command(&input), "多个游戏启动程序");
}

#[cfg(windows)]
#[test]
fn running_process_and_junction_guards() {
    let tmp = TempDirGuard::new("win-guard");
    let root = tmp.path().join("game-guard");
    fs::create_dir_all(root.join("game")).unwrap();
    fs::create_dir_all(root.join("renpy")).unwrap();
    let paths = test_paths(tmp.path());

    // 运行中进程阻止写入
    let sys32 = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let guard_exe = root.join("game").join("guard.exe");
    fs::copy(Path::new(&sys32).join("System32").join("cmd.exe"), &guard_exe).unwrap();
    let mut child = Command::new(&guard_exe)
        .args(["/d", "/q", "/k"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let tx_res = transaction(&paths.backups, &root, &[], || Ok(()));
    fs::write(root.join("Novel.py"), []).unwrap();
    fs::copy(&guard_exe, root.join("Novel.exe")).unwrap();
    let launch = game_launch_command(&root.to_string_lossy());
    let _ = child.kill();
    let _ = child.wait();
    assert_user_err(tx_res, "请先关闭");
    assert_user_err(launch, "已有程序在运行");

    // 用临时副本模拟启动器，确认实际子进程能从工作目录读取游戏文件。
    let status = game_launch_command(&root.to_string_lossy())
        .unwrap()
        .args(["/d", "/c", "type", "Novel.py"])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());

    // 目录联接检测与拒绝
    let junction = tmp.path().join("junction-game");
    let status = Command::new("cmd.exe")
        .arg("/d")
        .arg("/c")
        .arg("mklink")
        .arg("/J")
        .arg(&junction)
        .arg(&root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(is_link(&junction));
    assert!(!is_link(&root));
    assert_user_err(validate_game_root(&junction.to_string_lossy()), "目录联接");
    let _ = fs::remove_dir(&junction);
}

#[test]
fn backup_and_update_retention() {
    let tmp = TempDirGuard::new("retention");
    let prune_root = tmp.path().join("prune-backups");
    fs::create_dir_all(&prune_root).unwrap();

    // 构造 13 份按顺序间隔创建的备份（使用有序睡眠太慢，直接校验保留数量 <= 11 且安静游戏保留）
    let mut busy_dirs = Vec::new();
    for _ in 0..13 {
        let dir = prune_root.join(Uuid::new_v4().simple().to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("target.txt"), r"D:\Games\Busy").unwrap();
        busy_dirs.push(dir);
    }
    let quiet = prune_root.join(Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&quiet).unwrap();
    fs::write(quiet.join("target.txt"), r"D:\Games\Quiet").unwrap();

    prune_backups(&prune_root);
    let remaining_busy = busy_dirs.iter().filter(|d| d.is_dir()).count();
    assert_eq!(remaining_busy, 11);
    assert!(quiet.is_dir());

    // 更新目录清理不会删除非 GUID 用户目录
    let updates = tmp.path().join("updates");
    let unrelated = updates.join("user-files");
    fs::create_dir_all(&unrelated).unwrap();
    prune_updates(&updates);
    assert!(unrelated.is_dir());
}

#[test]
fn entered_key_only_applies_to_its_original_api_address() {
    use renpy_translator_core::api::ApiKeyDraft;

    let draft = ApiKeyDraft {
        address: "https://A.example:443/V1/".into(),
        value: "fixture".into(),
    };
    assert_eq!(draft.for_address("https://a.example/V1").unwrap(), "fixture");
    for other in ["https://b.example/V1", "https://a.example/v1", "https://a.example:444/V1"] {
        assert!(draft.for_address(other).is_err());
    }
}

#[test]
fn saved_key_only_applies_to_its_original_api_address() {
    let mut config = Map::new();
    let original = "https://api.example.invalid/v1";
    let replacement = "https://other.example.invalid/v1";
    set_api_credentials(&mut config, original, "fixture-old", false).unwrap();
    let saved = config.clone();

    for changed in [
        replacement,
        "https://api.example.invalid:444/v1",
        "https://api.example.invalid/V1",
    ] {
        assert_user_err(
            set_api_credentials(&mut config, changed, "", false),
            "API 地址已变更",
        );
        assert_user_err(
            resolve_api_key_for_url(&config, changed, "", false),
            "API 地址已变更",
        );
        assert_eq!(config, saved);
    }

    let opencode = "https://opencode.ai/inference/openai/v1";
    assert!(resolve_api_key_for_url(&config, opencode, "", false).unwrap().is_empty());
    assert_user_err(set_api_credentials(&mut config, opencode, "", false), "API 地址已变更");
    assert_eq!(config, saved);

    set_api_credentials(&mut config, "https://API.example.invalid:443/v1/", "", false).unwrap();
    assert_eq!(
        resolve_api_key_for_url(&config, original, "", false).unwrap(),
        "fixture-old"
    );
    assert!(
        resolve_api_key_for_url(&config, original, "fixture-draft", true)
            .unwrap()
            .is_empty()
    );
    set_api_credentials(&mut config, replacement, "fixture-new", false).unwrap();
    assert_eq!(
        resolve_api_key_for_url(&config, replacement, "", false).unwrap(),
        "fixture-new"
    );
    set_api_credentials(&mut config, original, "", true).unwrap();
    assert!(
        resolve_api_key_for_url(&config, original, "", false)
            .unwrap()
            .is_empty()
    );

    let mut legacy = json!({"base_url": original, "api_key": "fixture-legacy"})
        .as_object()
        .unwrap()
        .clone();
    assert_user_err(
        set_api_credentials(&mut legacy, replacement, "", false),
        "API 地址已变更",
    );
    assert_eq!(read_string(&legacy, "api_key").unwrap(), "fixture-legacy");
    set_api_credentials(&mut legacy, original, "", false).unwrap();
    assert!(read_string(&legacy, "api_key").unwrap().is_empty());
    assert_eq!(
        resolve_api_key_for_url(&legacy, original, "", false).unwrap(),
        "fixture-legacy"
    );
}

#[test]
fn api_protocol_models_and_mock_server() {
    let tmp = TempDirGuard::new("api");
    let paths = test_paths(tmp.path());

    assert_eq!(
        endpoint("https://api.anthropic.com/v1/").unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        endpoint("https://api.deepseek.com").unwrap(),
        "https://api.deepseek.com/chat/completions"
    );
    assert_eq!(
        models_endpoint("https://api.openai.com/v1/").unwrap(),
        "https://api.openai.com/v1/models"
    );
    assert_eq!(
        models_endpoint("https://api.deepseek.com/chat/completions").unwrap(),
        "https://api.deepseek.com/models"
    );
    assert_eq!(
        models_endpoint("https://api.anthropic.com/v1/messages").unwrap(),
        "https://api.anthropic.com/v1/models"
    );
    assert_eq!(
        models_endpoint("http://127.0.0.1:11434/v1/models").unwrap(),
        "http://127.0.0.1:11434/v1/models"
    );
    assert_user_err(validate_api_base_url("http://example.com"), "HTTPS");

    // Claude payload & response
    let mut claude_cfg = default_config(&paths).unwrap();
    claude_cfg.insert("model".into(), Value::String("claude-haiku-5-5".into()));
    let payload = anthropic_payload(&claude_cfg, r#"{"texts":["Hello"]}"#).unwrap();
    assert_eq!(payload["model"], "claude-haiku-5-5");
    assert!(!payload.contains_key("temperature"));
    assert!(!payload.contains_key("thinking"));
    assert_eq!(payload["output_config"]["effort"], "low");
    assert_eq!(
        payload["output_config"]["format"]["schema"]["additionalProperties"],
        false
    );
    claude_cfg.insert("thinking_enabled".into(), Value::Bool(true));
    claude_cfg.insert("json_response_format".into(), Value::Bool(false));
    assert!(!anthropic_payload(&claude_cfg, "{}").unwrap().contains_key("output_config"));

    let claude_resp = json!({
        "content": [
            {"type": "thinking", "thinking": "", "signature": "s"},
            {"type": "text", "text": "{\"translations\":[\"你好\"]}"}
        ],
        "stop_reason": "end_turn"
    });
    assert_eq!(anthropic_text(&claude_resp).unwrap(), r#"{"translations":["你好"]}"#);
    assert_user_err(
        anthropic_text(&json!({"content": [], "stop_reason": "refusal"})),
        "拒绝",
    );

    // OpenAI / DeepSeek / custom provider options
    let make_opts = |host: &str, thinking: bool| {
        let mut p = Map::new();
        p.insert("max_tokens".into(), json!(100));
        p.insert("temperature".into(), json!(0.1));
        apply_provider_options(&mut p, host, thinking);
        p
    };
    let oa = make_opts("api.openai.com", true);
    assert!(!oa.contains_key("thinking") && !oa.contains_key("temperature") && !oa.contains_key("max_tokens"));
    assert_eq!(oa["max_completion_tokens"], 100);
    assert!(!make_opts("generativelanguage.googleapis.com", false).contains_key("thinking"));
    assert_eq!(make_opts("API.DeepSeek.com", false)["thinking"]["type"], "disabled");
    assert!(make_opts("ark.cn-beijing.volces.com", false).contains_key("thinking"));
    assert_eq!(make_opts("127.0.0.1", true)["thinking"]["type"], "enabled");

    // 错误详情提取、密钥脱敏与内容审查识别
    let (d1, b1) = extract_error_detail(
        r#"{"error":{"message":"Content Exists Risk","type":"invalid_request_error"}}"#,
        "",
    );
    assert_eq!(d1, "Content Exists Risk");
    assert!(b1);

    let (d2, b2) = extract_error_detail(
        r#"{"error":{"message":"Incorrect API key provided: sk-secret-123"}}"#,
        "sk-secret-123",
    );
    assert!(d2.contains("***") && !d2.contains("sk-secret-123"));
    assert!(!b2);

    let (d3, b3) = extract_error_detail("<html>502 Bad Gateway</html>", "");
    assert!(d3.is_empty() && !b3);

    // OpenAI text & refusal/content_filter
    assert_user_err(
        openai_text(&json!({"choices":[{"finish_reason":"content_filter","message":{"content":""}}]})),
        "内容审查",
    );
    assert_user_err(
        openai_text(&json!({"choices":[{"finish_reason":"stop","message":{"content":null,"refusal":"Cannot comply"}}]})),
        "拒绝",
    );
    assert_eq!(
        openai_text(&json!({"choices":[{"finish_reason":"stop","message":{"content":[{"type":"text","text":"{\"translations\":[\"你好\"]}"}]}}]})).unwrap(),
        r#"{"translations":["你好"]}"#
    );

    // /models 解析与回环测试
    assert_eq!(
        parse_models_response(r#"{"data":[{"id":"gpt-b"},{"id":"gpt-a"},{"id":"gpt-b"}]}"#).unwrap(),
        vec!["gpt-a", "gpt-b"]
    );
    assert_eq!(
        parse_models_response(r#"{"models":[{"name":"qwen3:8b"},{"name":"deepseek-r1"}]}"#).unwrap(),
        vec!["deepseek-r1", "qwen3:8b"]
    );
    assert_user_err(parse_models_response(r#"{"data":[]}"#), "未找到可用模型");

    let rt = tokio::runtime::Runtime::new().unwrap();

    // 回环 /models 服务测试
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("GET /v1/models"));
            if i == 0 {
                let body = r#"{"data":[{"id":"model-beta"},{"id":"model-alpha"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).unwrap();
            } else {
                stream
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        }
    });
    let base = format!("http://127.0.0.1:{port}/v1");
    assert_eq!(
        rt.block_on(fetch_models(&base, "list-key", 10)).unwrap(),
        vec!["model-alpha", "model-beta"]
    );
    assert_user_err(rt.block_on(fetch_models(&base, "list-key", 10)), "HTTP 404");
    srv.join().unwrap();

    // 回环翻译测试
    let cases: &[(u16, &str, bool, &str)] = &[
        (
            200,
            r#"{"choices":[{"message":{"content":"{\"translations\":[\"你好\"]}"}}]}"#,
            true,
            "",
        ),
        (401, r#"{"error":"invalid key"}"#, false, "invalid key"),
        (429, r#"{"error":"rate limited"}"#, false, "HTTP 429"),
        (503, r#"{"error":"offline"}"#, false, "HTTP 503"),
        (200, "not JSON", false, "translations"),
        (
            400,
            r#"{"error":{"message":"Content Exists Risk"}}"#,
            false,
            "内容审查",
        ),
        (
            400,
            r#"{"error":{"message":"Unsupported value: temperature"}}"#,
            false,
            "Unsupported value: temperature",
        ),
        (
            200,
            r#"{"choices":[{"finish_reason":"content_filter","message":{"content":""}}]}"#,
            false,
            "内容审查",
        ),
        (
            200,
            r#"{"choices":[{"message":{"content":"{\"translations\":[]}"}}]}"#,
            false,
            "translations",
        ),
    ];

    for &(status, body, should_pass, expected_err) in cases {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body_owned = body.to_string();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("POST /chat/completions"));
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body_owned.len(),
                body_owned
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let mut sample = default_config(&paths).unwrap();
        sample.remove("use_magpie");
        sample.insert("model".into(), json!("mock-model"));
        sample.insert("base_url".into(), Value::String(format!("http://127.0.0.1:{port}")));
        normalize_key(&mut sample, "mock-key", false).unwrap();

        let outcome = rt.block_on(test_connection(&sample));
        server.join().unwrap();
        if should_pass {
            let text =
                outcome.unwrap_or_else(|e| panic!("expected pass for HTTP {status}: {e:?}"));
            assert_eq!(text, "你好");
        } else {
            let err = outcome.as_ref().unwrap_err();
            assert_eq!(
                is_fatal_batch_error(err),
                matches!(status, 401 | 429 | 503),
                "{err:?}"
            );
            assert_user_err(outcome, expected_err);
        }
    }
}

#[test]
fn dropped_paths_history_custom_fonts_cache_stats_and_backup_restore() {
    use renpy_translator_core::config::{
        DroppedItem, inspect_dropped_path, read_games_history, remove_game_from_history,
        validate_custom_font, write_games_history,
    };
    use renpy_translator_core::install::{inspect_cache_stats, list_backups, restore_backup};

    let tmp = TempDirGuard::new("batch2");
    let paths = test_paths(tmp.path());

    // 1. 历史目录移除（忽略大小写与尾部斜杠）
    let games_file = paths.games_path();
    write_games_history(
        &games_file,
        &[
            r"D:\Games\Alpha".to_string(),
            r"D:\Games\Beta\".to_string(),
        ],
    )
    .unwrap();
    let remaining = remove_game_from_history(&games_file, "d:/games/beta").unwrap();
    assert_eq!(remaining, vec![r"D:\Games\Alpha".to_string()]);
    assert_eq!(read_games_history(&games_file).unwrap(), remaining);

    // 2. 拖放路径智能识别（游戏目录、.exe、game 子目录、字体文件、JSONL 汉化包）
    let game_root = tmp.path().join("MyRenpyGame");
    fs::create_dir_all(game_root.join("game").join("fonts")).unwrap();
    fs::create_dir_all(game_root.join("renpy")).unwrap();
    let exe_file = game_root.join("MyRenpyGame.exe");
    fs::write(&exe_file, b"MZ").unwrap();

    let expected_root = DroppedItem::GameRoot {
        root: game_root.to_string_lossy().to_string(),
    };
    assert_eq!(
        inspect_dropped_path(&game_root.to_string_lossy(), None).unwrap(),
        expected_root
    );
    assert_eq!(
        inspect_dropped_path(&exe_file.to_string_lossy(), None).unwrap(),
        expected_root
    );
    assert_eq!(
        inspect_dropped_path(&game_root.join("game").to_string_lossy(), None).unwrap(),
        expected_root
    );

    // 游戏内字体转为便携相对路径；外部字体保留正斜杠绝对路径
    let internal_font = game_root.join("game").join("fonts").join("CustomSans.ttf");
    fs::write(&internal_font, b"font-bytes").unwrap();
    assert_eq!(
        validate_custom_font(&internal_font.to_string_lossy(), Some(&game_root)).unwrap(),
        "fonts/CustomSans.ttf"
    );
    assert_eq!(
        inspect_dropped_path(&internal_font.to_string_lossy(), Some(&game_root)).unwrap(),
        DroppedItem::FontFile {
            path: "fonts/CustomSans.ttf".to_string()
        }
    );

    let external_font = tmp.path().join("ExternalFont.otf");
    fs::write(&external_font, b"otf-bytes").unwrap();
    assert_eq!(
        validate_custom_font(&external_font.to_string_lossy(), Some(&game_root)).unwrap(),
        external_font.to_string_lossy().replace('\\', "/")
    );
    let bad_ext = tmp.path().join("not-a-font.txt");
    fs::write(&bad_ext, b"plain").unwrap();
    assert_user_err(
        validate_custom_font(&bad_ext.to_string_lossy(), Some(&game_root)),
        "字体格式",
    );

    // JSONL 汉化包文件夹识别
    let pack_dir = tmp.path().join("pack-folder");
    fs::create_dir_all(pack_dir.join("sub")).unwrap();
    fs::write(
        pack_dir.join("sub").join("part1.jsonl"),
        r#"{"source":"Hi","translation":"嗨"}"#,
    )
    .unwrap();
    assert_eq!(
        inspect_dropped_path(&pack_dir.to_string_lossy(), None).unwrap(),
        DroppedItem::TranslationPack {
            directory: pack_dir.to_string_lossy().to_string()
        }
    );
    assert_user_err(
        inspect_dropped_path(&bad_ext.to_string_lossy(), None),
        "未能识别",
    );

    // 3. 缓存统计与备份快照恢复闭环
    let mut cfg = default_config(&paths).unwrap();
    cfg.insert("model".into(), Value::String("model-v1".into()));
    install(
        &paths,
        &paths.backups,
        &game_root,
        cfg,
        None,
        "fonts/CustomSans.ttf",
        Some(&pack_dir.to_string_lossy()),
    )
    .unwrap();

    let data_dir = game_data_dir(&game_root).unwrap();
    atomic_write(
        &data_dir.join("cache.jsonl"),
        "{\"source\":\"A\",\"translation\":\"甲\"}\n{\"source\":\"B\",\"translation\":\"乙\"}\n",
    )
    .unwrap();

    // 清空缓存会生成包含原 cache.jsonl 的备份快照
    renpy_translator_core::install::clear_cache(&paths.backups, &game_root).unwrap();
    let after_clear = inspect_cache_stats(&paths.backups, &game_root).unwrap();
    assert!(after_clear.runtime_exists);
    assert_eq!(after_clear.runtime_entries, 0);
    assert!(after_clear.pretranslated_exists);
    assert_eq!(after_clear.pretranslated_entries, 1);
    assert!(after_clear.backup_count >= 1);

    let backups = list_backups(&paths.backups, &game_root).unwrap();
    assert!(!backups.is_empty());
    let cache_backup = backups
        .iter()
        .find(|b| b.files.iter().any(|f| f == "live_translator/cache.jsonl"))
        .expect("should find cache backup");

    // 非法备份 ID 必须拒绝
    assert_user_err(
        restore_backup(&paths.backups, &game_root, "../escape"),
        "无效的备份标识",
    );

    // 恢复快照后运行时缓存回归 2 条
    let restored_files =
        restore_backup(&paths.backups, &game_root, &cache_backup.id).unwrap();
    assert_eq!(restored_files, 1);
    let after_restore = inspect_cache_stats(&paths.backups, &game_root).unwrap();
    assert_eq!(after_restore.runtime_entries, 2);
}

#[test]
fn restore_install_snapshot_removes_files_added_after_backup() {
    use renpy_translator_core::install::{list_backups, restore_backup};

    for legacy in [false, true] {
        let tmp = TempDirGuard::new("restore-mode");
        let paths = test_paths(tmp.path());
        let root = tmp.path().join("game-fixture");
        let game = root.join("game");
        let data = game.join("live_translator");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(root.join("renpy")).unwrap();
        let user_file = data.join("user.txt");
        fs::write(&user_file, "keep this").unwrap();
        let cfg = default_config(&paths).unwrap();
        let font = default_font();
        let main = game.join("zz_live_translator.rpy");
        let exclusive = game.join("zz_live_translator_camp_buddy.rpy");
        let compiled_exclusive = game.join("zz_live_translator_camp_buddy.rpyc");
        let translations = data.join("pretranslated.jsonl");

        install(&paths, &paths.backups, &root, cfg.clone(), None, &font, None).unwrap();
        let initial = list_backups(&paths.backups, &root).unwrap().remove(0);
        assert!(initial.files.is_empty());
        assert!(initial
            .absent_files
            .iter()
            .any(|name| name == "zz_live_translator.rpy"));
        install(
            &paths,
            &paths.backups,
            &root,
            cfg,
            Some("camp-buddy-scoutmaster"),
            &font,
            None,
        )
        .unwrap();
        fs::write(&compiled_exclusive, "exclusive bytecode fixture").unwrap();
        let old_id = list_backups(&paths.backups, &root)
            .unwrap()
            .into_iter()
            .find(|entry| entry.files.iter().any(|name| name == "live_translator/installation.json"))
            .unwrap()
            .id;
        if legacy {
            fs::remove_file(paths.backups.join(&old_id).join("absent-files.json")).unwrap();
        }

        restore_backup(&paths.backups, &root, &old_id).unwrap();
        let mode = inspect_installation(&paths, &root).unwrap();
        assert!(!mode.bundled && mode.status.contains("文件完整"));
        assert!(!exclusive.exists() && !compiled_exclusive.exists() && !translations.exists());
        assert_eq!(fs::read_to_string(&user_file).unwrap(), "keep this");

        // 恢复前也备份了专属脚本和译文，可以再次恢复到专属模式。
        let undo = list_backups(&paths.backups, &root)
            .unwrap()
            .into_iter()
            .find(|entry| entry.files.iter().any(|name| name == "zz_live_translator_camp_buddy.rpy"))
            .unwrap();
        restore_backup(&paths.backups, &root, &undo.id).unwrap();
        assert!(inspect_installation(&paths, &root).unwrap().bundled);
        assert!(exclusive.is_file() && compiled_exclusive.is_file() && translations.is_file());

        restore_backup(&paths.backups, &root, &initial.id).unwrap();
        assert!(!main.exists() && !exclusive.exists() && !translations.exists());
        assert!(!data.join("installation.json").exists());
        assert_eq!(fs::read_to_string(user_file).unwrap(), "keep this");
    }
}

#[test]
fn external_llama_cpp_detection_and_settings() {
    use renpy_translator_core::config::{DroppedItem, inspect_dropped_path};
    use renpy_translator_core::local_model::external::{describe_external_llama, locate_llama_server};
    use renpy_translator_core::local_model::{LocalModelSettings, RuntimeBackend};

    let tmp = TempDirGuard::new("external-llama");
    let paths = test_paths(tmp.path());

    // 1. 便携版：根目录直接含 llama-server.exe 与 CUDA DLL
    let cuda_root = tmp.path().join("LLM").join("llama.cpp");
    fs::create_dir_all(&cuda_root).unwrap();
    fs::write(cuda_root.join("llama-server.exe"), b"MZ").unwrap();
    fs::write(cuda_root.join("ggml-cuda.dll"), b"dll").unwrap();
    fs::write(cuda_root.join("ggml-cpu-x64.dll"), b"dll").unwrap();
    let info = describe_external_llama(&cuda_root, false).unwrap();
    assert!(info.server_path.ends_with("llama-server.exe"));
    assert_eq!(info.backend, RuntimeBackend::Cuda);
    assert_eq!(info.detected_dlls, vec!["ggml-cuda.dll".to_string()]);

    // 2. 自编译：build/bin/Release 嵌套目录 + Vulkan
    let build_root = tmp.path().join("src-build");
    let nested = build_root.join("build").join("bin").join("Release");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("llama-server.exe"), b"MZ").unwrap();
    fs::write(nested.join("ggml-vulkan.dll"), b"dll").unwrap();
    let nested_info = describe_external_llama(&build_root, false).unwrap();
    assert_eq!(nested_info.backend, RuntimeBackend::Vulkan);
    assert!(nested_info.server_path.contains("Release"));

    // 3. 只有 CPU DLL 时识别为纯 CPU；一级子目录兜底；直接给 exe 路径
    let cpu_root = tmp.path().join("cpu-pack");
    let cpu_sub = cpu_root.join("llama-b9999-bin-win-cpu-x64");
    fs::create_dir_all(&cpu_sub).unwrap();
    fs::write(cpu_sub.join("llama-server.exe"), b"MZ").unwrap();
    fs::write(cpu_sub.join("ggml-cpu-x64.dll"), b"dll").unwrap();
    assert_eq!(
        describe_external_llama(&cpu_root, false).unwrap().backend,
        RuntimeBackend::Cpu
    );
    assert!(locate_llama_server(&cpu_sub.join("llama-server.exe")).is_ok());

    // 4. 无效目录与非 llama-server 文件被拒绝
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_user_err(locate_llama_server(&empty), "没有找到");
    let other = tmp.path().join("notepad.exe");
    fs::write(&other, b"MZ").unwrap();
    assert_user_err(locate_llama_server(&other), "llama-server.exe");

    // 5. 设置规范化：允许直接填文件夹并解析为 exe；清空路径同时清空版本
    let mut settings = LocalModelSettings::with_defaults(&paths);
    settings.custom_server_path = cuda_root.to_string_lossy().to_string();
    settings.normalize(&paths).unwrap();
    assert!(settings.custom_server_path.ends_with("llama-server.exe"));
    settings.custom_server_version = "1234 (abcdef)".into();
    settings.custom_server_path.clear();
    settings.normalize(&paths).unwrap();
    assert!(settings.custom_server_version.is_empty());

    // 6. 拖放识别：llama.cpp 文件夹 / exe 均识别，Ren'Py 游戏目录不受影响
    assert!(matches!(
        inspect_dropped_path(&cuda_root.to_string_lossy(), None).unwrap(),
        DroppedItem::LlamaCpp { .. }
    ));
    assert!(matches!(
        inspect_dropped_path(&cuda_root.join("llama-server.exe").to_string_lossy(), None).unwrap(),
        DroppedItem::LlamaCpp { .. }
    ));
}

#[test]
fn preset_integrity_checks_actual_size_and_upgrades_legacy_catalog() {
    use renpy_translator_core::local_model::catalog::{
        fallback_local_catalog, parse_local_catalog,
    };
    use renpy_translator_core::local_model::download::validate_preset_model;
    use renpy_translator_core::local_model::validate_gguf_file;

    let catalog = fallback_local_catalog();
    let gemma = catalog
        .models
        .iter()
        .find(|preset| preset.id == "gemma-3-12b-abliterated-q4km")
        .unwrap();
    let mut legacy = serde_json::to_value(gemma).unwrap();
    legacy["filename"] = json!("gemma-3-12b-it-abliterated-Q4_K_M.gguf");
    legacy["sha256"] = json!("");
    legacy["size_bytes"] = json!(7840000000_u64);
    let raw = json!({"schema_version": 1, "updated_at": "2026-12-08", "models": [legacy]});
    assert_eq!(
        parse_local_catalog(&raw.to_string(), "test", true)
            .unwrap()
            .models,
        std::slice::from_ref(gemma)
    );

    let tmp = TempDirGuard::new("truncated-preset");
    let path = tmp.path().join(&gemma.filename);
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(b"GGUF\x03\0\0\0").unwrap();
    file.set_len(16 * 1024).unwrap();
    drop(file);
    assert!(validate_gguf_file(&path).is_ok());
    assert_user_err(validate_preset_model(&path, gemma), "模型文件大小不匹配");

    let mut test_preset = gemma.clone();
    test_preset.size_bytes = 16 * 1024 + 1;
    assert!(validate_preset_model(&path, &test_preset).is_err());
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(test_preset.size_bytes)
        .unwrap();
    assert!(validate_preset_model(&path, &test_preset).is_ok());
}

#[test]
fn local_model_catalog_hardware_scanner_and_gateway_contracts() {
    use renpy_translator_core::config::{DroppedItem, inspect_dropped_path};
    use renpy_translator_core::local_model::catalog::load_local_catalog;
    use renpy_translator_core::local_model::gateway::{
        LocalModelManager, prepare_local_chat_payload,
    };
    use renpy_translator_core::local_model::hardware::{
        GpuInfo, HardwareInfo, detect_hardware, recommend_for_hardware,
    };
    use renpy_translator_core::local_model::scanner::{scan_directory_gguf, scan_ollama_models};
    use renpy_translator_core::local_model::{
        LOCAL_MODEL_ID, LocalModelSettings, RuntimeBackend, is_local_gateway_url, load_settings,
        save_settings, validate_gguf_file,
    };

    let tmp = TempDirGuard::new("local-model");
    let paths = test_paths(tmp.path());

    // 1. 内置 local-models.json 能正确解析且包含多档无审查模型
    let catalog = load_local_catalog(&paths.home, &paths.bundled_local_models_path());
    assert!(catalog.models.len() >= 4);
    assert!(catalog.models.iter().all(|m| m.uncensored));

    // 2. 真机硬件检测不应崩溃且应拿到合理 CPU 线程与内存
    let live_hw = detect_hardware();
    assert!(live_hw.cpu_threads >= 1);
    assert!(live_hw.total_ram_mb >= 1024);

    // 3. 按不同显存档位推荐模型（扣减 2GB 游戏显存余量）
    let make_hw = |vram_mb: u64, ram_mb: u64| HardwareInfo {
        cpu_name: "Test CPU".into(),
        cpu_threads: 16,
        total_ram_mb: ram_mb,
        avail_ram_mb: ram_mb / 2,
        gpus: if vram_mb > 0 {
            vec![GpuInfo {
                name: "Test GPU".into(),
                vendor: "NVIDIA".into(),
                vram_mb,
                shared_mem_mb: ram_mb / 2,
            }]
        } else {
            Vec::new()
        },
        primary_gpu: if vram_mb > 0 {
            Some(GpuInfo {
                name: "Test GPU".into(),
                vendor: "NVIDIA".into(),
                vram_mb,
                shared_mem_mb: ram_mb / 2,
            })
        } else {
            None
        },
    };

    let rec_cpu = recommend_for_hardware(&make_hw(0, 16384), &catalog.models);
    assert_eq!(rec_cpu.recommended_backend, RuntimeBackend::Cpu);
    assert_eq!(rec_cpu.recommended_model_id, "qwen3.5-4b-uncensored-q4km");

    let rec_8g = recommend_for_hardware(&make_hw(8192, 16384), &catalog.models);
    assert_eq!(rec_8g.recommended_backend, RuntimeBackend::Vulkan);
    assert!(
        rec_8g.recommended_model_id == "qwen3.5-9b-uncensored-q4km"
            || rec_8g.recommended_model_id == "qwen3.5-4b-uncensored-q6k"
    );

    let rec_12g = recommend_for_hardware(&make_hw(12288, 32768), &catalog.models);
    assert_eq!(rec_12g.recommended_backend, RuntimeBackend::Vulkan);
    assert!(
        rec_12g.recommended_model_id == "qwen3.5-9b-uncensored-q6k"
            || rec_12g.recommended_model_id == "gemma-3-12b-abliterated-q4km"
    );

    // 4. GGUF 魔数校验 + 拖放识别 + LM Studio / Ollama 扫描
    let make_fake_gguf = |file_path: &Path| {
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut bytes = vec![0u8; 32 * 1024];
        bytes[0..4].copy_from_slice(b"GGUF");
        bytes[4..8].copy_from_slice(&3u32.to_le_bytes());
        fs::write(file_path, bytes).unwrap();
    };

    let good_gguf = tmp.path().join("scan").join("Qwen3.5-9B-Test-Q4_K_M.gguf");
    let mmproj_gguf = tmp.path().join("scan").join("mmproj-model-f16.gguf");
    let split2_gguf = tmp.path().join("scan").join("big-00002-of-00003.gguf");
    let bad_gguf = tmp.path().join("scan").join("corrupted.gguf");
    make_fake_gguf(&good_gguf);
    make_fake_gguf(&mmproj_gguf);
    make_fake_gguf(&split2_gguf);
    fs::write(&bad_gguf, vec![0u8; 32 * 1024]).unwrap();

    assert!(validate_gguf_file(&good_gguf).is_ok());
    assert!(validate_gguf_file(&bad_gguf).is_err());

    let dropped = inspect_dropped_path(&good_gguf.to_string_lossy(), None).unwrap();
    assert!(matches!(dropped, DroppedItem::GgufModel { .. }));

    let dir_found = scan_directory_gguf(&tmp.path().join("scan"), "lmstudio");
    assert_eq!(dir_found.len(), 1);
    assert!(dir_found[0].name.contains("Qwen3.5-9B-Test"));
    assert!(dir_found[0].disable_thinking);

    // 模拟 Ollama manifests + blobs（无 .gguf 扩展名）
    let ollama_root = tmp.path().join("ollama");
    let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let blob_path = ollama_root.join("blobs").join(format!("sha256-{digest}"));
    make_fake_gguf(&blob_path);
    let manifest_path = ollama_root
        .join("manifests")
        .join("registry.ollama.ai")
        .join("library")
        .join("qwen3.5")
        .join("9b");
    fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();
    fs::write(
        &manifest_path,
        json!({
            "layers": [
                {
                    "mediaType": "application/vnd.ollama.image.model",
                    "digest": format!("sha256:{digest}")
                }
            ]
        })
        .to_string(),
    )
    .unwrap();
    let ollama_found = scan_ollama_models(&ollama_root);
    assert_eq!(ollama_found.len(), 1);
    assert_eq!(ollama_found[0].name, "qwen3.5:9b（Ollama）");
    assert_eq!(ollama_found[0].source, "ollama");

    // 5. 本地设置持久化与网关请求增强（JSON Schema 升级 + 关闭 thinking + repeat_penalty）
    let mut settings = LocalModelSettings::with_defaults(&paths);
    settings.enabled = true;
    settings.unload_after_game_exit_secs = 60;
    settings.idle_unload_enabled = true;
    settings.idle_unload_minutes = 25;
    save_settings(&paths, &settings).unwrap();
    let reloaded = load_settings(&paths);
    assert!(reloaded.enabled);
    assert_eq!(reloaded.unload_after_game_exit_secs, 60);
    assert_eq!(reloaded.idle_unload_minutes, 25);
    assert!(is_local_gateway_url(&reloaded.gateway_base_url(), reloaded.port));

    let raw_req = serde_json::to_vec(&json!({
        "model": LOCAL_MODEL_ID,
        "messages": [
            { "role": "system", "content": "只返回 JSON，格式为 {\"translations\":[\"译文\"]}" },
            { "role": "user", "content": "{\"texts\":[\"Hello\"]}" }
        ],
        "response_format": { "type": "json_object" },
        "thinking": { "type": "disabled" }
    }))
    .unwrap();
    let prepared: Value =
        serde_json::from_slice(&prepare_local_chat_payload(&raw_req, true).unwrap()).unwrap();
    assert!(prepared.get("thinking").is_none());
    assert_eq!(
        prepared["chat_template_kwargs"]["enable_thinking"],
        Value::Bool(false)
    );
    assert_eq!(prepared["response_format"]["type"], "json_schema");
    assert!(prepared["repeat_penalty"].as_f64().unwrap() > 1.0);

    // 6. 本地网关启动待机 + /health /v1/models /v1/session/exit 端到端验证 + 回环免 Key test_connection
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe.local_addr().unwrap().port();
        drop(probe);

        let mut gw_settings = LocalModelSettings::with_defaults(&paths);
        gw_settings.enabled = true;
        gw_settings.port = free_port;
        let mgr = LocalModelManager::new(gw_settings.clone(), catalog.clone(), paths.default_local_models_dir());
        let snap = mgr.apply_settings(gw_settings.clone()).await.unwrap();
        assert_eq!(snap.phase, "standby");
        assert!(snap.gateway_listening);

        let client = reqwest::Client::new();
        let health: Value = client
            .get(format!("http://127.0.0.1:{free_port}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["phase"], "standby");

        let models_resp: Value = client
            .get(format!("http://127.0.0.1:{free_port}/v1/models"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(models_resp["data"][0]["id"], LOCAL_MODEL_ID);

        let exit_resp = client
            .post(format!("http://127.0.0.1:{free_port}/v1/session/exit"))
            .json(&json!({ "pid": 99999 }))
            .send()
            .await
            .unwrap();
        assert!(exit_resp.status().is_success());

        mgr.shutdown_sync();

        // 验证 api::test_connection 对本机回环地址允许空 API Key
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req_buf = [0u8; 4096];
                let _ = sock.read(&mut req_buf).await;
                let body = r#"{"choices":[{"message":{"content":"{\"translations\":[\"你好\"]}"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut local_cfg = default_config(&paths).unwrap();
        local_cfg.insert(
            "base_url".into(),
            Value::String(format!("http://127.0.0.1:{mock_port}/v1")),
        );
        local_cfg.insert("model".into(), Value::String(LOCAL_MODEL_ID.into()));
        local_cfg.insert("api_key_encrypted".into(), Value::String(String::new()));
        let translated = test_connection(&local_cfg).await.unwrap();
        assert_eq!(translated, "你好");
        let _ = server_task.await;
    });
}

/// 构造标准 RPA-3.0 归档（含 protocol 2 Pickle 索引、XOR 混淆与可选字节前缀），供纯 Rust 解包测试。
fn build_test_rpa3(entries: &[(&str, &[u8], &[u8])], key: u32) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    let mut out = vec![0u8; 34]; // 头部占位 "RPA-3.0 <16hex> <8hex>\n"
    let mut index_records: Vec<(&str, u64, u64, &[u8])> = Vec::new();

    for (name, prefix, body) in entries {
        let offset = out.len() as u64;
        out.extend_from_slice(body);
        index_records.push((name, offset, body.len() as u64, prefix));
    }

    let index_offset = out.len() as u64;

    // 手工拼装 Python Pickle protocol 2 字典：{name: [(offset^key, length^key, prefix)]}
    let mut pkl = Vec::<u8>::new();
    pkl.extend_from_slice(&[0x80, 0x02]); // PROTO 2
    pkl.push(b'}'); // EMPTY_DICT
    pkl.push(b'('); // MARK for SETITEMS
    for (name, offset, length, prefix) in index_records {
        // key: BINUNICODE
        pkl.push(b'X');
        pkl.extend_from_slice(&(name.len() as u32).to_le_bytes());
        pkl.extend_from_slice(name.as_bytes());
        // value: list of 1 tuple
        pkl.push(b']'); // EMPTY_LIST
        // tuple: (offset ^ key, length ^ key, prefix via _codecs.encode)
        let obf_off = (offset ^ u64::from(key)) as u32;
        let obf_len = (length ^ u64::from(key)) as u32;
        pkl.push(b'J');
        pkl.extend_from_slice(&(obf_off as i32).to_le_bytes());
        pkl.push(b'J');
        pkl.extend_from_slice(&(obf_len as i32).to_le_bytes());
        // prefix via _codecs.encode(u"...", "latin1")
        pkl.extend_from_slice(b"c_codecs\nencode\n");
        pkl.push(b'X');
        let latin_str: String = prefix.iter().map(|&b| char::from(b)).collect();
        pkl.extend_from_slice(&(latin_str.len() as u32).to_le_bytes());
        pkl.extend_from_slice(latin_str.as_bytes());
        pkl.push(b'X');
        pkl.extend_from_slice(&6u32.to_le_bytes());
        pkl.extend_from_slice(b"latin1");
        pkl.push(0x86); // TUPLE2
        pkl.push(b'R'); // REDUCE
        pkl.push(0x87); // TUPLE3
        pkl.push(b'a'); // APPEND
    }
    pkl.push(b'u'); // SETITEMS
    pkl.push(b'.'); // STOP

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&pkl).unwrap();
    let compressed = enc.finish().unwrap();
    out.extend_from_slice(&compressed);

    let header = format!("RPA-3.0 {:016x} {:08x}\n", index_offset, key);
    assert_eq!(header.len(), 34);
    out[..34].copy_from_slice(header.as_bytes());
    out
}

#[test]
fn pretranslate_rpa_extract_prompt_parse_guardrails_and_pack_export() {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use renpy_translator_core::config::default_config;
    use renpy_translator_core::install::merge_translations;
    use renpy_translator_core::pretranslate::export::ExportPackOptions;
    use renpy_translator_core::pretranslate::parser::{parse_and_validate, validate_entry};
    use renpy_translator_core::pretranslate::rpa::read_rpa_scripts;
    use renpy_translator_core::pretranslate::{
        DraftEntryInput, build_prompt_for_chunk, commit_draft_entries, export_chunks,
        export_standalone_pack, extract_and_save_session, get_chunk_detail,
        import_queue_file_into_session, load_session_view, preview_import_text,
    };
    use std::io::Write;

    let tmp = TempDirGuard::new("pretranslate");
    let paths = test_paths(tmp.path());

    // 1. 构造含磁盘 .rpy + RPA-3.0 封包 + 已有 pretranslated/cache 的模拟游戏
    let game_root = tmp.path().join("DemoNovel");
    let game_dir = game_root.join("game");
    let data_dir = game_dir.join("live_translator");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(game_root.join("renpy")).unwrap();
    fs::create_dir_all(game_dir.join("tl").join("chinese")).unwrap();

    // 磁盘脚本：screens.rpy（最高优先级）+ zz_live_translator.rpy（必须跳过）+ tl/（必须跳过）
    fs::write(
        game_dir.join("screens.rpy"),
        r#"
screen main_menu():
    textbutton "Start Adventure"
    text _("Settings Menu")
"#,
    )
    .unwrap();
    fs::write(
        game_dir.join("zz_live_translator.rpy"),
        r#""This mod text must never be extracted.""#,
    )
    .unwrap();
    fs::write(
        game_dir.join("tl").join("chinese").join("script.rpy"),
        r#""Existing tl file should be ignored.""#,
    )
    .unwrap();

    // RPA-3.0 封包：包含 script.rpy（带 prefix）与一个 .rpyc
    let rpa_script = br#"
define k = Character("Keitaro")
label start:
    k "Welcome back, [player]! Ready to see {i}Keitaro{/i}?"
    "You scored %d points today."
    menu:
        "Follow Keitaro":
            jump camp
        "Stay here":
            jump rest
"#;
    let rpa_bytes = build_test_rpa3(
        &[
            ("script.rpy", b"# prefix\n", rpa_script),
            ("compiled_only.rpyc", b"", b"RENPY_BYTECODE"),
            ("zz_live_translator_extra.rpy", b"", br#""Ignore mod in rpa""#),
        ],
        0x1234_5678,
    );
    let rpa_path = game_dir.join("scripts.rpa");
    fs::write(&rpa_path, &rpa_bytes).unwrap();

    let scan = read_rpa_scripts(&rpa_path).unwrap();
    assert_eq!(scan.rpy_files.len(), 1);
    assert_eq!(scan.rpyc_count, 1);
    assert!(scan.rpy_files[0].content.starts_with("# prefix\n"));

    // 恶意 Pickle（引用 os.system）必须被安全沙箱拒绝
    let bad_rpa = {
        let mut out = vec![0u8; 34];
        let pkl = b"\x80\x02cos\nsystem\n(X\x02\x00\x00\x00id\x85R.";
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(pkl).unwrap();
        let comp = enc.finish().unwrap();
        let off = out.len();
        out.extend_from_slice(&comp);
        let hdr = format!("RPA-3.0 {:016x} {:08x}\n", off, 0u32);
        out[..34].copy_from_slice(hdr.as_bytes());
        out
    };
    let bad_rpa_path = tmp.path().join("malicious.rpa");
    fs::write(&bad_rpa_path, &bad_rpa).unwrap();
    assert_user_err(read_rpa_scripts(&bad_rpa_path), "不允许的对象");

    // 已有预译文与运行时缓存：用于验证增量去重与合并导出优先级
    fs::write(
        data_dir.join("pretranslated.jsonl"),
        "{\"source\":\"Settings Menu\",\"translation\":\"设置菜单\"}\n",
    )
    .unwrap();
    fs::write(
        data_dir.join("cache.jsonl"),
        "{\"source\":\"Stay here\",\"translation\":\"留在这儿（旧缓存）\"}\n",
    )
    .unwrap();

    let mut cfg = default_config(&paths).unwrap();
    cfg.insert(
        "protected_names".into(),
        Value::Array(vec![Value::String("Keitaro".into())]),
    );

    // 2. 增量提取（默认排除已有 pretranslated 与 cache）
    let session = extract_and_save_session(&paths, &game_root, &cfg, false, 50).unwrap();
    assert!(session.exists);
    assert!(!session.stats.rpyc_only);
    assert_eq!(session.stats.disk_rpy_files, 1);
    assert_eq!(session.stats.rpa_files_scanned, 1);
    assert_eq!(session.stats.rpa_rpy_files, 1);
    assert_eq!(session.stats.skipped_existing, 2);
    assert_eq!(session.total_items, 4);

    // 验证文件优先级排序：screens.rpy 在 script.rpy 之前
    let detail = get_chunk_detail(&paths, &game_root, &cfg, 0).unwrap();
    assert_eq!(detail.items[0].item.source, "Start Adventure");
    assert_eq!(detail.items[1].item.speaker_name, "Keitaro");
    assert!(detail.items[1].item.source.contains("[player]"));

    // 3. 提示词生成与分片文件导出
    let prompt_text = build_prompt_for_chunk(&paths, &game_root, &cfg, 0, None, false).unwrap();
    assert!(prompt_text.contains("Keitaro"));
    assert!(prompt_text.contains("<说话人: Keitaro>"));
    assert!(prompt_text.contains("[1] Start Adventure"));

    let retry_prompt =
        build_prompt_for_chunk(&paths, &game_root, &cfg, 0, Some(&[2, 4]), false).unwrap();
    assert!(retry_prompt.contains("[2]"));
    assert!(retry_prompt.contains("[4]"));
    assert!(!retry_prompt.contains("[1] Start Adventure"));

    let export_txt = export_chunks(
        &paths,
        &game_root,
        &cfg,
        &tmp.path().join("chunk_prompts_txt"),
        None,
        "txt",
    )
    .unwrap();
    assert_eq!(export_txt.exported_chunks, 1);
    assert_eq!(export_txt.exported_items, 4);

    let export_json = export_chunks(
        &paths,
        &game_root,
        &cfg,
        &tmp.path().join("chunk_prompts_json"),
        Some(0),
        "json",
    )
    .unwrap();
    assert_eq!(export_json.exported_chunks, 1);
    for (fmt, first) in [("txt", &export_txt), ("json", &export_json)] {
        let base = tmp.path().join(format!("chunk_prompts_{fmt}"));
        assert_eq!(Path::new(&first.output_dir).parent(), Some(base.as_path()));
        let original = &first.files[0];
        let legacy = base.join(Path::new(original).file_name().unwrap());
        fs::write(&legacy, "旧版导出").unwrap();
        fs::write(original, "人工修改").unwrap();
        let next = export_chunks(&paths, &game_root, &cfg, &base, Some(0), fmt).unwrap();
        assert_ne!(first.output_dir, next.output_dir);
        assert!(Path::new(&next.files[0]).is_file());
        assert_eq!(fs::read_to_string(original).unwrap(), "人工修改");
        assert_eq!(fs::read_to_string(legacy).unwrap(), "旧版导出");
    }

    let mut cleared = cfg.clone();
    cleared.insert("protected_names".into(), json!([]));
    let cleared_view = load_session_view(&paths, &game_root, &cleared).unwrap();
    assert!(cleared_view.protected_names.is_empty());
    let names_absent = load_session_view(&paths, &game_root, &Map::new()).unwrap();
    assert_eq!(names_absent.protected_names, ["Keitaro"]);
    let cleared_prompt =
        build_prompt_for_chunk(&paths, &game_root, &cleared, 0, None, false).unwrap();
    assert!(prompt_text.contains("以下专有英文人名"));
    assert!(!cleared_prompt.contains("以下专有英文人名"));

    let cleared_export = export_chunks(
        &paths,
        &game_root,
        &cleared,
        &tmp.path().join("cleared_export"),
        None,
        "json",
    )
    .unwrap();
    let exported = fs::read_to_string(&cleared_export.files[0]).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&exported).unwrap()["protected_names"],
        json!([])
    );
    let cleared_preview = preview_import_text(
        &paths,
        &game_root,
        &cleared,
        0,
        r#"{"2":"欢迎回来，[player]！"}"#,
    )
    .unwrap();
    assert!(
        cleared_preview.entries[0]
            .warnings
            .iter()
            .all(|w| w.code != "protected_name_missing")
    );

    // 4. 多格式高容错回填解析 + 护栏校验
    let queue_items: Vec<_> = detail.items.iter().map(|i| i.item.clone()).collect();
    let expected_refs: Vec<_> = queue_items.iter().collect();
    let protected = vec!["Keitaro".to_string()];

    // (a) 带寒暄与尾随逗号的 Markdown JSON 代码块，且有意遗漏 #4、弄丢 #2 的标签与人名
    let messy_reply = r#"
好的，这是你要的翻译结果：
```json
{
  "1": "开始冒险",
  "2": "欢迎回来！准备好了吗？",
  "3": "你今天获得了 %d 分。",
}
```
希望有帮助！
"#;
    let preview = parse_and_validate(messy_reply, &expected_refs, &queue_items, &protected).unwrap();
    assert_eq!(preview.detected_format, "JSON 编号映射");
    assert_eq!(preview.missing_indices, vec![4]);
    assert_eq!(preview.valid_count, 2);
    assert_eq!(preview.error_count, 1);
    // 第 2 条应触发 tag_mismatch + var_mismatch + protected_name_missing 三项告警
    let codes2: Vec<&str> = preview.entries[1]
        .warnings
        .iter()
        .map(|w| w.code.as_str())
        .collect();
    assert!(codes2.contains(&"tag_mismatch"));
    assert!(codes2.contains(&"var_mismatch"));
    assert!(codes2.contains(&"protected_name_missing"));

    // (b) 纯文本编号行 + 标准 JSONL 解析
    let plain_reply = "[4] 跟着 Keitaro";
    let p_plain = parse_and_validate(plain_reply, &expected_refs, &queue_items, &protected).unwrap();
    assert_eq!(p_plain.detected_format, "纯文本编号行");
    assert_eq!(p_plain.entries.len(), 1);
    assert_eq!(p_plain.entries[0].index, 4);
    assert!(p_plain.entries[0].warnings.is_empty());

    let mixed = parse_and_validate(
        r#"{"1":"片外编号","3":"本片编号"}"#,
        &[&queue_items[2]],
        &queue_items,
        &protected,
    )
    .unwrap();
    assert_eq!(mixed.out_of_range_indices, [1]);
    assert_eq!(mixed.entries.len(), 1);
    assert_eq!(mixed.entries[0].index, 3);

    let jsonl_reply = "{\"source\":\"Start Adventure\",\"translation\":\"开始冒险\"}\n{\"source\":\"Stay here\",\"translation\":\"留在这里（新精翻）\"}\n";
    let p_jsonl = parse_and_validate(jsonl_reply, &expected_refs, &queue_items, &protected).unwrap();
    assert_eq!(p_jsonl.detected_format, "标准 JSONL");
    assert_eq!(p_jsonl.entries.len(), 2);

    // 单独验证 printf 占位符与复读告警
    let w_printf = validate_entry("Score: %d pts", "得分：很多分", &protected);
    assert!(w_printf.iter().any(|w| w.code == "printf_mismatch"));
    let w_echo = validate_entry("Follow me right now", "Follow me right now", &protected);
    assert!(w_echo.iter().any(|w| w.code == "echo"));

    // 5. 写入草稿 & 导出独立副本并验证 merge_translations 严格通过
    let commit = commit_draft_entries(
        &paths,
        &game_root,
        &cfg,
        &[
            DraftEntryInput {
                source: "Start Adventure".into(),
                translation: "开始冒险".into(),
            },
            DraftEntryInput {
                source: "Welcome back, [player]! Ready to see {i}Keitaro{/i}?".into(),
                translation: "欢迎回来，[player]！准备好见 {i}Keitaro{/i} 了吗？".into(),
            },
            DraftEntryInput {
                source: "You scored %d points today.".into(),
                translation: "你今天获得了 %d 分。".into(),
            },
            DraftEntryInput {
                source: "Follow Keitaro".into(),
                translation: "跟着 Keitaro".into(),
            },
            DraftEntryInput {
                source: "Stay here".into(),
                translation: "留在这里（精翻覆盖旧缓存）".into(),
            },
        ],
    )
    .unwrap();
    assert_eq!(commit.saved_count, 5);
    assert_eq!(commit.session.translated_count, 4);
    assert_eq!(commit.session.chunks[0].status, "done");

    let pack_res = export_standalone_pack(
        &paths,
        &game_root,
        &ExportPackOptions {
            custom_output_dir: None,
            merge_existing_pretranslated: true,
            merge_existing_cache: true,
        },
    )
    .unwrap();
    assert_eq!(pack_res.total_entries, 6);
    let (merged_body, verified) = merge_translations(Path::new(&pack_res.output_dir), true).unwrap();
    assert_eq!(verified, 6);
    assert!(merged_body.contains("留在这里（精翻覆盖旧缓存）"));
    assert!(!merged_body.contains("留在这儿（旧缓存）"));
    assert!(merged_body.contains("设置菜单"));

    // 6. 验证纯 .rpyc 游戏的识别与缓存文件兜底导入
    let rpyc_root = tmp.path().join("CompiledOnlyGame");
    fs::create_dir_all(rpyc_root.join("game").join("live_translator")).unwrap();
    fs::create_dir_all(rpyc_root.join("renpy")).unwrap();
    fs::write(rpyc_root.join("game").join("script.rpyc"), b"BYTECODE").unwrap();
    let rpyc_session = extract_and_save_session(&paths, &rpyc_root, &cfg, false, 120).unwrap();
    assert!(rpyc_session.stats.rpyc_only);
    assert_eq!(rpyc_session.total_items, 0);

    let cache_path = rpyc_root.join("game").join("live_translator").join("cache.jsonl");
    fs::write(
        &cache_path,
        "{\"source\":\"Good morning!\",\"translation\":\"早安！\"}\n{\"source\":\"Good night!\",\"translation\":\"晚安！\"}\n",
    )
    .unwrap();
    let imported = import_queue_file_into_session(&paths, &rpyc_root, &cfg, &cache_path, 120).unwrap();
    assert_eq!(imported.total_items, 2);
    let reloaded = load_session_view(&paths, &rpyc_root, &cfg).unwrap();
    assert_eq!(reloaded.total_items, 2);
}

#[test]
fn rpa_segment_encoding_is_profile_scoped_and_header_gated() {
    use renpy_translator_core::packs::ArchiveLayout;
    use renpy_translator_core::pretranslate::rpa::read_rpa_scripts_with_layout;
    let folder = TempDirGuard::new("archive-layout");
    let file = folder.path().join("renamed.rpa");
    let body = b"label start:\n    \"A fixture line.\"\n";
    let mut data = build_test_rpa3(&[("story.rpy", b"", body)], 0x79ab_cdef);
    data[25..33].copy_from_slice(b"01234567");
    fs::write(&file, &data).unwrap();
    assert!(read_rpa_scripts_with_layout(&file, &[]).is_err());
    let layout = ArchiveLayout {
        header_xor: 0x0123_4567,
        index_xor: 0x79ab_cdef,
    };
    assert_eq!(
        read_rpa_scripts_with_layout(&file, std::slice::from_ref(&layout))
            .unwrap()
            .rpy_files[0]
            .content
            .as_bytes(),
        body
    );
    data[25..33].copy_from_slice(b"79abcdef");
    fs::write(&file, data).unwrap();
    assert!(read_rpa_scripts_with_layout(&file, &[layout]).is_ok());
}

#[test]
fn compiled_statement_trees_loose_archived_and_patch_order() {
    use flate2::{Compression, write::ZlibEncoder};
    use renpy_translator_core::pretranslate::extractor::extract_game_queue;
    use std::io::Write;

    // Synthetic protocol-2 statement tree. No Python installation or proprietary game assets required.
    fn string(s: &str) -> Vec<u8> {
        [
            b"X".as_slice(),
            &(s.len() as u32).to_le_bytes(),
            s.as_bytes(),
        ]
        .concat()
    }
    fn list(nodes: &[Vec<u8>]) -> Vec<u8> {
        [b"](".as_slice(), &nodes.concat(), b"e"].concat()
    }
    fn obj(module: &str, class: &str, fields: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut p = format!("c{module}\n{class}\n").into_bytes();
        p.extend_from_slice(b")\x81}(");
        for (n, v) in fields {
            p.extend(string(n));
            p.extend(v);
        }
        p.extend_from_slice(b"ub");
        p
    }
    fn compiled(line: &str, rpc2: bool) -> Vec<u8> {
        let say = |s: &str| {
            obj(
                "renpy.ast",
                "Say",
                &[
                    ("who", string("alice")),
                    ("what", string(s)),
                    ("linenumber", vec![b'K', 42]),
                ],
            )
        };
        let menu = obj(
            "renpy.ast",
            "Menu",
            &[(
                "items",
                list(&[[string("Open the door."), b"NN\x87".to_vec()].concat()]),
            )],
        );
        let screen = obj(
            "renpy.sl2.slast",
            "SLDisplayable",
            &[
                ("name", string("text")),
                ("positional", list(&[string("message_text")])),
            ],
        );
        let trans = obj(
            "renpy.ast",
            "Translate",
            &[
                ("language", string("fr")),
                ("block", list(&[say("Translated branch must stay hidden.")])),
            ],
        );
        let block = list(&[say(line), menu, trans, screen]);
        let label = obj(
            "renpy.ast",
            "Label",
            &[
                ("_name", string("chapter")),
                ("block", block),
                ("private", string("Internal debug message.")),
            ],
        );
        let raw = [b"\x80\x02}".to_vec(), list(&[label]), b"\x86.".to_vec()].concat();
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(&raw).unwrap();
        let body = z.finish().unwrap();
        if !rpc2 {
            return body;
        }
        // Slot 1 is not necessarily the first table entry.
        let mut r = b"RENPY RPC2".to_vec();
        for n in [2, 46, 1, 1, 47, body.len() as u32, 0, 0, 0] {
            r.extend(n.to_le_bytes());
        }
        r.push(0);
        r.extend(body);
        r
    }
    let tmp = TempDirGuard::new("compiled-text");
    let game = tmp.path().join("game");
    fs::create_dir_all(game.join("sub")).unwrap();
    fs::create_dir(tmp.path().join("renpy")).unwrap();
    fs::write(
        game.join("sub/dialogue.RPYC"),
        compiled("Let's find Alice.", true),
    )
    .unwrap();
    fs::write(game.join("defs.rpy"),"define alice = Character(\"Alice\")\ninit python:\n    message_text = u\"\"\"Visible message\\nSecond line.\"\"\"\n    private = \"Must stay hidden.\"\n").unwrap();
    fs::write(
        game.join("base.rpa"),
        build_test_rpa3(&[("patch.rpy", b"", b"\"Obsolete source\"")], 0),
    )
    .unwrap();
    fs::write(
        game.join("patch.rpa"),
        build_test_rpa3(
            &[
                ("patch.rpyc", b"", &compiled("New patch text.", false)),
                ("sub/dialogue.rpy", b"", b"\"Shadowed archive line.\""),
            ],
            0,
        ),
    )
    .unwrap();
    fs::write(game.join("broken.rpyc"), b"RENPY RPC2").unwrap();
    let output = extract_game_queue(tmp.path(), true).unwrap();
    assert_eq!(
        (output.stats.compiled_read, output.stats.compiled_failed),
        (2, 1)
    );
    let find = |s: &str| output.items.iter().find(|r| r.source == s);
    let line = find("Let's find Alice.").unwrap();
    assert_eq!(
        (
            &line.file,
            line.line,
            line.label.as_str(),
            line.speaker_name.as_str()
        ),
        (&"sub/dialogue.RPYC".to_string(), 42, "chapter", "Alice")
    );
    assert_eq!(find("Open the door.").unwrap().kind, "menu");
    for s in ["Visible message\nSecond line.", "New patch text."] {
        assert!(find(s).is_some(), "{s}");
    }
    for s in [
        "Obsolete source",
        "Shadowed archive line.",
        "Must stay hidden.",
        "Translated branch must stay hidden.",
        "Internal debug message.",
    ] {
        assert!(find(s).is_none(), "{s}");
    }
    fs::write(game.join("sub/dialogue.rpy"), "\"Loose replacement.\"").unwrap();
    let next = extract_game_queue(tmp.path(), true).unwrap();
    assert_eq!(next.stats.compiled_read, 1);
    assert!(!next.items.iter().any(|r| r.source == "Let's find Alice."));
}

#[test]
fn extract_patched_scripts_and_monologues() {
    use renpy_translator_core::pretranslate::extractor::extract_game_queue;

    let tmp = TempDirGuard::new("rpy-dialogue");
    let game_dir = tmp.path().join("game");
    fs::create_dir(&game_dir).unwrap();
    fs::create_dir(tmp.path().join("renpy")).unwrap();
    for (name, dialogue) in [("archive", "Old dialogue."), ("patch", "Patched dialogue.")] {
        let script = format!("label bonus:\n    \"{dialogue}\"\n");
        let archive = build_test_rpa3(&[("bonus.rpy", b"", script.as_bytes())], 0);
        fs::write(game_dir.join(format!("{name}.rpa")), archive).unwrap();
    }
    fs::write(
        game_dir.join("script.rpy"),
        r#"
define e = Character("Eileen")
define voice = Character(
    kind=e,
)
label start:
    e @ happy "Temporary attributes."
    voice "Inherited speaker."
    voice @ sad """
        A wrapped line
        stays in the first paragraph.

        This is the next \n paragraph.
    """
    "Stranger" """An inline monologue."""
"#,
    )
    .unwrap();
    fs::write(
        game_dir.join("single.rpy"),
        r#"
rpy monologue single
label single:
    """
    One line.
    Another line.
    """
"#,
    )
    .unwrap();
    fs::write(
        game_dir.join("none.rpy"),
        r#"
rpy monologue none
label unsplit:
    """
    This keeps newlines.

    This remains in the same source.
    """
"#,
    )
    .unwrap();

    let output = extract_game_queue(tmp.path(), true).unwrap();
    let find = |source| output.items.iter().find(|item| item.source == source);
    assert!(find("Old dialogue.").is_none());
    assert!(find("Patched dialogue.").is_some());
    for source in [
        "Temporary attributes.",
        "Inherited speaker.",
        "A wrapped line stays in the first paragraph.",
        "This is the next \n paragraph.",
    ] {
        assert_eq!(find(source).unwrap().speaker_name, "Eileen");
    }
    assert_eq!(
        find("A wrapped line stays in the first paragraph.")
            .unwrap()
            .line,
        10
    );
    assert_eq!(find("This is the next \n paragraph.").unwrap().line, 13);
    assert_eq!(
        find("An inline monologue.").unwrap().speaker_name,
        "Stranger"
    );
    assert!(find("One line.").is_some());
    assert!(find("Another line.").is_some());
    assert!(find("This keeps newlines.\n\nThis remains in the same source.").is_some());

    fs::write(
        game_dir.join("bonus.rpy"),
        "label bonus:\n    \"Loose dialogue.\"\n",
    )
    .unwrap();
    let loose = extract_game_queue(tmp.path(), true).unwrap();
    assert!(
        loose
            .items
            .iter()
            .any(|item| item.source == "Loose dialogue.")
    );
    assert!(
        loose
            .items
            .iter()
            .all(|item| item.source != "Patched dialogue.")
    );
}

#[test]
fn security_and_regression_guards_for_local_model_and_pretranslate() {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use renpy_translator_core::config::default_config;
    use renpy_translator_core::local_model::catalog::{load_local_catalog, parse_local_catalog};
    use renpy_translator_core::local_model::gateway::LocalModelManager;
    use renpy_translator_core::local_model::hardware::{GpuInfo, HardwareInfo, recommend_for_hardware};
    use renpy_translator_core::local_model::scanner::{scan_directory_gguf, scan_ollama_models};
    use renpy_translator_core::local_model::LocalModelSettings;
    use renpy_translator_core::pretranslate::export::ExportPackOptions;
    use renpy_translator_core::pretranslate::extractor::{QueueItem, extract_game_queue};
    use renpy_translator_core::pretranslate::parser::{parse_and_validate, validate_entry};
    use renpy_translator_core::pretranslate::rpa::read_rpa_scripts;
    use renpy_translator_core::pretranslate::{
        DraftEntryInput, commit_draft_entries, export_chunks, export_standalone_pack,
        extract_and_save_session,
    };
    use std::io::Write;

    let tmp = TempDirGuard::new("security-regressions");
    let paths = test_paths(tmp.path());

    // 1. Pickle 指数内存炸弹（DUP + TUPLE2 x 70）与超深嵌套（NONE + TUPLE1 x 80）必须安全拦截
    let wrap_rpa = |pkl: &[u8], header_keys: &str| -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(pkl).unwrap();
        let comp = enc.finish().unwrap();
        let placeholder_len = format!("RPA-3.0 {:016x} {}\n", 0u64, header_keys).len();
        let mut out = vec![0u8; placeholder_len];
        let off = out.len() as u64;
        out.extend_from_slice(&comp);
        let hdr = format!("RPA-3.0 {:016x} {}\n", off, header_keys);
        out[..placeholder_len].copy_from_slice(hdr.as_bytes());
        out
    };

    let mut bomb = vec![0x80, 0x02, b'N'];
    for _ in 0..70 {
        bomb.push(b'2'); // DUP
        bomb.push(0x86); // TUPLE2
    }
    bomb.push(b'.');
    let bomb_path = tmp.path().join("bomb.rpa");
    fs::write(&bomb_path, wrap_rpa(&bomb, "00000000")).unwrap();
    assert_user_err(read_rpa_scripts(&bomb_path), "嵌套层级过深");

    let mut deep = vec![0x80, 0x02, b'N'];
    deep.extend([0x85; 80]); // TUPLE1
    deep.push(b'.');
    let deep_path = tmp.path().join("deep.rpa");
    fs::write(&deep_path, wrap_rpa(&deep, "00000000")).unwrap();
    assert_user_err(read_rpa_scripts(&deep_path), "嵌套层级过深");

    // 2. RPA-3.0 多子密钥（parts[2..] 全部异或）与 Memo 列表别名修改
    let multi_key_rpa = {
        let k1: u32 = 0x1111_2222;
        let k2: u32 = 0x3333_4444;
        let combined = u64::from(k1 ^ k2);
        let body = b"\"Multi-key hello\"\n";
        let header_keys = format!("{k1:08x} {k2:08x}");
        let hdr_len = format!("RPA-3.0 {:016x} {}\n", 0u64, header_keys).len();
        let mut out = vec![0u8; hdr_len];
        let data_off = out.len() as u64;
        out.extend_from_slice(body);
        let idx_off = out.len() as u64;
        // 构造先 BINPUT 空 list 再 APPEND，再通过 BINGET 放入 dict 的 pickle 索引
        let mut pkl = vec![0x80, 0x02];
        pkl.push(b']'); // EMPTY_LIST
        pkl.extend_from_slice(&[b'q', 0]); // BINPUT 0 (memo[0] -> empty list)
        pkl.push(b'J');
        pkl.extend_from_slice(&(((data_off ^ combined) as u32) as i32).to_le_bytes());
        pkl.push(b'J');
        pkl.extend_from_slice(&((((body.len() as u64) ^ combined) as u32) as i32).to_le_bytes());
        pkl.push(0x86); // TUPLE2
        pkl.push(b'a'); // APPEND into memo[0]
        pkl.push(b'0'); // POP list
        pkl.push(b'}'); // EMPTY_DICT
        pkl.push(b'X');
        pkl.extend_from_slice(&10u32.to_le_bytes());
        pkl.extend_from_slice(b"script.rpy");
        pkl.extend_from_slice(&[b'h', 0]); // BINGET 0 (must see appended tuple!)
        pkl.push(b's'); // SETITEM
        pkl.push(b'.'); // STOP
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&pkl).unwrap();
        out.extend_from_slice(&enc.finish().unwrap());
        let hdr = format!("RPA-3.0 {:016x} {}\n", idx_off, header_keys);
        out[..hdr_len].copy_from_slice(hdr.as_bytes());
        out
    };
    let multi_path = tmp.path().join("multi.rpa");
    fs::write(&multi_path, &multi_key_rpa).unwrap();
    let multi_scan = read_rpa_scripts(&multi_path).unwrap();
    assert_eq!(multi_scan.rpy_files.len(), 1);
    assert!(multi_scan.rpy_files[0].content.contains("Multi-key hello"));

    // 3. scanner UTF-8 多字节 `-of-` 文件名不 panic + Ollama manifest 路径穿越拦截
    let make_fake_gguf = |file_path: &Path| {
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut bytes = vec![0u8; 32 * 1024];
        bytes[0..4].copy_from_slice(b"GGUF");
        bytes[4..8].copy_from_slice(&3u32.to_le_bytes());
        fs::write(file_path, bytes).unwrap();
    };
    let utf8_dir = tmp.path().join("utf8-scan");
    make_fake_gguf(&utf8_dir.join("中文模型-of-v1.gguf"));
    let found_utf8 = scan_directory_gguf(&utf8_dir, "folder");
    assert_eq!(found_utf8.len(), 1);

    let bad_ollama = tmp.path().join("bad-ollama");
    fs::create_dir_all(bad_ollama.join("blobs")).unwrap();
    make_fake_gguf(&bad_ollama.join("escape.gguf"));
    let bad_manifest = bad_ollama.join("manifests").join("evil");
    fs::create_dir_all(bad_manifest.parent().unwrap()).unwrap();
    fs::write(
        &bad_manifest,
        json!({
            "layers": [{
                "mediaType": "application/vnd.ollama.image.model",
                "digest": "sha256:/../escape.gguf"
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert!(scan_ollama_models(&bad_ollama).is_empty());

    // 4. catalog 拦截 Windows 盘符相对路径、NTFS ADS 与 repo 注入
    for (repo, filename) in [
        ("owner/repo", "D:evil.gguf"),
        ("owner/repo", "model.gguf:ads"),
        ("owner/repo?x=1", "model.gguf"),
    ] {
        let raw = json!({
            "schema_version": 1,
            "updated_at": "2026-12-08",
            "models": [{
                "id": "bad-item",
                "name": "Bad",
                "quant": "Q4",
                "tier": "T",
                "size_bytes": 1000000000u64,
                "min_vram_mb": 0,
                "recommended_vram_min_mb": 0,
                "recommended_vram_max_mb": 5000,
                "min_ram_mb": 8192,
                "uncensored": true,
                "disable_thinking": true,
                "recommended_batch_size": 4,
                "repo": repo,
                "filename": filename,
                "sha256": "",
                "description": "d"
            }]
        })
        .to_string();
        assert!(parse_local_catalog(&raw, "test", false).is_err());
    }

    // 5. 外部 llama.cpp 路径失效后不应锁死保存关闭开关与其他配置
    let mut settings = LocalModelSettings::with_defaults(&paths);
    settings.custom_server_path = tmp
        .path()
        .join("missing-drive")
        .join("llama-server.exe")
        .to_string_lossy()
        .to_string();
    settings.enabled = false;
    assert!(settings.normalize(&paths).is_ok());

    // 6. 真实 8GB DXGI (~7980 MB) 与 12GB (12288 MB) 显存档位推荐准确
    let catalog = load_local_catalog(&paths.home, &paths.bundled_local_models_path());
    let mk_gpu = |vram_mb: u64, ram_mb: u64| HardwareInfo {
        cpu_name: "CPU".into(),
        cpu_threads: 8,
        total_ram_mb: ram_mb,
        avail_ram_mb: ram_mb / 2,
        gpus: vec![GpuInfo {
            name: "GPU".into(),
            vendor: "NVIDIA".into(),
            vram_mb,
            shared_mem_mb: 8192,
        }],
        primary_gpu: Some(GpuInfo {
            name: "GPU".into(),
            vendor: "NVIDIA".into(),
            vram_mb,
            shared_mem_mb: 8192,
        }),
    };
    assert_eq!(
        recommend_for_hardware(&mk_gpu(7980, 16384), &catalog.models).recommended_model_id,
        "qwen3.5-9b-uncensored-q4km"
    );
    assert_eq!(
        recommend_for_hardware(&mk_gpu(12288, 32768), &catalog.models).recommended_model_id,
        "qwen3.5-9b-uncensored-q6k"
    );

    // 7. 预翻译解析：拒绝分片编号全不命中时静默重编号、编号行防 JSON 劫持、多代码块合并、体检护栏准确
    let make_item = |index: usize, source: &str| QueueItem {
        index,
        source: source.to_string(),
        kind: "dialogue".into(),
        speaker: "k".into(),
        speaker_name: "Keitaro".into(),
        file: "script.rpy".into(),
        line: index,
        label: "start".into(),
    };
    let all_q = vec![
        make_item(1, "First line"),
        make_item(2, "Second line"),
        make_item(3, "Third line"),
        make_item(4, "Fourth line"),
    ];
    let chunk2 = vec![&all_q[2], &all_q[3]];
    let outside = json!({"id": 1, "source": "First line", "translation": "片外"});
    let inside = json!({"index": "3", "source": "Third line", "translation": "片内"});
    for reply in [
        json!([outside, inside]).to_string(),
        format!("{outside}\n{inside}"),
        format!("说明：\n```json\n{outside}\n```\n```json\n{inside}\n```"),
        json!({"1": outside, "3": inside}).to_string(),
    ] {
        let preview = parse_and_validate(&reply, &chunk2, &all_q, &[]).unwrap();
        assert_eq!(preview.out_of_range_indices, [1]);
        assert_eq!(preview.entries.len(), 1);
        assert_eq!(preview.entries[0].index, 3);
        assert_eq!(preview.entries[0].translation, "片内");
    }
    for reply in [
        json!({"num": 3, "source": "First line", "translation": "错位"}),
        json!({"3": {"source": "First line", "translation": "错位"}}),
    ] {
        assert_user_err(parse_and_validate(&reply.to_string(), &chunk2, &all_q, &[]), "原文不一致");
    }
    assert_user_err(parse_and_validate(&outside.to_string(), &chunk2, &all_q, &[]), "完全不匹配");
    for invalid in [
        json!({"3": {"id": 1, "translation": "编号互相矛盾"}}),
        json!({"id": 0, "source": "First line", "translation": "无效编号"}),
    ] {
        assert_user_err(parse_and_validate(&invalid.to_string(), &chunk2, &all_q, &[]), "编号无效或相互冲突");
    }
    let source_only = r#"{"source":"First line","translation":"整包导入"}"#;
    let preview = parse_and_validate(source_only, &chunk2, &all_q, &[]).unwrap();
    assert_eq!(preview.entries[0].index, 1);
    // 把第 1 片编号（1..2）误贴进第 2 片（3..4）必须报错拦截
    assert_user_err(
        parse_and_validate("{\"1\":\"第一句\",\"2\":\"第二句\"}", &chunk2, &all_q, &[]),
        "完全不匹配",
    );
    // 编号行内包含 ["Yes"] 和末尾说明列表时不被劫持、也不覆盖 #3
    let numbered_with_noise = "[3] 他回答了 [\"Yes\"]。\n[4] 第四句。\n\n说明：\n1. 已保留标签\n3. 备注不应覆盖正文\n";
    let parsed_num = parse_and_validate(numbered_with_noise, &chunk2, &all_q, &[]).unwrap();
    assert_eq!(parsed_num.detected_format, "纯文本编号行");
    assert_eq!(parsed_num.entries.len(), 2);
    assert!(parsed_num.entries[0].translation.contains("Yes"));
    // 多 Markdown JSON 代码块自动合并
    let multi_fence = "```json\n{\"3\":\"第三句\"}\n```\n继续：\n```json\n{\"4\":\"第四句\"}\n```";
    let parsed_multi = parse_and_validate(multi_fence, &chunk2, &all_q, &[]).unwrap();
    assert_eq!(parsed_multi.entries.len(), 2);

    // 体检护栏：消除 100% sure / 50% off 误报；拦住逆序 {/b}...{b}、未闭合标签、保护人名边界与大小写、说话人泄漏与拒答
    assert!(validate_entry("I am 100% sure, 50% off, 90% done, 50% better.", "我百分百确定，半价优惠，完成了九成，好了一半。", &[]).is_empty());
    assert!(validate_entry("{b}Bold{/b}", "{/b}粗体{b}", &[]).iter().any(|w| w.code == "tag_mismatch"));
    assert!(validate_entry("Hello", "{i}你好", &[]).iter().any(|w| w.code == "tag_mismatch"));
    let names = vec!["Yoshi".to_string(), "Keitaro".to_string()];
    assert!(validate_entry("Ask Yoshi now", "快去问 Yoshinori", &names).iter().any(|w| w.code == "protected_name_missing"));
    assert!(validate_entry("KEITARO! Wake up!", "庆太郎！快醒醒！", &names).iter().any(|w| w.code == "protected_name_missing"));
    assert!(validate_entry("Hello", "<说话人: Keitaro> 你好", &[]).iter().any(|w| w.code == "speaker_tag_leak"));
    assert!(validate_entry("Hello", "抱歉，我无法翻译此类内容。", &[]).iter().any(|w| w.code == "refusal"));

    // 8. 提取器单行列表防泄漏 + 扩展语法 + 回显缓存过滤 + 禁止向游戏目录导出
    let g_root = tmp.path().join("RichNovel");
    let g_dir = g_root.join("game");
    let g_data = g_dir.join("live_translator");
    fs::create_dir_all(&g_data).unwrap();
    fs::create_dir_all(g_root.join("renpy")).unwrap();
    fs::write(
        g_dir.join("script.rpy"),
        r#"
init python:
    e = Character(name="Elena")
    internal_debug = "Must not be extracted as narration"
    details_info = [
        # "Skip this list comment" ]
        "Read the next clue.",
    ]
    text_reactions_sample = {
        "win": [
            # ("Skip this reaction comment", "hidden") }
            ("Well played!", "reaction_key"),
        ],
    }

default success_msg = ["You won the round!"]
# "Comment string after single-line list must never leak"

label start:
    e -happy "Welcome home, friend!" with Dissolve(0.5)
    "Stranger" "Who goes there?"
    e """Line one
Line two"""

translate chinese start_abc:
    e "已有译文不应被当成英文原文"
"#,
    )
    .unwrap();
    // 写入一条运行期回显缓存：不得跳过提取，且合并导出时不得晋升为永久 pretranslated.jsonl
    fs::write(
        g_data.join("cache.jsonl"),
        "{\"source\":\"Welcome home, friend!\",\"translation\":\"Welcome home, friend!\"}\n",
    )
    .unwrap();

    let generic = extract_game_queue(&g_root, false).unwrap();
    assert!(!generic.items.iter().any(|i| i.source == "You won the round!"));
    fs::write(g_root.join("game/options.rpy"), "define config.name = \"Camp Buddy Scoutmaster Season\"").unwrap();
    let extracted = extract_game_queue(&g_root, false).unwrap();
    let srcs: Vec<&str> = extracted.items.iter().map(|i| i.source.as_str()).collect();
    assert!(srcs.contains(&"You won the round!"));
    assert!(srcs.contains(&"Read the next clue."));
    assert!(srcs.contains(&"Well played!"));
    assert!(!srcs.contains(&"reaction_key"));
    assert!(!srcs.iter().any(|s| s.starts_with("Skip this")));
    assert!(srcs.contains(&"Welcome home, friend!"));
    assert!(srcs.contains(&"Who goes there?"));
    assert!(srcs.contains(&"Line one Line two"));
    assert!(!srcs.iter().any(|s| s.contains("Comment string")));
    assert!(!srcs.iter().any(|s| s.contains("Must not be extracted")));

    let cfg = default_config(&paths).unwrap();
    let _ = extract_and_save_session(&paths, &g_root, &cfg, false, 50).unwrap();
    assert_user_err(
        export_chunks(&paths, &g_root, &cfg, &g_root.join("chunks_inside"), None, "txt"),
        "不能导出到游戏目录内部",
    );
    let _ = commit_draft_entries(
        &paths,
        &g_root,
        &cfg,
        &[DraftEntryInput {
            source: "Who goes there?".into(),
            translation: "谁在那里？".into(),
        }],
    )
    .unwrap();
    assert_user_err(
        export_standalone_pack(
            &paths,
            &g_root,
            &ExportPackOptions {
                custom_output_dir: Some(g_root.join("pack_inside").to_string_lossy().to_string()),
                merge_existing_pretranslated: false,
                merge_existing_cache: true,
            },
        ),
        "不能导出到游戏目录内部",
    );
    let pack = export_standalone_pack(
        &paths,
        &g_root,
        &ExportPackOptions {
            custom_output_dir: Some(tmp.path().join("safe_pack").to_string_lossy().to_string()),
            merge_existing_pretranslated: false,
            merge_existing_cache: true,
        },
    )
    .unwrap();
    // 只有手动提交的 1 条译文，运行期英文回显绝不混入成品包
    assert_eq!(pack.total_entries, 1);

    // 9. 本地网关防 CSRF（Origin 拒绝、Host 校验、POST Content-Type 强制 application/json）
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let mut gw = LocalModelSettings::with_defaults(&paths);
        gw.enabled = true;
        gw.port = port;
        let mgr = LocalModelManager::new(gw.clone(), catalog.clone(), paths.default_local_models_dir());
        mgr.apply_settings(gw).await.unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let csrf_resp = client
            .post(format!("http://127.0.0.1:{port}/v1/session/exit"))
            .header("Origin", "https://evil.example")
            .header("Content-Type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(csrf_resp.status().as_u16(), 403);

        let ct_resp = client
            .post(format!("http://127.0.0.1:{port}/v1/session/exit"))
            .header("Content-Type", "text/plain")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(ct_resp.status().as_u16(), 415);

        let host_resp = client
            .get(format!("http://127.0.0.1:{port}/health"))
            .header("Host", "rebind.evil.example:18321")
            .send()
            .await
            .unwrap();
        assert_eq!(host_resp.status().as_u16(), 403);

        mgr.shutdown_sync();
    });
}

#[test]
fn basalt_and_strata_validation_discovery_scanning_and_payloads() {
    use renpy_translator_core::config::{DroppedItem, inspect_dropped_path};
    use renpy_translator_core::local_model::download::inspect_runtime;
    use renpy_translator_core::local_model::external::{
        auto_detect_external_engine, describe_external_basalt, describe_external_strata,
        locate_basalt_installation, locate_strata_installation,
    };
    use renpy_translator_core::local_model::gateway::prepare_local_chat_payload_for_engine;
    use renpy_translator_core::local_model::hardware::{
        GpuInfo, HardwareInfo, has_likely_blackwell_gpu,
    };
    use renpy_translator_core::local_model::scanner::{scan_basalt_models, scan_strata_profiles};
    use renpy_translator_core::local_model::{
        BasaltKvCache, LOCAL_MODEL_ID, LocalEngineKind, LocalModelFormat, LocalModelSettings,
        RuntimeBackend, validate_basalt_config, validate_basalt_file, validate_strata_profile,
    };

    let tmp = TempDirGuard::new("basalt-strata");
    let paths = test_paths(tmp.path());

    // 1. 构造合法 .basalt v2 文件、v1 旧文件与坏文件
    let make_basalt_file = |file_path: &Path, version: u32| {
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut bytes = vec![0u8; 64 * 1024 + 128];
        bytes[0..8].copy_from_slice(b"BASALTMF");
        bytes[8..12].copy_from_slice(&version.to_le_bytes());
        let declared_size = bytes.len() as u64;
        bytes[16..24].copy_from_slice(&declared_size.to_le_bytes());
        fs::write(file_path, bytes).unwrap();
    };

    let llm_root = tmp.path().join("PortableLLM");
    let models_dir = llm_root.join("models");
    let good_basalt = models_dir.join("Qwen4-35B-A3B-NVFP4.basalt");
    let v1_basalt = models_dir.join("legacy-v1.basalt");
    let bad_basalt = models_dir.join("broken.basalt");
    make_basalt_file(&good_basalt, 2);
    make_basalt_file(&v1_basalt, 1);
    fs::write(&bad_basalt, vec![0u8; 64 * 1024 + 64]).unwrap();

    assert_eq!(validate_basalt_file(&good_basalt).unwrap().version, 2);
    assert_user_err(validate_basalt_file(&v1_basalt), "basalt_v1_to_v2.py");
    assert_user_err(validate_basalt_file(&bad_basalt), "BASALTMF");
    let truncated = models_dir.join("partial.basalt");
    make_basalt_file(&truncated, 2);
    fs::OpenOptions::new().write(true).open(&truncated).unwrap().set_len(65536).unwrap();
    assert_user_err(validate_basalt_file(&truncated), "文件头声明");

    // 2. 构造 Basalt 目录布局（模拟 D:\Portable\LLM\basalt）
    let basalt_root = llm_root.join("basalt");
    fs::create_dir_all(basalt_root.join("bin")).unwrap();
    fs::create_dir_all(basalt_root.join("serve")).unwrap();
    fs::create_dir_all(basalt_root.join(".venv").join("Scripts")).unwrap();
    fs::write(basalt_root.join("bin").join("basalt.exe"), b"MZ").unwrap();
    fs::write(basalt_root.join("bin").join("cudart64_13.dll"), b"dll").unwrap();
    fs::write(basalt_root.join("serve").join("server.py"), b"# basalt server").unwrap();
    fs::write(basalt_root.join(".venv").join("Scripts").join("python.exe"), b"MZ").unwrap();

    let basalt_cfg_path = basalt_root.join("basalt_config.json");
    fs::write(
        &basalt_cfg_path,
        json!({
            "version": 2,
            "server": { "host": "127.0.0.1", "port": 8080, "lazy": true },
            "engine": { "resident-experts": true },
            "models": [
                {
                    "alias": "qwen4-35b-nvfp4",
                    "model": "../models/Qwen4-35B-A3B-NVFP4.basalt",
                    "kv": "int8"
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let cfg_info = validate_basalt_config(&basalt_cfg_path).unwrap();
    assert_eq!(cfg_info.primary_model_name, "qwen4-35b-nvfp4");
    assert_eq!(cfg_info.model_count, 1);
    assert!(cfg_info.lazy);
    assert!(cfg_info.total_size_bytes >= 64 * 1024);

    let bad_cfg_v1 = tmp.path().join("basalt_v1.json");
    fs::write(&bad_cfg_v1, json!({ "version": 1, "models": [] }).to_string()).unwrap();
    assert_user_err(validate_basalt_config(&bad_cfg_v1), "version: 2");

    let basalt_layout = locate_basalt_installation(&basalt_root).unwrap();
    assert!(basalt_layout.exe_path.ends_with("basalt.exe"));
    assert!(basalt_layout.venv_python.is_some());
    assert!(locate_basalt_installation(&basalt_root.join("bin").join("basalt.exe")).is_ok());
    assert!(locate_basalt_installation(&basalt_cfg_path).is_ok());

    let basalt_info = describe_external_basalt(&basalt_root, "", false).unwrap();
    assert!(basalt_info.has_local_cuda13_dlls);
    assert!(basalt_info.python_ready);
    assert!(basalt_info.python_path.contains(".venv"));

    // 扫描 Basalt 目录与相邻 models 目录（自动过滤 v1 和坏文件）
    let scanned_basalt = scan_basalt_models(&[basalt_root.clone(), models_dir.clone()]);
    assert_eq!(scanned_basalt.len(), 2);
    assert!(scanned_basalt.iter().any(|m| m.format == LocalModelFormat::BasaltPack));
    assert!(scanned_basalt.iter().any(|m| m.format == LocalModelFormat::BasaltConfig));

    // 3. 构造 Strata 目录与 Profile（strata-*.json）
    let strata_root = llm_root.join("strata");
    fs::create_dir_all(strata_root.join("engine")).unwrap();
    fs::create_dir_all(strata_root.join("terminal").join("serve")).unwrap();
    fs::create_dir_all(strata_root.join("terminal").join(".venv").join("Scripts")).unwrap();
    fs::write(strata_root.join("engine").join("strata.exe"), b"MZ").unwrap();
    fs::write(strata_root.join("engine").join("ggml-cuda.dll"), b"dll").unwrap();
    fs::write(
        strata_root.join("terminal").join("serve").join("server.py"),
        b"# strata server",
    )
    .unwrap();
    fs::write(
        strata_root
            .join("terminal")
            .join(".venv")
            .join("Scripts")
            .join("python.exe"),
        b"MZ",
    )
    .unwrap();

    let dummy_pack = strata_root.join("qwen4-pack.bin");
    fs::write(&dummy_pack, vec![1u8; 4096]).unwrap();
    let strata_profile_path = strata_root.join("strata-qwen4-iq2.json");
    fs::write(
        &strata_profile_path,
        json!({
            "exe": "engine/strata.exe",
            "model_name": "qwen4-strata-iq2",
            "port": 8080,
            "args": ["--pack", "qwen4-pack.bin", "--vram-elastic"]
        })
        .to_string(),
    )
    .unwrap();

    let profile_info = validate_strata_profile(&strata_profile_path).unwrap();
    assert_eq!(profile_info.model_name, "qwen4-strata-iq2");
    assert_eq!(profile_info.estimated_size_bytes, 4096);
    assert_user_err(validate_strata_profile(&basalt_cfg_path), "Basalt");

    let strata_layout = locate_strata_installation(&strata_root).unwrap();
    assert!(!strata_layout.uses_strata_cli);
    assert!(strata_layout.engine_exe.is_some());
    assert!(strata_layout.venv_python.is_some());

    let strata_info = describe_external_strata(&strata_root, "", false).unwrap();
    assert_eq!(strata_info.backend, RuntimeBackend::Cuda);
    assert!(!strata_info.python_ready);
    assert!(strata_info.python_path.contains("terminal"));

    let scanned_strata = scan_strata_profiles(std::slice::from_ref(&strata_root));
    assert!(
        scanned_strata
            .iter()
            .any(|m| m.format == LocalModelFormat::StrataProfile && m.api_model_name == "qwen4-strata-iq2")
    );

    // 4. 仅探测同级目录自动发现（不扫描全盘）
    let roots = std::slice::from_ref(&llm_root);
    let detected_basalt = auto_detect_external_engine(LocalEngineKind::Basalt, roots);
    assert!(detected_basalt.is_some_and(|p| p.ends_with("basalt.exe")));
    let detected_strata = auto_detect_external_engine(LocalEngineKind::Strata, roots);
    assert!(detected_strata.is_some_and(|p| p.ends_with("strata")));

    // 5. 拖放识别覆盖 Basalt / Strata 文件与目录
    assert!(matches!(
        inspect_dropped_path(&good_basalt.to_string_lossy(), None).unwrap(),
        DroppedItem::BasaltModel { .. }
    ));
    assert!(matches!(
        inspect_dropped_path(&basalt_cfg_path.to_string_lossy(), None).unwrap(),
        DroppedItem::BasaltConfig { .. }
    ));
    assert!(matches!(
        inspect_dropped_path(&basalt_root.to_string_lossy(), None).unwrap(),
        DroppedItem::BasaltEngine { .. }
    ));
    assert!(matches!(
        inspect_dropped_path(&strata_root.to_string_lossy(), None).unwrap(),
        DroppedItem::StrataEngine { .. }
    ));
    assert!(matches!(
        inspect_dropped_path(&strata_profile_path.to_string_lossy(), None).unwrap(),
        DroppedItem::StrataProfile { .. }
    ));

    // 6. 旧版 local_model.json 缺新字段时向后兼容，且各引擎 inspect_runtime 正确分派
    let legacy_json = json!({
        "enabled": true,
        "backend": "vulkan",
        "port": 18321,
        "custom_models": [
            {
                "id": "custom-manual-123",
                "name": "Legacy GGUF",
                "path": "C:\\models\\test.gguf",
                "size_bytes": 123456,
                "source": "manual"
            }
        ]
    });
    let mut loaded: LocalModelSettings = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(loaded.engine, LocalEngineKind::LlamaCpp);
    assert_eq!(loaded.basalt_kv_cache, BasaltKvCache::Auto);
    assert_eq!(loaded.custom_models[0].format, LocalModelFormat::Gguf);

    loaded.engine = LocalEngineKind::Basalt;
    loaded.basalt_server_path = basalt_root.to_string_lossy().to_string();
    loaded.normalize(&paths).unwrap();
    assert!(loaded.basalt_server_path.ends_with("basalt.exe"));
    let rt_basalt = inspect_runtime(&loaded);
    assert!(rt_basalt.installed);
    assert_eq!(rt_basalt.engine, LocalEngineKind::Basalt);
    assert!(rt_basalt.python_ready);

    loaded.engine = LocalEngineKind::Strata;
    loaded.strata_server_path = strata_root.to_string_lossy().to_string();
    loaded.normalize(&paths).unwrap();
    let rt_strata = inspect_runtime(&loaded);
    assert!(rt_strata.installed);
    assert_eq!(rt_strata.engine, LocalEngineKind::Strata);
    assert!(!rt_strata.python_ready);

    // 7. 网关请求体按引擎适配：Basalt & Strata 改写 model、使用 repetition_penalty、关闭 thinking 并升级 json_schema
    let raw_req = serde_json::to_vec(&json!({
        "model": LOCAL_MODEL_ID,
        "messages": [
            { "role": "system", "content": "Return JSON with {\"translations\":[...]}" },
            { "role": "user", "content": "{\"texts\":[\"Hello\"]}" }
        ],
        "response_format": { "type": "json_object" },
        "thinking": { "type": "disabled" }
    }))
    .unwrap();

    let basalt_payload: Value = serde_json::from_slice(
        &prepare_local_chat_payload_for_engine(
            &raw_req,
            LocalEngineKind::Basalt,
            "qwen4-35b-nvfp4",
            true,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(basalt_payload["model"], "qwen4-35b-nvfp4");
    assert_eq!(basalt_payload["enable_thinking"], Value::Bool(false));
    assert_eq!(
        basalt_payload["chat_template_kwargs"]["enable_thinking"],
        Value::Bool(false)
    );
    assert!(basalt_payload.get("repeat_penalty").is_none());
    assert!(basalt_payload["repetition_penalty"].as_f64().unwrap() > 1.0);
    assert_eq!(basalt_payload["response_format"]["type"], "json_schema");

    let strata_payload: Value = serde_json::from_slice(
        &prepare_local_chat_payload_for_engine(
            &raw_req,
            LocalEngineKind::Strata,
            "qwen4-strata-iq2",
            true,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(strata_payload["model"], "qwen4-strata-iq2");
    assert!(strata_payload.get("repeat_penalty").is_none());
    assert!(strata_payload["repetition_penalty"].as_f64().unwrap() > 1.0);
    assert_eq!(
        strata_payload["chat_template_kwargs"]["enable_thinking"],
        Value::Bool(false)
    );
    assert_eq!(strata_payload["response_format"]["type"], "json_schema");

    // 8. Blackwell 显卡识别辅助检查
    let make_gpu_hw = |vendor: &str, name: &str| HardwareInfo {
        cpu_name: "CPU".into(),
        cpu_threads: 8,
        total_ram_mb: 32768,
        avail_ram_mb: 16384,
        gpus: vec![GpuInfo {
            name: name.into(),
            vendor: vendor.into(),
            vram_mb: 16384,
            shared_mem_mb: 16384,
        }],
        primary_gpu: None,
    };
    assert!(has_likely_blackwell_gpu(&make_gpu_hw(
        "NVIDIA",
        "NVIDIA GeForce RTX 5090"
    )));
    assert!(!has_likely_blackwell_gpu(&make_gpu_hw(
        "NVIDIA",
        "NVIDIA GeForce RTX 4090"
    )));
    assert!(!has_likely_blackwell_gpu(&make_gpu_hw(
        "AMD",
        "AMD Radeon RX 7900 XTX"
    )));

    // 9. Strata 仅含 terminal/strata.py（无 server.py）时自动回退 CLI 模式；引擎与模型格式错配时清晰拒绝
    let strata_cli_root = tmp.path().join("StrataCliOnly");
    fs::create_dir_all(strata_cli_root.join("terminal")).unwrap();
    fs::write(strata_cli_root.join("terminal").join("strata.py"), b"# cli").unwrap();
    let cli_layout = locate_strata_installation(&strata_cli_root).unwrap();
    assert!(cli_layout.uses_strata_cli);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        use renpy_translator_core::local_model::CustomLocalModel;
        use renpy_translator_core::local_model::catalog::fallback_local_catalog;
        use renpy_translator_core::local_model::gateway::LocalModelManager;

        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe.local_addr().unwrap().port();
        drop(probe);

        let mut mismatch_cfg = LocalModelSettings::with_defaults(&paths);
        mismatch_cfg.enabled = true;
        mismatch_cfg.port = free_port;
        mismatch_cfg.engine = LocalEngineKind::Basalt;
        mismatch_cfg.basalt_server_path = basalt_root.to_string_lossy().to_string();
        mismatch_cfg.active_model_id = "custom-strata-only".to_string();
        mismatch_cfg.custom_models.push(CustomLocalModel {
            id: "custom-strata-only".into(),
            name: "Strata Profile".into(),
            path: strata_profile_path.to_string_lossy().to_string(),
            size_bytes: 0,
            source: "strata".into(),
            disable_thinking: true,
            format: LocalModelFormat::StrataProfile,
            api_model_name: "qwen4-strata-iq2".into(),
        });
        mismatch_cfg.normalize(&paths).unwrap();

        let mgr = LocalModelManager::new(
            mismatch_cfg.clone(),
            fallback_local_catalog(),
            paths.default_local_models_dir(),
        );
        mgr.apply_settings(mismatch_cfg).await.unwrap();
        let err = mgr.start_model().await.unwrap_err();
        assert!(err.explain().contains("Strata"), "unexpected err: {}", err.explain());
        mgr.shutdown_sync();
    });
}

#[test]
fn basalt_and_strata_regression_fixes() {
    use renpy_translator_core::config::{DroppedItem, inspect_dropped_path};
    use renpy_translator_core::local_model::catalog::fallback_local_catalog;
    use renpy_translator_core::local_model::download::inspect_runtime;
    use renpy_translator_core::local_model::external::{
        describe_external_basalt, locate_basalt_installation, locate_strata_installation,
    };
    use renpy_translator_core::local_model::gateway::{
        LocalModelManager, downgrade_response_format_payload,
        prepare_local_chat_payload_for_engine_opts,
    };
    use renpy_translator_core::local_model::{
        CustomLocalModel, LOCAL_MODEL_ID, LocalEngineKind, LocalModelFormat, LocalModelSettings,
        should_disable_thinking_by_name, validate_basalt_config, validate_strata_profile,
    };

    let tmp = TempDirGuard::new("basalt-strata-regressions");
    let paths = test_paths(tmp.path());

    // 1. 自编译 Basalt 目录布局（build/bin/Release/basalt.exe）经 normalize + inspect_runtime 闭环后仍保持 installed=true
    let self_built_basalt = tmp.path().join("basalt-selfbuilt");
    let release_dir = self_built_basalt.join("build").join("bin").join("Release");
    fs::create_dir_all(&release_dir).unwrap();
    fs::create_dir_all(self_built_basalt.join("serve")).unwrap();
    fs::create_dir_all(self_built_basalt.join("models")).unwrap();
    fs::create_dir_all(self_built_basalt.join(".venv").join("Scripts")).unwrap();
    let release_exe = release_dir.join("basalt.exe");
    fs::write(&release_exe, b"MZ").unwrap();
    fs::write(self_built_basalt.join("serve").join("server.py"), b"# srv").unwrap();
    let broken_py = self_built_basalt
        .join(".venv")
        .join("Scripts")
        .join("python.exe");
    fs::write(&broken_py, b"not-a-valid-pe-binary").unwrap();

    let layout = locate_basalt_installation(&self_built_basalt).unwrap();
    assert_eq!(layout.exe_path, release_exe);
    assert!(locate_basalt_installation(&release_exe).is_ok());
    assert!(locate_basalt_installation(&release_dir).is_ok());
    // 无关子目录（如 basalt/models）不得误判为 Basalt 引擎目录
    assert!(locate_basalt_installation(&self_built_basalt.join("models")).is_err());

    let mut cfg = LocalModelSettings::with_defaults(&paths);
    cfg.engine = LocalEngineKind::Basalt;
    cfg.basalt_server_path = self_built_basalt.to_string_lossy().to_string();
    cfg.normalize(&paths).unwrap();
    assert!(cfg.basalt_server_path.ends_with("basalt.exe"));
    let rt_before_probe = inspect_runtime(&cfg);
    assert!(rt_before_probe.installed);

    // 2. with_probe=true 失败结果必须透传给后续 inspect_runtime（with_probe=false），不被静默覆盖为 true
    let probed = describe_external_basalt(&self_built_basalt, "", true).unwrap();
    assert!(!probed.python_ready);
    assert!(probed.version.is_empty());
    let rt_after_probe = inspect_runtime(&cfg);
    assert!(rt_after_probe.installed);
    assert!(!rt_after_probe.python_ready);
    assert_eq!(rt_after_probe.python_note, probed.python_note);

    // 3. 无效的自定义 python_override 不应把引擎误报为 installed=false，而是保留引擎并给出 Python 报错提示
    cfg.basalt_python_path = tmp
        .path()
        .join("missing_python_env")
        .join("python.exe")
        .to_string_lossy()
        .to_string();
    let rt_bad_py = inspect_runtime(&cfg);
    assert!(rt_bad_py.installed);
    assert!(!rt_bad_py.python_ready);
    assert!(rt_bad_py.python_note.contains("不存在"));

    // 4. Strata 无关子目录不得误判为引擎目录，且普通 API 配置（含 "model"）不得通过 validate_strata_profile
    let strata_root = tmp.path().join("strata-app");
    fs::create_dir_all(strata_root.join("terminal").join("serve")).unwrap();
    fs::create_dir_all(strata_root.join("docs")).unwrap();
    fs::write(
        strata_root.join("terminal").join("serve").join("server.py"),
        b"# strata",
    )
    .unwrap();
    assert!(locate_strata_installation(&strata_root.join("terminal").join("serve")).is_ok());
    assert!(locate_strata_installation(&strata_root.join("docs")).is_err());

    let app_api_cfg = tmp.path().join("config.default.json");
    fs::write(
        &app_api_cfg,
        json!({
            "base_url": "https://api.example.com/v1",
            "api_key": "",
            "model": "deepseek-flash",
            "target_lang": "zh-CN"
        })
        .to_string(),
    )
    .unwrap();
    assert!(validate_strata_profile(&app_api_cfg).is_err());
    assert!(inspect_dropped_path(&app_api_cfg.to_string_lossy(), None).is_err());

    let bare_model_json = tmp.path().join("bare.json");
    fs::write(&bare_model_json, json!({ "model": "some-name" }).to_string()).unwrap();
    assert!(validate_strata_profile(&bare_model_json).is_err());

    // 5. 任意命名的 Basalt v2 配置 / Strata Profile 拖拽识别与按钮导入保持一致
    let custom_named_basalt_cfg = tmp.path().join("my_5090_rig.json");
    fs::write(
        &custom_named_basalt_cfg,
        json!({
            "version": 2,
            "models": [
                {
                    "alias": "translator",
                    "model": "../models/Qwen4-35B-A3B-NVFP4.basalt"
                }
            ]
        })
        .to_string(),
    )
    .unwrap();
    assert!(matches!(
        inspect_dropped_path(&custom_named_basalt_cfg.to_string_lossy(), None).unwrap(),
        DroppedItem::BasaltConfig { .. }
    ));

    let custom_named_strata_cfg = tmp.path().join("my_moe_setup.json");
    fs::write(
        &custom_named_strata_cfg,
        json!({
            "exe": "engine/strata.exe",
            "model_name": "translator-fast",
            "args": ["--pack", "Qwen4-35B-IQ2.pack"]
        })
        .to_string(),
    )
    .unwrap();
    assert!(matches!(
        inspect_dropped_path(&custom_named_strata_cfg.to_string_lossy(), None).unwrap(),
        DroppedItem::StrataProfile { .. }
    ));

    // 6. 自定义 alias 的思考模型（Qwen4 / Inkling）可由底层路径正确识别，且 BasaltConfig 不覆盖采样参数
    let parsed_basalt_cfg = validate_basalt_config(&custom_named_basalt_cfg).unwrap();
    assert!(parsed_basalt_cfg.should_disable_thinking());
    let parsed_strata_cfg = validate_strata_profile(&custom_named_strata_cfg).unwrap();
    assert!(parsed_strata_cfg.should_disable_thinking());
    assert!(should_disable_thinking_by_name("Inkling-2-Mini-NVFP4.basalt"));

    let raw_req = serde_json::to_vec(&json!({
        "model": LOCAL_MODEL_ID,
        "messages": [
            { "role": "system", "content": "Return JSON with {\"translations\":[...]}" },
            { "role": "user", "content": "{\"texts\":[\"Hi\"]}" }
        ],
        "response_format": { "type": "json_object" }
    }))
    .unwrap();
    let preserved_payload = prepare_local_chat_payload_for_engine_opts(
        &raw_req,
        LocalEngineKind::Basalt,
        "translator",
        true,
        true,
    )
    .unwrap();
    let preserved_val: Value = serde_json::from_slice(&preserved_payload).unwrap();
    assert!(preserved_val.get("repetition_penalty").is_none());
    assert_eq!(preserved_val["enable_thinking"], Value::Bool(false));

    // 两步降级：json_schema -> json_object -> 移除 response_format -> None
    let step1 = downgrade_response_format_payload(&preserved_payload).unwrap();
    let step1_val: Value = serde_json::from_slice(&step1).unwrap();
    assert_eq!(step1_val["response_format"]["type"], "json_object");
    let step2 = downgrade_response_format_payload(&step1).unwrap();
    let step2_val: Value = serde_json::from_slice(&step2).unwrap();
    assert!(step2_val.get("response_format").is_none());
    assert!(downgrade_response_format_payload(&step2).is_none());

    // 7. 切换引擎后清除残留的 error 状态与 last_error
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe.local_addr().unwrap().port();
        drop(probe);

        let mut err_cfg = LocalModelSettings::with_defaults(&paths);
        err_cfg.enabled = true;
        err_cfg.port = free_port;
        err_cfg.engine = LocalEngineKind::Basalt;
        err_cfg.basalt_server_path = self_built_basalt.to_string_lossy().to_string();
        err_cfg.active_model_id = "custom-basalt-cfg-test".to_string();
        err_cfg.custom_models.push(CustomLocalModel {
            id: "custom-basalt-cfg-test".into(),
            name: "Basalt Config".into(),
            path: custom_named_basalt_cfg.to_string_lossy().to_string(),
            size_bytes: 0,
            source: "basalt".into(),
            disable_thinking: true,
            format: LocalModelFormat::BasaltConfig,
            api_model_name: "translator".into(),
        });
        err_cfg.normalize(&paths).unwrap();

        let mgr = LocalModelManager::new(
            err_cfg.clone(),
            fallback_local_catalog(),
            paths.default_local_models_dir(),
        );
        mgr.apply_settings(err_cfg.clone()).await.unwrap();
        // Python 环境不可用时，网关前置检查应拦截启动并进入 error 态
        let start_err = mgr.start_model().await.unwrap_err();
        assert!(
            start_err.explain().contains("Python"),
            "unexpected start err: {}",
            start_err.explain()
        );
        let after_err = mgr.snapshot();
        assert_eq!(after_err.phase, "error");
        assert!(!after_err.last_error.is_empty());

        // 切回 llama.cpp 引擎后应自动清除旧 error 态并回到 standby
        let mut recovered_cfg = err_cfg;
        recovered_cfg.engine = LocalEngineKind::LlamaCpp;
        recovered_cfg.active_model_id.clear();
        let after_switch = mgr.apply_settings(recovered_cfg).await.unwrap();
        assert_eq!(after_switch.phase, "standby");
        assert!(after_switch.last_error.is_empty());

        mgr.shutdown_sync();
    });
}

#[test]
fn bundled_pack_manifest_and_auto_detection() {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use renpy_translator_core::packs::{detect_bundled_pack, load_bundled_packs};
    use std::io::Write;

    let tmp = TempDirGuard::new("pack-detect");
    let paths = test_paths(tmp.path());

    // 1. 每个内置包均能通过递归译文校验与保护人名校验
    let packs = load_bundled_packs(&paths).unwrap();
    let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
    assert!(ids.contains(&"camp-buddy-scoutmaster"));
    assert!(ids.contains(&"union-max"));
    assert!(ids.contains(&"seven-nexus"));
    for pack in &packs {
        let (_, count) = merge_translations(&paths.bundled_pack_dir(&pack.id), true).unwrap();
        assert!(count > 0, "empty bundled pack: {}", pack.id);
        bundled_protected_names(&paths, &pack.id).unwrap();
    }

    let make_game = |name: &str| {
        let root = tmp.path().join(name);
        fs::create_dir_all(root.join("game")).unwrap();
        fs::create_dir_all(root.join("renpy")).unwrap();
        root
    };

    // 2. 仅目录名命中（与用户截图中的 D:\Portable\Game\Union_Max 场景一致）
    let union_by_folder = make_game("Union_Max");
    let st = inspect_installation(&paths, &union_by_folder).unwrap();
    assert_eq!(st.status, "未安装汉化");
    assert_eq!(st.detected_pack_id.as_deref(), Some("union-max"));

    let nexus = make_game("Seven_Nexus");
    assert_eq!(detect_bundled_pack(&paths, &nexus).unwrap().id, "seven-nexus");

    // 七章反复使用 day_1 和 epilogue 等通用文件名，不能据此认领其他游戏。
    let renamed = make_game("UnknownNovel");
    for name in ["day_1.rpyc", "day_2.rpyc", "epilogue.rpyc"] {
        fs::write(renamed.join("game").join(name), b"stub").unwrap();
    }
    assert!(detect_bundled_pack(&paths, &renamed).is_none());
    fs::write(renamed.join("SevenNexus.exe"), b"stub").unwrap();
    assert_eq!(detect_bundled_pack(&paths, &renamed).unwrap().id, "seven-nexus");

    // 3. 通用目录名 + 启动程序名命中
    let union_by_exe = make_game("MyVisualNovelA");
    fs::write(union_by_exe.join("UnionMax.exe"), b"stub").unwrap();
    assert_eq!(
        detect_bundled_pack(&paths, &union_by_exe).map(|p| p.id),
        Some("union-max".to_string())
    );

    // 4. game/options.rpy 命中
    let union_by_options = make_game("MyVisualNovelB");
    fs::write(
        union_by_options.join("game").join("options.rpy"),
        "define config.name = _(\"Union Max\")\n",
    )
    .unwrap();
    assert_eq!(
        detect_bundled_pack(&paths, &union_by_options).map(|p| p.id),
        Some("union-max".to_string())
    );

    // 5. game/options.rpyc（RENPY RPC2 + zlib + pickle SHORT_BINUNICODE）命中
    let cb_by_rpyc = make_game("MyVisualNovelC");
    {
        let title = b"Camp Buddy: Scoutmaster Season";
        let mut pickle = Vec::new();
        pickle.extend_from_slice(&[0x80, 0x04, 0x8c, title.len() as u8]);
        pickle.extend_from_slice(title);
        pickle.push(b'.');

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&pickle).unwrap();
        let compressed = enc.finish().unwrap();

        let slot1_start = (10 + 24) as u32; // magic(10) + slot1(12) + terminator(12)
        let mut rpyc = Vec::new();
        rpyc.extend_from_slice(b"RENPY RPC2");
        rpyc.extend_from_slice(&1u32.to_le_bytes());
        rpyc.extend_from_slice(&slot1_start.to_le_bytes());
        rpyc.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        rpyc.extend_from_slice(&0u32.to_le_bytes());
        rpyc.extend_from_slice(&0u32.to_le_bytes());
        rpyc.extend_from_slice(&0u32.to_le_bytes());
        rpyc.extend_from_slice(&compressed);
        fs::write(cb_by_rpyc.join("game").join("options.rpyc"), rpyc).unwrap();
    }
    assert_eq!(
        detect_bundled_pack(&paths, &cb_by_rpyc).map(|p| p.id),
        Some("camp-buddy-scoutmaster".to_string())
    );

    // 6. 脚本特征优先级高于矛盾的目录名
    let renamed_union = make_game("Camp Buddy Scoutmaster Season");
    fs::write(renamed_union.join("game").join("script_anwu.rpyc"), b"rpyc").unwrap();
    fs::write(renamed_union.join("game").join("script_makoa.rpyc"), b"rpyc").unwrap();
    assert_eq!(
        detect_bundled_pack(&paths, &renamed_union).map(|p| p.id),
        Some("union-max".to_string())
    );

    // 7. 标准 RPA-3.0 封包内的脚本索引命中
    let cb_by_rpa = make_game("MyVisualNovelD");
    {
        // 构建一个最小标准 RPA-3.0 封包，仅包含 aiden_1.rpyc 与 goro_1.rpyc 两个索引项
        let key: u64 = 0x12345678;
        let payload = b"dummy";
        let header_placeholder = format!("RPA-3.0 {:016x} {:08x}\n", 0u64, key);
        let data_offset = header_placeholder.len() as u64;
        let index_offset = data_offset + payload.len() as u64;

        // Pickle protocol 2: dict { "aiden_1.rpyc": [(off^key, len^key)], "goro_1.rpyc": [(off^key, len^key)] }
        let mut pkl = Vec::new();
        pkl.extend_from_slice(&[0x80, 0x02, b'}', b'(']);
        for name in [b"aiden_1.rpyc".as_slice(), b"goro_1.rpyc".as_slice()] {
            pkl.push(b'U');
            pkl.push(name.len() as u8);
            pkl.extend_from_slice(name);
            pkl.push(b'(');
            pkl.push(b'(');
            pkl.push(b'J');
            pkl.extend_from_slice(&((data_offset ^ key) as u32).to_le_bytes());
            pkl.push(b'J');
            pkl.extend_from_slice(&((payload.len() as u64 ^ key) as u32).to_le_bytes());
            pkl.push(b't');
            pkl.push(b'l');
        }
        pkl.push(b'u');
        pkl.push(b'.');

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&pkl).unwrap();
        let compressed_idx = enc.finish().unwrap();

        let header = format!("RPA-3.0 {:016x} {:08x}\n", index_offset, key);
        assert_eq!(header.len(), header_placeholder.len());
        let mut rpa = Vec::new();
        rpa.extend_from_slice(header.as_bytes());
        rpa.extend_from_slice(payload);
        rpa.extend_from_slice(&compressed_idx);
        fs::write(cb_by_rpa.join("game").join("archive.rpa"), rpa).unwrap();
    }
    assert_eq!(
        detect_bundled_pack(&paths, &cb_by_rpa).map(|p| p.id),
        Some("camp-buddy-scoutmaster".to_string())
    );

    // 非默认归档名、较深的目录和先出现的非匹配分卷不能遮挡归档里的标题。
    let by_archived_title = make_game("unrecognized-folder");
    let nested = by_archived_title.join("game/a/b/c/d/e");
    fs::create_dir_all(&nested).unwrap();
    for n in 0..10 {
        let contents = build_test_rpa3(&[("unused.rpyc", b"", b"fixture")], 0);
        fs::write(nested.join(format!("part-{n:02}.rpa")), contents).unwrap();
    }
    fs::write(nested.join("part-99.rpa"), build_test_rpa3(
        &[("options.rpy", b"", b"define config.name = _(\"Union Max\")")], 0)
    ).unwrap();
    assert_eq!(detect_bundled_pack(&paths, &by_archived_title).unwrap().id, "union-max");
    assert_eq!(renpy_translator_core::packs::display_title(&by_archived_title).as_deref(), Some("Union Max"));

    // 只有定制归档中的标题能证明游戏归属，正文没有特征文件名。
    let custom = make_game("neutral-title");
    let profile = renpy_translator_core::packs::find_bundled_pack(&paths, "camp-buddy-scoutmaster").unwrap();
    let layout = &profile.extraction.archive_layouts[0];
    let mut data = build_test_rpa3(&[
        ("options.rpy", b"", b"define config.name = \"Camp Buddy Scoutmaster Season\""),
        ("scene.rpy", b"", b"label start:\n    \"Test custom archive.\"\n"),
    ], layout.index_xor);
    data[25..33].copy_from_slice(format!("{:08x}", layout.header_xor).as_bytes());
    fs::write(custom.join("game/scripts.rpa"), data).unwrap();
    assert_eq!(detect_bundled_pack(&paths, &custom).unwrap().id, profile.id);
    let out = renpy_translator_core::pretranslate::extractor::extract_game_queue(&custom, true).unwrap();
    assert!(out.items.iter().any(|i| i.source == "Test custom archive."));

    // 8. 原版 Camp Buddy（非 Scoutmaster Season）不能误匹配
    let original_cb = make_game("Camp Buddy");
    fs::write(original_cb.join("CampBuddy.exe"), b"stub").unwrap();
    fs::write(original_cb.join("game").join("day01.rpyc"), b"rpyc").unwrap();
    assert_eq!(detect_bundled_pack(&paths, &original_cb), None);

    // 9. 已安装通用模式的 Union_Max 不应被自动预选覆盖
    let sys_font = default_font();
    let cfg = default_config(&paths).unwrap();
    install(&paths, &paths.backups, &union_by_folder, cfg, None, &sys_font, None).unwrap();
    let installed_state = inspect_installation(&paths, &union_by_folder).unwrap();
    assert_eq!(installed_state.pack, "custom");
    assert!(!installed_state.bundled);
    assert_eq!(installed_state.detected_pack_id, None);

    // 10. 未知内置包标识应拒绝安装
    assert_user_err(
        install(
            &paths,
            &paths.backups,
            &union_by_folder,
            default_config(&paths).unwrap(),
            Some("unknown-game"),
            &sys_font,
            None,
        ),
        "未找到内置专属译文",
    );
}

#[test]
fn visible_menu_and_tagged_text_survive_filters() {
    use renpy_translator_core::pretranslate::extractor::{extract_game_queue, import_queue_from_file};
    let tmp = TempDirGuard::new("visible");
    let root = tmp.path();
    fs::create_dir_all(root.join("game")).unwrap();
    fs::create_dir_all(root.join("renpy")).unwrap();
    fs::write(root.join("game/script.rpy"), r##"label start:
    "Read #1" # _("Ignore this.")
    menu:
        "YES":
            pass
        "NO":
            pass
screen demo():
    textbutton "OK"
    text "{color=#abc}Read{/color}"
    text "A_1"
"##).unwrap();
    let out = extract_game_queue(root, true).unwrap();
    let rows: Vec<_> = out.items.iter().map(|i| i.source.as_str()).collect();
    assert_eq!(rows, ["Read #1", "YES", "NO", "OK", "{color=#abc}Read{/color}"]);
    let file = root.join("in.txt");
    fs::write(&file, "{b}Read the story{/b}\n{color=#abc}Visit town{/color}\nVisit [city].").unwrap();
    assert_eq!(import_queue_from_file(&file).unwrap().len(), 3);
}
