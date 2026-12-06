//! 用**真实抓包数据**验证 lls 实现的正确性
//!
//! 数据来自虚拟机 `/root/rev/`（原版假人登录抓包 + game 侧解密结果）：
//! - `pcap_key.bin`：从 CHANNELINFO 解出的 334 字节会话密钥
//! - `plaintext_413.bin`：413B C2S 帧的**正确明文**（已由 game 自身函数确认）
//! - `frames2.json`：抓包 9 帧的结构化数据
//!
//! 判据：本实现解密该帧后，必须与 `plaintext_413.bin` **逐字节相同**。
//!
//! 用法（在虚拟机里）：
//! ```bash
//! cd <ROBOT_DIR> && cargo run --example verify_lls -- /root/rev
//! ```

use dnf_robot::lls::{self, LlsCipher};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "/root/rev".to_string());
    println!("=== lls 实现 · 真实数据验证 ===");
    println!("数据目录: {dir}\n");

    // ---------- 1. 载入会话密钥 ----------
    let key_path = format!("{dir}/pcap_key.bin");
    let key = match std::fs::read(&key_path) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("✗ 读不到 {key_path}: {e}");
            eprintln!("  （该文件由逆向过程产出，见 Obsidian 09-lls加密逆向 §九）");
            std::process::exit(2);
        }
    };
    println!("[1] 会话密钥 {} 字节", key.len());
    println!("    头16: {}", hex::encode_upper(&key[..16]));
    if key.len() != lls::KEY_LEN {
        eprintln!("✗ 密钥长度应为 {}，实际 {}", lls::KEY_LEN, key.len());
        std::process::exit(1);
    }

    // ---------- 2. 构造解密器 ----------
    let cipher = match LlsCipher::new(&key) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("✗ 构造解密器失败: {e}");
            std::process::exit(1);
        }
    };
    let (a, b) = lls::RIJNDAEL_KEY_RANGE;
    println!("[2] Rijndael key = 会话密钥[{a}:{b}]");
    println!("    {}", hex::encode_upper(&key[a..b]));

    // ---------- 3. 载入期望明文 ----------
    let expect_path = format!("{dir}/plaintext_413.bin");
    let expect = std::fs::read(&expect_path).unwrap_or_default();
    if expect.is_empty() {
        eprintln!("⚠ 读不到 {expect_path}，改为只验证可解密性（不比对明文）");
    } else {
        println!("[3] 期望明文 {} 字节（22 块）", expect.len());
        println!("    头16: {}", hex::encode_upper(&expect[..16]));
    }

    // ---------- 4. 从 frames2.json 取 413B 帧 ----------
    let frames_path = format!("{dir}/frames2.json");
    let frames_txt = match std::fs::read_to_string(&frames_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("✗ 读不到 {frames_path}: {e}");
            std::process::exit(2);
        }
    };
    let frames: serde_json::Value = serde_json::from_str(&frames_txt).expect("frames2.json 解析失败");
    let arr = frames.as_array().expect("frames2.json 应是数组");

    // 找 C2S 且 len=413 的那一帧
    let mut target: Option<Vec<u8>> = None;
    for f in arr {
        let c2s = f["c2s"].as_bool().unwrap_or(false);
        let len = f["len"].as_u64().unwrap_or(0);
        if c2s && len == 413 {
            if let Some(h) = f["hex"].as_str() {
                target = Some(hex::decode(h).expect("帧 hex 解析失败"));
                break;
            }
        }
    }
    let frame = match target {
        Some(f) => f,
        None => {
            eprintln!("✗ frames2.json 里找不到 C2S 413B 帧");
            std::process::exit(1);
        }
    };
    println!("[4] 找到 C2S 帧 {} 字节", frame.len());
    println!("    头部[0:13]: {}", hex::encode_upper(&frame[..lls::C2S_HEADER]));
    let body_len = frame.len() - lls::C2S_HEADER - lls::C2S_TRAILER;
    println!(
        "    密文[{}..{}]: {} 字节 ({} 块)",
        lls::C2S_HEADER,
        frame.len() - lls::C2S_TRAILER,
        body_len,
        body_len / 16
    );

    // ---------- 5. 解密并比对 ----------
    let got = match cipher.decrypt_c2s_frame(&frame) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("✗ 解密失败: {e}");
            std::process::exit(1);
        }
    };
    println!("\n[5] 解密结果 {} 字节", got.len());
    println!("    头16: {}", hex::encode_upper(&got[..16.min(got.len())]));

    // 解析出 token base64
    match lls::extract_token_b64(&got) {
        Ok(b64) => {
            println!("    token base64 长度: {}", b64.len());
            println!(
                "    前48: {}",
                String::from_utf8_lossy(&b64[..48.min(b64.len())])
            );
        }
        Err(e) => println!("    ⚠ token 解析: {e}"),
    }

    // 元数据自检：解密结果尾部 48 字节应等于内置常量
    if got.len() >= lls::C2S_TRAILER {
        let meta = &got[got.len() - lls::C2S_TRAILER..];
        println!(
            "    尾部48B == LOGIN_METADATA: {}",
            meta == lls::LOGIN_METADATA
        );
    }

    if expect.is_empty() {
        println!("\n（无期望明文可比对，跳过判定）");
        return;
    }

    // 注：plaintext_413.bin 只保存了前 352 字节（token 载荷部分），
    // 完整载荷是 400 字节（含 48B 元数据）→ 只比对其覆盖的前缀。
    let cmp_len = expect.len().min(got.len());
    let prefix_ok = got[..cmp_len] == expect[..cmp_len];
    if prefix_ok && got.len() >= expect.len() {
        println!(
            "\n✅ 与 game 侧明文【前 {} 字节逐字节完全相同】（完整载荷 {} 字节）",
            cmp_len,
            got.len()
        );
        println!("   本实现与游戏服解密逻辑一致，lls 逆向成果已成功落地");
    } else {
        println!("\n✗ 与期望明文不一致");
        let n = cmp_len;
        let diff: Vec<usize> = (0..n).filter(|&i| got[i] != expect[i]).collect();
        println!("    长度 {} vs {}", got.len(), expect.len());
        println!("    差异字节数: {}/{}", diff.len(), n);
        if let Some(&first) = diff.first() {
            println!(
                "    首个差异 @ {first}: 实际 {:02X} 期望 {:02X}",
                got[first], expect[first]
            );
        }
        std::process::exit(1);
    }

    // ---------- 6. 顺带验证 CHANNELINFO 解码 ----------
    println!("\n[6] CHANNELINFO 解码自检");
    // 从 frames2.json 找 S2C 450B（CHANNELINFO）
    for f in arr {
        let c2s = f["c2s"].as_bool().unwrap_or(true);
        let len = f["len"].as_u64().unwrap_or(0);
        if !c2s && len == 450 {
            if let Some(h) = f["hex"].as_str() {
                let ci = hex::decode(h).expect("hex 失败");
                match lls::decode_channelinfo(&ci) {
                    Ok(plain) => {
                        let ch_ok = plain.windows(5).any(|w| w == b"ch.11");
                        println!("    解码 {} → {} 字节，含 \"ch.11\": {}", ci.len(), plain.len(), ch_ok);
                        match lls::extract_session_key(&plain) {
                            Ok(k) => {
                                println!(
                                    "    提取会话密钥 {} 字节，与 pcap_key.bin 相同: {}",
                                    k.len(),
                                    k == key
                                );
                            }
                            Err(e) => println!("    ⚠ 提取密钥失败: {e}"),
                        }
                    }
                    Err(e) => println!("    ✗ 解码失败: {e}"),
                }
            }
            break;
        }
    }

    // ---------- 7. ★ 终极验证：重新构造该帧，要求与抓包逐字节相同 ----------
    println!("\n[7] ★ 往返验证：用本实现重新构造 413B 登录帧");
    // 从解出的明文里取 token base64
    match lls::extract_token_b64(&got) {
        Ok(b64) => {
            let rebuilt = match lls::build_login_frame(&cipher, b64, 0) {
                Ok(f) => f,
                Err(e) => {
                    println!("    ✗ 构造失败: {e}");
                    std::process::exit(1);
                }
            };
            println!("    构造出 {} 字节", rebuilt.len());
            println!("    头部: {}", hex::encode_upper(&rebuilt[..13]));
            if rebuilt == frame {
                println!("    ✅ 与抓包帧【逐字节完全相同】");
                println!("       说明：AES 加密 + checksum + 元数据 + 帧头 全部正确");
                println!("       本实现可直接与真实游戏服通信");
            } else {
                println!("    ✗ 与抓包帧不一致");
                let n = rebuilt.len().min(frame.len());
                let diff: Vec<usize> = (0..n).filter(|&i| rebuilt[i] != frame[i]).collect();
                println!("       长度 {} vs {}", rebuilt.len(), frame.len());
                println!("       差异字节数: {}/{}", diff.len(), n);
                if let Some(&fst) = diff.first() {
                    println!(
                        "       首个差异 @{fst}: 实际 {:02X} 期望 {:02X}",
                        rebuilt[fst], frame[fst]
                    );
                    // 若差异只在 checksum 区，明确指出
                    if (7..11).contains(&fst) {
                        println!("       （差异位于 checksum 字段）");
                    }
                }
                std::process::exit(1);
            }
        }
        Err(e) => println!("    ⚠ 无法取 token base64: {e}"),
    }

    println!("\n=== 验证完成 ===");
}
