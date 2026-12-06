//! 源 IP 别名自动就绪
//!
//! # 为什么需要
//!
//! `df_game_r` 校验假人连接的源 IP（必须等于插件配置的 `InnerIP`）。
//! 实测：源 IP 不对时，game 完成 TCP 握手后**立即发 FIN**，假人表现为
//! `NORMAL_DROP_ERROR` 无限重连。
//!
//! 而 `ip addr add <ROBOT_BIND_IP>/32 ...` 添加的别名**不是持久化的**，
//! 虚拟机重启后就没了——这是部署时最容易踩的坑（服务"看起来在跑"但假人全连不上）。
//!
//! # 策略
//!
//! 启动时**先试着直接绑定**目标源地址：
//! - 能绑上 → 别名已就绪，直接返回（零副作用）
//! - 绑不上 → 探测默认网卡 → `ip addr add <ip>/32 dev <iface>` → 再试一次
//! - 仍失败 → 返回明确错误（而不是让假人静默全部失败）
//!
//! 用"能否绑定"作为判据，而不是解析 `ip addr` 输出，
//! 因为前者直接等价于"连接能不能用"，且不受输出格式变化影响。

use crate::error::{Error, Result};
use std::net::{IpAddr, SocketAddr, TcpListener};

/// 确保源地址可用（必要时自动添加别名）
pub fn ensure_bind_ip(ip: &str) -> Result<()> {
    let ip = ip.trim();
    if ip.is_empty() {
        log::debug!("未配置源 IP 绑定，跳过别名检查");
        return Ok(());
    }

    let addr: IpAddr = ip
        .parse()
        .map_err(|e| Error::Config(format!("channel_bind_ip 非法 {ip:?}: {e}")))?;

    if can_bind(addr) {
        log::info!("源 IP 绑定 {ip} 已就绪");
        return Ok(());
    }

    // 别名不存在：自动添加
    log::warn!("源 IP {ip} 不在本机，尝试自动添加别名…");
    #[cfg(target_os = "linux")]
    {
        let iface = default_iface()?;
        add_alias(ip, &iface)?;
        // 给内核一点时间让地址生效
        std::thread::sleep(std::time::Duration::from_millis(300));
        if can_bind(addr) {
            log::info!("已自动添加源 IP 别名 {ip}/32 (dev {iface})");
            return Ok(());
        }
        return Err(Error::Config(format!(
            "添加别名后仍无法绑定 {ip}（网卡 {iface}）"
        )));
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(Error::Config(format!(
            "源 IP {ip} 不在本机，且本平台不支持自动添加别名；请手动添加"
        )))
    }
}

/// 尝试绑定该地址（占用 0 端口，只验证可用性）
fn can_bind(ip: IpAddr) -> bool {
    TcpListener::bind(SocketAddr::new(ip, 0)).is_ok()
}

/// 探测默认路由所在网卡
#[cfg(target_os = "linux")]
fn default_iface() -> Result<String> {
    let out = std::process::Command::new("ip")
        .args(["route", "show", "default"])
        .output()
        .map_err(|e| Error::Config(format!("执行 ip route 失败: {e}")))?;
    let text = String::from_utf8_lossy(&out.stdout);
    // 形如：default via 192.168.200.2 dev ens33 proto dhcp metric 100
    let toks: Vec<&str> = text.split_whitespace().collect();
    if let Some(pos) = toks.iter().position(|t| *t == "dev") {
        if let Some(iface) = toks.get(pos + 1) {
            return Ok((*iface).to_string());
        }
    }
    Err(Error::Config(format!(
        "无法确定默认网卡（ip route 输出: {}）",
        text.trim()
    )))
}

/// 添加 /32 别名
#[cfg(target_os = "linux")]
fn add_alias(ip: &str, iface: &str) -> Result<()> {
    let cidr = format!("{ip}/32");
    let out = std::process::Command::new("ip")
        .args(["addr", "add", &cidr, "dev", iface])
        .output()
        .map_err(|e| Error::Config(format!("执行 ip addr add 失败: {e}")))?;

    if out.status.success() {
        return Ok(());
    }

    let err = String::from_utf8_lossy(&out.stderr);
    // 已存在不算错（并发启动时会遇到）
    if err.contains("File exists") {
        return Ok(());
    }
    Err(Error::Config(format!(
        "添加源 IP 别名 {cidr} 失败: {}（需 root 权限）",
        err.trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_ip_is_noop() {
        assert!(ensure_bind_ip("").is_ok());
        assert!(ensure_bind_ip("   ").is_ok());
    }

    #[test]
    fn invalid_ip_rejected() {
        let r = ensure_bind_ip("not-an-ip");
        assert!(r.is_err());
        match r.unwrap_err() {
            Error::Config(m) => assert!(m.contains("非法"), "实际: {m}"),
            other => panic!("错误类型不符: {other}"),
        }
    }

    #[test]
    fn loopback_always_bindable() {
        // 127.0.0.1 必然存在，用于验证"已就绪"快路径不产生副作用
        assert!(ensure_bind_ip("127.0.0.1").is_ok());
    }

    #[test]
    fn can_bind_reports_loopback_true() {
        assert!(can_bind("127.0.0.1".parse().unwrap()));
    }
}
