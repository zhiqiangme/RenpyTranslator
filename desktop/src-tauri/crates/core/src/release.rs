//! 管理器、独立更新器和发布自检共同使用的发行包检查。
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use crate::config::{self, AppPaths};
use crate::fs_guard::no_links;
use crate::install::{merge_bundled, sha256_hex_file};
use crate::{CoreError, CoreResult};

pub const INDEX: &str = "Resources/release-files.json";
pub type FileList = BTreeMap<String, String>;

/// 清单中的路径将用于安装目录写入，禁止相对跳转、盘符、别名和重复目标。
pub fn read_index(path: &Path) -> CoreResult<FileList> {
    no_links(path)?;
    let files: FileList = serde_json::from_slice(&fs::read(path)?)
        .map_err(|_| CoreError::user("发行文件清单 release-files.json 格式错误。"))?;
    let mut seen = HashSet::new();
    seen.insert(INDEX.to_lowercase());
    for (name, hash) in &files {
        if !(matches!(
            name.as_str(),
            "RenpyTranslator.exe" | "RenpyTranslator.Updater.exe"
        ) || name.starts_with("Resources/"))
            || name.contains(['\\', ':', '\0'])
            || name
                .split('/')
                .any(|s| s.is_empty() || s.ends_with(['.', ' ']))
            || !seen.insert(name.to_lowercase())
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(CoreError::user(format!(
                "发行文件清单包含无效路径或校验值：{name}"
            )));
        }
    }
    Ok(files)
}

fn check_tree(root: &Path, dir: &Path, files: &FileList) -> CoreResult<()> {
    for item in fs::read_dir(dir)? {
        let path = item?.path();
        no_links(&path)?;
        if path.is_dir() {
            check_tree(root, &path, files)?;
            continue;
        }
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if name != INDEX && !files.contains_key(&name) {
            return Err(CoreError::user(format!("更新包包含清单外文件：{name}")));
        }
    }
    Ok(())
}

pub fn verify(root: &Path, expected_version: &str) -> CoreResult<FileList> {
    verify_files(root, expected_version, true).map(|(files, _)| files)
}

/// 安装目录内可以有卸载器和个人文件，只有新下载的暂存目录需要严格拒绝清单外文件。
pub fn verify_installed(root: &Path, expected_version: &str) -> CoreResult<Vec<String>> {
    verify_files(root, expected_version, false).map(|(_, log)| log)
}

fn verify_files(
    root: &Path,
    expected_version: &str,
    staged: bool,
) -> CoreResult<(FileList, Vec<String>)> {
    let files = read_index(&root.join(INDEX))
        .map_err(|e| CoreError::user(format!("发行文件清单缺失或无效：{}", e.explain())))?;
    if staged {
        check_tree(root, root, &files)?;
    }
    for (name, hash) in &files {
        let path = root.join(name);
        no_links(&path)?;
        if !path.is_file() || !sha256_hex_file(&path)?.eq_ignore_ascii_case(hash) {
            return Err(CoreError::user(format!("发行文件缺失或校验失败：{name}")));
        }
    }

    let require = |name: &str| -> CoreResult<()> {
        if !files.contains_key(name) || root.join(name).metadata()?.len() == 0 {
            return Err(CoreError::user(format!("发行包缺少有效文件：{name}")));
        }
        Ok(())
    };
    for name in [
        "RenpyTranslator.exe",
        "RenpyTranslator.Updater.exe",
        "Resources/LICENSE",
        "Resources/game/zz_live_translator.rpy",
        "Resources/version.txt",
        "Resources/config.default.json",
        "Resources/local-models.json",
        "Resources/translations/packs.json",
        "Resources/skills/renpy-pretranslate/SKILL.md",
    ] {
        require(name)?;
    }
    let paths = &AppPaths {
        exe_dir: root.to_owned(),
        resources: root.join("Resources"),
        home: root.to_owned(),
        backups: root.join("backups"),
    };
    let version = fs::read_to_string(paths.resource_version_path())?;
    if crate::updates::parse_version(expected_version).is_none()
        || version.trim() != expected_version
    {
        return Err(CoreError::user(format!(
            "资源版本与发行版本 {expected_version} 不匹配。"
        )));
    }
    let default = config::default_config(paths)?;
    if default
        .get("use_magpie")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(CoreError::user("发行包中的默认配置未选择 Magpie。"));
    }
    crate::magpie::validate_base_url(&config::read_string(&default, "base_url")?)?;
    let mut log = vec![
        format!(
            "PASS {} files verified, version {expected_version}",
            files.len()
        ),
        "PASS Bundled default Magpie config".into(),
    ];
    for pack in crate::packs::load_bundled_packs(paths)? {
        require(&format!(
            "Resources/translations/{}/protected-names.json",
            pack.id
        ))?;
        for script in &pack.extra_scripts {
            require(&format!("Resources/game/{script}"))?;
        }
        let names = config::bundled_protected_names(paths, &pack.id)?;
        let (_, count) = merge_bundled(paths, &pack.id, &names)
            .map_err(|e| CoreError::user(format!("{}：{}", pack.name, e.explain())))?;
        log.push(format!(
            "PASS Bundled pack {} valid ({count} lines, {} protected names)",
            pack.id,
            names.len()
        ));
    }
    let catalog = crate::local_model::catalog::load_bundled_local_catalog_strict(
        &paths.bundled_local_models_path(),
    )?;
    log.push(format!(
        "PASS Local models catalog loaded ({} presets)",
        catalog.models.len()
    ));
    if crate::pretranslate::read_bundled_skill(paths)?
        .trim()
        .is_empty()
    {
        return Err(CoreError::user("发行包中的 SKILL.md 为空。"));
    }
    log.push("PASS Bundled pretranslate SKILL.md present".into());
    Ok((files, log))
}
