use crate::commands::AppState;
use renpy_translator_core::{
    CoreError, CoreResult,
    config::{self, AppPaths},
    fs_guard, install, pretranslate,
};
use serde::Serialize;
use std::{fs, path::Path};
use tauri::State;

#[derive(Serialize)]
pub struct LibraryEntry {
    title: String,
    root: String,
    pack: String,
    status: String,
    upgradable: bool,
}

fn history(paths: &AppPaths) -> CoreResult<Vec<String>> {
    if !paths.games_path().exists() {
        return Ok(Vec::new());
    }
    config::read_games_history(&paths.games_path())
}

#[tauri::command]
pub async fn game_library(state: State<'_, AppState>) -> Result<Vec<LibraryEntry>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut rows = Vec::new();
        for root in history(&paths)?.into_iter().rev() {
            let (pack, status, upgradable) =
                match install::inspect_installation(&paths, Path::new(&root)) {
                    Ok(s) => (s.pack, s.status, s.update_available),
                    Err(e) => (String::new(), e.explain(), false),
                };
            rows.push(LibraryEntry {
                title: pretranslate::extract_game_display_name(Path::new(&root)),
                root,
                pack,
                status,
                upgradable,
            });
        }
        Ok::<_, CoreError>(rows)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.explain())
}

#[tauri::command]
pub async fn upgrade_library_games(
    state: State<'_, AppState>,
    roots: Vec<String>,
) -> Result<Vec<String>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let history = history(&paths)?;
        let mut messages = Vec::new();
        for root in roots {
            let result = (|| {
                if !history.iter().any(|r| r.eq_ignore_ascii_case(&root)) {
                    return Err(CoreError::user("非历史游戏目录"));
                }
                let dir = Path::new(&root);
                let s = install::inspect_installation(&paths, dir)?;
                if !s.update_available {
                    return Ok("无需升级".to_string());
                }
                // 状态检查后配置仍可能被移动。批量升级只能写回实际读到的游戏配置。
                let (cfg, saved) = config::load_game_config_with_source(&paths, dir)?;
                if !saved {
                    return Err(CoreError::user("游戏配置缺失，请先恢复备份或重新配置。"));
                }
                let font = config::read_string(&cfg, "font")?;
                install::install(
                    &paths,
                    &paths.backups,
                    dir,
                    cfg,
                    s.bundled_pack_id.as_deref(),
                    &font,
                    s.custom_pack.then_some(s.custom_directory.as_str()),
                )?;
                Ok("升级成功".to_string())
            })();
            messages.push(format!(
                "{root} · {}",
                result.unwrap_or_else(|e| format!("未升级：{}", e.explain()))
            ));
        }
        Ok::<_, CoreError>(messages)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.explain())
}

#[tauri::command]
pub fn set_game_defaults(state: State<'_, AppState>, root: Option<String>) -> Result<(), String> {
    let paths = &state.paths;
    let target = paths.home.join("game-defaults.json");
    fs_guard::no_links(&target).map_err(|e| e.explain())?;
    if let Some(root) = root {
        let dir = config::validate_game_root(&root).map_err(|e| e.explain())?;
        let cfg = config::load_game_config(paths, &dir).map_err(|e| e.explain())?;
        fs_guard::write_json_object(&target, &config::shared_defaults(&cfg))
            .map_err(|e| e.explain())
    } else if target.exists() {
        fs::remove_file(target).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

#[tauri::command]
pub async fn reconnect_game_workspace(
    state: State<'_, AppState>,
    previous: String,
    root: String,
) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !history(&paths)?
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&previous))
        {
            return Err(CoreError::user("请选择历史目录。"));
        }
        pretranslate::reconnect_workspace(&paths, Path::new(&previous), Path::new(&root))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.explain())
}

#[tauri::command]
pub async fn apply_game_defaults(state: State<'_, AppState>, root: String) -> Result<(), String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dir = config::validate_game_root(&root)?;
        let file = paths.home.join("game-defaults.json");
        fs_guard::no_links(&file)?;
        if !file.is_file() {
            return Err(CoreError::user("请先保存一份新游戏默认设置。"));
        }
        let settings = config::shared_defaults(&fs_guard::read_json_object(&file)?);
        let mut cfg = config::load_game_config(&paths, &dir)?;
        if let Some(url) = settings.get("base_url").and_then(|v| v.as_str()) {
            // 沿用已有凭据绑定规则：跨端点时拒绝带入旧密钥。
            renpy_translator_core::api::set_api_credentials(&mut cfg, url, "", false)?;
        }
        cfg.extend(settings);
        install::save_config(&paths.backups, &dir, &cfg)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.explain())
}
