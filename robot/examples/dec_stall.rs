//! 解密抓包里的摆摊包（sub=88 建店 / sub=90 上架），拿真人的权威载荷格式。
//!
//! 用法：cargo run --release --example dec_stall -- /root/rev/stall.pcap
//!
//! ★★ 先自检再解真人 ★★
//! 我们自己的假人发的 sub=88/90 明文是**已知的**（代码里构造的），
//! 用它验证「帧切分 + 密钥提取 + 算法选择」三件事都对，
//! 然后再去解真人的包 —— 否则解出乱码根本分不清是包切错还是密钥错。

use dnf_robot::lls::{self, LlsCipher};
use std::collections::BTreeMap;
use std::io::Read;

/// C2S 帧头长度（`build_frame` 用 13）
const C2S_HEADER: usize = 13;
/// S2C 帧头长度（`S2C_HEADER`）
const S2C_HEADER: usize = 15;

#[derive(Clone)]
struct Pkt {
    src: [u8; 4],
    dst: [u8; 4],
    sport: u16,
    dport: u16,
    payload: Vec<u8>,
}

fn parse_pcap(path: &str) -> Vec<Pkt> {
    let mut f = std::fs::File::open(path).unwrap();
    let mut all = Vec::new();
    f.read_to_end(&mut all).unwrap();
    let mut i = 24usize;
    let mut out = Vec::new();
    while i + 16 <= all.len() {
        let caplen = u32::from_le_bytes(all[i + 8..i + 12].try_into().unwrap()) as usize;
        i += 16;
        if i + caplen > all.len() {
            break;
        }
        let pkt = &all[i..i + caplen];
        i += caplen;
        if pkt.len() < 34 {
            continue;
        }
        let ip = &pkt[14..];
        if ip.len() < 20 || ip[9] != 6 {
            continue;
        }
        let ihl = ((ip[0] & 0x0f) as usize) * 4;
        let tcp = &ip[ihl..];
        if tcp.len() < 20 {
            continue;
        }
        let doff = ((tcp[12] >> 4) as usize) * 4;
        let total = u16::from_be_bytes(ip[2..4].try_into().unwrap()) as usize;
        let avail = total.saturating_sub(ihl + doff);
        let ln = avail.min(tcp.len().saturating_sub(doff));
        if ln == 0 {
            continue;
        }
        out.push(Pkt {
            src: [ip[12], ip[13], ip[14], ip[15]],
            dst: [ip[16], ip[17], ip[18], ip[19]],
            sport: u16::from_be_bytes(tcp[0..2].try_into().unwrap()),
            dport: u16::from_be_bytes(tcp[2..4].try_into().unwrap()),
            payload: tcp[doff..doff + ln].to_vec(),
        });
    }
    out
}

/// 按 total 字段切帧。
///
/// ★ total（`[3:7]` 小端 u32）= **头部 + 密文** 的总长，
///   所以切帧本身与方向无关；只有取 body 时的偏移与方向有关。
fn split_frames(buf: &[u8], hdr: usize) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut frames = Vec::new();
    let mut off = 0usize;
    while off + 7 <= buf.len() {
        let total = u32::from_le_bytes(buf[off + 3..off + 7].try_into().unwrap()) as usize;
        // 长度明显不合理 → 说明切歪了，放弃剩余
        if total < hdr || total > 64 * 1024 {
            break;
        }
        if off + total > buf.len() {
            break;
        }
        frames.push(buf[off..off + total].to_vec());
        off += total;
    }
    (frames, buf[off..].to_vec())
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/root/rev/stall.pcap".into());
    let pkts = parse_pcap(&path);
    println!("总包数: {}", pkts.len());

    // 按「客户端源端口 + 客户端 IP」分组，真人和假人天然分开
    let mut conns: BTreeMap<(String, u16), Vec<(bool, Vec<u8>)>> = BTreeMap::new();
    for p in &pkts {
        let is_client = p.dport == 10011;
        let key = match conns_key(p) {
            Some(k) => k,
            None => continue,
        };
        conns.entry(key).or_default().push((is_client, p.payload.clone()));
    }
    println!("连接数: {}\n", conns.len());

    for ((ip, cport), frames) in &conns {
        // 1) 先把 S2C 字节全部拼接再切帧 —— CHANNELINFO（数百字节）常被 TCP 分段，
        //    逐段切帧会拿不到完整首帧，导致密钥提取失败。
        let mut s2c_acc: Vec<u8> = Vec::new();
        let mut c2s_acc: Vec<u8> = Vec::new();
        for (is_c2s, data) in frames {
            if *is_c2s {
                c2s_acc.extend_from_slice(data);
            } else {
                s2c_acc.extend_from_slice(data);
            }
        }
        let (s2c, _) = split_frames(&s2c_acc, S2C_HEADER);

        let mut cipher: Option<LlsCipher> = None;
        for cand in &s2c {
            if cand.len() < 300 {
                continue;
            }
            if let Ok(c) = LlsCipher::from_channelinfo(cand) {
                cipher = Some(c);
                break;
            }
        }
        let Some(cipher) = cipher else {
            println!("===== 连接 {ip}:{cport}  未取到 CHANNELINFO（S2C {} 帧）=====\n",
                s2c.len());
            continue;
        };
        println!(
            "===== 连接 {ip}:{cport}  会话密钥={} =====",
            hex::encode(&cipher.session_key()[..16])
        );

        // 2) 把所有 C2S 字节拼起来再切帧
        let (c2s, _) = split_frames(&c2s_acc, C2S_HEADER);
        let mut shown = 0;
        for raw in &c2s {
            let sub = u16::from_le_bytes(raw[1..3].try_into().unwrap());
            if sub != 88 && sub != 90 && sub != 17 {
                continue;
            }
            let body = &raw[C2S_HEADER..];
            let algo = lls::crypto_type(sub);
            let dec = match cipher.decrypt_with(algo, body) {
                Ok(d) => d,
                Err(e) => {
                    println!("  sub={sub} 解密失败: {e}");
                    continue;
                }
            };
            shown += 1;
            println!("  --- C2S sub={sub} 密文 {} → 明文 {} 字节 ---", body.len(), dec.len());
            println!("      {}", hex::encode(&dec));
            if sub == 88 && dec.len() >= 8 {
                println!(
                    "      解析: village={} area={} x={} y={} dollSlot=0x{:04X}",
                    dec[0],
                    dec[1],
                    i16::from_le_bytes(dec[2..4].try_into().unwrap()),
                    i16::from_le_bytes(dec[4..6].try_into().unwrap()),
                    u16::from_le_bytes(dec[6..8].try_into().unwrap()),
                );
            }
            if sub == 90 {
                parse_90(&dec);
            }
        }
        if shown == 0 {
            println!("  （无 88/90 包）");
        }
        println!();
    }
}

fn fmt_ip(a: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
}

/// 统一算出「(客户端IP, 客户端端口)」
///
/// 客户端 = 10011 端口【之外】的那一端。
/// （之前按方向分别取 src/dst，一旦 pcap 里出现回环/镜像就会分裂成两个 key）
fn conns_key(p: &Pkt) -> Option<(String, u16)> {
    if p.dport == 10011 {
        Some((fmt_ip(p.src), p.sport))
    } else if p.sport == 10011 {
        Some((fmt_ip(p.dst), p.dport))
    } else {
        None
    }
}

/// 解析 CompleteDisplay 明文
fn parse_90(d: &[u8]) {
    if d.len() < 4 {
        println!("      太短");
        return;
    }
    let name_len = i32::from_le_bytes(d[0..4].try_into().unwrap()) as usize;
    if name_len > 0x29 || d.len() < 4 + name_len + 1 {
        println!("      ★ 名称长度异常 {name_len} ⇒ 解密结果不可信（帧切分或密钥不对）");
        return;
    }
    let name = String::from_utf8_lossy(&d[4..4 + name_len]);
    let mut p = 4 + name_len;
    while p < d.len() && d[p] == 0 {
        p += 1;
    }
    let item_count = d[p];
    p += 1;
    println!("      摊位名=\"{name}\"  商品数={item_count}");
    for i in 0..item_count as usize {
        if p + 13 > d.len() {
            println!("      第 {i} 项数据不足");
            break;
        }
        let slot_no = i16::from_le_bytes(d[p..p + 2].try_into().unwrap());
        let price = i32::from_le_bytes(d[p + 2..p + 6].try_into().unwrap());
        let space = d[p + 6];
        let inven_slot = i16::from_le_bytes(d[p + 7..p + 9].try_into().unwrap());
        let qty = i32::from_le_bytes(d[p + 9..p + 13].try_into().unwrap());
        p += 13;
        println!(
            "      商品[{i}] 摊位格={:<3} 价格={:<9} space={:<3} 背包槽={:<5} 数量={}",
            slot_no, price, space, inven_slot, qty
        );
    }
    if p + 2 <= d.len() {
        println!(
            "      dollSlot=0x{:04X}  剩余 {} 字节",
            u16::from_le_bytes(d[p..p + 2].try_into().unwrap()),
            d.len() - p - 2
        );
    }
}
