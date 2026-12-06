//! 错误类型

use std::fmt;

#[derive(Debug)]
pub enum Error {
    /// 配置缺失/非法
    Config(String),
    /// 网络 IO
    Io(std::io::Error),
    /// JSON 编解码
    Json(serde_json::Error),
    /// RSA / token 生成
    Token(String),
    /// 数据库
    Db(String),
    /// 协议层错误（握手失败、包格式非法等）
    Protocol(String),
    /// 业务层：ID 不存在、超授权上限等
    Business(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Config(s) => write!(f, "配置错误: {s}"),
            Error::Io(e) => write!(f, "IO 错误: {e}"),
            Error::Json(e) => write!(f, "JSON 错误: {e}"),
            Error::Token(s) => write!(f, "Token 错误: {s}"),
            Error::Db(s) => write!(f, "数据库错误: {s}"),
            Error::Protocol(s) => write!(f, "协议错误: {s}"),
            Error::Business(s) => write!(f, "业务错误: {s}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}

impl From<Box<dyn std::error::Error + Send + Sync>> for Error {
    fn from(e: Box<dyn std::error::Error + Send + Sync>) -> Self {
        Error::Token(e.to_string())
    }
}
