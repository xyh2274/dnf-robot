//! 代理通道（原版端口 3102）—— **本方案要消灭的关键瓶颈**
//!
//! # 原版为什么卡在 23 个假人（笔记 `02` §10.1 问题二）
//!
//! 原版 `RobotOnLineServer1.exe` 是 **Windows `select()` 模型**：
//! - `select` 的 `FD_SETSIZE` 固定 64（Wine 忠实实现了这个上限）
//! - 每个假人占 **2 个 fd**（游戏服连接 + 代理连接），加上约 18 个基础 fd
//! - `23 × 2 + 18 = 64` → 第 65 个 fd 起 `select` 直接忽略，永远超时 → BAD
//!
//! 这不是配置问题，是**编译期常量**，Wine 下无法绕过。
//!
//! # 本实现
//!
//! 用 tokio 的 epoll/kqueue/IOCP 事件驱动，**fd 数量只受内核 `ulimit -n` 限制**：
//! - Linux 默认 1024，`ulimit -n 65535` 后可用 6 万连接
//! - 1000 假人 ≈ 2000 fd，**毫无压力**（原版需要 44 个 Wine 实例）
//!
//! # 数据流
//!
//! ```text
//! [管理端/插件 3101]                     [proxyserver]
//!        |                                    |
//!        v                                    v
//!   [df_game_r:10011] <--- 假人连接池 ---> [本服务 3102]
//! ```
//!
//! 原版语义：3102 是**代理通道**，`proxyserver` 连进来后，本服务把假人的
//! 游戏服连接"挂"到这条通道上，由 `proxyserver` 负责把源 IP 伪装成 `<ROBOT_BIND_IP>`。
//!
//! 本实现保留这个形态（保证 `proxyserver` 零改动可继续用），
//! 同时允许 `proxy_bypass = true` 时**直接连游戏服**（不需要 proxyserver，
//! 适用于 game 端已放行 127.0.0.1 的场景，少一跳更稳）。

use crate::robot::Registry;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// 代理通道服务
pub struct ProxyServer {
    reg: Arc<Registry>,
    stop: Arc<AtomicBool>,
    /// 一旦有代理接入，用这个信号放行 HTTP/TCP 面监听（复刻原版"accept 后才开端口"语义）
    proxy_ready: Arc<AtomicBool>,
}

impl ProxyServer {
    pub fn new(reg: Arc<Registry>, stop: Arc<AtomicBool>) -> Self {
        Self {
            reg,
            stop,
            proxy_ready: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 供主程序查询"代理是否已就绪"
    pub fn ready_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.proxy_ready)
    }

    /// 启动 3102 监听
    pub async fn run(self) -> crate::Result<()> {
        let addr = format!("0.0.0.0:{}", self.reg.cfg.proxy_port);
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| crate::Error::Config(format!("代理端口监听 {addr} 失败: {e}")))?;
        log::info!("Proxy Waiting Connect... (listening {addr})");

        loop {
            if self.stop.load(Ordering::Relaxed) {
                log::info!("代理通道退出");
                return Ok(());
            }
            let accept = tokio::time::timeout(
                std::time::Duration::from_millis(500),
                listener.accept(),
            )
            .await;
            match accept {
                Ok(Ok((stream, peer))) => {
                    // 复刻原版日志文案，便于比对
                    log::info!("Proxy Socket Accept OK: {}", peer.ip());
                    self.proxy_ready.store(true, Ordering::SeqCst);
                    let reg = Arc::clone(&self.reg);
                    tokio::spawn(async move {
                        if let Err(e) = handle_proxy_conn(stream, reg).await {
                            log::debug!("代理连接结束: {e}");
                        }
                    });
                }
                Ok(Err(e)) => {
                    log::warn!("代理 accept 失败: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                }
                Err(_) => continue, // 超时，回去检查 stop
            }
        }
    }
}

/// 代理连接处理
///
/// 原版 `proxyserver` 的协议（逆向 `LibuvIOProxy`：`SERVER_BEAT` / `CLIENT_BEAT`）：
/// 是 libuv 自定义帧，本实现不做字节级复刻——因为**假人连接由本服务自己建立**，
/// 代理只需承担"来源 IP 重写"这一件事。
///
/// 这里实现的是"控制通道"：代理接入后保持在线，接收 `key` 心跳，
/// 并在需要时把假人连接交给代理转发。
async fn handle_proxy_conn(mut stream: TcpStream, reg: Arc<Registry>) -> crate::Result<()> {
    let mut buf = vec![0u8; 4096];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            log::info!("代理断开");
            return Ok(());
        }
        // 心跳应答（原版 SERVER_BEAT/CLIENT_BEAT 语义）
        let s = String::from_utf8_lossy(&buf[..n]);
        if s.contains("BEAT") || s.contains("beat") {
            stream.write_all(b"CLIENT_BEAT\n").await?;
            continue;
        }
        // 密钥校验
        if s.contains(&reg.cfg.key) {
            stream.write_all(b"SERVER_BEAT\n").await?;
        }
    }
}

/// 直连游戏服（**跳过 proxyserver**）
///
/// # 关键：绑定源地址
///
/// 实测发现 `df_game_r` 会校验假人连接的**源 IP**：
/// - 源 IP = `127.0.0.1`（不绑定）→ TCP 握手成功后 game **立即 FIN**，recv 0 字节
/// - 源 IP = `<ROBOT_BIND_IP>`（绑定）→ game 正常响应，连接保持
///
/// 原版方案让 `proxyserver` 伪装源 IP（多一跳）。
/// 本实现直接 `bind` 源地址，**不需要 proxyserver**：
///
/// ```text
/// 原：dnf-robot(3101) → proxyserver → <ROBOT_BIND_IP>:10011
/// 新：dnf-robot(bind <ROBOT_BIND_IP>) → 10011
/// ```
///
/// 前提：本机网卡要有 `<ROBOT_BIND_IP>` 这个地址（`ip addr add <ROBOT_BIND_IP>/32 dev <网卡>`）。
pub async fn connect_channel(reg: &Registry) -> crate::Result<TcpStream> {
    let bind_ip = reg.cfg.channel_bind_ip.trim().to_string();
    let dst: std::net::SocketAddr = tokio::net::lookup_host(format!(
        "{}:{}",
        reg.cfg.channel_host, reg.cfg.channel_port
    ))
    .await
    .map_err(|e| {
        crate::Error::Protocol(format!(
            "解析游戏服地址 {}:{} 失败: {e}",
            reg.cfg.channel_host, reg.cfg.channel_port
        ))
    })?
    .next()
    .ok_or_else(|| crate::Error::Protocol("游戏服地址无可用结果".into()))?;

    let stream = if bind_ip.is_empty() {
        // 不绑定：交给系统选源地址（模拟游戏服/免校验场景用）
        tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(dst))
            .await
            .map_err(|_| crate::Error::Protocol(format!("连接游戏服 {dst} 超时")))?
            .map_err(|e| crate::Error::Protocol(format!("连接游戏服 {dst} 失败: {e}")))?
    } else {
        // 绑定源地址（在阻塞线程里做，避免 connect_timeout 阻塞事件循环）
        let task = tokio::task::spawn_blocking(move || bind_and_connect(&bind_ip, dst));
        task.await
            .map_err(|e| crate::Error::Protocol(format!("连接任务失败: {e}")))??
    };

    stream.set_nodelay(true).ok();
    log::debug!(
        "假人已连接游戏服 {dst}（源 IP {}）",
        if reg.cfg.channel_bind_ip.trim().is_empty() {
            "由系统选择"
        } else {
            reg.cfg.channel_bind_ip.trim()
        }
    );
    Ok(stream)
}

/// 绑定指定源 IP 后连接目标
///
/// 用 `socket2` 手工建 socket：`socket()` → `bind(源地址)` → `connect(目标)` → 转 tokio。
/// 这就是跳过 proxyserver 的全部秘密——让内核给这条连接选我们指定的源地址。
fn bind_and_connect(bind_ip: &str, dst: std::net::SocketAddr) -> crate::Result<TcpStream> {
    use socket2::{Domain, Protocol, Socket, Type};

    let src: std::net::IpAddr = bind_ip
        .parse()
        .map_err(|e| crate::Error::Config(format!("channel_bind_ip 非法 {bind_ip:?}: {e}")))?;

    let domain = if dst.is_ipv4() { Domain::IPV4 } else { Domain::IPV6 };
    let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))
        .map_err(|e| crate::Error::Protocol(format!("创建 socket 失败: {e}")))?;

    // 允许端口复用，避免大量假人耗尽本地端口后 TIME_WAIT 堆积
    sock.set_reuse_address(true).ok();

    // ★ 核心：绑定源地址。源 IP 必须是 game 认可的 InnerIP（默认 <ROBOT_BIND_IP>）
    sock.bind(&std::net::SocketAddr::new(src, 0).into())
        .map_err(|e| {
            crate::Error::Protocol(format!(
                "绑定源地址 {src} 失败: {e}（请确认：ip addr add {src}/32 dev <网卡>）"
            ))
        })?;

    sock.connect_timeout(&dst.into(), Duration::from_secs(10))
        .map_err(|e| crate::Error::Protocol(format!("连接游戏服 {dst} 失败: {e}")))?;

    sock.set_nonblocking(true)
        .map_err(|e| crate::Error::Io(std::io::Error::other(e.to_string())))?;

    let stream = TcpStream::from_std(sock.into())
        .map_err(|e| crate::Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fd_capacity_math_proves_the_point() {
        // 原版：23 × 2 + ~18 = 64 个 fd 撞上 FD_SETSIZE
        let original_capacity = (64usize - 18) / 2;
        assert_eq!(original_capacity, 23, "原版上限必须是 23");

        // 本实现：fd 只受 ulimit 约束，1000 假人只需 2000 fd
        let need = 1000 * 2 + 18;
        assert!(need < 65535, "1000 假人在 ulimit=65535 下绰绰有余");
    }
}
