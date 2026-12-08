use std::io;
use thiserror::Error;

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    /// 面向用户的中文诊断信息，原样透传给界面，不再套壳。
    #[error("{0}")]
    User(String),

    #[error(transparent)]
    Io(#[from] io::Error),

    #[error(transparent)]
    Http(#[from] reqwest::Error),

    #[error("{message}")]
    TranslationHttp {
        status: reqwest::StatusCode,
        message: String,
    },

    #[error("{0}")]
    TranslationResponse(String),

    #[error("{0}")]
    Other(String),
}

impl CoreError {
    pub fn user(message: impl Into<String>) -> Self {
        Self::User(message.into())
    }

    /// 面向用户的中文提示：自带中文诊断原样返回，系统英文异常按类型转换为中文说明。
    pub fn explain(&self) -> String {
        match self {
            CoreError::User(msg) | CoreError::TranslationResponse(msg) => msg.clone(),
            CoreError::TranslationHttp { message, .. } => message.clone(),
            CoreError::Http(err) => {
                if err.is_timeout() {
                    "请求超时，请稍后重试。".to_string()
                } else {
                    "网络请求失败，请检查网络与服务地址。".to_string()
                }
            }
            CoreError::Io(err) => match err.kind() {
                io::ErrorKind::PermissionDenied => {
                    "没有访问权限，请确认目录可写、文件未被占用。".to_string()
                }
                io::ErrorKind::NotFound => "文件或目录不存在，可能已被移动或删除。".to_string(),
                io::ErrorKind::InvalidInput => "路径或参数无效，请重新选择游戏目录。".to_string(),
                _ => {
                    let msg = err.to_string();
                    format!("文件读写失败，请确认游戏已关闭且目录可写。{}", technical(&msg))
                }
            },
            CoreError::Other(msg) => format!("操作失败，请重试。{}", technical(msg)),
        }
    }
}

fn technical(message: &str) -> String {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("（技术信息：{trimmed}）")
    }
}
