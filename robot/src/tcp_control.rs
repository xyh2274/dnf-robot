//! TCP 指令面（原版端口 3101）
//!
//! # 原版语义
//!
//! 管理端 `RobotHttp.cs::RobotSocket` 连 3101 后，把**每个假人的登录包**逐字节发给假人服务。
//! 包格式（`GetLongCode` 拼装，见下）：这是一个手写的 protobuf 编码流，
//! 外层固定头 + `MsgOnLineUserInfo` 字段序列。
//!
//! ```text
//! 000800 XXXX 0000000000000a28 <key hex> 12 YY
//!   0308001207302e302e302e3018 <port> 20642ad802 <token hex> 30 <uid> 38 <cid>
//!   4014486450 <vill> 58 <area> 60 <x> 68 <y> 70 <disOpen> 78 <disCost>
//!   8001 <storeOpen> 8a01 <titleLen><title> [9201 <item>]* | 00
//! ```
//!
//! # 本实现
//!
//! 完整复刻该编码器（`encode_long_code`），并提供解码器用于回放/排障。
//! 这样管理端即使不走 HTTP、直接走 TCP 下发，也能零改动工作。
//!
//! 补充：TCP 面还接受 `msgType` 文本协议（`msgType=N\n{json}\n`）作为便捷通道，
//! 便于脚本与 Rust 自身测试使用。

use crate::proto::*;
use crate::robot::{Registry, RobotSnapshot};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 原版包头魔数（十六进制**文本** "000800" 的字节形态：0x00 0x08 0x00）
const MAGIC: [u8; 3] = [0x00, 0x08, 0x00];
/// 原版包头标识（文本形态，仅用于日志与测试断言）
pub const MAGIC_TEXT: &str = "000800";
/// 原版包里的固定中段（文本形态 "0000000000000a28" → 8 字节）
const PRE_TAIL: [u8; 8] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0A, 0x28];
/// 原版长度修正基准（0x138 = 312）
const LEN_BASE: usize = 0x138;

/// 把 int 编码成原版用的"变长 128 进制" hex
///
/// 原版 `IntConvertHex` 的算法很特殊：不是标准 protobuf varint，
/// 而是把数值拆成 128 进制后，对**中间**各组做 `(n - (next - 1) * 128)` 修正。
/// 逆向自 `RobotSocket.IntConvertHex` / `HexInt` / `Recursive128`。
pub fn int_to_hex(uid: i32) -> String {
    if uid < 0 {
        return "00".into();
    }
    let mut datas: Vec<i32> = Vec::new();
    recursive128(uid, &mut datas);
    if uid > 127 {
        let first = datas[0];
        datas.insert(0, uid - (first - 1) * 128);
    }
    hex_int(&datas)
}

fn recursive128(uid: i32, datas: &mut Vec<i32>) {
    if uid < 128 {
        datas.push(uid);
        return;
    }
    let n = uid / 128;
    datas.push(n);
    if n >= 128 {
        recursive128(n, datas);
    }
}

fn hex_int(datas: &[i32]) -> String {
    match datas.len() {
        1 => format!("{:02X}", datas[0]),
        2 => datas.iter().map(|d| format!("{:02X}", d)).collect(),
        3 => {
            let mut s = String::new();
            s.push_str(&format!("{:02X}", datas[0]));
            s.push_str(&format!("{:02X}", datas[1] - (datas[2] - 1) * 128));
            s.push_str(&format!("{:02X}", datas[2]));
            s
        }
        4 => {
            let mut s = String::new();
            s.push_str(&format!("{:02X}", datas[0]));
            s.push_str(&format!("{:02X}", datas[1] - (datas[2] - 1) * 128));
            s.push_str(&format!("{:02X}", datas[2] - (datas[3] - 1) * 128));
            s.push_str(&format!("{:02X}", datas[3]));
            s
        }
        _ => datas.iter().map(|d| format!("{:02X}", d)).collect(),
    }
}

/// 编码一个假人的上线包（等价原版 `GetLongCode`）
///
/// # 实现要点（原版是"十六进制文本拼接"，但魔数与长度是**原始字节**）
///
/// 原版 C# 里 `sb` 是纯 hex 文本，只有魔数 3 字节和长度 2 字节是**直接写字面量**：
/// ```csharp
/// sb.Append("000800");            // ← 这 6 个字符进 hex→bytes 后是 0x00 0x08 0x00（3 字节）
/// sb.Append("XXXX");              // ← 长度，低字节在前
/// sb.Append("0000000000000a28");
/// ```
/// 所以产物的前 5 字节是 `00 08 00 <len_lo> <len_hi>`。
/// 之前按"整个字符串都是 hex"解码会把 `000800` 变成 3 字节魔数 + 错误偏移，
/// 导致包整体错位；这里改为**先拼 hex 片段、再统一 decode，魔数与长度单独写字节**。
pub fn encode_long_code(u: &RobotSnapshot, key: &str) -> Vec<u8> {
    // ① hex 文本部分（不含魔数与长度）
    let mut hex_body = String::new();
    hex_body.push_str(&hex::encode_upper(PRE_TAIL));
    hex_body.push_str(&hex::encode_upper(key.as_bytes())); // 通讯密钥 20 字节
    hex_body.push_str("12");
    hex_body.push_str("00"); // YY 占位，稍后替换
    hex_body.push_str("0308001207302e302e302e3018"); // ip = "0.0.0.0"
    hex_body.push_str(&int_to_hex(u.port as i32)); // 频道端口
    hex_body.push_str("20642ad802");
    hex_body.push_str(&hex::encode_upper(u.token.as_bytes())); // token
    hex_body.push_str("30");
    hex_body.push_str(&int_to_hex(u.uid)); // UID
    hex_body.push_str("38");
    hex_body.push_str(&int_to_hex(u.cid)); // CID
    hex_body.push_str("4014486450");
    hex_body.push_str(&format!("{:02X}", u.cur_vill)); // 地图
    hex_body.push_str("58");
    hex_body.push_str(&format!("{:02X}", u.cur_area)); // 房间
    hex_body.push_str("60");
    hex_body.push_str(&int_to_hex(u.cur_x));
    hex_body.push_str("68");
    hex_body.push_str(&int_to_hex(u.cur_y));
    hex_body.push_str("70");
    hex_body.push_str(if u.dis_open { "01" } else { "00" }); // 分解开关
    hex_body.push_str("78");
    let dis_cost_hex = int_to_hex(u.dis_cost);
    hex_body.push_str(if u.dis_open { &dis_cost_hex } else { "00" });
    hex_body.push_str("8001"); // 摆摊开关（tag 128,01）
    let store_on = u.store_open && !u.dis_open; // 分解优先
    hex_body.push_str(if store_on { "01" } else { "00" });
    hex_body.push_str("8a01"); // 摊位名（tag 138,01）
    if store_on && !u.store_title.is_empty() {
        let title = u.store_title.as_bytes();
        hex_body.push_str(&format!("{:02X}", title.len()));
        hex_body.push_str(&hex::encode_upper(title));
    } else {
        hex_body.push_str("00");
    }

    let body = match hex::decode(&hex_body) {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };

    // ② 总长 = 3(魔数) + 2(长度) + body
    let total = MAGIC.len() + 2 + body.len();
    // YY = 总长 - 0x138（原版用这个差值填 protobuf 的字符串长度前缀）
    let yy = total.saturating_sub(LEN_BASE) as u8;
    // 把 hex_body 里 "1200" 的 00 换成实际 yy
    let mut body = body;
    // "12" + yy 位于 body 的偏移 8 之后（PRE_TAIL 8 字节 + key 20 字节 = 28，再 1 字节 0x12）
    let yy_pos = PRE_TAIL.len() + key.len() + 1;
    if yy_pos < body.len() {
        body[yy_pos] = yy;
    }

    // ③ 组装：魔数 + 长度(低,高) + body
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&MAGIC);
    let len = total as u16;
    out.push((len & 0xFF) as u8); // 低位在前
    out.push((len >> 8) as u8);
    out.extend_from_slice(&body);
    out
}

/// TCP 指令面服务
pub struct TcpControl {
    reg: Arc<Registry>,
    stop: Arc<AtomicBool>,
}

impl TcpControl {
    pub fn new(reg: Arc<Registry>, stop: Arc<AtomicBool>) -> Self {
        Self { reg, stop }
    }

    pub fn serve(&self, port: u16) -> crate::Result<()> {
        let addr = format!("0.0.0.0:{port}");
        let listener = TcpListener::bind(&addr)
            .map_err(|e| crate::Error::Config(format!("TCP 监听 {addr} 失败: {e}")))?;
        listener
            .set_nonblocking(true)
            .map_err(crate::Error::Io)?;
        log::info!("TCPRobotServer running on {addr}");

        loop {
            if self.stop.load(Ordering::Relaxed) {
                log::info!("TCP 指令面退出");
                return Ok(());
            }
            match listener.accept() {
                Ok((stream, peer)) => {
                    log::debug!("TCP 指令面接入: {peer}");
                    let reg = Arc::clone(&self.reg);
                    std::thread::spawn(move || {
                        if let Err(e) = handle_conn(stream, reg) {
                            log::debug!("TCP 连接结束: {e}");
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => {
                    log::warn!("TCP accept 失败: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
        }
    }
}

/// 单连接处理
///
/// 支持两种帧：
/// 1. 文本行协议：`msgType=N\n` 紧跟一行 JSON（脚本/测试用）
/// 2. 原始二进制登录包（原版 `GetLongCode` 输出）——直接接收入库并触发上线
/// 3. ★ 游戏服插件连接（模式 B）：连上后**不发任何数据**，等指令下发
///
/// # 插件连接的识别（关键，踩过坑）
///
/// 原版链路是「管理端与插件连同一个端口，由服务端中转」：
/// ```text
/// C# 管理端 ──connect──> RobotOnLineServer:3101 <──connect── 插件(游戏服内)
/// ```
/// 反汇编 `libantisvrinline.so` 证实插件是**惰性连接**：
/// `Init success!` 只读配置不连接；等有人下发 `MsgOnLineRequest`
/// 时才 `socket()+connect()`。而它连的目标就是 cfg 里的
/// `RobotIP:RobotPort`（与 C# 管理端同一个端口）。
///
/// 所以本端口上会有两种角色：
///   - 管理端/脚本：连上后立刻发 `msgType=` 文本或 `00 08 00` 二进制
///   - 插件：连上后**不发数据**，等指令
///
/// 判别方式：读超时（短超时 1.5s）内没有任何字节 → 判定为插件，
/// 交给 `PluginHub` 走指令下发通道。这个判据安全：真实管理端
/// 连上后必然立刻发指令，不会干等 1.5 秒。
fn handle_conn(mut stream: TcpStream, reg: Arc<Registry>) -> crate::Result<()> {
    // 先短超时探测首包：区分「发指令的客户端」和「等指令的插件」
    stream.set_read_timeout(Some(std::time::Duration::from_millis(1500)))?;
    let mut probe = [0u8; 4096];
    let first = match stream.read(&mut probe) {
        Ok(n) if n > 0 => probe[..n].to_vec(),
        // 没发数据 → 游戏服插件（模式 B），挂进插件通道
        _ => {
            let hub = reg.plugin_hub_arc();
            return match hub {
                Some(h) => h.serve_plugin_stream(stream),
                None => {
                    log::debug!("3101 收到无首包连接，但插件通道未启用，关闭");
                    Ok(())
                }
            };
        }
    };
    stream.set_read_timeout(Some(std::time::Duration::from_secs(120)))?;
    let mut buf = [0u8; 8192];
    let mut acc: Vec<u8> = first;
    // ★ 抓包开关（ROBOT_CAPTURE=1）：把 3101 上收到的每批原始字节落盘，
    //   用于分析 Windows 管理端/插件下发的二进制指令（`00 08 00` 那套）。
    let capture = std::env::var("ROBOT_CAPTURE").unwrap_or_default() == "1";
    if capture {
        capture_tcp(&acc);
    }

    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        if capture {
            capture_tcp(&buf[..n]);
        }
        acc.extend_from_slice(&buf[..n]);

        // 优先按文本行协议解析
        if let Some(resp) = try_text_frame(&mut acc, &reg) {
            stream.write_all(resp.as_bytes())?;
            stream.flush()?;
            continue;
        }

        // 否则尝试按二进制登录包解析（原版包长由头部给出）
        if acc.len() >= 8 {
            if let Some(parsed) = try_binary_frame(&mut acc, &reg) {
                log::info!("TCP 面收到二进制登录包: uid={} id={}", parsed.uid, parsed.id);
            }
        }

        if acc.len() > 4 * 1024 * 1024 {
            acc.clear();
            return Err(crate::Error::Protocol("TCP 缓冲超限".into()));
        }
    }
}

/// 抓包落盘（3101 TCP 面）：每行一条 JSON
///
/// 记录 3101 上收到的**原始字节**，用于分析 Windows 假人管理端
/// （或游戏服插件）下发的二进制指令。`00 08 00` 魔数即 `MsgOnLineRequest`；
/// `msgType=` 开头则是文本行协议（站街/喊话等便捷指令走这里）。
///
/// 目标文件：`ROBOT_CAPTURE_FILE`（默认 `capture_http.log`，与 HTTP 面共用，
/// 靠 `src` 字段区分）。
fn capture_tcp(raw: &[u8]) {
    use std::io::Write;
    let path = std::env::var("ROBOT_CAPTURE_FILE")
        .unwrap_or_else(|_| "capture_http.log".to_string());
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let take = raw.len().min(64 * 1024);
    let mut hex = String::with_capacity(take * 2);
    for b in &raw[..take] {
        hex.push_str(&format!("{b:02x}"));
    }
    let rec = serde_json::json!({
        "ts": ts,
        "src": "tcp3101",
        "len": raw.len(),
        "text": String::from_utf8_lossy(raw),
        "hex": hex,
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{rec}");
    }
}

/// 文本帧：`msgType=N\n` + 一行 JSON
fn try_text_frame(acc: &mut Vec<u8>, reg: &Registry) -> Option<String> {
    let text = std::str::from_utf8(acc).ok()?;
    let (first, rest) = text.split_once('\n')?;
    let msg_type: i32 = first.trim().strip_prefix("msgType=")?.trim().parse().ok()?;

    let body_line = if msg_type == MSG_LIST {
        // 查询不需要 body
        ""
    } else {
        let (b, _r) = rest.split_once('\n')?;
        b
    };
    if msg_type != MSG_LIST && body_line.is_empty() {
        return None;
    }

    let mut form = format!("msgType={msg_type}");
    if !body_line.is_empty() {
        form.push_str("&msgBody=");
        form.push_str(&url_encode(body_line));
    }
    acc.clear();
    let env = crate::http_api::dispatch(&form, reg);
    Some(format!("{}\n", env.to_json()))
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 二进制帧：原版登录包
///
/// 布局：`[00 08 00] [len_lo len_hi] [body...]`，长度字段含头 5 字节。
fn try_binary_frame(acc: &mut Vec<u8>, reg: &Registry) -> Option<DecodedLogin> {
    if acc.len() < 5 {
        return None;
    }
    // 魔数校验（3 字节）
    if acc[0..3] != MAGIC {
        // 非原版包，丢弃首字节避免死循环
        acc.remove(0);
        return None;
    }
    // 长度：低字节在前
    let total = (acc[3] as usize) | ((acc[4] as usize) << 8);
    if total <= 5 {
        acc.remove(0);
        return None;
    }
    if acc.len() < total {
        return None;
    }
    let packet = acc[0..total].to_vec();
    acc.drain(0..total);
    decode_long_code(&packet).map(|mut d| {
        // 注册并上线
        let info = MsgOnlineUserInfo {
            id: 0,
            ip: "0.0.0.0".into(),
            port: d.port as i32,
            delay: 100,
            token: d.token.clone(),
            uid: d.uid,
            cid: d.cid,
            max_reconn: 20,
            re_delay: 5,
            birth_vill: d.vill,
            birth_area: d.area,
            birth_x: d.x,
            birth_y: d.y,
            dis_open: d.dis_open as i32,
            dis_cost: d.dis_cost,
            store_open: d.store_open as i32,
            store_title: d.store_title.clone(),
            store_info: vec![],
        };
        let res = reg.online(&[info]);
        // online() 返回每项状态；注册得到的 id 需要在注册表里按 uid 反查
        let _ = res;
        d.id = reg
            .find_id_by_uid(d.uid)
            .unwrap_or(0);
        d
    })
}

/// 解码后的登录包
#[derive(Debug, Clone, Default)]
pub struct DecodedLogin {
    pub id: i32,
    pub port: u16,
    pub token: String,
    pub uid: i32,
    pub cid: i32,
    pub vill: i32,
    pub area: i32,
    pub x: i32,
    pub y: i32,
    pub dis_open: bool,
    pub dis_cost: i32,
    pub store_open: bool,
    pub store_title: String,
}

/// 尽力解码登录包（用于排障与回放；解析失败的字段保持 0/空）
///
/// 只做**只读解析**，不假设位域绝对精确——协议细节里 tag 顺序有固定串，
/// 因此按已知锚点定位：`0x12`(port) → `20642ad802`(token) → `0x30`(uid) → `0x38`(cid)。
pub fn decode_long_code(packet: &[u8]) -> Option<DecodedLogin> {
    if packet.len() < 5 + PRE_TAIL.len() {
        return None;
    }
    if packet[0..3] != MAGIC {
        return None;
    }
    let body = &packet[5..];
    let mut d = DecodedLogin::default();

    // 定位 token 锚点 "20 64 2a d8 02"（lastError 的 tag+固定头）
    let anchor = [0x20u8, 0x64, 0x2A, 0xD8, 0x02];
    let pos = body.windows(5).position(|w| w == anchor)?;
    let after = &body[pos + 5..];
    // token 是 ASCII 的 Base64/hex 字节串；到下个 tag(0x30) 为止
    let token_end = after.iter().position(|b| *b == 0x30).unwrap_or(after.len());
    d.token = String::from_utf8_lossy(&after[..token_end]).into_owned();

    // uid：token 之后紧跟 0x30
    if token_end + 1 < after.len() {
        let (uid, used) = read_varint(&after[token_end + 1..])?;
        d.uid = uid;
        let rest = &after[token_end + 1 + used..];
        // cid：0x38
        if rest.first() == Some(&0x38) {
            if let Some((cid, u)) = read_varint(&rest[1..]) {
                d.cid = cid;
                let r2 = &rest[1 + u..];
                // vill：tag 0x58
                if let Some(p) = r2.iter().position(|b| *b == 0x58) {
                    if let Some((vill, _)) = read_varint(&r2[p + 1..]) {
                        d.vill = vill;
                    }
                }
                if let Some(p) = r2.iter().position(|b| *b == 0x60) {
                    if let Some((x, _)) = read_varint(&r2[p + 1..]) {
                        d.x = x;
                    }
                }
                if let Some(p) = r2.iter().position(|b| *b == 0x68) {
                    if let Some((y, _)) = read_varint(&r2[p + 1..]) {
                        d.y = y;
                    }
                }
            }
        }
    }
    // 频道端口：0x12 后的小整数（出现在 body 前部）
    if let Some(p) = body.iter().position(|b| *b == 0x18) {
        if let Some((port, _)) = read_varint(&body[p + 1..]) {
            d.port = port.max(0) as u16;
        }
    }
    Some(d)
}

/// 读 protobuf varint，返回 (值, 消耗字节数)
fn read_varint(buf: &[u8]) -> Option<(i32, usize)> {
    let mut v: u64 = 0;
    for (i, b) in buf.iter().take(10).enumerate() {
        v |= ((*b & 0x7F) as u64) << (7 * i);
        if *b & 0x80 == 0 {
            return Some((v as i32, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn int_to_hex_single_byte() {
        assert_eq!(int_to_hex(0), "00");
        assert_eq!(int_to_hex(5), "05");
        assert_eq!(int_to_hex(127), "7F");
    }

    #[test]
    fn int_to_hex_port_roundtrip() {
        // 10011 = 0x271B → 需要 3 组 128 进制
        let h = int_to_hex(10011);
        assert_eq!(h.len() % 2, 0, "必须是整字节: {h}");
    }

    #[test]
    fn encode_long_code_has_magic_and_key() {
        let s = RobotSnapshot {
            id: 0, uid: 21, cid: 0, port: 10011,
            token: "QUJD".into(),
            cur_vill: 2, cur_area: 1, cur_x: 300, cur_y: 150,
            max_reconn: 20, re_delay: 5, stopped_by_user: false,
            store_open: false, store_title: String::new(),
            dis_open: false, dis_cost: 0,
            via_plugin: false,
        };
        let key = "<ROBOT_LICENSE_KEY>";
        let pkt = encode_long_code(&s, key);
        assert!(pkt.len() > 100, "包应有实际内容, 实际 {}", pkt.len());
        // 前 3 字节魔数
        assert_eq!(&pkt[0..3], &MAGIC, "应以魔数 00 08 00 开头");
        // 通讯密钥以字节形式出现在包内
        assert!(
            pkt.windows(key.len()).any(|w| w == key.as_bytes()),
            "应含通讯密钥字节"
        );
        // token 经「hex 文本 → decode」往返后，在包里是它的**原始 ASCII 字节**
        // （原版 ByteToHexString + HexStringToBytes 就是这层往返）
        assert!(
            pkt.windows(4).any(|w| w == b"QUJD"),
            "包内应含 token 原始字节 QUJD"
        );
    }

    #[test]
    fn encoded_length_field_is_low_high() {
        let s = RobotSnapshot {
            id: 0, uid: 1, cid: 0, port: 10011,
            token: "QUJD".into(),
            cur_vill: 2, cur_area: 1, cur_x: 1, cur_y: 1,
            max_reconn: 20, re_delay: 5, stopped_by_user: false,
            store_open: false, store_title: String::new(),
            dis_open: false, dis_cost: 0,
            via_plugin: false,
        };
        let pkt = encode_long_code(&s, "K");
        let total = pkt.len();
        let declared = (pkt[3] as usize) | ((pkt[4] as usize) << 8);
        assert_eq!(declared, total, "长度字段必须等于实际长度（低字节在前）");
    }

    #[test]
    fn encoded_yy_length_fits_in_one_byte() {
        // YY = 总长 - 0x138；包通常小于 312，因此 YY 多为 0，但不能溢出
        let s = RobotSnapshot {
            id: 0, uid: 100, cid: 0, port: 10011,
            token: "QUJD".into(),
            cur_vill: 2, cur_area: 1, cur_x: 500, cur_y: 250,
            max_reconn: 20, re_delay: 5, stopped_by_user: false,
            store_open: true, store_title: "收装备".into(),
            dis_open: false, dis_cost: 0,
            via_plugin: false,
        };
        let pkt = encode_long_code(&s, "K");
        assert!(!pkt.is_empty());
        assert!(pkt.len() < 0x138, "普通包应短于 312 字节，实际 {}", pkt.len());
    }

    #[test]
    fn store_title_affects_packet_length() {
        let base = RobotSnapshot {
            id: 0, uid: 21, cid: 0, port: 10011,
            token: "QUJD".into(),
            cur_vill: 2, cur_area: 1, cur_x: 300, cur_y: 150,
            max_reconn: 20, re_delay: 5, stopped_by_user: false,
            store_open: true, store_title: String::new(),
            dis_open: false, dis_cost: 0,
            via_plugin: false,
        };
        let mut with_title = base.clone();
        with_title.store_title = "收装备".into();
        let a = encode_long_code(&base, "K").len();
        let b = encode_long_code(&with_title, "K").len();
        assert!(b > a, "有摊位名的包应更长: {a} vs {b}");
    }

    #[test]
    fn decompose_disables_store_in_packet() {
        // 用相同 dis_cost 避免"分解费用编码长度"干扰长度对比
        let mk = |dis: bool, store: bool| RobotSnapshot {
            id: 0, uid: 21, cid: 0, port: 10011,
            token: "QUJD".into(),
            cur_vill: 2, cur_area: 1, cur_x: 1, cur_y: 1,
            max_reconn: 20, re_delay: 5, stopped_by_user: false,
            store_open: store, store_title: "收装备".into(),
            dis_open: dis, dis_cost: 0,
            via_plugin: false,
        };
        let only_store = encode_long_code(&mk(false, true), "K");
        let both = encode_long_code(&mk(true, true), "K");
        // 都开时，摊位名（9 字节 UTF-8 + 1 字节长度）不应写入
        assert!(
            both.len() < only_store.len(),
            "分解优先时不应写入摊位名: {} vs {}",
            both.len(),
            only_store.len()
        );
        // 且摊位名的 UTF-8 字节不应出现在 both 里
        let title = "收装备".as_bytes();
        assert!(
            !both.windows(title.len()).any(|w| w == title),
            "both 包内不应出现摊位名字节"
        );
        assert!(
            only_store.windows(title.len()).any(|w| w == title),
            "only_store 包内应出现摊位名字节"
        );
    }

    #[test]
    fn text_frame_parses_list() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        let mut acc = b"msgType=1\n".to_vec();
        let out = try_text_frame(&mut acc, &reg).expect("应解析出响应");
        assert!(out.contains("\"msgType\":1"));
        assert!(acc.is_empty(), "解析后应清空缓冲");
    }

    #[test]
    fn text_frame_requires_body_for_create() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        let mut acc = b"msgType=4\n".to_vec();
        assert!(try_text_frame(&mut acc, &reg).is_none(), "缺 body 时不应出响应");
    }

    #[test]
    fn text_frame_create_and_list() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        let mut acc = b"msgType=2\n{\"key\":\"K\",\"userinfos\":[{\"uid\":21,\"port\":10011,\"token\":\"T\"}]}\n".to_vec();
        let out = try_text_frame(&mut acc, &reg).expect("应解析");
        assert!(out.contains("CREATE_NO_ERROR"), "实际: {out}");
        assert_eq!(reg.count(), 1);
    }
}
