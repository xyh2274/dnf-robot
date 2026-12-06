//! lls 通信加密 —— **已逆向完整的实现**
//!
//! 逆向过程与证据见 Obsidian `假人系统/09-lls加密逆向.md`。
//! 本模块是该笔记「⭐ 完整算法」章节的可执行版本，**端到端已验证**。
//!
//! # 完整协议流程
//!
//! ```text
//! ① 连上 game:10011（源 IP 必须 = <ROBOT_BIND_IP>，否则立刻 FIN）
//!
//! ② 收 CHANNELINFO（S2C 450B）：
//!      明文 = ror8(密文[i], 2) ^ 0xB5      ← 加密区从帧 offset 7 开始
//!      明文[8:342] = 334 字节【会话密钥】   ← 每进程随机的「密钥表」
//!
//! ③ 后续会话帧（C2S 为例）：
//!      [0:13]    13 字节头部（明文）
//!      [13:..]   AES-128-ECB 密文（N×16）
//!      [末尾 48] 48 字节尾部
//!
//! ④ 解密出的明文结构：
//!      u32le(0) + u32le(base64长度) + base64(token)
//!
//! ⑤ token = base64 解码 → 256B RSA 块
//!      服务端用【公钥】运算验证（RSA_public_decrypt，PKCS#1 v1.5）
//!      还原出 P1 ‖ %010X(uid) ‖ P2
//! ```
//!
//! # 关键事实（避免重蹈覆辙）
//!
//! - **会话密钥每进程随机**（game 启动时 `rand()` 生成），通过 CHANNELINFO 下发。
//!   所以**不能硬编码密钥**，必须解析 CHANNELINFO。同一进程内多次连接密钥相同。
//! - **CryptoType = sub % 14**，不是 %15（实测修正）。
//! - Rijndael 用的 key = 会话密钥 `[8:24]`（16 字节），**不是** `[16:32]`。
//! - token 在 wire 上是 **base64 文本**，不是裸 256 字节 RSA 块。

use crate::error::{Error, Result};
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;
// lls 多算法链路：`sub % 14` 决定算法（见 Obsidian 09 §29）
//   sub=2 SetIP → BlowFish；sub=4 SelectCharac → TwoFish
use aes::cipher::generic_array::GenericArray;
use blowfish::Blowfish;
use twofish::Twofish;

/// CHANNELINFO 的外层变换常量（`ror8(b, 2) ^ 0xB5`）
pub const CI_XOR: u8 = 0xB5;
/// CHANNELINFO 的旋转位数
pub const CI_ROT: u32 = 2;
/// CHANNELINFO 加密区在帧内的起始偏移
pub const CI_BODY_OFFSET: usize = 7;
/// 会话密钥在 CHANNELINFO 明文中的偏移与长度
pub const KEY_OFFSET: usize = 8;
pub const KEY_LEN: usize = 334;
/// Rijndael 用的密钥切片（会话密钥内）
///
/// 由 [`KEY_SLICES`] 派生（type 1 = Rijndael），避免两处定义漂移。
pub const RIJNDAEL_KEY_RANGE: (usize, usize) = KEY_SLICES[1];
/// Rijndael 的算法编号
pub const RIJNDAEL_TYPE: u8 = 1;
/// C2S 帧头部长度 / 尾部长度
pub const C2S_HEADER: usize = 13;
pub const C2S_TRAILER: usize = 48;
/// 算法总数（CryptoType = sub % 14）
pub const ALGO_COUNT: u8 = 14;

/// 权威密钥切片表：`(start, end)`，按 `Cipher::Initialize` 的注册顺序累加
///
/// # 来源（**源码级**，非推算）
///
/// 台服 1031 服务端源码重建 [rednf](https://github.com/LoyieKing/rednf)：
/// - 顺序：`Game/Cipher.h` 的 `enum CRYPTO_GRAPH_TYPE`（0=SHIFT … 13=ANUBIS）
/// - 长度：`Game/CNCrypto.cpp` 的 `LTC_WRAPPER_DEF` 宏参数 + `GetKeySize_*.inc`
/// - 规则：`Game/Cipher/Initialize.inc`
///   ```c
///   for (i = 0; i < CRYPTO_GRAPH_MAX; ++i) {
///       int ks = m_graphs[i]->GetKeySize();
///       m_graphs[i]->Initialize(key, ks);
///       key += ks;  keyLen -= ks;      // 顺序累加
///   }
///   ```
///
/// 累加合计 **恰好 334 字节**，与 CHANNELINFO 下发的 blob 长度完全吻合。
///
/// # 印证
///
/// 其中 `Rijndael` = `[8:24]`，与「全窗口暴力反推」唯一命中的结果一致
/// （见 Obsidian `09-lls加密逆向` §7.12）——两条独立路径互证。
///
/// ⚠️ 早期笔记按「注册顺序 × 各自 GetKeyLength」推算时把 0 号误当成 Kasumi(16)，
/// 实际是 **Shift(8)**，导致整表错位。
pub const KEY_SLICES: [(usize, usize); ALGO_COUNT as usize] = [
    (0, 8),     // 0  Shift    (key 8,  block 4)
    (8, 24),    // 1  Rijndael (key 16, block 16) ★ 登录链路用的就是它
    (24, 80),   // 2  BlowFish (key 56, block 8)
    (80, 140),  // 3  RC6      (key 60, block 16)
    (140, 172), // 4  TwoFish  (key 32, block 16)
    (172, 188), // 5  Tea      (key 16, block 16)
    (188, 204), // 6  Kasumi   (key 16, block 8)
    (204, 220), // 7  XTea     (key 16, block 8)
    (220, 236), // 8  Noekeon  (key 16, block 16)
    (236, 252), // 9  Khazad   (key 16, block 8)
    (252, 268), // 10 Cast5    (key 16, block 8)
    (268, 278), // 11 Skipjack (key 10, block 8) ← 登录**成功**回复 sub=53 用这个
    (278, 318), // 12 Multi2   (key 40, block 8)
    (318, 334), // 13 Anubis   (key 16, block 16)
];

/// 各算法的块大小（源码 `LTC_WRAPPER_DEF` 参数 / `GetBlockSize_*.inc`）
pub const BLOCK_SIZES: [usize; ALGO_COUNT as usize] =
    [4, 16, 8, 16, 16, 16, 8, 8, 16, 8, 8, 8, 8, 16];

/// 取某算法的密钥切片
pub fn key_slice(t: u8) -> (usize, usize) {
    KEY_SLICES[(t % ALGO_COUNT) as usize]
}

/// 取某算法的块大小
pub fn block_size(t: u8) -> usize {
    BLOCK_SIZES[(t % ALGO_COUNT) as usize]
}

/// 8 位右循环移位
#[inline]
pub fn ror8(b: u8, n: u32) -> u8 {
    let n = n & 7;
    if n == 0 {
        b
    } else {
        (b >> n) | (b << (8 - n))
    }
}

/// 8 位左循环移位
#[inline]
pub fn rol8(b: u8, n: u32) -> u8 {
    let n = n & 7;
    if n == 0 {
        b
    } else {
        (b << n) | (b >> (8 - n))
    }
}

/// 解码 CHANNELINFO 帧体：`ror8(b, 2) ^ 0xB5`
///
/// 入参是**整帧**（含头部），函数内部自动跳过 [`CI_BODY_OFFSET`]。
pub fn decode_channelinfo(frame: &[u8]) -> Result<Vec<u8>> {
    if frame.len() <= CI_BODY_OFFSET {
        return Err(Error::Protocol(format!(
            "CHANNELINFO 帧太短: {} 字节",
            frame.len()
        )));
    }
    Ok(frame[CI_BODY_OFFSET..]
        .iter()
        .map(|&b| ror8(b, CI_ROT) ^ CI_XOR)
        .collect())
}

/// 编码 CHANNELINFO 帧体（逆运算，用于测试/自造帧）
pub fn encode_channelinfo_body(plain: &[u8]) -> Vec<u8> {
    plain
        .iter()
        .map(|&b| rol8(b ^ CI_XOR, CI_ROT))
        .collect()
}

/// 从 CHANNELINFO 明文里提取 334 字节会话密钥
///
/// # 判据
///
/// 明文结构为 `[8字节前缀][334字节密钥][u32le=5]["ch."…]`。
/// 本函数用「`u32le` 长度字段 + `ch.` 前缀」做结构校验，
/// 校验失败则退回固定偏移 [`KEY_OFFSET`]（并在 debug 日志里提示）。
pub fn extract_session_key(ci_plain: &[u8]) -> Result<Vec<u8>> {
    if ci_plain.len() < KEY_OFFSET + KEY_LEN {
        return Err(Error::Protocol(format!(
            "CHANNELINFO 明文太短: {} 字节（需要 ≥ {}）",
            ci_plain.len(),
            KEY_OFFSET + KEY_LEN
        )));
    }

    // 结构校验：密钥后紧跟 u32le(频道名长度) + "ch."
    let after = KEY_OFFSET + KEY_LEN;
    if ci_plain.len() >= after + 8 {
        let name_len = u32::from_le_bytes([
            ci_plain[after],
            ci_plain[after + 1],
            ci_plain[after + 2],
            ci_plain[after + 3],
        ]) as usize;
        let name = &ci_plain[after + 4..];
        if name_len > 0 && name_len <= 32 && name.starts_with(b"ch.") {
            log::debug!(
                "CHANNELINFO 结构校验通过：频道名 {}",
                String::from_utf8_lossy(&name[..name_len.min(name.len())])
            );
            return Ok(ci_plain[KEY_OFFSET..after].to_vec());
        }
    }

    log::debug!("CHANNELINFO 结构校验未通过，按固定偏移取密钥");
    Ok(ci_plain[KEY_OFFSET..after].to_vec())
}

/// lls 会话加密器（AES-128-ECB）
///
/// 密钥来自 CHANNELINFO 的会话密钥表，切片 [`RIJNDAEL_KEY_RANGE`]。
pub struct LlsCipher {
    cipher: Aes128,
    /// 会话密钥（334 字节，保留以便按需派生其他算法）
    session_key: Vec<u8>,
}

impl LlsCipher {
    /// 从 334 字节会话密钥构造
    pub fn new(session_key: &[u8]) -> Result<Self> {
        let (a, b) = RIJNDAEL_KEY_RANGE;
        if session_key.len() < b {
            return Err(Error::Protocol(format!(
                "会话密钥太短: {} 字节（需要 ≥ {b}）",
                session_key.len()
            )));
        }
        let k = &session_key[a..b];
        let cipher = Aes128::new_from_slice(k)
            .map_err(|e| Error::Protocol(format!("AES key 初始化失败: {e}")))?;
        Ok(Self {
            cipher,
            session_key: session_key.to_vec(),
        })
    }

    /// 从 CHANNELINFO **整帧**直接构造（解析密钥 + 初始化）
    pub fn from_channelinfo(frame: &[u8]) -> Result<Self> {
        let plain = decode_channelinfo(frame)?;
        let key = extract_session_key(&plain)?;
        Self::new(&key)
    }

    /// 会话密钥原文（排障用）
    pub fn session_key(&self) -> &[u8] {
        &self.session_key
    }

    /// 解密一段密文（长度必须是 16 的倍数；非整块尾部原样透传）
    ///
    /// 与 game 侧 `Cipher::Decrypt` 行为一致：整块 ECB，不足一块的部分不动。
    pub fn decrypt(&self, data: &[u8]) -> Vec<u8> {
        let mut out = data.to_vec();
        let blocks = out.len() / 16;
        for i in 0..blocks {
            let mut blk = aes::Block::clone_from_slice(&out[i * 16..i * 16 + 16]);
            self.cipher.decrypt_block(&mut blk);
            out[i * 16..i * 16 + 16].copy_from_slice(&blk);
        }
        out
    }

    /// 加密一段明文
    pub fn encrypt(&self, data: &[u8]) -> Vec<u8> {
        let mut out = data.to_vec();
        let blocks = out.len() / 16;
        for i in 0..blocks {
            let mut blk = aes::Block::clone_from_slice(&out[i * 16..i * 16 + 16]);
            self.cipher.encrypt_block(&mut blk);
            out[i * 16..i * 16 + 16].copy_from_slice(&blk);
        }
        out
    }

    // ── 多算法支持（`sub % 14` 选算法；见 Obsidian 09 §29）─────────────────
    //
    // 服务端按 `sub % 14` 选算法解密，故**发送方必须用同一算法加密**。
    // 密钥取 `KEY_SLICES[algo]` 切片（与算法一一对应）。

    /// 按算法编号加密（`algo` 即 `sub % 14`）
    ///
    /// 空载荷直接返回空（无需加密）——这是 `sub=7` 这类纯头包能工作的原因。
    pub fn encrypt_with(&self, algo: u8, data: &[u8]) -> Result<Vec<u8>> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        match algo % ALGO_COUNT {
            1 => Ok(self.encrypt(data)),
            2 => self.crypt_blowfish(data, true),
            3 => self.crypt_rc6(data),
            4 => self.crypt_twofish(data, true),
            6 => self.crypt_kasumi(data),
            7 => Ok(self.crypt_xtea(data, true)?),
            9 => self.crypt_khazad(data),
            10 => self.crypt_cast5(data),
            _ => Err(Error::Protocol(format!(
                "encrypt_with 未实现算法 {algo}={}（该 sub 暂不支持发送）",
                algo_name(algo % ALGO_COUNT)
            ))),
        }
    }

    /// Kasumi（algo=6，key 16B 切片 `[204:220]`，block 8B，ECB）
    ///
    /// 3GPP TS 35.202 标准算法（3GPP Kasumi）。
    /// 用途：`sub=90`（`Dispatcher_CompleteDisplay`，**摆摊上架**）。
    fn crypt_kasumi(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (a, b) = key_slice(6);
        let k = &self.session_key[a..b];
        if k.len() < crate::kasumi::KEY_SIZE {
            return Err(Error::Protocol(format!(
                "Kasumi key 不足 {} 字节（切片 [{a}:{b}] 得 {}）",
                crate::kasumi::KEY_SIZE,
                k.len()
            )));
        }
        crate::kasumi::encrypt_ecb(&k[..crate::kasumi::KEY_SIZE], data)
            .ok_or_else(|| Error::Protocol("Kasumi 加密失败".into()))
    }

    /// Kasumi 解密（ECB）
    ///
    /// 仅用于**离线解密抓包**（还原真人的 `sub=90` 摆摊上架载荷格式）。
    /// 客户端→服务端方向也只用加密，这个函数不在发送路径上。
    pub fn decrypt_kasumi(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (a, b) = key_slice(6);
        let k = &self.session_key[a..b];
        if k.len() < crate::kasumi::KEY_SIZE {
            return Err(Error::Protocol(format!(
                "Kasumi key 不足 {} 字节（切片 [{a}:{b}] 得 {}）",
                crate::kasumi::KEY_SIZE,
                k.len()
            )));
        }
        crate::kasumi::decrypt_ecb(&k[..crate::kasumi::KEY_SIZE], data)
            .ok_or_else(|| Error::Protocol("Kasumi 解密失败".into()))
    }

    /// RC6（algo=3，key 60B 切片 `[80:140]`，block 16B，ECB）
    ///
    /// ⚠️ 这是 **ORIG 自创变体**（不是标准 RC6），详见 [`crate::rc6`]。
    /// 用途：`sub=17`（聊天/喊话）。
    fn crypt_rc6(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (a, b) = key_slice(3);
        let k = &self.session_key[a..b];
        if k.len() < crate::rc6::KEY_SIZE {
            return Err(Error::Protocol(format!(
                "RC6 key 不足 {} 字节（切片 [{a}:{b}] 得 {}）",
                crate::rc6::KEY_SIZE,
                k.len()
            )));
        }
        crate::rc6::encrypt_ecb(&k[..crate::rc6::KEY_SIZE], data)
            .ok_or_else(|| Error::Protocol("RC6 密钥编排失败".into()))
    }

    /// Khazad（algo=9，key 16B 切片 `[236:252]`，block 8B，ECB）
    ///
    /// 用途：`sub=37`（`DisPatcher_SetPos`，更新坐标）。
    fn crypt_khazad(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (a, b) = key_slice(9);
        let k = &self.session_key[a..b];
        if k.len() < crate::khazad::KEY_SIZE {
            return Err(Error::Protocol(format!(
                "Khazad key 不足 {} 字节（切片 [{a}:{b}] 得 {}）",
                crate::khazad::KEY_SIZE,
                k.len()
            )));
        }
        crate::khazad::encrypt_ecb(&k[..crate::khazad::KEY_SIZE], data)
            .ok_or_else(|| Error::Protocol("Khazad 密钥编排失败".into()))
    }

    /// CAST5（algo=10，key 16B 切片 `[252:268]`，block 8B，ECB）
    ///
    /// 算法实现在 [`crate::cast5`]，已用 RFC 2144 的 128-bit 官方向量验证。
    /// 用途：`sub=38`（`DisPatcher_SetArea`，切换城镇/区域）等 `sub%14==10` 的帧。
    fn crypt_cast5(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (a, b) = key_slice(10);
        let k = &self.session_key[a..b];
        if k.len() < crate::cast5::KEY_SIZE {
            return Err(Error::Protocol(format!(
                "Cast5 key 不足 {} 字节（切片 [{a}:{b}] 得 {}）",
                crate::cast5::KEY_SIZE,
                k.len()
            )));
        }
        crate::cast5::encrypt_ecb(&k[..crate::cast5::KEY_SIZE], data)
            .ok_or_else(|| Error::Protocol("Cast5 密钥编排失败".into()))
    }

    /// 按算法编号解密（`algo` 即 `sub % 14`）
    pub fn decrypt_with(&self, algo: u8, data: &[u8]) -> Result<Vec<u8>> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        match algo % ALGO_COUNT {
            1 => Ok(self.decrypt(data)),
            2 => self.crypt_blowfish(data, false),
            4 => self.crypt_twofish(data, false),
            6 => self.decrypt_kasumi(data),
            _ => Err(Error::Protocol(format!(
                "decrypt_with 未实现算法 {algo}={}",
                algo_name(algo % ALGO_COUNT)
            ))),
        }
    }

    /// BlowFish（algo=2，key 56B，block 8B）
    ///
    /// ⚠️ 字节序：LibTomCrypt 的 blowfish 用 **大端**（`LOAD32H`），
    /// 故必须 `Blowfish<BigEndian>`，不能用默认推断。
    fn crypt_blowfish(&self, data: &[u8], enc: bool) -> Result<Vec<u8>> {
        const BS: usize = 8;
        let (a, b) = key_slice(2);
        let c: Blowfish<byteorder::BigEndian> = Blowfish::new_from_slice(&self.session_key[a..b])
            .map_err(|e| Error::Protocol(format!("BlowFish key 初始化失败: {e}")))?;
        let mut out = data.to_vec();
        for i in 0..(out.len() / BS) {
            let mut blk = GenericArray::clone_from_slice(&out[i * BS..i * BS + BS]);
            if enc {
                c.encrypt_block(&mut blk);
            } else {
                c.decrypt_block(&mut blk);
            }
            out[i * BS..i * BS + BS].copy_from_slice(&blk);
        }
        Ok(out)
    }

    /// TwoFish（algo=4，key 32B，block 16B）
    fn crypt_twofish(&self, data: &[u8], enc: bool) -> Result<Vec<u8>> {
        const BS: usize = 16;
        let (a, b) = key_slice(4);
        let c = Twofish::new_from_slice(&self.session_key[a..b])
            .map_err(|e| Error::Protocol(format!("TwoFish key 初始化失败: {e}")))?;
        let mut out = data.to_vec();
        for i in 0..(out.len() / BS) {
            let mut blk = GenericArray::clone_from_slice(&out[i * BS..i * BS + BS]);
            if enc {
                c.encrypt_block(&mut blk);
            } else {
                c.decrypt_block(&mut blk);
            }
            out[i * BS..i * BS + BS].copy_from_slice(&blk);
        }
        Ok(out)
    }

    /// XTea（algo=7，key 16B，block 8B，**32 轮，无填充**）
    ///
    /// 依据 rednf `CNCryptoAlgo/XTea.inc`（LibTomCrypt `xtea_setup`/`xtea_ecb_encrypt`）：
    /// sum 初值 0、delta `0x9E3779B9`、**32 轮**，无白化。
    fn crypt_xtea(&self, data: &[u8], enc: bool) -> Result<Vec<u8>> {
        const BS: usize = 8;
        const DELTA: u32 = 0x9E37_79B9;
        const ROUNDS: u32 = 32;
        let (a, b) = key_slice(7);
        let k = &self.session_key[a..b];
        if k.len() < 16 {
            return Err(Error::Protocol("XTea key 不足 16 字节".into()));
        }
        let mut key = [0u32; 4];
        for i in 0..4 {
            key[i] = u32::from_le_bytes([k[i * 4], k[i * 4 + 1], k[i * 4 + 2], k[i * 4 + 3]]);
        }
        let mut out = data.to_vec();
        for i in 0..(out.len() / BS) {
            let mut v0 = u32::from_le_bytes([
                out[i * BS],
                out[i * BS + 1],
                out[i * BS + 2],
                out[i * BS + 3],
            ]);
            let mut v1 = u32::from_le_bytes([
                out[i * BS + 4],
                out[i * BS + 5],
                out[i * BS + 6],
                out[i * BS + 7],
            ]);
            if enc {
                let mut sum: u32 = 0;
                for _ in 0..ROUNDS {
                    v0 = v0.wrapping_add(
                        (((v1 << 4) ^ (v1 >> 5)).wrapping_add(v1))
                            ^ (sum.wrapping_add(key[(sum & 3) as usize])),
                    );
                    sum = sum.wrapping_add(DELTA);
                    v1 = v1.wrapping_add(
                        (((v0 << 4) ^ (v0 >> 5)).wrapping_add(v0))
                            ^ (sum.wrapping_add(key[((sum >> 11) & 3) as usize])),
                    );
                }
            } else {
                let mut sum: u32 = DELTA.wrapping_mul(ROUNDS);
                for _ in 0..ROUNDS {
                    v1 = v1.wrapping_sub(
                        (((v0 << 4) ^ (v0 >> 5)).wrapping_add(v0))
                            ^ (sum.wrapping_add(key[((sum >> 11) & 3) as usize])),
                    );
                    sum = sum.wrapping_sub(DELTA);
                    v0 = v0.wrapping_sub(
                        (((v1 << 4) ^ (v1 >> 5)).wrapping_add(v1))
                            ^ (sum.wrapping_add(key[(sum & 3) as usize])),
                    );
                }
            }
            out[i * BS..i * BS + 4].copy_from_slice(&v0.to_le_bytes());
            out[i * BS + 4..i * BS + 8].copy_from_slice(&v1.to_le_bytes());
        }
        Ok(out)
    }

    /// 解密一个完整的 C2S 帧，返回解出的明文载荷
    ///
    /// # 帧结构（实测确认）
    ///
    /// ```text
    /// [0:13]   13 字节头部（明文）
    /// [13:]    载荷密文（AES-128-ECB，整块部分加密，不足一块的余数原样透传）
    /// ```
    ///
    /// ⚠️ **没有独立的"尾部"**。早期以为 `413 = 13 头 + 352 密文 + 48 尾`，
    /// 实际是 `413 = 13 头 + 400 全加密体`——那 48 字节也是密文的一部分，
    /// 解密后是元数据（见 [`LOGIN_METADATA`]）。
    /// 识别方法：把 `[13:413]` 整段解密，前 352 字节是 token 载荷、
    /// 后 48 字节正好等于 [`LOGIN_METADATA`]。
    pub fn decrypt_c2s_frame(&self, frame: &[u8]) -> Result<Vec<u8>> {
        if frame.len() < C2S_HEADER {
            return Err(Error::Protocol(format!("C2S 帧太短: {} 字节", frame.len())));
        }
        let body = &frame[C2S_HEADER..];
        // 按 sub%14 选算法（多算法链路；sub<256 时头部 [1] 即 sub 低字节）
        let sub = u16::from_le_bytes([frame[1], frame[2]]);
        self.decrypt_with(crypto_type(sub), body)
    }

    /// 构造一个完整的 C2S 帧
    ///
    /// # checksum 规则（已实测确认）
    ///
    /// `checksum = crc32N( u16le(seq) ‖ 明文载荷 )`
    /// —— 两个真实样本（uid21/uid22）全部命中，见 [`crate::crc32::c2s_checksum`]。
    ///
    /// # 参数
    ///
    /// - `header_prefix`：头部前 7 字节（即 `cmd + sub + len`），由调用方给出
    ///   （`len` 字段必须等于整帧长度；本函数会校验）
    /// - `seq`：序号（参与 checksum）
    /// - `trailer`：**不由调用方给出**——原版 48 字节元数据由构造方生成，
    ///   实测与内容无关（两次抓包逐字节相同），故作为常量内置
    pub fn build_c2s_frame_with_checksum(
        &self,
        header_prefix: &[u8],
        seq: u16,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        if header_prefix.len() != 7 {
            return Err(Error::Protocol(format!(
                "头部前缀必须 7 字节（cmd+sub+len），收到 {}",
                header_prefix.len()
            )));
        }
        // checksum 基于【明文载荷 + seq】
        let cs = crate::crc32::c2s_checksum(seq, payload);

        let mut header = Vec::with_capacity(C2S_HEADER);
        header.extend_from_slice(header_prefix);
        header.extend_from_slice(&cs.to_le_bytes());
        header.extend_from_slice(&seq.to_le_bytes());

        let ct = self.encrypt_with(header_prefix[1], payload)?;
        let total = header.len() + ct.len();
        // 校验长度字段：约定 caller 把总长放在 header_prefix[3..7]
        let declared = u32::from_le_bytes([
            header_prefix[3],
            header_prefix[4],
            header_prefix[5],
            header_prefix[6],
        ]) as usize;
        if declared != total {
            log::debug!(
                "长度字段 {} 与实际 {} 不一致（不影响发送，但建议调用方修正）",
                declared,
                total
            );
        }

        let mut out = header;
        out.extend_from_slice(&ct);
        Ok(out)
    }
}

/// 登录帧的 48 字节元数据（实测与内容无关，两次抓包逐字节相同）
///
/// 结构（解密后观察）：
/// ```text
/// [0:8]   8 字节 0
/// [8:11]  00 08 00
/// [11]    00
/// [12:16] 00 f2 03 22
/// [16:28] 12 字节高熵（疑似会话相关常量）
/// [28:32] 01 03 00 01
/// [32:48] 16 字节 0
/// ```
pub const LOGIN_METADATA: [u8; C2S_TRAILER] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0x08, 0x00, 0x00, //
    0x00, 0xf2, 0x03, 0x22, //
    0xcf, 0x10, 0x4e, 0x91, 0xd0, 0x22, 0x67, 0x32, 0x01, 0xc9, 0x3f, 0xab, //
    0x01, 0x03, 0x00, 0x01, //
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
];

/// 构造登录载荷：`u32le(0) + u32le(b64len) + base64(token) + 48B元数据`
///
/// 返回 400 字节（25 个 AES 块），与抓包中的真实登录帧体一致。
pub fn build_login_payload(token_b64: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + token_b64.len() + C2S_TRAILER);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(token_b64.len() as u32).to_le_bytes());
    out.extend_from_slice(token_b64);
    out.extend_from_slice(&LOGIN_METADATA);
    out
}

/// 构造完整的登录帧（子命令 1 = 登录）
///
/// 等价于抓包中的 413 字节帧。`token` 是 base64 文本（344 字符）。
pub fn build_login_frame(cipher: &LlsCipher, token_b64: &[u8], seq: u16) -> Result<Vec<u8>> {
    let payload = build_login_payload(token_b64);
    build_frame(cipher, 1, 1, seq, &payload)
}

/// ★ SelectCharac（sub=4）的 C2S 帧 —— **让假人真正进入游戏世界**
///
/// # 依据（2026-10-28 用原版 Windows 假人服务抓包逐字节验证）
///
/// - rednf `DisPatcher_SelectCharac::read`：body **只有 1 字节 `slot`（角色槽位）**
/// - 补齐到 16 → 总帧 `13+16 = 29` 字节
/// - 加密算法 = `4 % 14 = 4` = **TwoFish**（key = 切片 `[140:172]` 32 字节）
/// - 实测我们构造的帧与原版抓包**逐字节相同**：
///   `0104001d0000004b291db50c00d3e42d704ca00d7e0b5cd39f45e0571c`
///
/// # 为什么必须有这一步
///
/// 只发登录帧时，用户停在「选角色界面」：`Sessions` 增长但 **`Users` 恒为 0**，
/// 游戏内完全看不到假人。发出 sub=4 后服务端走
/// `DB_LoadCharac → setCharacInfoDetail → Inter_LoadCharac → Inter_LoadEtc`
/// → **`Users+1`**，假人在游戏内可见。
///
/// # ⚠️ 两个前提
///
/// 1. 该账号**必须真的有角色**——`checkSelectCharac(slot)` 要求
///    `m_characList.size() > slot`；账号无角色时选角必失败（服务端回 sub=199 并断开）。
/// 2. `seq` 取值**不敏感**（原版用 12，我们用 1/11/12 均被接受）。
pub fn build_select_charac_frame(cipher: &LlsCipher, slot: u8, seq: u16) -> Result<Vec<u8>> {
    build_frame(cipher, 1, 4, seq, &[slot])
}

/// ★ `DisPatcher_SetArea`（sub=38）—— **切换城镇/区域**，让假人走出赛丽亚房间
///
/// # 为什么必须发这个包
///
/// 假人进世界时服务端走 `reach_game_world()` →
/// `set_area(village->get_gate_area())`，而 `get_gate_area()` 返回**第一个
/// `m_areaType == 1` 的区域** —— 在 DNF 里那就是**赛丽亚房间**（私人空间）。
///
/// `Area::insert_user()` 对 `m_areaType == 1` 的区域有特殊分支：
/// ```c
/// if (m_areaType == 1) {
///     packet(0x18); user->Send(packet);   // 只发给自己
///     return;                              // ← 不 send_to_all / send_area_users
/// }
/// ```
/// 所以在 gate area 里的角色**不会被广播给任何人**，玩家永远看不到。
/// 只有换到 `m_areaType != 1` 的普通区域（街道）才会互相可见。
///
/// # 载荷（rednf `MSG_SET_USER_AREA`，`PacketTypes.h:1625`，pack(1)）
///
/// ```text
/// +0x0d  s8    vill     城镇号
/// +0x0e  s8    area     区域号
/// +0x0f  u16   x
/// +0x11  u16   y
/// +0x13  s8    z
/// +0x14  u16   prevVill
/// +0x16  u16   prevArea
/// ```
/// 服务端 `read_35.inc` 从 `+0x0d` 起读，`process_35.inc` 转调
/// `move_area(user, vill, area, x, y, z, true, 0, prevVill, prevArea)`。
///
/// ⚠️ 载荷布局：`read()` 用 `packet.get_byte/get_short` **顺序读取**，
/// 而 `MSG_SET_USER_AREA` 的 `+0x0d` 只是它在 `MSG_BASE` 结构体内的字段偏移
/// （前 13 字节是 `PacketHeader`）。所以线上载荷**不含**这 13 字节头，
/// 必须直接从 `vill` 开始按序排列：
/// ```text
/// [0]    s8   vill
/// [1]    s8   area
/// [2:4]  u16  x      (LE)
/// [4:6]  u16  y      (LE)
/// [6]    s8   z
/// [7:9]  u16  prevVill (LE)
/// [9:11] u16  prevArea (LE)
/// ```
/// 共 11 字节，补齐到 16（2 个 Cast5 块）。
pub fn build_set_area_frame(
    cipher: &LlsCipher,
    vill: i8,
    area: i8,
    x: u16,
    y: u16,
    z: i8,
    prev_vill: u16,
    prev_area: u16,
    seq: u16,
) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(11);
    body.push(vill as u8);
    body.push(area as u8);
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.push(z as u8);
    body.extend_from_slice(&prev_vill.to_le_bytes());
    body.extend_from_slice(&prev_area.to_le_bytes());
    build_frame(cipher, 1, 38, seq, &body)
}

/// ★ `DisPatcher_SendMess`（sub=17）—— **聊天/喊话**，让假人像活人一样说话
///
/// # 载荷（rednf `dispatch_sig_40.inc`，逐字段 `get_*` 顺序读取）
///
/// ```text
/// [0]      u8    msgType     聊天类型（0 = 普通频道，见下）
/// [1:3]    u16   target      目标（普通频道填 0）
/// [3:7]    i32   recvCharno  接收角色号（普通频道填 0）
/// [7:11]   i32   msgLen      消息字节数（不含结尾 NUL）
/// [11:..]  str   msgBuf      消息 UTF-8 内容
/// ```
///
/// `msgType` 常用值：
/// - `0`  普通频道（同城镇可见，最常用）
/// - `1`  队伍
/// - `2`  公会
/// - `3`  私聊
/// - `0x24/0x25/0x26` 社区频道监视包（需要额外 nick 字段，不要用）
/// - `0xb/0xc/0x23` 聊天消耗品（要背包道具，不要用）
///
/// 服务端会做 `rewriteUsableEmoticon` + `CSyncSlangFilter` 违禁词过滤。
pub fn build_chat_frame(
    cipher: &LlsCipher,
    msg_type: u8,
    target: u16,
    recv_charno: i32,
    msg: &[u8],
    seq: u16,
) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(11 + msg.len());
    body.push(msg_type);
    body.extend_from_slice(&target.to_le_bytes());
    body.extend_from_slice(&recv_charno.to_le_bytes());
    body.extend_from_slice(&(msg.len() as i32).to_le_bytes());
    body.extend_from_slice(msg);
    build_frame(cipher, 1, 17, seq, &body)
}

/// 摊位商品条目（对应 `private_store::PrivateStoreItem` 的线上字段）
#[derive(Debug, Clone)]
pub struct StoreItem {
    /// 摊位格号 0..6（服务端 `AddItem` 要求 `field44 < 7`，且 0 会 ResetItems）
    pub slot_no: u16,
    /// 售价
    pub price: i32,
    /// 背包分区（`ENUM_ITEMSPACE`，经 `GetInvenTypeFromItemSpace` 映射到 INVEN_TYPE）
    /// 实测映射：3→0(普通背包) 0→1(装备) 1→2(装扮) 2→4 7→3(宠物)
    /// ⚠️ `field46 == 3` 会被 `AddItem` 直接拒绝，所以上架普通背包物品要用 0
    pub space: u8,
    /// 该分区内的槽位索引（就是背包 box 号）
    pub inven_slot: u16,
    /// ★ 上架数量（服务端读的是 `item.m_item.m_addInfo2` = **数量，不是物品 ID**）
    ///
    /// ★★★ 2026-10-31 读透源码后的更正 ★★★
    ///
    /// 之前这里写成「物品 ID」，是错的。依据：
    ///
    /// 1. `Inven_Item`（`Inven_Item.h:267-301`，pack(1)，61 字节）：
    ///        +0x00 m_seal
    ///        +0x01 m_itemType
    ///        +0x02 m_addInfo    ← ★ 物品索引（item idx）
    ///        +0x06 m_attr
    ///        +0x07 m_addInfo2   ← ★ 数量（set_add_info / get_add_info）
    /// 2. `CPrivateStore::AddItem` 找物品用的是**从背包读出来的** `m_addInfo`：
    ///        Inven_Item srcItem = inventory->GetInvenSlot(
    ///            GetInvenTypeFromItemSpace(item.m_field46), item.m_field48);
    ///        CItem* itemInfo = find_item((int)srcItem.m_addInfo);   // ← 背包里的
    ///    ⇒ 物品 ID 由服务端按 (space, 槽号) 自己回查，**不由包里给**。
    /// 3. 包里的 `m_addInfo2` 被当数量校验：
    ///        if (item.m_field46 != 1 && item.m_item.m_addInfo2 < 1) return 拒绝;
    ///    ⇒ 填 0 会被直接拒；填物品 ID（如 3247）会让摊位显示 3247 件。
    /// 4. C# 假人管理系统 `StoreData.count = 1` 也印证这里就是数量。
    ///
    /// 所以本字段填 **1**（或真实堆叠数）。物品 ID 留在 `item_id` 里
    /// 只用于自检/日志，不进包。
    pub count: i32,
    /// 物品 ID（**不进包**，仅用于校验背包槽里确实是这件物品）
    pub item_id: i32,
}

/// ★ `Dispatcher_CompleteDisplay`（**sub=90**）—— **设店名 + 上架商品**
///
/// 摆摊是**两个包**，`sub=88` 只负责建店，本包负责填内容：
///
/// # 载荷（rednf `Dispatchers/dispatch_sig_59.inc` 逐字段 get_*）
///
/// ```text
/// i32   nameLen                 店名长度（服务端限制 slotIdx <= 0x28）
/// str   name                    UTF-8 店名
/// u8    itemCount               商品件数
/// 每件 13 字节：
///   u16 slot_no     (m_field44) 摊位格 0..6
///   i32 price       (m_field40)
///   u8  space       (m_field46) ENUM_ITEMSPACE
///   u16 inven_slot  (m_field48)
///   i32 count       (m_item.m_addInfo2)
/// u16   dollSlot
/// ```
/// 算法 `59 % 14 = 3` → **RC6**
///
/// # 算法
///
/// `90 % 14 = 6` → **Kasumi**（不是 RC6）。服务端的 Kasumi 用的是它自己的
/// S7/S9 盒与 FL/FO 结构，与标准 3GPP 不同，见 §15.2 与 [`crate::kasumi`]。
pub fn build_complete_display_frame(
    cipher: &LlsCipher,
    name: &str,
    items: &[StoreItem],
    doll_slot: u16,
    seq: u16,
) -> Result<Vec<u8>> {
    let nb = name.as_bytes();
    let mut body = Vec::with_capacity(4 + nb.len() + 1 + items.len() * 13 + 2);
    body.extend_from_slice(&(nb.len() as i32).to_le_bytes());
    body.extend_from_slice(nb);
    body.push(items.len() as u8);
    for it in items {
        body.extend_from_slice(&it.slot_no.to_le_bytes());
        body.extend_from_slice(&it.price.to_le_bytes());
        body.push(it.space);
        body.extend_from_slice(&it.inven_slot.to_le_bytes());
        // ★ 第 5 字段 = m_item.m_addInfo2 = **数量**（不是物品 ID）
        //   物品 ID 由服务端按 (space, inven_slot) 自己回查背包得到。
        body.extend_from_slice(&it.count.to_le_bytes());
    }
    body.extend_from_slice(&doll_slot.to_le_bytes());
    build_frame(cipher, 1, 90, seq, &body)   // ★ sub=90 = Dispatcher_CompleteDisplay
}

/// ★ `Dispatcher_CreatePrivateStore`（sub=88）—— **摆摊**

/// # 载荷（rednf `Dispatchers/dispatch_sig_100.inc` 逐字段 get_*）
///
/// ```text
/// [0]   u8   villageNo
/// [1]   u8   areaNo
/// [2:4] i16  posX
/// [4:6] i16  posY
/// [6:8] u16  dollSlot
/// ```
/// 共 8 字节。算法 `88 % 14 = 4` → TwoFish。
///
/// # 服务端前置条件（不满足会 SendCmdErrorPacket 0x58）
///
/// 1. `state == 3` 且 `getCurCharacR() != 0`
/// 2. 非 PVP 频道、频道类型 != 7
/// 3. `village != 0`
/// 4. **不能在 gate 房间**（`get_area() != village->get_gate_area()`）
///    —— 正好对应「假人必须离开赛丽亚房间」这条约束
/// 5. 无服务限制、安全检查 0x3c 通过
/// 6. **`villageNo/areaNo` 必须等于自己当前所在地**
///    ⇒ 必须在 sub=38 换区成功之后再发，并留出处理时间
///
/// # dollSlot
///
/// `CPrivateStore::CreatePrivateStore` 里：
/// - `IsPermissionPrivateStore()` 为真（= `isAffectedPremium(8)`）→ dollSlot **必须** 0xFFFF
/// - 为假 → 必须传背包里的「个人商店人偶」槽位（2600471/2600472/2600473）
///
/// 实测 `taiwan_login.member_premium` 里机器人账号均有 `pre_type=8`（有效期到 2030），
/// 所以这里固定用 0xFFFF，不需要娃娃道具。
pub fn build_create_store_frame(
    cipher: &LlsCipher,
    vill: u8,
    area: u8,
    x: i16,
    y: i16,
    doll_slot: u16,
    seq: u16,
) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(8);
    body.push(vill);
    body.push(area);
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&doll_slot.to_le_bytes());
    debug_assert!(body.len() == 8);
    build_frame(cipher, 1, 88, seq, &body)
}

/// ★ `DisPatcher_SetPos`（sub=37）—— **仅更新坐标**（不换区域）
///
/// 与 sub=38（SetArea，换区域）互补：本包只挪位置，服务端走
/// `GameWorld::move_position()` → 广播 `0x16` 坐标包给同区域所有人。
/// 这是让假人"在原地附近走动"最轻量的手段。
///
/// # 载荷（rednf `DisPatcher_SetPos::read`，`read_34.inc`）
///
/// ```text
/// [0:2]  u16   m_0d  x   （ushort 零扩展）
/// [2:4]  u16   m_0f  y
/// [4]    s8    m_11  z   （sbyte 符号扩展）
/// [5:7]  u16   m_12  dir
/// ```
/// 共 **7 字节**（补齐到 8 = 1 个 Khazad 块）。
///
/// ⚠️ 少发 `dir` 会让服务端 `get_short` 失败 → `LineFunc(0x1ca8)`
/// → 记录 `abnormal down user by packet` 并断开连接。
pub fn build_set_pos_frame(
    cipher: &LlsCipher,
    x: u16,
    y: u16,
    z: i8,
    direction: u16,
    seq: u16,
) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(7);
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.push(z as u8);
    body.extend_from_slice(&direction.to_le_bytes());
    build_frame(cipher, 1, 37, seq, &body)
}

/// 构造任意 C2S 会话帧
///
/// # 参数
///
/// - `cmd`：命令字节（客户端发往服务端为 `1`）
/// - `sub`：子命令（登录 = `1`）；服务端按 `sub % 14` 选算法，但**加密方
///   用哪一段密钥由发起方决定**——实测登录帧（sub=1）用的是 Rijndael `[8:24]`。
///   本函数固定按 `sub % 14` 选密钥切片以便未来扩展，当前只有
///   `sub % 14 == 1`（Rijndael/AES）有实现。
/// - `seq`：序号，参与 checksum，发送时应递增
/// - `payload`：明文载荷（会被 AES-ECB 加密，长度会按 16 向上补齐）
pub fn build_frame(
    cipher: &LlsCipher,
    cmd: u8,
    sub: u16,
    seq: u16,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let algo = crypto_type(sub);
    if !matches!(algo, 1 | 2 | 3 | 4 | 6 | 7 | 9 | 10) {
        return Err(Error::Protocol(format!(
            "build_frame 尚未实现 sub%14={algo}（{}）；已支持 1=Rijndael 2=BlowFish 3=RC6 4=TwoFish 6=Kasumi 7=XTea 9=Khazad 10=Cast5（sub={sub}）",
            algo_name(algo)
        )));
    }

    // ★ 按**该算法的块大小**补齐，不能一律补到 16。
    //
    // 实测真人客户端的 sub=37（SetPos）帧是 21 字节 = 13 头 + **8** 密文，
    // 对应明文 7 字节补齐到 8（Khazad 块大小 8）。原来一律补到 16 会多出
    // 8 字节零填充，服务端读到的是被污染的数据，客户端表现就是动作异常。
    let block = match algo {
        1 => 16,   // Rijndael / AES
        2 => 8,    // BlowFish
        3 => 16,   // RC6
        4 => 16,   // TwoFish
        6 => 8,    // Kasumi
        7 => 8,    // XTea
        9 => 8,    // Khazad
        10 => 8,   // Cast5
        _ => 16,
    };
    let mut body = payload.to_vec();
    if body.is_empty() {
        // 空载荷不加密（sub=7 这类纯头包）
    } else {
        while body.len() % block != 0 {
            body.push(0);
        }
    }

    let total = (C2S_HEADER + body.len()) as u32;
    let mut prefix = Vec::with_capacity(7);
    prefix.push(cmd);
    prefix.extend_from_slice(&sub.to_le_bytes());
    prefix.extend_from_slice(&total.to_le_bytes());

    // ★ checksum 的取值范围：服务端按「解密后的正文长度」参与 CRC，
    //   即 total - 11（头 11 字节不含长度字段）… 实测应等于【密文长度】。
    //   这里传【补齐后】的 body（与密文等长）。
    cipher.build_c2s_frame_with_checksum(&prefix, seq, &body)
}

/// 加密时使用的算法（由子命令决定）
///
/// ⚠️ 已实现并验证的只有 `Rijndael`（`sub % 14 == 1`，即 AES-128-ECB，
/// 密钥取会话密钥 `[8:24]`）。其余 13 种（Kasumi / BlowFish / RC6 / …）的
/// 密钥切片与调用约定尚未逐个验证，遇到时报错而不是猜。
pub fn encryption_algo_for(sub: u16) -> u8 {
    crypto_type(sub)
}

/// 从解密出的明文里取出 token 的 base64 文本
///
/// 明文结构：`u32le(0) + u32le(b64len) + base64(token)`
pub fn extract_token_b64(plain: &[u8]) -> Result<&[u8]> {
    if plain.len() < 8 {
        return Err(Error::Protocol(format!("载荷太短: {} 字节", plain.len())));
    }
    let b64len = u32::from_le_bytes([plain[4], plain[5], plain[6], plain[7]]) as usize;
    if b64len == 0 || 8 + b64len > plain.len() {
        return Err(Error::Protocol(format!(
            "base64 长度字段异常: {b64len}（载荷 {} 字节）",
            plain.len()
        )));
    }
    Ok(&plain[8..8 + b64len])
}

/// 组装带 token 的载荷：`u32le(0) + u32le(b64len) + base64`
pub fn build_token_payload(token_b64: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + token_b64.len());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(token_b64.len() as u32).to_le_bytes());
    out.extend_from_slice(token_b64);
    out
}

/// CryptoType = `sub % 14`
#[inline]
pub fn crypto_type(sub: u16) -> u8 {
    (sub % ALGO_COUNT as u16) as u8
}

/// 算法名（**源码权威顺序**，见 [`KEY_SLICES`] 的注释）
///
/// 顺序来自 rednf 的 `Game/Cipher.h` `enum CRYPTO_GRAPH_TYPE`。
/// ⚠️ 早期据 frida 运行时对象-vtable 推断的表把 0 号记成 Kasumi，
/// 实际是 **Shift**，导致 10/14 项错位——以本表为准。
pub fn algo_name(t: u8) -> &'static str {
    match t % ALGO_COUNT {
        0 => "Shift",
        1 => "Rijndael", // = AES-128-ECB，登录链路用的就是它
        2 => "BlowFish",
        3 => "RC6",
        4 => "TwoFish",
        5 => "Tea",
        6 => "Kasumi",
        7 => "XTea",
        8 => "Noekeon",
        9 => "Khazad",
        10 => "Cast5",
        11 => "Skipjack", // 登录**成功**回复 sub=53 → 53%14=11 用它
        12 => "Multi2",
        _ => "Anubis",
    }
}

// ---------------------------------------------------------------------------
// S2C 帧解析
// ---------------------------------------------------------------------------

/// 帧定界的公共前缀长度：`cmd(1) + sub(2) + 总长(4)`
///
/// # 与 body 偏移的区别（重要）
///
/// 这是**两种帧共有**的最小头部 —— 读 `[3:7]` 的长度字段即可定界。
/// 但 `cmd/sub/len` 之后的**字段布局不同**：
///
/// | 帧类型 | 头部总长 | body 起始 | 证据 |
/// |---|---|---|---|
/// | CHANNELINFO（首帧） | 7 | `raw[7:]` | `450 - 7 = 443` = 其明文长度 |
/// | 普通 S2C 会话帧 | **15** | `raw[15:]` | 源码 `PacketBuf.h`：`PKT_BODY_OFF = 15` |
///
/// 普通 S2C 帧在 `[7:15]` 之间还有 `crc1(4) + crc2(4)` 两个校验和字段
/// （源码 `PKT_CRC1_OFF = 7`、`PKT_CRC2_OFF = 11`）。
///
/// ⚠️ 因此**不要用本常量去取 body** —— 用 [`RawFrame::body`] 或
/// [`RawFrame::channelinfo_body`]，它们会按帧类型选正确偏移。
pub const FRAME_FIXED_PREFIX: usize = 7;

/// 普通 S2C 会话帧的头部长度（源码 `PacketBuf.h` 的 `PKT_BODY_OFF`）
pub const S2C_HEADER: usize = 15;

/// CHANNELINFO（连接后首帧）的头部长度
pub const CHANNELINFO_HEADER: usize = 7;

/// 登录回复：子命令 53（`0x35`）—— **服务端接受了登录**
///
/// 实测（2026-10-28）：发送 checksum 正确的登录帧 → 收到 39 字节、`sub=53`。
pub const RESP_LOGIN_ACCEPT: u16 = 53;

/// 登录回复：子命令 199（`0xc7`）—— **服务端拒绝了登录**
///
/// 实测：checksum 填错时收到 31 字节、`sub=199`。
pub const RESP_LOGIN_REJECT: u16 = 199;

/// 一个已按长度切好的帧
#[derive(Debug, Clone)]
pub struct RawFrame {
    /// 完整原始字节（含头部）
    pub raw: Vec<u8>,
}

impl RawFrame {
    /// 命令字节（S2C 里 0 = 服务端主动下发）
    pub fn cmd(&self) -> u8 {
        self.raw.first().copied().unwrap_or(0)
    }

    /// 子命令（小端 u16，位于 `[1:3]`）
    ///
    /// 它同时决定加密算法：`sub % 14`（见 [`crypto_type`]）。
    pub fn sub(&self) -> u16 {
        if self.raw.len() < 3 {
            return 0;
        }
        u16::from_le_bytes([self.raw[1], self.raw[2]])
    }

    /// 头部声明的总长度（小端 u32，位于 `[3:7]`）
    pub fn declared_len(&self) -> usize {
        if self.raw.len() < 7 {
            return 0;
        }
        u32::from_le_bytes([self.raw[3], self.raw[4], self.raw[5], self.raw[6]]) as usize
    }

    /// 普通 S2C 会话帧的 body（跳过 15 字节头）
    ///
    /// ⚠️ **CHANNELINFO 不适用**（它是 7 字节头）—— 用 [`Self::channelinfo_body`]。
    pub fn body(&self) -> &[u8] {
        if self.raw.len() <= S2C_HEADER {
            &[]
        } else {
            &self.raw[S2C_HEADER..]
        }
    }

    /// CHANNELINFO 帧的 body（跳过 7 字节头）
    pub fn channelinfo_body(&self) -> &[u8] {
        if self.raw.len() <= CHANNELINFO_HEADER {
            &[]
        } else {
            &self.raw[CHANNELINFO_HEADER..]
        }
    }

    /// `[7:11]` 的 crc1（普通 S2C 帧）
    pub fn crc1(&self) -> u32 {
        if self.raw.len() < 11 {
            return 0;
        }
        u32::from_le_bytes([self.raw[7], self.raw[8], self.raw[9], self.raw[10]])
    }

    /// `[11:15]` 的 crc2（普通 S2C 帧）
    pub fn crc2(&self) -> u32 {
        if self.raw.len() < 15 {
            return 0;
        }
        u32::from_le_bytes([self.raw[11], self.raw[12], self.raw[13], self.raw[14]])
    }

    /// 校验普通 S2C 帧的 crc1 是否与 `crc32N(body@15)` 相符
    ///
    /// 源码依据：`PacketBuf::encFinalize` 里
    /// `crc1 = crc32N(m_ptr + PKT_BODY_OFF, m_size - PKT_BODY_OFF)`。
    /// 实测（39 字节登录回复）命中。
    pub fn verify_crc1(&self) -> bool {
        self.crc1() == crate::crc32::crc32n(self.body())
    }

    /// 该帧应使用的算法（`sub % 14`）
    pub fn crypto_type(&self) -> u8 {
        crypto_type(self.sub())
    }

    /// 该帧应使用的算法名
    pub fn algo_name(&self) -> &'static str {
        algo_name(self.crypto_type())
    }

    /// 是否为「登录被接受」回复
    pub fn is_login_accept(&self) -> bool {
        self.sub() == RESP_LOGIN_ACCEPT
    }

    /// 是否为「登录被拒绝」回复
    pub fn is_login_reject(&self) -> bool {
        self.sub() == RESP_LOGIN_REJECT
    }
}

/// 按「头部长度字段」切帧的读取缓冲
///
/// 与 [`crate::dnf_proto::FrameCodec`]（魔数 `0008` 那套）不同：
/// lls 会话帧**没有魔数**，靠 `[3:7]` 的总长度自行定界。
/// 这个定界方式对 CHANNELINFO（450）、登录接受（39）、登录拒绝（31）都成立。
#[derive(Debug)]
pub struct FrameReader {
    pending: Vec<u8>,
    /// 单帧上限，防止被畸形长度字段带偏导致内存膨胀
    max_frame: usize,
}

impl Default for FrameReader {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            max_frame: 1024 * 1024,
        }
    }
}

impl FrameReader {
    pub fn new(max_frame: usize) -> Self {
        Self {
            pending: Vec::new(),
            max_frame,
        }
    }

    /// 追加刚读到的字节
    pub fn push(&mut self, data: &[u8]) {
        self.pending.extend_from_slice(data);
    }

    /// 已缓冲但尚未成帧的字节数
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// 尝试取出一个完整帧
    ///
    /// 返回 `Ok(None)` 表示数据还不够，需要继续读。
    /// 长度字段明显非法（0 或超过 `max_frame`）时清空缓冲并报错——
    /// 这种情况说明流已错位，继续解析只会得到垃圾。
    pub fn next_frame(&mut self) -> Result<Option<RawFrame>> {
        if self.pending.len() < FRAME_FIXED_PREFIX {
            return Ok(None);
        }
        let total = u32::from_le_bytes([
            self.pending[3],
            self.pending[4],
            self.pending[5],
            self.pending[6],
        ]) as usize;

        if total < FRAME_FIXED_PREFIX || total > self.max_frame {
            let bad = total;
            self.pending.clear();
            return Err(Error::Protocol(format!(
                "lls 帧长度字段非法: {bad}（上限 {}），流已错位，缓冲已清空",
                self.max_frame
            )));
        }
        if self.pending.len() < total {
            return Ok(None);
        }
        let raw: Vec<u8> = self.pending.drain(0..total).collect();
        Ok(Some(RawFrame { raw }))
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个 CHANNELINFO 帧（用于测试）
    ///
    /// 头部布局与真实抓包一致：`cmd(1) + sub(2,LE) + 总长(4,LE)`，
    /// 其中**总长按实际帧长填写**（真实 CHANNELINFO 是 450 字节、sub=1）。
    fn make_ci_frame(session_key: &[u8], channel: &str) -> Vec<u8> {
        assert_eq!(session_key.len(), KEY_LEN);
        // 明文 = [8字节前缀][334密钥][u32le len][频道名]...
        let mut plain = vec![0u8; 8];
        plain.extend_from_slice(session_key);
        plain.extend_from_slice(&(channel.len() as u32).to_le_bytes());
        plain.extend_from_slice(channel.as_bytes());

        let body = encode_channelinfo_body(&plain);
        // CHANNELINFO 是 7 字节头（不是普通 S2C 的 15 字节）
        let total = (CHANNELINFO_HEADER + body.len()) as u32;

        let mut frame = Vec::with_capacity(total as usize);
        frame.push(0u8); // cmd
        frame.extend_from_slice(&1u16.to_le_bytes()); // sub = 1（与真实 CHANNELINFO 一致）
        frame.extend_from_slice(&total.to_le_bytes());
        frame.extend_from_slice(&body);
        frame
    }

    fn sample_key() -> Vec<u8> {
        // 用确定性数据当"会话密钥"（不是真实密钥，仅测试用）
        (0..KEY_LEN).map(|i| (i as u8).wrapping_mul(7).wrapping_add(3)).collect()
    }

    #[test]
    fn ror8_rol8_are_inverse() {
        for b in 0..=255u8 {
            for n in 0..8u32 {
                assert_eq!(rol8(ror8(b, n), n), b, "b={b} n={n}");
                assert_eq!(ror8(rol8(b, n), n), b, "b={b} n={n}");
            }
        }
    }

    #[test]
    fn ror8_zero_shift_is_identity() {
        for b in 0..=255u8 {
            assert_eq!(ror8(b, 0), b);
            assert_eq!(rol8(b, 0), b);
        }
    }

    #[test]
    fn channelinfo_roundtrip() {
        let key = sample_key();
        let frame = make_ci_frame(&key, "ch.11");
        let plain = decode_channelinfo(&frame).unwrap();
        assert!(plain.windows(5).any(|w| w == b"ch.11"), "明文应含 ch.11");
    }

    #[test]
    fn extract_key_from_channelinfo() {
        let key = sample_key();
        let frame = make_ci_frame(&key, "ch.11");
        let plain = decode_channelinfo(&frame).unwrap();
        let got = extract_session_key(&plain).unwrap();
        assert_eq!(got, key, "提取的会话密钥必须与写入的一致");
        assert_eq!(got.len(), KEY_LEN);
    }

    #[test]
    fn extract_key_falls_back_on_bad_structure() {
        // 没有 "ch." 结构时，应退回固定偏移而不是报错
        let mut plain = vec![0u8; 400];
        for (i, b) in plain.iter_mut().enumerate() {
            if (KEY_OFFSET..KEY_OFFSET + KEY_LEN).contains(&i) {
                *b = (i % 251) as u8;
            }
        }
        let got = extract_session_key(&plain).unwrap();
        assert_eq!(got.len(), KEY_LEN);
    }

    #[test]
    fn cipher_ecb_roundtrip() {
        let key = sample_key();
        let c = LlsCipher::new(&key).unwrap();
        let plain: Vec<u8> = (0..32).map(|i| i as u8).collect();
        let ct = c.encrypt(&plain);
        assert_ne!(ct, plain, "加密后应变化");
        assert_eq!(c.decrypt(&ct), plain, "解密应还原");
    }

    #[test]
    fn cipher_uses_key_slice_8_24() {
        // 两个密钥只在 [8:24] 不同 → 密文应不同
        let mut k1 = sample_key();
        let mut k2 = sample_key();
        k1[8] = 0x00;
        k2[8] = 0xFF;
        let c1 = LlsCipher::new(&k1).unwrap();
        let c2 = LlsCipher::new(&k2).unwrap();
        let plain = vec![0u8; 16];
        assert_ne!(c1.encrypt(&plain), c2.encrypt(&plain), "密钥切片应影响结果");

        // 只改切片外的字节 → 密文应相同（证明用的确实是 [8:24]）
        let mut k3 = sample_key();
        let mut k4 = sample_key();
        k3[0] = 0x00; // 切片外
        k4[0] = 0xFF; // 切片外
        let c3 = LlsCipher::new(&k3).unwrap();
        let c4 = LlsCipher::new(&k4).unwrap();
        assert_eq!(
            c3.encrypt(&plain),
            c4.encrypt(&plain),
            "切片外的字节不应影响密文（证明 key 取自 [8:24]）"
        );
    }

    #[test]
    fn ecb_known_vector() {
        // AES-128 ECB 标准测试向量（FIPS-197）
        // key = 000102...0f, plain = 00112233445566778899aabbccddeeff
        let key = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];
        // 构造 334 字节会话密钥，把测试 key 放在 [8:24]
        let mut session = vec![0u8; KEY_LEN];
        session[8..24].copy_from_slice(&key);
        let c = LlsCipher::new(&session).unwrap();
        let plain = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let ct = c.encrypt(&plain);
        let expect = [
            0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4,
            0xc5, 0x5a,
        ];
        assert_eq!(&ct[..], &expect[..], "必须与 FIPS-197 标准向量一致");
    }

    #[test]
    fn c2s_frame_roundtrip() {
        let key = sample_key();
        let c = LlsCipher::new(&key).unwrap();
        // 载荷模拟真实登录帧体：352 字节 token 载荷 + 48 字节元数据 = 400（25 块）
        let payload = build_token_payload(b"AAAAAAAA");
        assert_eq!(payload.len(), 16, "8 + 8 = 16 字节");
        let mut body = payload.clone();
        body.extend_from_slice(&LOGIN_METADATA);
        assert_eq!(body.len(), 64, "16 + 48 = 64 字节（4 块）");

        // 头部前缀 = cmd + sub + 总长
        let total = (C2S_HEADER + body.len()) as u32;
        let mut prefix = vec![1u8];
        prefix.extend_from_slice(&1u16.to_le_bytes());
        prefix.extend_from_slice(&total.to_le_bytes());

        let frame = c.build_c2s_frame_with_checksum(&prefix, 0, &body).unwrap();
        assert_eq!(frame.len(), C2S_HEADER + body.len());
        assert_eq!(
            u32::from_le_bytes([frame[3], frame[4], frame[5], frame[6]]),
            frame.len() as u32,
            "长度字段应等于整帧长度"
        );
        // checksum 字段应为 crc32N(seq ‖ body)
        let expect_cs = crate::crc32::c2s_checksum(0, &body);
        assert_eq!(
            u32::from_le_bytes([frame[7], frame[8], frame[9], frame[10]]),
            expect_cs,
            "checksum 字段应为 crc32N(seq‖明文)"
        );

        let got = c.decrypt_c2s_frame(&frame).unwrap();
        assert_eq!(got, body, "解出的载荷应与原始一致（含 48B 元数据）");
    }

    #[test]
    fn token_payload_roundtrip() {
        let b64 = b"jYXF9BY68MMN1OKafeBAryqCyu74uNYNN";
        let p = build_token_payload(b64);
        assert_eq!(p.len(), 8 + b64.len());
        assert_eq!(&p[0..4], &0u32.to_le_bytes());
        assert_eq!(
            u32::from_le_bytes([p[4], p[5], p[6], p[7]]),
            b64.len() as u32
        );
        assert_eq!(extract_token_b64(&p).unwrap(), b64);
    }

    #[test]
    fn extract_token_rejects_bad_length() {
        let mut p = build_token_payload(b"abc");
        p[4] = 0xFF; // 把长度改大
        assert!(extract_token_b64(&p).is_err());
    }

    #[test]
    fn crypto_type_is_mod_14() {
        assert_eq!(crypto_type(1), 1);
        assert_eq!(crypto_type(14), 0);
        assert_eq!(crypto_type(15), 1);
        assert_eq!(crypto_type(199), 199 % 14);
        assert_eq!(crypto_type(53), 53 % 14);
    }

    #[test]
    fn algo_name_covers_all() {
        assert_eq!(algo_name(1), "Rijndael");
        assert_eq!(algo_name(13), "Anubis");
        assert_eq!(algo_name(14), "Shift"); // 取模回到 0 = Shift
        assert_eq!(algo_name(0), "Shift");
    }

    /// ★ 权威切片表自检：合计必须等于 CHANNELINFO blob 的实际长度
    #[test]
    fn key_slices_sum_to_334() {
        let total: usize = KEY_SLICES.iter().map(|(a, b)| b - a).sum();
        assert_eq!(total, 334, "切片累加必须等于 334（blob 实际长度）");

        // 必须连续无缝隙、无重叠
        let mut expect_start = 0usize;
        for (i, &(a, b)) in KEY_SLICES.iter().enumerate() {
            assert_eq!(a, expect_start, "第 {i} 段起点应接上一段末尾");
            assert!(b > a, "第 {i} 段长度必须为正");
            expect_start = b;
        }
        assert_eq!(expect_start, 334, "最后一段必须恰好收在 334");
    }

    /// ★ Rijndael 切片必须与暴力反推结果一致（两条独立路径互证）
    #[test]
    fn rijndael_slice_matches_bruteforce() {
        assert_eq!(key_slice(1), (8, 24), "Rijndael 应为 [8:24]");
        assert_eq!(block_size(1), 16, "Rijndael 块 16");
        // 0 号是 Shift(8) 而非 Kasumi(16) —— 早期错位正是这个原因
        assert_eq!(key_slice(0), (0, 8), "0 号 Shift 是 8 字节");
    }

    /// ★ 登录回复用到的两个算法（源码确认）
    #[test]
    fn login_reply_algos_match_source() {
        // 登录成功 sub=53 → 53%14=11 → Skipjack（不是我早先记的 Noekeon）
        assert_eq!(crypto_type(53), 11);
        assert_eq!(algo_name(crypto_type(53)), "Skipjack");
        assert_eq!(key_slice(11), (268, 278), "Skipjack 是 10 字节密钥");
        assert_eq!(block_size(11), 8);
        // 登录拒绝 sub=199 → 199%14=3 → RC6
        assert_eq!(crypto_type(199), 3);
        assert_eq!(algo_name(crypto_type(199)), "RC6");
    }

    /// 全部 14 个算法都要能取到合法切片与块大小
    #[test]
    fn all_algos_have_valid_slice_and_block() {
        for t in 0..ALGO_COUNT {
            let (a, b) = key_slice(t);
            assert!(b <= 334 && b > a, "type {t} 切片非法");
            let bs = block_size(t);
            assert!(bs.is_power_of_two(), "type {t} 块大小应为 2 的幂");
            assert!(!algo_name(t).is_empty());
        }
    }

    #[test]
    fn decrypt_trailing_partial_block_passthrough() {
        // 与 game 一致：非整块尾部原样保留
        let key = sample_key();
        let c = LlsCipher::new(&key).unwrap();
        let data: Vec<u8> = (0..20).map(|i| i as u8).collect(); // 16 + 4
        let ct = c.encrypt(&data);
        let pt = c.decrypt(&ct);
        assert_eq!(pt, data);
        assert_eq!(&pt[16..20], &data[16..20], "尾部 4 字节应原样透传");
    }

    #[test]
    fn too_short_inputs_rejected() {
        assert!(decode_channelinfo(&[0u8; 3]).is_err());
        assert!(extract_session_key(&[0u8; 10]).is_err());
        assert!(LlsCipher::new(&[0u8; 4]).is_err());
        let c = LlsCipher::new(&sample_key()).unwrap();
        assert!(c.decrypt_c2s_frame(&[0u8; 10]).is_err());
    }

    // ---------------- S2C 帧解析 ----------------

    /// 造一个**普通 S2C 会话帧**：`cmd + sub(LE) + len(LE) + crc1 + crc2 + body`
    ///
    /// 头部 15 字节（源码 `PacketBuf.h` 的 `PKT_BODY_OFF`），
    /// 其中 `crc1[7:11]` 按 `crc32N(body)` 填好以便测试校验。
    fn make_frame(cmd: u8, sub: u16, body: &[u8]) -> Vec<u8> {
        let total = (S2C_HEADER + body.len()) as u32;
        let crc1 = crate::crc32::crc32n(body);
        let mut v = Vec::with_capacity(total as usize);
        v.push(cmd);
        v.extend_from_slice(&sub.to_le_bytes());
        v.extend_from_slice(&total.to_le_bytes());
        v.extend_from_slice(&crc1.to_le_bytes()); // [7:11]
        v.extend_from_slice(&0u32.to_le_bytes()); // [11:15] crc2（压缩后才重算）
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn raw_frame_parses_header_fields() {
        let f = make_frame(0, RESP_LOGIN_ACCEPT, &[0u8; 32]);
        let rf = RawFrame { raw: f.clone() };
        assert_eq!(f.len(), 47, "15 头 + 32 体 = 47");
        assert_eq!(rf.cmd(), 0);
        assert_eq!(rf.sub(), 53);
        assert_eq!(rf.declared_len(), f.len());
        assert_eq!(rf.body().len(), 32);
        assert!(rf.verify_crc1(), "crc1 应等于 crc32N(body)");
        assert_eq!(rf.crypto_type(), 53 % 14);
        assert_eq!(rf.algo_name(), "Skipjack");
        assert!(rf.is_login_accept());
        assert!(!rf.is_login_reject());
    }

    #[test]
    fn reject_frame_is_recognized() {
        // 实测：checksum 错误 → 31 字节、sub=199
        // 15 头 + 16 体 = 31，与实测长度吻合
        let f = make_frame(0, RESP_LOGIN_REJECT, &[0u8; 16]);
        assert_eq!(f.len(), 31, "拒绝帧实例应为 31 字节（15+16）");
        let rf = RawFrame { raw: f };
        assert!(rf.is_login_reject());
        assert!(!rf.is_login_accept());
        assert_eq!(rf.crypto_type(), 199 % 14);
        assert_eq!(rf.algo_name(), "RC6");
    }

    /// ★ 用真实 39 字节登录回复验证 S2C 帧结构（源码 `PacketBuf.h`）
    #[test]
    fn real_login_reply_frame_matches_source_layout() {
        // 实测抓到的登录成功回复（uid=21，某进程）
        let raw = hex::decode(concat!(
            "003500270000000c9f24b60c7950db07",
            "a2dfb3c7743beda5268728029c7444845e4eb5a11d7bc6",
        ))
        .expect("hex 解析失败");
        assert_eq!(raw.len(), 39, "实测回复 39 字节");
        let rf = RawFrame { raw };
        // 头部字段
        assert_eq!(rf.cmd(), 0);
        assert_eq!(rf.sub(), 53, "登录被接受");
        assert_eq!(rf.declared_len(), 39);
        // body@15 = 24 字节，是 8 的倍数（Skipjack 块 8）
        assert_eq!(rf.body().len(), 24);
        assert_eq!(rf.body().len() % block_size(rf.crypto_type()), 0);
        // ★ 关键：crc1 == crc32N(body@15) —— 与源码 encFinalize 一致
        assert!(
            rf.verify_crc1(),
            "crc1(0x{:08X}) 应等于 crc32N(body@15)(0x{:08X})",
            rf.crc1(),
            crate::crc32::crc32n(rf.body())
        );
    }

    #[test]
    fn channelinfo_frame_uses_7_byte_header() {
        // CHANNELINFO：真实实例 450 字节、sub=1
        let key = sample_key();
        let frame = make_ci_frame(&key, "ch.11");
        let rf = RawFrame { raw: frame.clone() };
        assert_eq!(rf.declared_len(), frame.len(), "长度字段应自洽");
        assert_eq!(rf.sub(), 1, "真实 CHANNELINFO 的 sub=1");
        assert_eq!(rf.crypto_type(), 1);
        assert_eq!(rf.algo_name(), "Rijndael");
        // ★ CHANNELINFO 用 7 字节头取体（不是 15）
        assert!(rf.channelinfo_body().len() > 340, "CHANNELINFO 体应很大");

        // 解码后应能取出会话密钥（这才是本帧的用途）
        let cipher = LlsCipher::from_channelinfo(&frame).unwrap();
        assert_eq!(cipher.session_key(), &key[..]);
    }

    #[test]
    fn real_channelinfo_capture_is_450_bytes() {
        // 真实抓包实证：CHANNELINFO 450 字节、sub=1 → 7 字节头
        // 450 - 7 = 443 = 解密后的明文长度
        let total = 450usize;
        let sub = 1u16;
        assert_eq!(total - CHANNELINFO_HEADER, 443);
        assert_eq!(crypto_type(sub), 1);
        // 两种帧的头长度必须不同（防将来又被混用）
        assert_ne!(S2C_HEADER, CHANNELINFO_HEADER);
        assert_eq!(S2C_HEADER, 15);
        assert_eq!(CHANNELINFO_HEADER, 7);
    }

    #[test]
    fn frame_reader_waits_for_full_frame() {
        let mut r = FrameReader::default();
        let f = make_frame(0, RESP_LOGIN_ACCEPT, &[0xABu8; 32]);
        // 先喂一半 → 不应出帧
        r.push(&f[..10]);
        assert!(r.next_frame().unwrap().is_none(), "数据不全时不应出帧");
        // 补齐 → 出帧
        r.push(&f[10..]);
        let got = r.next_frame().unwrap().expect("应取出完整帧");
        assert_eq!(got.raw, f);
        assert!(r.next_frame().unwrap().is_none(), "取完后不应再有帧");
    }

    #[test]
    fn frame_reader_handles_multiple_frames_in_one_read() {
        let mut r = FrameReader::default();
        let a = make_frame(0, RESP_LOGIN_ACCEPT, &[1u8; 16]);
        let b = make_frame(0, RESP_LOGIN_REJECT, &[2u8; 8]);
        let mut all = a.clone();
        all.extend_from_slice(&b);
        // 一次读到两个帧
        r.push(&all);
        let f1 = r.next_frame().unwrap().unwrap();
        let f2 = r.next_frame().unwrap().unwrap();
        assert_eq!(f1.raw, a);
        assert_eq!(f2.raw, b);
        assert!(r.next_frame().unwrap().is_none());
    }

    #[test]
    fn frame_reader_rejects_absurd_length_and_clears() {
        let mut r = FrameReader::default();
        let mut bad = vec![0u8, 1, 0];
        bad.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // 长度字段非法
        bad.extend_from_slice(&[0u8; 8]);
        r.push(&bad);
        assert!(r.next_frame().is_err(), "非法长度应报错");
        assert_eq!(r.pending_len(), 0, "报错后必须清空缓冲");
    }

    #[test]
    fn frame_reader_rejects_zero_length() {
        let mut r = FrameReader::default();
        let mut bad = vec![0u8, 1, 0];
        bad.extend_from_slice(&0u32.to_le_bytes());
        r.push(&bad);
        assert!(r.next_frame().is_err());
    }

    #[test]
    fn frame_reader_can_recover_after_clear() {
        let mut r = FrameReader::default();
        r.push(&[0xFF; 5]);
        r.clear();
        let f = make_frame(0, RESP_LOGIN_ACCEPT, &[7u8; 16]);
        r.push(&f);
        assert_eq!(r.next_frame().unwrap().unwrap().raw, f);
    }
}
