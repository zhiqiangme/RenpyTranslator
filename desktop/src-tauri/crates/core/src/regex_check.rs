use regex::Regex;
use serde_json::Value;

use crate::{CoreError, CoreResult};

/// 发行包不依赖 Python：限定为 Rust regex 与游戏内 Python re 都支持的基础正则子集。
pub fn validate_skip_pattern(pattern: &str) -> CoreResult<()> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut in_class = false;
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            i += 1;
            let escaped = chars[i];
            if escaped.is_ascii_alphanumeric() && !"dDsSwWbBAnrtfav".contains(escaped) {
                return Err(CoreError::user(
                    "跳过规则使用基础正则语法，不支持命名组、反向引用或扩展转义；请直接填写文字或使用字符类。",
                ));
            }
            i += 1;
            continue;
        }
        if ch == '[' {
            if in_class {
                return Err(CoreError::user(
                    "跳过规则不支持嵌套字符类，请转义字面量方括号。",
                ));
            }
            in_class = true;
        } else if ch == ']' {
            in_class = false;
        } else if !in_class && ch == '{' {
            let mut end = None;
            for (idx, &c) in chars.iter().enumerate().skip(i + 1) {
                if c == '}' {
                    end = Some(idx);
                    break;
                }
            }
            let valid_quantifier = end.is_some_and(|e| {
                let inner: String = chars[(i + 1)..e].iter().collect();
                is_valid_quantifier(&inner)
            });
            if !valid_quantifier {
                return Err(CoreError::user(
                    "跳过规则的次数限定请使用 {n}、{n,} 或 {n,m}；字面量花括号请转义。",
                ));
            }
            i = end.unwrap();
        } else if !in_class
            && ch == '('
            && i + 1 < chars.len()
            && chars[i + 1] == '?'
            && (i + 2 >= chars.len() || chars[i + 2] != ':')
        {
            return Err(CoreError::user(
                "跳过规则仅支持普通组和 (?:...) 非捕获组，不支持命名组、前后查找或内联选项。",
            ));
        }
        i += 1;
    }

    Regex::new(pattern).map_err(|_| CoreError::user("跳过规则包含无效的正则表达式。"))?;
    Ok(())
}

fn is_valid_quantifier(inner: &str) -> bool {
    let mut parts = inner.split(',');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(second) => {
            parts.next().is_none() && second.bytes().all(|b| b.is_ascii_digit())
        }
    }
}

/// 校验 JSON 字符串数组（保护人名 / 跳过规则）。
pub fn parse_string_array(text: &str, key: &str) -> CoreResult<Vec<String>> {
    let label = if key == "skip_patterns" {
        "跳过规则"
    } else {
        "保护人名"
    };
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(clean).map_err(|err| {
        CoreError::user(format!("{label} JSON 格式错误，第 {} 行。", err.line()))
    })?;
    let Some(array) = value.as_array() else {
        return Err(CoreError::user(format!("{label}必须是 JSON 字符串数组。")));
    };

    let mut items = Vec::with_capacity(array.len());
    for entry in array {
        let Some(s) = entry.as_str() else {
            return Err(CoreError::user(format!("{label}的每个元素必须是字符串。")));
        };
        if key == "skip_patterns" {
            validate_skip_pattern(s)?;
        }
        items.push(s.to_string());
    }
    Ok(items)
}
