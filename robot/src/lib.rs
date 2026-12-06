//! DNF 假人服务 —— Rust 重写版
//!
//! 对标原版 `RobotOnLineServer1.exe`（第三方闭源，C++ / Poco / protobuf / libuv），
//! 目标：
//!  1. **突破 Wine 单实例 23 假人上限**（原版 Windows select 模型受 `FD_SETSIZE=64` 限制）
//!  2. 去掉 Wine + Xvfb 运行时（原方案 36.6 MB 且依赖图形服务器）
//!  3. 保留与原版**逐字节兼容**的外部接口，现有管理台 / gmweb / 脚本零改动即可接管
//!
//! # 端口职责（来自逆向与实测，见 Obsidian `假人系统/02` §1）
//!
//! | 端口 | 原版职责 | 本实现 |
//! |---|---|---|
//! | 3102 | 接受 `proxyserver` 连接（源 IP 伪装 <ROBOT_BIND_IP>） | 保留：`proxy` 模块 |
//! | 3100 | HTTP 管理面，`msgType 1-8`；**accept 成功后才监听** | 保留原语义 |
//! | 3101 | TCP 指令面（管理端直连下发，免 HTTP） | 保留：`tcp_control` 模块 |
//!
//! # 关键事实（逆向证据）
//!
//! - 假人服务**只做转发**：真正的 DNF 协议栈在客户端侧构造。
//!   证据：`RobotHttp.cs::GetLongCode()` 直接拼出 protobuf 登录包，
//!   二进制里残留 `DNFPacketRecv/DNFPacketSend/DNFCryptSkipjack/DNFCryptTwoFish/...`
//!   但没有真正的握手实现 → 这部分由 `dnf_proto` 模块承接。
//! - token 由**管理端**用私钥生成（`Tools.cs::GetUIDToken`），服务只是透传。
//!   本实现内置同算法（`token` 模块），可脱离管理端独立运行。

pub mod config;
pub mod error;
pub mod token;
pub mod proto;
pub mod robot;
pub mod http_api;
pub mod tcp_control;
pub mod proxy;
pub mod importer;
pub mod dnf_proto;
/// ★ lls 通信加密（已逆向完整：CHANNELINFO + AES-128-ECB + token）
pub mod cast5;
pub mod kasumi;
pub mod rc6;
pub mod khazad;
pub mod lls;
/// DNF 专用 CRC32（C2S 帧 checksum 用）
pub mod crc32;
pub mod client;
pub mod jobs;
pub mod netalias;
/// ★ 游戏服 UserOnLine 插件的 protobuf 契约（`MsgOnLine*`）
///
/// 字段号从 `RobotOnLineServer1.exe` 内嵌的 FileDescriptorProto 解析得到，
/// 权威且不可猜（见 docs/假人开发笔记.md §19.5.6）。
pub mod plugin_proto;
/// ★ 插件通道：让游戏服【自己】造假人（复刻 Windows 那套的核心机制）
///
/// 与 `client.rs`（从外部模拟 LLS 客户端）并列为第二条实现路径。
/// 摆摊、选角、进图这类「外部模拟很难」的功能走这条通道。
pub mod plugin_channel;
/// ★ 登录前置清理：同账号去重 + `member_join_info` 清理
///
/// 坑：`member_join_info.m_id` 是主键（每账号一条），服务端登录时 INSERT，
/// 第二次登录必冲突 → 登录被拒（`sub=199`）。假人每次重启都要重登，故须自清。
pub mod join_clean;

pub use config::Config;
pub use error::{Error, Result};
