//! 配置
//!
//! 读取顺序（后者覆盖前者）：
//!   1. 内置默认值（与原版 `run.bat` 参数一致）
//!   2. `config.json`（本程序目录，同原版 `Sys.json` 的角色）
//!   3. 环境变量 `DNF_ROBOT_*`
//!   4. 命令行参数
//!
//! 兼容原版两个配置文件：
//!   - `userAuth.json` → `{"user":{"key":"...","max":1000}}`
//!   - `useronline-10011.cfg` → `InnerIP/RobotIP/RobotPort/Key`（插件侧配置，这里只读不写）

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// lls 通信加密模式（算法见 Obsidian `09-lls加密逆向`）
///
/// 真实 `df_game_r` 要求完整 lls 握手（CHANNELINFO 取密钥 → AES-ECB 登录帧），
/// 而模拟游戏服（单纯监听 10011 的脚本）不会下发 CHANNELINFO。
/// 因此默认 `Auto`：优先 lls，拿不到就回退，两种目标都能跑。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum LlsMode {
    /// 自动（默认）：优先 lls 握手，读不到 CHANNELINFO 时回退旧的明文登录
    #[default]
    Auto,
    /// 强制：必须完成 lls 握手，否则报错（真实 df_game_r 联调推荐，便于发现问题）
    Force,
    /// 关闭：完全走旧的明文流程（兼容模拟游戏服 / 排查对照）
    Off,
}

impl LlsMode {
    /// 从字符串解析（大小写不敏感），供环境变量用
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "AUTO" => Some(LlsMode::Auto),
            "FORCE" | "ON" | "TRUE" | "1" => Some(LlsMode::Force),
            "OFF" | "FALSE" | "0" | "NONE" => Some(LlsMode::Off),
            _ => None,
        }
    }

    /// 是否要尝试 lls 握手
    pub fn tries_handshake(self) -> bool {
        !matches!(self, LlsMode::Off)
    }

    /// 失败时是否必须报错（而不是回退）
    pub fn is_strict(self) -> bool {
        matches!(self, LlsMode::Force)
    }
}

/// 全局配置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// HTTP 管理面端口（原版 3100），**需要等 proxy 接入后才监听**
    pub http_port: u16,
    /// TCP 指令面端口（原版 3101），同样等 proxy 接入
    pub tcp_port: u16,
    /// 代理通道端口（原版 3102），启动立即监听
    pub proxy_port: u16,
    /// ★ 插件通道端口（本实现新增，默认 3103）
    ///
    /// 游戏服内的 `libantisvrinline.so` 插件会按
    /// `useronline-<频道端口>.cfg` 里的 `RobotIP`/`RobotPort`
    /// **主动连过来**。把该 cfg 的 `RobotPort` 指到这里，
    /// 就能让服务端自己造假人（摆摊/选角/进图都不走 LLS）。
    ///
    /// 之所以不复用 3101：3101 现在收的是管理端的 `GetLongCode`，
    /// 插件也连进来的话两种角色无法区分。独立端口零歧义。
    pub plugin_port: u16,
    /// 是否启用插件通道（false = 完全不监听，只用 LLS 模拟）
    pub plugin_enabled: bool,
    /// ★ 新注册的假人是否**默认**走插件通道
    ///
    /// false（默认）= 仍走 LLS 模拟，插件通道只服务被显式标记的假人。
    ///   这样在插件通道尚未验证前，现有行为完全不变，零风险。
    /// true = 新假人默认交给插件；`client.rs` 那条路只服务被显式改回的假人。
    ///
    /// 单个假人可用 HTTP `msgType=11` 随时在两条路之间切换。
    pub plugin_default: bool,
    /// 通讯密钥，必须与管理端 `Sys.json::RobotKey` 一致
    pub key: String,
    /// 授权上限，替代原版 `userAuth.json::user.max`
    pub max_robots: usize,
    /// 私钥路径（相对本程序目录或绝对路径）
    pub key_file: PathBuf,
    /// 游戏频道端口（假人连接的 df_game_r 端口）
    pub channel_port: u16,
    /// 游戏频道地址（真实 df_game_r 通常为 127.0.0.1 或 <OLD_SERVER_IP>）
    pub channel_host: String,
    /// 游戏频道**源地址**（本地 bind 用）。
    ///
    /// # 为什么需要它（实测结论）
    ///
    /// `df_game_r` 对假人连接做**源 IP 校验**：只接受来自 `InnerIP`（默认 <ROBOT_BIND_IP>）的连接。
    /// 实测证明：
    /// - 不 bind（源 IP = 127.0.0.1）→ game 完成 TCP 握手后**立即发 FIN**，recv 0 字节
    /// - bind <ROBOT_BIND_IP> → game 正常响应 450 字节，连接保持
    ///
    /// 原版做法是让 `proxyserver` 做源 IP 伪装（多一跳转发）。
    /// 本实现改为**直接 bind 源地址**，从而完全跳过 proxyserver。
    ///
    /// 为空 = 不绑定（用系统默认路由选源地址）。
    pub channel_bind_ip: String,
    /// 是否在 proxy 尚未连接时也监听 3100/3101（调试用；原版为 false）
    pub allow_early_http: bool,
    /// lls 通信加密模式（真实 df_game_r 必须开）
    pub lls_mode: LlsMode,
    /// 等待 CHANNELINFO 的超时（秒）——超时后按 [`LlsMode`] 决定回退还是报错
    pub lls_handshake_timeout_secs: u64,
    /// 并发连接上限（本实现不受 FD_SETSIZE 限制，可远高于 23）
    pub max_conns: usize,
    /// 日志级别
    pub log_level: String,
    /// 数据库（可选，仅 importer 使用）
    pub db: DbConfig,
    /// 假人行为默认参数
    pub behavior: BehaviorConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DbConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// `game` 库（d_taiwan / taiwan_cain 等都在这个实例里）
    pub database: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    /// 站街比例 %
    pub stand_ratio: u32,
    /// 走路比例 %
    pub walk_ratio: u32,
    /// 喊话比例 %
    pub speak_ratio: u32,
    /// 摆摊比例 %
    pub store_ratio: u32,
    /// 走路间隔（秒）
    pub walk_interval: u64,
    /// 喊话间隔（秒）
    pub speak_interval: u64,
    /// 出生点分布：按地图随机坐标
    pub birth_points: Vec<BirthPoint>,
    /// 喊话文本池
    pub speak_lines: Vec<String>,
    /// 摊位名池
    pub store_titles: Vec<String>,
}

/// 出生点/活动区域
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BirthPoint {
    pub vill: i32,
    pub area: i32,
    pub xmin: i32,
    pub xmax: i32,
    pub ymin: i32,
    pub ymax: i32,
}

impl Default for DbConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 3306,
            user: "game".into(),
            password: "<DB_PASSWORD>".into(),
            database: "game".into(),
        }
    }
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            stand_ratio: 40,
            walk_ratio: 25,
            speak_ratio: 15,
            store_ratio: 10,
            walk_interval: 10,
            speak_interval: 60,
            birth_points: vec![
                BirthPoint { vill: 2, area: 1, xmin: 380, xmax: 900, ymin: 150, ymax: 320 },
                BirthPoint { vill: 3, area: 1, xmin: 400, xmax: 1100, ymin: 150, ymax: 350 },
            ],
            speak_lines: vec![
                "收+12以上装备 价格好说".into(),
                "出深渊票 私聊".into(),
                "组队刷图 来人".into(),
            ],
            store_titles: vec![
                "高价收装备".into(),
                "便宜出售材料".into(),
                "史诗代做".into(),
            ],
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            http_port: 3100,
            tcp_port: 3101,
            proxy_port: 3102,
            plugin_port: 3103,
            plugin_enabled: true,
            plugin_default: false,
            // 原版 run.bat / userAuth.json / 管理端 Sys.json 三处一致
            key: "<ROBOT_LICENSE_KEY>".into(),
            max_robots: 1000,
            key_file: PathBuf::from("privatekey.pem"),
            channel_port: 10011,
            channel_host: "127.0.0.1".into(),
            // 真实 df_game_r 只接受来自 InnerIP 的连接；直连模式必须绑定它
            channel_bind_ip: "<ROBOT_BIND_IP>".into(),
            allow_early_http: false,
            lls_mode: LlsMode::Auto,
            lls_handshake_timeout_secs: 5,
            max_conns: 4096,
            log_level: "info".into(),
            db: DbConfig::default(),
            behavior: BehaviorConfig::default(),
        }
    }
}

impl Config {
    /// 解析本程序目录
    pub fn base_dir() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// 从 `config.json` 加载（不存在则用默认值）
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let mut cfg = Config::default();
        let p = path.as_ref();
        if p.exists() {
            let text = std::fs::read_to_string(p)
                .map_err(|e| Error::Config(format!("读取 {} 失败: {e}", p.display())))?;
            let saved: Config = serde_json::from_str(&text)
                .map_err(|e| Error::Config(format!("解析 {} 失败: {e}", p.display())))?;
            cfg = saved;
        }
        cfg.apply_env();
        cfg.validate()?;
        Ok(cfg)
    }

    /// 环境变量覆盖：`DNF_ROBOT_HTTP_PORT` / `_TCP_PORT` / `_PROXY_PORT` / `_KEY` / `_MAX` / `_KEY_FILE`
    fn apply_env(&mut self) {
        use std::env::var;
        if let Ok(v) = var("DNF_ROBOT_HTTP_PORT") {
            if let Ok(n) = v.parse() {
                self.http_port = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_TCP_PORT") {
            if let Ok(n) = v.parse() {
                self.tcp_port = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_PROXY_PORT") {
            if let Ok(n) = v.parse() {
                self.proxy_port = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_PLUGIN_PORT") {
            if let Ok(n) = v.parse() {
                self.plugin_port = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_PLUGIN") {
            self.plugin_enabled = matches!(v.as_str(), "1" | "true" | "yes" | "on");
        }
        if let Ok(v) = var("DNF_ROBOT_PLUGIN_DEFAULT") {
            self.plugin_default = matches!(v.as_str(), "1" | "true" | "yes" | "on");
        }
        if let Ok(v) = var("DNF_ROBOT_KEY") {
            self.key = v;
        }
        if let Ok(v) = var("DNF_ROBOT_MAX") {
            if let Ok(n) = v.parse() {
                self.max_robots = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_KEY_FILE") {
            self.key_file = PathBuf::from(v);
        }
        if let Ok(v) = var("DNF_ROBOT_CHANNEL_PORT") {
            if let Ok(n) = v.parse() {
                self.channel_port = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_CHANNEL_HOST") {
            self.channel_host = v;
        }
        if let Ok(v) = var("DNF_ROBOT_CHANNEL_BIND_IP") {
            self.channel_bind_ip = v;
        }
        if let Ok(v) = var("DNF_ROBOT_LLS_MODE") {
            if let Some(m) = LlsMode::parse(&v) {
                self.lls_mode = m;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_LLS_TIMEOUT") {
            if let Ok(n) = v.parse() {
                self.lls_handshake_timeout_secs = n;
            }
        }
        if let Ok(v) = var("DNF_ROBOT_LOG") {
            self.log_level = v;
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.key.is_empty() {
            return Err(Error::Config("通讯密钥不能为空".into()));
        }
        if self.max_robots == 0 {
            return Err(Error::Config("max_robots 不能为 0".into()));
        }
        // 端口不能互相冲突（插件端口只在启用时参与校验：
        // 禁用时根本不 bind，配成相同值不算错误，不该拦住启动）
        let mut ports = vec![self.http_port, self.tcp_port, self.proxy_port];
        if self.plugin_enabled {
            ports.push(self.plugin_port);
        }
        ports.sort_unstable();
        for w in ports.windows(2) {
            if w[0] == w[1] {
                return Err(Error::Config(format!("端口冲突: {}", w[0])));
            }
        }
        Ok(())
    }

    /// 私钥实际路径（相对路径按程序目录解析）
    pub fn resolved_key_file(&self) -> PathBuf {
        if self.key_file.is_absolute() {
            self.key_file.clone()
        } else {
            Self::base_dir().join(&self.key_file)
        }
    }

    /// 原版 `userAuth.json` 形态
    pub fn to_user_auth_json(&self) -> String {
        format!(
            "{{\n    \"user\":\n    {{\n        \"key\": \"{}\",\n        \"max\": {}\n    }}\n}}",
            self.key, self.max_robots
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_original() {
        let c = Config::default();
        assert_eq!(c.http_port, 3100);
        assert_eq!(c.tcp_port, 3101);
        assert_eq!(c.proxy_port, 3102);
        assert_eq!(c.channel_port, 10011);
        assert_eq!(c.key, "<ROBOT_LICENSE_KEY>");
        assert_eq!(c.max_robots, 1000);
    }

    #[test]
    fn port_collision_rejected() {
        let mut c = Config::default();
        c.tcp_port = 3100;
        assert!(c.validate().is_err());
    }

    #[test]
    fn user_auth_json_matches_original_shape() {
        let c = Config::default();
        let j = c.to_user_auth_json();
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["user"]["key"], c.key);
        assert_eq!(v["user"]["max"], 1000);
    }

    #[test]
    fn config_json_partial_override() {
        // 只写一个字段也应生效，其余取默认
        let dir = std::env::temp_dir().join("dnf_robot_cfg_test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("config.json");
        std::fs::write(&f, r#"{"http_port": 4100}"#).unwrap();
        let c = Config::load(&f).unwrap();
        assert_eq!(c.http_port, 4100);
        assert_eq!(c.proxy_port, 3102);
        std::fs::remove_file(&f).ok();
    }

    #[test]
    fn lls_mode_defaults_to_auto() {
        assert_eq!(Config::default().lls_mode, LlsMode::Auto);
        assert!(LlsMode::Auto.tries_handshake());
        assert!(!LlsMode::Auto.is_strict());
    }

    #[test]
    fn lls_mode_parsing_is_case_insensitive() {
        assert_eq!(LlsMode::parse("auto"), Some(LlsMode::Auto));
        assert_eq!(LlsMode::parse(" FORCE "), Some(LlsMode::Force));
        assert_eq!(LlsMode::parse("on"), Some(LlsMode::Force));
        assert_eq!(LlsMode::parse("off"), Some(LlsMode::Off));
        assert_eq!(LlsMode::parse("0"), Some(LlsMode::Off));
        assert_eq!(LlsMode::parse("bogus"), None);
    }

    #[test]
    fn lls_mode_semantics() {
        assert!(!LlsMode::Off.tries_handshake(), "Off 不应尝试握手");
        assert!(LlsMode::Force.tries_handshake());
        assert!(LlsMode::Force.is_strict(), "Force 失败必须报错");
        assert!(!LlsMode::Off.is_strict());
    }

    #[test]
    fn lls_mode_serializes_as_uppercase() {
        // config.json 里写 "FORCE" / "AUTO" / "OFF"
        let j = serde_json::to_string(&LlsMode::Force).unwrap();
        assert_eq!(j, "\"FORCE\"");
        let back: LlsMode = serde_json::from_str("\"AUTO\"").unwrap();
        assert_eq!(back, LlsMode::Auto);
    }
}
