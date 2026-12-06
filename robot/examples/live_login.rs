//! ★ 真实 df_game_r 联调：用 lls 握手登录游戏服
//!
//! 这是 lls 接入的**验收测试**：不依赖抓包数据，直接连真实游戏服，
//! 走完整流程（CHANNELINFO → 取会话密钥 → AES-ECB 登录帧 → 读回复），
//! 并以 game 日志里的 `Success!! Uid:` 作为最终判据。
//!
//! 用法（在虚拟机里）：
//! ```bash
//! cd <ROBOT_DIR> && cargo run --example live_login -- 21
//! ```
//!
//! # 判据
//!
//! - 服务端回复 `sub=53`（39 字节）→ 登录被接受
//! - 服务端回复 `sub=199`（31 字节）→ 被拒（token / checksum 问题）
//! - 连接被立刻关闭 → 源 IP 不对（需 bind <ROBOT_BIND_IP>）

use dnf_robot::lls::{self, FrameReader, LlsCipher};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// 构造 uid 的 base64 token（用真实私钥，与生产同一套算法）
fn make_token(uid: i64) -> Result<String, String> {
    let path = std::env::var("PRIVATE_KEY").unwrap_or_else(|_| "privatekey.pem".to_string());
    let tg = dnf_robot::token::TokenGen::from_file(&path)
        .map_err(|e| format!("加载私钥 {path} 失败: {e}"))?;
    tg.make(uid).map_err(|e| format!("生成 token 失败: {e}"))
}

#[tokio::main]
async fn main() {
    let uid: i64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(21);
    let host = std::env::var("CHANNEL_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = std::env::var("CHANNEL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10011);
    let bind_ip = std::env::var("CHANNEL_BIND_IP").unwrap_or_else(|_| "<ROBOT_BIND_IP>".to_string());

    println!("=== 真实 df_game_r 联调（lls 登录）===");
    println!("目标: {host}:{port}  源 IP: {bind_ip}  uid: {uid}\n");

    // ---- 1. 生成 token ----
    let token = match make_token(uid) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("✗ {e}");
            std::process::exit(2);
        }
    };
    println!("[1] token 生成成功（{} 字符）", token.len());
    println!("    前48: {}", &token[..48.min(token.len())]);

    // ---- 2. 连接（绑定源 IP）----
    println!("\n[2] 连接游戏服…");
    let stream = match connect_with_bind(&bind_ip, &host, port).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("✗ 连接失败: {e}");
            std::process::exit(1);
        }
    };
    println!("    已连接");
    let (mut rd, mut wr) = stream.into_split();

    // ---- 3. 收 CHANNELINFO ----
    println!("\n[3] 等待 CHANNELINFO…");
    let mut reader = FrameReader::default();
    let mut buf = vec![0u8; 16384];
    let cipher: LlsCipher;
    loop {
        match tokio::time::timeout(Duration::from_secs(8), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                eprintln!("✗ 连接被对端关闭（源 IP 可能不对，game 只接受 <ROBOT_BIND_IP>）");
                std::process::exit(1);
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                match reader.next_frame() {
                    Ok(Some(rf)) => {
                        println!(
                            "    收到帧 {} 字节  sub={}  算法={}",
                            rf.raw.len(),
                            rf.sub(),
                            rf.algo_name()
                        );
                        match LlsCipher::from_channelinfo(&rf.raw) {
                            Ok(c) => {
                                println!("    会话密钥 {} 字节", c.session_key().len());
                                println!(
                                    "    密钥前四字节: {:02X?}",
                                    &c.session_key()[..4]
                                );
                                cipher = c;
                                break;
                            }
                            Err(e) => {
                                eprintln!("✗ 提取会话密钥失败: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!("✗ 帧解析失败: {e}");
                        std::process::exit(1);
                    }
                }
            }
            Ok(Err(e)) => {
                eprintln!("✗ 读失败: {e}");
                std::process::exit(1);
            }
            Err(_) => {
                eprintln!("✗ 等待 CHANNELINFO 超时（{} 字节已收）", reader.pending_len());
                std::process::exit(1);
            }
        }
    }

    // ---- 4. 构造并发送登录帧 ----
    println!("\n[4] 构造 lls 登录帧…");
    let frame = match lls::build_login_frame(&cipher, token.as_bytes(), 0) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("✗ 构造失败: {e}");
            std::process::exit(1);
        }
    };
    println!("    帧 {} 字节", frame.len());
    println!("    头部: {}", hex::encode_upper(&frame[..13]));
    println!(
        "    checksum 字段: {}",
        hex::encode_upper(&frame[7..11])
    );
    if let Err(e) = wr.write_all(&frame).await {
        eprintln!("✗ 发送失败: {e}");
        std::process::exit(1);
    }
    let _ = wr.flush().await;
    println!("    已发送");

    // ---- 5. 读回复 ----
    println!("\n[5] 等待登录回复…");
    loop {
        match tokio::time::timeout(Duration::from_secs(8), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                println!("    对端关闭了连接（无回复）");
                break;
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                match reader.next_frame() {
                    Ok(Some(rf)) => {
                        println!(
                            "    收到回复 {} 字节  sub={}  算法={}",
                            rf.raw.len(),
                            rf.sub(),
                            rf.algo_name()
                        );
                        println!("    原始: {}", hex::encode_upper(&rf.raw));
                        if rf.is_login_accept() {
                            println!("\n✅ 登录被接受（sub=53）");
                            println!("   请核对 game 日志应有 [Taiwan, Auth] Success!! Uid:{uid}");
                        } else if rf.is_login_reject() {
                            println!("\n✗ 登录被拒（sub=199）——token 或 checksum 有问题");
                            std::process::exit(1);
                        } else {
                            println!("\n? 收到其他子命令 sub={}", rf.sub());
                        }
                        break;
                    }
                    Ok(None) => continue,
                    Err(e) => {
                        println!("    帧解析失败: {e}");
                        break;
                    }
                }
            }
            Ok(Err(e)) => {
                println!("    读失败: {e}");
                break;
            }
            Err(_) => {
                println!("    等待回复超时");
                break;
            }
        }
    }

    // ---- 6. 保持连接观察 ----
    println!("\n[6] 保持连接 3 秒，观察是否被服务端断开…");
    let t0 = std::time::Instant::now();
    loop {
        match tokio::time::timeout(Duration::from_secs(3), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                println!("    服务端在 {:.1}s 后关闭连接", t0.elapsed().as_secs_f32());
                break;
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                while let Ok(Some(rf)) = reader.next_frame() {
                    println!("    另收到 {} 字节 sub={}", rf.raw.len(), rf.sub());
                }
            }
            Ok(Err(e)) => {
                println!("    读错误: {e}");
                break;
            }
            Err(_) => {
                println!("    连接保持正常（3 秒无新数据）");
                break;
            }
        }
    }

    println!("\n=== 联调结束 ===");
}

/// 绑定源 IP 后连接（复用 proxy 模块的思路，这里独立实现以便示例自包含）
async fn connect_with_bind(bind_ip: &str, host: &str, port: u16) -> Result<TcpStream, String> {
    use socket2::{Domain, Protocol, Socket, Type};
    use std::net::{SocketAddr, ToSocketAddrs};

    // 解析目标地址（支持域名）
    let dst: SocketAddr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("地址解析失败 {host}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("地址无解析结果 {host}:{port}"))?;

    if bind_ip.trim().is_empty() {
        return TcpStream::connect(dst).await.map_err(|e| e.to_string());
    }

    let src: std::net::IpAddr = bind_ip
        .parse()
        .map_err(|e| format!("源 IP 非法 {bind_ip}: {e}"))?;
    let sock =
        Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).map_err(|e| e.to_string())?;
    sock.set_reuse_address(true).ok();
    sock.bind(&SocketAddr::new(src, 0).into())
        .map_err(|e| format!("绑定源地址 {src} 失败: {e}（需 ip addr add {src}/32 dev <网卡>）"))?;
    sock.connect_timeout(&dst.into(), Duration::from_secs(10))
        .map_err(|e| format!("连接 {dst} 失败: {e}"))?;
    sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    TcpStream::from_std(sock.into()).map_err(|e| e.to_string())
}
