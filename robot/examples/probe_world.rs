//! ★ 让假人「进入游戏世界」实验（多算法版）
//!
//! 依据 2026-10-28 真人抓包 + rednf 源码（见 Obsidian 09-lls加密逆向 §29）：
//!
//! ```text
//! [2] DisPatcher_SetIP        ← 登录后立刻发（上报 mac/ip/mtu）
//! [4] DisPatcher_SelectCharac ← ★ 选角 = 进世界（Users +1）
//! [7] DisPatcher_ReturnToSelectCharacter
//! [8] DisPatcher_GetUserInfo
//! ```
//!
//! `crypto_type(sub) = sub % 14`：sub=2→BlowFish、sub=4→TwoFish、sub=7→XTea。
//!
//! ## 用法
//!
//! ```bash
//! # 只发 SetIP
//! cargo run --example probe_world -- 200 setip
//!
//! # SetIP → SelectCharac（进世界）
//! cargo run --example probe_world -- 200 setip,select
//!
//! # 发裸 sub（便于试探）
//! cargo run --example probe_world -- 200 raw:7,raw:8
//! ```
//!
//! 环境变量：`CHANNEL_HOST` / `CHANNEL_PORT` / `CHANNEL_BIND_IP`
//!           `FAKE_INNER_IP`（默认 <HOST_NAT_IP>，即本机内网口）
//!           `FAKE_MAC`（32 字节 hex，默认全 0）

use std::time::Duration;

use dnf_robot::lls::{self, FrameReader, LlsCipher};
use dnf_robot::Result;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn make_token(uid: i64) -> Result<String> {
    let path = std::env::var("PRIVATE_KEY").unwrap_or_else(|_| "privatekey.pem".to_string());
    let tg = dnf_robot::token::TokenGen::from_file(&path)?;
    tg.make(uid)
}

/// 构造任意 sub 的 C2S 帧（按 sub%14 自动选算法加密）
///
/// ⚠️ 密文按 **16 字节对齐**（不是按算法块大小）——实测真人 SetIP 包
/// body 51B 被补齐到 64B（总帧 77B），而非 BlowFish 块大小 8 的倍数。
fn build_any_frame(cipher: &LlsCipher, sub: u16, seq: u16, payload: &[u8]) -> Result<Vec<u8>> {
    let body_len = if payload.is_empty() {
        0
    } else {
        payload.len().div_ceil(16) * 16
    };
    let mut body = payload.to_vec();
    while body.len() < body_len {
        body.push(0);
    }
    let total = (lls::C2S_HEADER + body_len) as u32;
    let mut prefix = Vec::with_capacity(7);
    prefix.push(1u8); // cmd: 客户端 → 服务端
    prefix.extend_from_slice(&sub.to_le_bytes());
    prefix.extend_from_slice(&total.to_le_bytes());
    cipher.build_c2s_frame_with_checksum(&prefix, seq, &body)
}

/// SetIP(sub=2) 包体：natType(1) innerIp(4) natIp(4) natPort(2) mtu(4) macLen(4) mac(N)
///
/// ⚠️ IP 用**网络序字节**（`octets()`）直接写，**不要** `u32::from(ip).to_le_bytes()`：
/// 服务端 `get_int` 按小端读，真人发 `C0 A8 C8 01` → 读出 `0x01C8A8C0`=29927616。
/// 若先转 u32 再 to_le_bytes 会得到 `01 C8 A8 C0` → 读出 `0xC0A8C801`（错，实测 -1062680575）。
fn setip_payload() -> Vec<u8> {
    let ip: std::net::Ipv4Addr = std::env::var("FAKE_INNER_IP")
        .unwrap_or_else(|_| "<HOST_NAT_IP>".into())
        .parse()
        .unwrap_or(std::net::Ipv4Addr::new(192, 168, 200, 1));
    let oct = ip.octets(); // 网络序：[192,168,200,1]

    // mac：默认给一个非零的 32 字节值（全 0 会被服务端 sha256 摘要成空）
    let mac_hex = std::env::var("FAKE_MAC").unwrap_or_else(|_| {
        "07E2FD440F5BF95B0DF8B7ED91502E29907855EFF419EA8AF0FFD3DE2A705633".into()
    });
    let mac: Vec<u8> = (0..mac_hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&mac_hex[i * 2..i * 2 + 2], 16).ok())
        .collect();

    let mut p = Vec::new();
    p.push(1u8); // nat type
    p.extend_from_slice(&oct); // inner ip（网络序）
    p.extend_from_slice(&oct); // nat ip（网络序）
    p.extend_from_slice(&50963u16.to_le_bytes()); // nat port
    p.extend_from_slice(&1472u32.to_le_bytes()); // mtu
    p.extend_from_slice(&(mac.len() as u32).to_le_bytes()); // mac len
    p.extend_from_slice(&mac);
    p
}

/// SelectCharac(sub=4) 包体：**只有 1 个字节 `slot`（角色槽位）**
///
/// 依据 rednf `DisPatcher_SelectCharac::read`：
/// ```c
/// char slot = 0;
/// if (!packet.get_byte(slot)) return LineFunc(...);
/// m.m_slot = slot;
/// ```
/// 补齐到 16 → 帧长 13+16 = **29B**，与真人抓包 sub=04 的 29 字节包一致。
fn select_payload(slot: u8) -> Vec<u8> {
    vec![slot]
}

#[tokio::main]
async fn main() {
    // ★ 早退模式：离线解密（KEY_HEX + DECRYPT_HEX + ALGO）
    //   用来解密抓包里的原版帧，与我们的帧做明文级对比
    if let (Ok(kh), Ok(ch)) = (
        std::env::var("KEY_HEX"),
        std::env::var("DECRYPT_HEX"),
    ) {
        let unhex = |s: &str| -> Vec<u8> {
            (0..s.len() / 2)
                .filter_map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
                .collect()
        };
        let key = unhex(&kh);
        let ct = unhex(&ch);
        let algo: u8 = std::env::var("ALGO")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        println!("密钥 {}B  密文 {}B  algo={algo}", key.len(), ct.len());
        match LlsCipher::new(&key) {
            Ok(c) => match c.decrypt_with(algo, &ct) {
                Ok(pt) => {
                    println!("★ 明文 ({}B):", pt.len());
                    for i in (0..pt.len()).step_by(32) {
                        let ch = &pt[i..pt.len().min(i + 32)];
                        println!(
                            "  {i:04x}  {:<96}  {}",
                            ch.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
                            ch.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect::<String>()
                        );
                    }
                }
                Err(e) => println!("✗ 解密失败: {e}"),
            },
            Err(e) => println!("✗ key 初始化失败: {e}"),
        }
        return;
    }

    let args: Vec<String> = std::env::args().collect();
    let uid: i64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    let plan: Vec<String> = args
        .get(2)
        .map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
        .unwrap_or_else(|| vec!["setip".into()]);

    let host = std::env::var("CHANNEL_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port: u16 = std::env::var("CHANNEL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10011);
    let bind_ip = std::env::var("CHANNEL_BIND_IP").unwrap_or_else(|_| "<ROBOT_BIND_IP>".into());

    println!("=== 假人「进入游戏世界」实验（多算法）===");
    println!("目标 {host}:{port}  源IP {bind_ip}  uid {uid}");
    println!("计划: {plan:?}\n");

    let token = match make_token(uid) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("✗ token 生成失败: {e}");
            std::process::exit(2);
        }
    };
    println!("[1] token 就绪（{} 字符）", token.len());

    println!("\n[2] 连接…");
    let stream = match connect_with_bind(&bind_ip, &host, port).await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("✗ {e}");
            std::process::exit(1);
        }
    };
    let (mut rd, mut wr) = stream.into_split();
    println!("    已连接");

    println!("\n[3] 等 CHANNELINFO…");
    let mut reader = FrameReader::default();
    let mut buf = vec![0u8; 32768];
    let cipher: LlsCipher;
    loop {
        match tokio::time::timeout(Duration::from_secs(8), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                eprintln!("✗ 连接被关闭");
                std::process::exit(1);
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                match reader.next_frame() {
                    Ok(Some(rf)) => {
                        println!("    收到 {}B sub={}", rf.raw.len(), rf.sub());
                        match LlsCipher::from_channelinfo(&rf.raw) {
                            Ok(c) => {
                                println!("    会话密钥 {} 字节", c.session_key().len());
                                if std::env::var("DUMP_KEY").is_ok() {
                                    println!("    ★ 会话密钥HEX: {}", hex::encode(c.session_key()));
                                }
                                cipher = c;
                                break;
                            }
                            Err(e) => {
                                eprintln!("✗ 取密钥失败: {e}");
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
                eprintln!("✗ 等 CHANNELINFO 超时");
                std::process::exit(1);
            }
        }
    }

    println!("\n[4] 发登录帧…");
    let frame = match lls::build_login_frame(&cipher, token.as_bytes(), 0) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("✗ {e}");
            std::process::exit(1);
        }
    };
    println!("    {}B  头 {}", frame.len(), hex::encode_upper(&frame[..13]));
    if wr.write_all(&frame).await.is_err() {
        eprintln!("✗ 发送失败");
        std::process::exit(1);
    }
    let _ = wr.flush().await;

    // ★ BURST：登录后**立即**连发计划包（模仿原版的流水线发送，不等登录回复）
    if std::env::var("BURST").is_ok() {
        println!("    ★ BURST：不等登录回复，立即连发后续包");
        let mut s: u16 = std::env::var("SEQ0")
            .ok()
            .and_then(|x| x.parse().ok())
            .unwrap_or(1);
        for item in &plan {
            let (sub, payload, label): (u16, Vec<u8>, String) = if item == "setip" {
                (2, setip_payload(), "SetIP".into())
            } else if let Some(rest) = item.strip_prefix("select") {
                let slot: u8 = rest
                    .strip_prefix(':')
                    .and_then(|x| x.parse().ok())
                    .unwrap_or(0);
                (4, select_payload(slot), format!("SelectCharac(slot={slot})"))
            } else {
                let n: u16 = item.parse().unwrap_or(7);
                (n, Vec::new(), format!("sub={n}"))
            };
            match build_any_frame(&cipher, sub, s, &payload) {
                Ok(f) => {
                    println!("    → 连发 {label} sub={sub} seq={s}  {}B", f.len());
                    if wr.write_all(&f).await.is_err() {
                        break;
                    }
                }
                Err(e) => println!("    ✗ {label} 构造失败: {e}"),
            }
            s = s.wrapping_add(1);
        }
        let _ = wr.flush().await;
    }

    println!("\n[5] 等登录回复…");
    let mut logged_in = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(8), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                println!("    对端关闭");
                break;
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                if let Ok(Some(rf)) = reader.next_frame() {
                    println!("    收到 {}B sub={}", rf.raw.len(), rf.sub());
                    if rf.is_login_accept() {
                        println!("    ✅ 登录被接受");
                        logged_in = true;
                    } else if rf.is_login_reject() {
                        eprintln!("    ✗ 登录被拒");
                        std::process::exit(1);
                    }
                    break;
                }
            }
            _ => {
                println!("    超时");
                break;
            }
        }
    }
    if !logged_in {
        eprintln!("✗ 未登录成功");
        std::process::exit(1);
    }

    // 5.5 ★ 登录后「纯监听」阶段：看服务端还发什么（原版可能据此决定下一步）
    if std::env::var("LISTEN_SECS").is_ok() {
        let secs: u64 = std::env::var("LISTEN_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        println!("\n[5.5] ★ 登录后纯监听 {secs} 秒（不发包）…");
        let t0 = std::time::Instant::now();
        loop {
            if t0.elapsed() >= Duration::from_secs(secs) {
                println!("    监听结束（{secs}s）");
                break;
            }
            match tokio::time::timeout(Duration::from_secs(1), rd.read(&mut buf)).await {
                Ok(Ok(0)) => {
                    println!("    ✗ 服务端关闭了连接（{}ms 时）", t0.elapsed().as_millis());
                    std::process::exit(1);
                }
                Ok(Ok(n)) => {
                    println!("    [原始 {n}B] {}", hex::encode(&buf[..n.min(64)]));
                    reader.push(&buf[..n]);
                    loop {
                        match reader.next_frame() {
                            Ok(Some(rf)) => println!(
                                "      ← {}B sub={}  {}",
                                rf.raw.len(),
                                rf.sub(),
                                hex::encode(&rf.raw[..rf.raw.len().min(32)])
                            ),
                            Ok(None) => break,
                            Err(e) => {
                                println!("      帧解析失败: {e}");
                                break;
                            }
                        }
                    }
                }
                Err(_) => {}
                Ok(Err(e)) => {
                    println!("    读错误: {e}");
                    std::process::exit(1);
                }
            }
        }
    }

    // 6. 按计划发包
    // 起始 seq 可用环境变量 SEQ0 覆盖（原版选角包 seq=12，见抓包）
    let mut seq: u16 = std::env::var("SEQ0")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    for item in &plan {
        let (sub, payload, label): (u16, Vec<u8>, String) = if item == "setip" {
            (2, setip_payload(), "SetIP".into())
        } else if let Some(rest) = item.strip_prefix("select") {
            let slot: u8 = rest
                .strip_prefix(':')
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            (4, select_payload(slot), format!("SelectCharac(slot={slot})"))
        } else if let Some(rest) = item.strip_prefix("raw:") {
            let s: u16 = rest.parse().unwrap_or(7);
            (s, Vec::new(), format!("raw sub={s}"))
        } else {
            let s: u16 = item.parse().unwrap_or(7);
            (s, Vec::new(), format!("sub={s}"))
        };

        let algo = lls::crypto_type(sub);
        println!(
            "\n[6] 发 {label}  sub={sub} algo={} seq={seq} payload={}B",
            lls::algo_name(algo),
            payload.len()
        );
        let f = match build_any_frame(&cipher, sub, seq, &payload) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("    ✗ 构造失败: {e}");
                seq = seq.wrapping_add(1);
                continue;
            }
        };
        println!("    帧 {}B  头 {}", f.len(), hex::encode_upper(&f[..13]));
        if std::env::var("DUMP_FRAME").is_ok() {
            println!("    ★ 完整帧: {}", hex::encode(&f));
            if f.len() > 13 {
                println!("    ★ body  : {}", hex::encode(&f[13..]));
            }
        }
        if wr.write_all(&f).await.is_err() {
            eprintln!("    ✗ 发送失败");
            break;
        }
        let _ = wr.flush().await;
        seq = seq.wrapping_add(1);

        // 读回复
        println!("    读回复…");
        let mut got = 0;
        for round in 0..10 {
            match tokio::time::timeout(Duration::from_secs(3), rd.read(&mut buf)).await {
                Ok(Ok(0)) => {
                    println!("    对端关闭");
                    break;
                }
                Ok(Ok(n)) => {
                    println!(
                        "    [原始 {n}B] {}",
                        hex::encode_upper(&buf[..n.min(48)])
                    );
                    reader.push(&buf[..n]);
                    loop {
                        match reader.next_frame() {
                            Ok(Some(rf)) => {
                                got += 1;
                                println!(
                                    "      ← {}B sub={}  {}",
                                    rf.raw.len(),
                                    rf.sub(),
                                    hex::encode_upper(&rf.raw[..rf.raw.len().min(24)])
                                );
                            }
                            Ok(None) => break,
                            Err(e) => {
                                println!("      帧解析失败: {e}");
                                break;
                            }
                        }
                    }
                }
                Err(_) => {
                    println!(
                        "      （3s 无数据；FrameReader pending={} 字节）",
                        reader.pending_len()
                    );
                    break;
                }
                Ok(Err(e)) => {
                    println!("      读错误: {e}");
                    break;
                }
            }
        }
        println!("    本轮收到 {got} 帧");
    }

    println!("\n[7] 保持 10 秒观察…");
    let t0 = std::time::Instant::now();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), rd.read(&mut buf)).await {
            Ok(Ok(0)) => {
                println!("    服务端在 {:.1}s 后关闭连接", t0.elapsed().as_secs_f32());
                break;
            }
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                let mut k = 0;
                while let Ok(Some(_rf)) = reader.next_frame() {
                    k += 1;
                }
                if k > 0 {
                    println!("    ← 又收到 {k} 帧");
                }
            }
            Ok(Err(e)) => {
                println!("    读错误: {e}");
                break;
            }
            Err(_) => {
                if t0.elapsed() >= Duration::from_secs(10) {
                    println!("    ✅ 连接保持正常（10s 未断开）");
                    break;
                }
            }
        }
    }

    println!("\n完成。请核对 game 日志：DisPatcher_SetIP / DB_LoadCharac / Users 计数");
}

async fn connect_with_bind(
    bind_ip: &str,
    host: &str,
    port: u16,
) -> std::result::Result<TcpStream, String> {
    use socket2::{Domain, Protocol, Socket, Type};
    use std::net::{SocketAddr, ToSocketAddrs};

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
        .map_err(|e| format!("绑定源地址 {src} 失败: {e}"))?;
    sock.connect_timeout(&dst.into(), Duration::from_secs(10))
        .map_err(|e| format!("连接 {dst} 失败: {e}"))?;
    sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    TcpStream::from_std(sock.into()).map_err(|e| e.to_string())
}
