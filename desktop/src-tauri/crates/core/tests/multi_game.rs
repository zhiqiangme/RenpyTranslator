use renpy_translator_core::{
    config::{self, AppPaths},
    install, packs, pretranslate,
};
use serde_json::json;
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> (Fixture, AppPaths, PathBuf) {
    let root = std::env::temp_dir().join(format!("renpy-multigame-{}", uuid::Uuid::new_v4()));
    let app = AppPaths {
        home: root.join("home"),
        backups: root.join("backups"),
        resources: root.join("resources"),
        exe_dir: root.clone(),
    };
    let original = AppPaths::detect();
    for dir in [
        &app.home,
        &app.resources.join("game"),
        &app.resources.join("translations"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }
    for file in ["config.default.json", "game/zz_live_translator.rpy"] {
        fs::copy(original.resources.join(file), app.resources.join(file)).unwrap();
    }
    fs::write(app.resources.join("version.txt"), "1.0.0").unwrap();
    for (id, name) in [("first", "Makoa"), ("second", "Aiden")] {
        let pack = app.bundled_pack_dir(id);
        fs::create_dir(&pack).unwrap();
        fs::write(pack.join("protected-names.json"), json!([name]).to_string()).unwrap();
        fs::write(
            pack.join("part.jsonl"),
            json!({"source":"OK","translation":"确定"}).to_string(),
        )
        .unwrap();
        fs::write(
            app.bundled_game_script(&format!("zz_live_translator_{id}.rpy")),
            "# fixture",
        )
        .unwrap();
    }
    let game = root.join("unknown");
    fs::create_dir_all(game.join("game")).unwrap();
    fs::create_dir_all(game.join("renpy")).unwrap();
    (Fixture(root), app, game)
}
fn manifest(app: &AppPaths, extra: bool) {
    let first_scripts = if extra {
        vec!["zz_live_translator_first.rpy"]
    } else {
        vec![]
    };
    fs::write(app.bundled_packs_manifest_path(),json!({"schema_version":1,"packs":[
        {"id":"first","name":"第一部","extra_scripts":first_scripts,"detect":{"name_phrases":["第一部"],"script_stems":["shared","shared2"]}},
        {"id":"second","name":"第二部","extra_scripts":["zz_live_translator_second.rpy"],"detect":{"name_phrases":["第二部"],"script_stems":["shared","shared2","scene3"]}}
    ]}).to_string()).unwrap();
}
#[test]
fn repair_filters_malformed_font_lists_and_preserves_unrelated_options() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let mut cfg = config::default_config(&app).unwrap();
    cfg.insert("font_replacements".into(), json!(null));
    cfg.insert("font_keep_patterns".into(), json!([1, "icon", null, ""]));
    cfg.insert("other".into(), json!({"keep": true}));
    install::install(&app, &app.backups, &game, cfg, Some("first"), "", None).unwrap();
    let path = game.join("game/live_translator/config.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(saved.get("font_replacements").is_none());
    assert_eq!(saved["font_keep_patterns"], json!(["icon"]));
    assert_eq!(saved["other"], json!({"keep": true}));
    saved["pack_protected_names"] = json!(null);
    saved["protected_names"] = json!([]);
    fs::write(path, saved.to_string()).unwrap();
    assert_eq!(config::load_game_config(&app, &game).unwrap()["protected_names"], json!(["Makoa"]));
}

#[test]
fn damaged_config_allows_recovery_without_loading_defaults_or_another_game() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let cfg = config::default_config(&app).unwrap();
    install::install(&app, &app.backups, &game, cfg.clone(), Some("first"), "", None).unwrap();
    let path = game.join("game/live_translator/config.json");
    let original = fs::read(&path).unwrap();
    install::save_config(&app.backups, &game, &cfg).unwrap();
    let backups = || install::list_backups(&app.backups, &game).unwrap();
    let valid = backups().into_iter().find(|b| b.files.iter().any(|f| f.ends_with("config.json"))).unwrap();
    for broken in [b"{".as_slice(), b"[]", b"\xff"] {
        fs::write(&path, broken).unwrap();
        let state = install::inspect_installation(&app, &game).unwrap();
        assert!(state.installed && state.config_corrupt && !state.update_available);
        assert!(config::load_game_config(&app, &game).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken);
    }
    let other = app.home.join("other");
    fs::create_dir_all(other.join("game")).unwrap();
    fs::create_dir_all(other.join("renpy")).unwrap();
    assert!(install::restore_backup(&app.backups, &other, &valid.id).is_err());
    install::restore_backup(&app.backups, &game, &valid.id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!install::inspect_installation(&app, &game).unwrap().config_corrupt);
    let bad = backups().into_iter().find(|b|
        fs::read(app.backups.join(&b.id).join("live_translator/config.json")).ok().as_deref() == Some(b"\xff")
    ).unwrap();
    assert!(install::restore_backup(&app.backups, &game, &bad.id).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);

    assert!(install::reset_damaged_config(&app, &game).is_err());
    fs::write(app.home.join("game-defaults.json"), r#"{"model":"group/test"}"#).unwrap();
    fs::write(&path, "bad").unwrap();
    let cache = path.with_file_name("cache.jsonl");
    fs::write(&cache, "keep").unwrap();
    install::reset_damaged_config(&app, &game).unwrap();
    let reset = config::load_game_config(&app, &game).unwrap();
    assert_eq!(reset["model"], "");
    assert_eq!(reset["protected_names"], json!(["Makoa"]));
    assert_eq!(fs::read_to_string(cache).unwrap(), "keep");
    assert!(backups().iter().any(|b|
        fs::read(app.backups.join(&b.id).join("live_translator/config.json")).ok().as_deref() == Some(b"bad")
    ));

    fs::write(&path, b"{").unwrap();
    install::uninstall(&app.backups, &game, false).unwrap();
    let state = install::inspect_installation(&app, &game).unwrap();
    assert!(state.config_corrupt && !state.installed);
    assert_eq!(fs::read(&path).unwrap(), b"{");
}

#[test]
fn missing_installed_config_never_inherits_new_game_routing() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let template = json!({"use_magpie":true,"model":"group/test","base_url":"http://127.0.0.1:7777/v1"});
    fs::write(app.home.join("game-defaults.json"), template.to_string()).unwrap();
    let fresh = config::load_game_config(&app, &game).unwrap();
    assert_eq!(fresh["model"], "group/test");
    let cfg = config::default_config(&app).unwrap();
    install::install(&app, &app.backups, &game, cfg.clone(), Some("first"), "", None).unwrap();
    manifest(&app, false);
    let inspect = || install::inspect_installation(&app, &game).unwrap();
    assert!(inspect().update_available);
    let dir = config::game_data_dir(&game).unwrap();
    fs::remove_file(dir.join("config.json")).unwrap();
    let state = inspect();
    assert!(state.config_missing && !state.update_available);
    assert_eq!(state.bundled_pack_id.as_deref(), Some("first"));
    assert!(state.status.contains("需要修复") && !state.status.contains("文件完整"));
    for path in [dir.join("installation.json"), game.join("game/zz_live_translator.rpy")] {
        let (loaded, saved) = config::load_game_config_with_source(&app, &game).unwrap();
        assert!(!saved && inspect().config_missing);
        assert_eq!(loaded["model"], "");
        assert_eq!(loaded["base_url"], cfg["base_url"]);
        assert!(!dir.join("config.json").exists());
        fs::remove_file(path).unwrap();
    }
    fs::write(game.join("game/zz_live_translator.rpyc"), "compiled").unwrap();
    assert!(inspect().config_missing);
    assert_eq!(config::load_game_config(&app, &game).unwrap()["model"], "");
}

#[test]
fn validate_format_like_the_preview_and_game() {
    let cases: Vec<(String, String, bool)> = serde_json::from_str(include_str!(
        "../../../../../tools/translation-format-cases.json"
    )).unwrap();
    for (source, translation, valid) in cases {
        let errors = pretranslate::parser::validate_entry(&source, &translation, &[]);
        assert_eq!(!errors.iter().any(|w| w.severity == "error"), valid, "{source} → {translation}");
        assert_eq!(pretranslate::parser::ensure_translation(&source, &translation, &[]).is_ok(), valid);
    }
}

#[test]
fn bundled_translations_pass_the_runtime_format_contract() {
    let paths = AppPaths::detect();
    for pack in packs::load_bundled_packs(&paths).unwrap() {
        let (_, count) = install::merge_translations(&paths.bundled_pack_dir(&pack.id), true)
            .unwrap_or_else(|err| panic!("{}: {}", pack.id, err.explain()));
        assert!(count > 0);
    }
}

#[test]
fn invalid_placeholders_cannot_reach_the_game_or_hide_untranslated_rows() {
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let cfg = config::default_config(&app).unwrap();
    let pack = app.home.join("custom");
    fs::create_dir_all(&pack).unwrap();
    let source = "A normal line.";
    let translation = "测试 [review_missing_name]";
    let row = json!({"source":source,"translation":translation}).to_string();
    fs::write(pack.join("file.jsonl"), &row).unwrap();
    let result = install::install(&app, &app.backups, &game, cfg.clone(), None, "", Some(pack.to_str().unwrap()));
    assert!(result.unwrap_err().explain().contains("变量"));
    assert!(!game.join("game/zz_live_translator.rpy").exists());
    let data = config::game_data_dir(&game).unwrap();
    fs::create_dir_all(&data).unwrap();
    for file in ["cache.jsonl", "pretranslated.jsonl"] {
        fs::write(data.join(file), &row).unwrap();
    }
    fs::write(game.join("game/script.rpy"), format!("label start:\n    \"{source}\"\n")).unwrap();
    let session = pretranslate::extract_and_save_session(&app, &game, &cfg, false, 50).unwrap();
    assert_eq!(session.total_items, 1);
    let preview = pretranslate::preview_import_text(&app, &game, &cfg, 0, &row).unwrap();
    assert_eq!(preview.error_count, 1);
    let change = serde_json::from_value(json!({
        "source":source, "translation":translation, "draft_revision":""
    })).unwrap();
    assert!(pretranslate::commit_checked_draft(&app, &game, &cfg, &[change], &session.queue_id).is_err());
    let ws = pretranslate::workspace_dir_for_game(&app, &game).unwrap();
    assert!(!ws.join("draft.jsonl").exists());
}

#[test]
fn saved_empty_model_is_distinct_from_a_new_game() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let (mut config, saved) = config::load_game_config_with_source(&app, &game).unwrap();
    assert!(!saved);
    config.insert("use_magpie".into(), json!(true));
    config.insert("model".into(), json!(""));
    config.insert("base_url".into(), json!("http://127.0.0.1:7777/v1"));
    let dir = config::game_data_dir(&game).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    let (loaded, saved) = config::load_game_config_with_source(&app, &game).unwrap();
    assert!(saved);
    assert_eq!(loaded["model"], "");
    assert_eq!(loaded["base_url"], "http://127.0.0.1:7777/v1");
}

#[test]
fn switching_retires_only_owned_scripts_and_old_pack_names() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let foreign = game.join("game/zz_live_translator_second.rpy");
    fs::write(&foreign, "# other project's script").unwrap();
    let cfg = |id: Option<&str>| {
        let mut cfg = config::load_game_config(&app, &game).unwrap();
        if !cfg["protected_names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "UserHero")
        {
            cfg["protected_names"]
                .as_array_mut()
                .unwrap()
                .push(json!("UserHero"));
        }
        install::install(
            &app,
            &app.backups,
            &game,
            cfg,
            id,
            &config::default_font(),
            None,
        )
    };
    cfg(Some("first")).unwrap();
    assert_eq!(
        fs::read_to_string(&foreign).unwrap(),
        "# other project's script"
    );
    manifest(&app, false);
    assert!(
        install::inspect_installation(&app, &game)
            .unwrap()
            .update_available
    );
    cfg(Some("first")).unwrap();
    assert!(!game.join("game/zz_live_translator_first.rpy").exists());
    assert!(
        !install::inspect_installation(&app, &game)
            .unwrap()
            .update_available
    );
    cfg(None).unwrap();
    assert!(cfg(Some("second")).unwrap_err().explain().contains("同名"));
    fs::remove_file(&foreign).unwrap();
    let compiled = foreign.with_extension("rpyc");
    fs::write(&compiled, "foreign bytecode").unwrap();
    assert!(cfg(Some("second")).is_err());
    assert_eq!(fs::read(&compiled).unwrap(), b"foreign bytecode");
    fs::remove_file(compiled).unwrap();
    cfg(Some("second")).unwrap();
    assert_eq!(
        config::load_game_config(&app, &game).unwrap()["protected_names"],
        json!(["UserHero", "Aiden"])
    );
    fs::write(
        app.bundled_pack_dir("first").join("part.jsonl"),
        json!({"source":"OK","translation":"好的"}).to_string(),
    )
    .unwrap();
    assert!(
        !install::inspect_installation(&app, &game)
            .unwrap()
            .update_available
    );
    fs::write(
        app.bundled_pack_dir("second").join("part.jsonl"),
        json!({"source":"Hello Aiden","translation":"你好"}).to_string(),
    )
    .unwrap();
    assert!(cfg(Some("second")).unwrap_err().explain().contains("Aiden"));
}
#[test]
fn unicode_titles_ambiguous_scripts_and_shared_defaults() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    fs::write(
        game.join("game/options.rpy"),
        "define config.name = _(\"第一部\")",
    )
    .unwrap();
    assert_eq!(packs::display_title(&game).as_deref(), Some("第一部"));
    assert_eq!(packs::detect_bundled_pack(&app, &game).unwrap().id, "first");
    assert_eq!(
        config::load_game_config(&app, &game).unwrap()["protected_names"],
        json!(["Makoa"])
    );
    fs::create_dir_all(game.join("game/live_translator")).unwrap();
    fs::write(
        game.join("game/script.rpy"),
        "label start:\n    \"Hello Makoa!\"\n",
    )
    .unwrap();
    fs::write(
        game.join("game/live_translator/cache.jsonl"),
        json!({"source":"Hello Makoa!","translation":"你好！"}).to_string(),
    )
    .unwrap();
    let cfg = config::load_game_config(&app, &game).unwrap();
    let session = pretranslate::extract_and_save_session(&app, &game, &cfg, false, 50).unwrap();
    assert_eq!(
        session.total_items, 1,
        "漏译角色名的缓存应该重新进入待译队列"
    );
    let template=config::shared_defaults(&serde_json::from_value(json!({"model":"fixture","api_key":"dummy","protected_names":["Aiden"],"font":"private.ttf"})).unwrap());
    assert_eq!(
        template,
        serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(
            json!({"model":"fixture","use_magpie":false})
        )
        .unwrap()
    );
    for name in ["shared", "shared2", "scene3"] {
        fs::write(game.join(format!("game/{name}.rpyc")), []).unwrap();
    }
    assert!(packs::detect_bundled_pack(&app, &game).is_none());
}
#[test]
fn pack_detection_counts_distinct_packs_and_stops_on_ambiguity() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let root = game.with_file_name("第一部");
    fs::rename(game, &root).unwrap();

    // 同一个游戏的多个启动文件只算一次命中。不同游戏同时命中时不能回退到目录名。
    fs::write(root.join("第二部.py"), []).unwrap();
    fs::write(root.join("第二部.sh"), []).unwrap();
    assert_eq!(packs::detect_bundled_pack(&app, &root).unwrap().id, "second");
    fs::write(root.join("第一部.py"), []).unwrap();
    assert!(packs::detect_bundled_pack(&app, &root).is_none());

    // 更高优先级的脚本特征可以消除启动文件的歧义。
    for name in ["shared", "scene3"] {
        fs::write(root.join(format!("game/{name}.rpy")), []).unwrap();
    }
    assert_eq!(packs::detect_bundled_pack(&app, &root).unwrap().id, "second");
}

#[test]
fn moved_workspace_keeps_original_and_refuses_overwrite() {
    let (_tmp, app, game) = fixture();
    manifest(&app, true);
    let old = game.with_file_name("previous");
    fs::rename(&game, &old).unwrap();
    fs::write(
        old.join("game/script.rpy"),
        "label start:\n    \"Hello there!\"\n",
    )
    .unwrap();
    let cfg = config::load_game_config(&app, &old).unwrap();
    pretranslate::extract_and_save_session(&app, &old, &cfg, true, 50).unwrap();
    pretranslate::commit_draft_entries(
        &app,
        &old,
        &cfg,
        &[pretranslate::DraftEntryInput {
            source: "Hello there!".into(),
            translation: "你好！".into(),
        }],
    )
    .unwrap();
    let old_ws = pretranslate::workspace_dir_for_game(&app, &old).unwrap();
    fs::rename(&old, &game).unwrap();
    pretranslate::reconnect_workspace(&app, &old, &game).unwrap();
    let new_ws = pretranslate::workspace_dir_for_game(&app, &game).unwrap();
    assert_eq!(
        fs::read(old_ws.join("draft.jsonl")).unwrap(),
        fs::read(new_ws.join("draft.jsonl")).unwrap()
    );
    assert!(pretranslate::reconnect_workspace(&app, &old, &game).is_err());
}

/// Set RENPY_TEST_GAME and RENPY_TEST_PACK (or "-" for an unknown title). Never installs into the game.
#[test]
#[ignore = "requires a supplied Ren'Py game directory"]
fn inspect_real_game_read_only() {
    let root = PathBuf::from(std::env::var("RENPY_TEST_GAME").unwrap());
    let expected = std::env::var("RENPY_TEST_PACK").unwrap();
    let paths = AppPaths::detect();
    let identified = packs::identify_bundled_pack(&paths, &root);
    let (pack, evidence) = identified
        .map(|(p, e)| (p.id, e))
        .unwrap_or(("-".into(), String::new()));
    assert_eq!(pack, expected);
    if let Ok(reference) = std::env::var("RENPY_TEST_SOURCE_REFERENCE") {
        let profile = packs::find_bundled_pack(&paths, &expected).unwrap();
        let mut verified = 0;
        for file in fs::read_dir(root.join("game"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
        {
            if file.extension().and_then(|s| s.to_str()) != Some("rpa") {
                continue;
            }
            let scan = pretranslate::rpa::read_rpa_scripts_with_layout(
                &file,
                &profile.extraction.archive_layouts,
            )
            .unwrap();
            if scan.rpy_files.is_empty() {
                continue;
            }
            println!(
                "{}: {} plaintext scripts",
                file.file_name().unwrap().to_string_lossy(),
                scan.rpy_files.len()
            );
            for script in scan.rpy_files {
                let original =
                    fs::read_to_string(PathBuf::from(&reference).join(&script.relative_path))
                        .unwrap();
                assert!(
                    script.content == original.trim_start_matches('\u{feff}'),
                    "{}",
                    script.relative_path
                );
                verified += 1;
            }
        }
        assert_eq!(
            verified,
            std::env::var("RENPY_TEST_REFERENCE_COUNT")
                .unwrap()
                .parse::<usize>()
                .unwrap()
        );
    }
    let title = pretranslate::extract_game_display_name(&root);
    if expected != "-" {
        assert!(packs::display_title(&root).is_some());
    }
    let queue = pretranslate::extractor::extract_game_queue(&root, true).unwrap();
    if let Ok(min) = std::env::var("RENPY_TEST_MIN_SOURCES") {
        assert!(queue.items.len() >= min.parse::<usize>().unwrap());
        assert!(
            queue.stats.warnings.is_empty(),
            "{:?}",
            queue.stats.warnings
        );
    }
    if let Ok(n) = std::env::var("RENPY_TEST_COMPILED") {
        assert_eq!(queue.stats.compiled_read, n.parse::<usize>().unwrap());
    }
    // Optional local comparison with a separate extractor. Export only source fingerprints, never game text.
    if let Ok(path) = std::env::var("RENPY_TEST_FINGERPRINTS") {
        use sha2::{Digest, Sha256};
        let rows: Vec<_> = queue
            .items
            .iter()
            .map(|q| {
                (
                    hex::encode(Sha256::digest(q.source.as_bytes())),
                    &q.file,
                    q.line,
                    &q.kind,
                )
            })
            .collect();
        fs::write(path, serde_json::to_vec(&rows).unwrap()).unwrap();
    }
    println!(
        "plain disk={}, archive={}, compiled_read={}, compiled_failed={}, compiled_texts={}",
        queue.stats.disk_rpy_files,
        queue.stats.rpa_rpy_files,
        queue.stats.compiled_read,
        queue.stats.compiled_failed,
        queue.stats.compiled_texts
    );
    println!(
        "{title} | {pack} | {evidence} | {} sources | {}",
        queue.items.len(),
        queue.stats.warnings.join(" / ")
    );
}

#[test]
fn corrupt_drafts_never_get_rewritten() {
    let (_tmp, app, game) = fixture();
    let cfg = config::default_config(&app).unwrap();
    let ws = pretranslate::workspace_dir_for_game(&app, &game).unwrap();
    fs::create_dir_all(&ws).unwrap();
    let path = ws.join("draft.jsonl");
    let row = r#"{"source":"Hello","translation":"你好"}"#;
    for bad in ["{", r#"{"source":"Hello2","translation":null}"#, row, "{}"] {
        let original = format!("{row}\n{bad}\n");
        fs::write(&path, &original).unwrap();
        let err = pretranslate::commit_draft_entries(&app, &game, &cfg, &[pretranslate::DraftEntryInput {
            source: "Next".into(), translation: "下一个".into(),
        }]).unwrap_err();
        assert!(err.explain().contains("第 2 行"));
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    }
}

#[test]
fn retained_drafts_can_move_and_exports_stay_independent() {
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let cfg = config::default_config(&app).unwrap();
    pretranslate::extract_and_save_session(&app, &game, &cfg, true, 50).unwrap();
    pretranslate::commit_draft_entries(&app, &game, &cfg, &[pretranslate::DraftEntryInput {
        source: "Hello".into(), translation: "你好".into(),
    }]).unwrap();
    pretranslate::reset_session(&app, &game, false).unwrap();
    let current = game.with_file_name("relocated");
    fs::rename(&game, &current).unwrap();
    fs::create_dir_all(pretranslate::workspace_dir_for_game(&app, &current).unwrap()).unwrap();
    pretranslate::reconnect_workspace(&app, &game, &current).unwrap();
    assert!(pretranslate::reconnect_workspace(&app, &game, &current).is_err());
    let mut opts = pretranslate::export::ExportPackOptions {
        custom_output_dir: Some(app.home.join("packs").to_string_lossy().into()),
        merge_existing_pretranslated: false, merge_existing_cache: false,
    };
    let first = pretranslate::export_standalone_pack(&app, &current, &opts).unwrap();
    let second = pretranslate::export_standalone_pack(&app, &current, &opts).unwrap();
    assert_ne!(first.output_dir, second.output_dir);
    for dir in [&first.output_dir, &second.output_dir] {
        assert_eq!(install::merge_translations(std::path::Path::new(dir), true).unwrap().1, 1);
    }
    opts.custom_output_dir = Some(first.output_dir);
    assert!(pretranslate::export_standalone_pack(&app, &current, &opts).is_err());
}

#[test]
fn numbered_replies_and_commits_stay_bound_to_their_queue() {
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let cfg = config::default_config(&app).unwrap();
    let file = app.home.join("source.txt");
    fs::write(&file, "First sentence.\nSecond sentence.\nThird sentence.").unwrap();
    let first = pretranslate::import_queue_file_into_session(&app, &game, &cfg, &file, 50).unwrap();
    let rows = [pretranslate::DraftChange {
        entry: pretranslate::DraftEntryInput { source: "First sentence.".into(), translation: "第一句。".into() },
        draft_revision: String::new(),
    }];
    pretranslate::commit_checked_draft(&app, &game, &cfg, &rows, &first.queue_id).unwrap();
    let prompt = pretranslate::build_prompt_for_chunk(&app, &game, &cfg, 0, None, true).unwrap();
    assert!(prompt.contains(&first.queue_id));
    assert!(!prompt.contains("First sentence."));
    let reply = json!({"queue_id":first.queue_id,"translations":{"2":"第二句。","3":"第三句。"}}).to_string();
    let preview = |text: &str| pretranslate::preview_import_text(&app, &game, &cfg, 0, text);
    let parsed = preview(&reply).unwrap();
    assert!(parsed.format_note.is_empty() && parsed.missing_indices.is_empty());
    let legacy = preview(r#"{"1":"另一句。"}"#).unwrap();
    assert!(!legacy.format_note.is_empty());
    assert_eq!(legacy.overwrite_count, 1);
    fs::write(&file, "Choose a city.\nSelect a time.\nFinish now.").unwrap();
    let next = pretranslate::import_queue_file_into_session(&app, &game, &cfg, &file, 50).unwrap();
    assert_ne!(first.queue_id, next.queue_id);
    assert!(preview(&reply).is_err());
    assert!(pretranslate::commit_checked_draft(&app, &game, &cfg, &rows, &first.queue_id).is_err());
}

#[test]
fn preview_only_overwrites_the_reviewed_version_of_each_draft() {
    use pretranslate::{DraftChange, DraftEntryInput};
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let cfg = config::default_config(&app).unwrap();
    let file = app.home.join("queue.txt");
    fs::write(&file, "First sentence.\nSecond sentence.\nThird sentence.").unwrap();
    let session = pretranslate::import_queue_file_into_session(&app, &game, &cfg, &file, 50).unwrap();
    let ws = pretranslate::workspace_dir_for_game(&app, &game).unwrap();
    let preview = || {
        let reply = r#"{"1":"第一句。","2":"第二句。"}"#;
        let p = pretranslate::preview_import_text(&app, &game, &cfg, 0, reply).unwrap();
        let changes = p.entries.into_iter().map(|row| {
            serde_json::from_value::<DraftChange>(serde_json::to_value(row).unwrap()).unwrap()
        }).collect::<Vec<_>>();
        (p.overwrite_count, changes)
    };
    let commit = |rows: &[DraftChange]| {
        pretranslate::commit_checked_draft(&app, &game, &cfg, rows, &session.queue_id)
    };
    let (count, stale) = preview();
    assert_eq!(count, 0);
    let edit = |translation: &str| {
        let item = &pretranslate::get_chunk_detail(&app, &game, &cfg, 0).unwrap().items[1];
        commit(&[DraftChange {
            entry: DraftEntryInput { source: item.item.source.clone(), translation: translation.into() },
            draft_revision: item.draft_revision.clone(),
        }]).unwrap();
    };
    edit("人工修订");
    let path = ws.join("draft.jsonl");
    let before = fs::read(&path).unwrap();
    assert!(commit(&stale).unwrap_err().explain().contains("草稿已变更"));
    assert_eq!(fs::read(&path).unwrap(), before);
    let (count, stale) = preview();
    assert_eq!(count, 1);
    edit("再次修订");
    assert!(commit(&stale).is_err());
    let (_, fresh) = preview();
    let mut draft = pretranslate::load_draft_map(&ws).unwrap();
    draft.insert("Third sentence.".into(), "独立修订".into());
    pretranslate::save_draft_map(&ws, &draft, &[]).unwrap();
    commit(&fresh).unwrap();
    let saved = pretranslate::load_draft_map(&ws).unwrap();
    assert_eq!(saved["Second sentence."], "第二句。");
    assert_eq!(saved["Third sentence."], "独立修订");
    assert!(!fs::read_to_string(&path).unwrap().contains("draft_revision"));
}

#[test]
fn validation_and_install_agree_on_custom_and_player_names() {
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let dir = app.home.join("custom");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("part.jsonl"), r#"{"source":"Hello Eve!","translation":"你好！"}"#).unwrap();
    for player in [false, true] {
        let mut cfg = config::default_config(&app).unwrap();
        cfg.insert("protected_names".into(), if player {json!(["Eve"])} else {json!([])});
        fs::write(dir.join("protected-names.json"), if player {"[]"} else {r#"["Eve"]"#}).unwrap();
        let check = install::validate_pack_for_game(&app, Some(&game), cfg.clone(), None, Some(&dir)).unwrap_err();
        assert!(check.explain().contains("part.jsonl:1"));
        let result = install::install(&app, &app.backups, &game, cfg, None, "", Some(&dir.to_string_lossy()));
        assert_eq!(result.unwrap_err().explain(), check.explain());
        assert!(!game.join("game/zz_live_translator.rpy").exists());
    }
}

#[test]
fn upgrading_replaces_legacy_font_before_cleanup() {
    let (_tmp, app, game) = fixture();
    manifest(&app, false);
    let legacy = game.join("game").join(config::LEGACY_BUNDLED_FONT);
    for path in [config::LEGACY_BUNDLED_FONT.to_string(), legacy.to_string_lossy().to_string()] {
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(&legacy, "old font").unwrap();
        let cfg = config::default_config(&app).unwrap();
        install::install(&app, &app.backups, &game, cfg, None, &path, None).unwrap();
        let saved = config::load_game_config(&app, &game).unwrap();
        assert_eq!(saved["font"], config::default_font());
        assert!(std::path::Path::new(saved["font"].as_str().unwrap()).is_file());
        assert!(!legacy.exists());
    }
}
