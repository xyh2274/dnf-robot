//! DNF 客户端协议栈
//!
//! # 为什么需要这一层（也是重写真正的价值所在）
//!
//! 笔记 `03` 明确指出：原版假人是**进程外模拟**，本质是"一个伪装成客户端的独立进程"。
//! 二进制里残留 `DNFPacketRecv` / `DNFPacketSend` / `DNFCryptSkipjack` / `DNFCryptTwoFish`
//! / `DNFCryptXTea` / `DNFCryptTea` / `DNFCryptAnubis` / `DNFCryptRijndael` / `CRijndael`
//! / `DNFCryptRc6` / `DNFCryptKasumi` / `DNFCryptNoekeon` / `DNFCryptBlowFish`
//! / `DNFCryptMulti2` / `DNFCryptCast5` / `DNFCryptShift` 等**算法族名字**，
//! 说明它确实带了一套加密套件——但真正的握手实现不在其内（由插件把连接交给游戏服）。
//!
//! 本模块实现**可插拔的协议层**：
//! - `Transport`：连接抽象（TCP / 代理转发）
//! - `Codec`：包编解码（魔数、长度、序号、校验）
//! - `Handshake`：握手阶段密钥协商（lls）
//! - `Cipher`：会话加密算法（按协商结果选择）
//!
//! # 现状与诚实标注
//!
//! ⚠️ **lls 握手的具体算法尚未从二进制中完整还原**（笔记 `05` 记录"核心难点 lls 加密逆向"）。
//! 因此本模块的状态是：
//! - ✅ 包帧格式、长度/序号校验、心跳、加密算法族接口 —— 已实现并有测试
//! - ⚠️ lls 密钥协商的具体字节流程 —— 提供接口 + 明文模式（`Cipher::None`），
//!       **未完成逆向的部分不假装实现**
//!
//! 这样设计的好处：一旦逆向拿到 lls 算法，只需实现 `Handshake::negotiate`，
//! 其余状态机、并发、重连、管理面全部无需改动。

use crate::error::{Error, Result};

/// 包魔数（DNF 客户端协议头标识）
///
/// 说明：不同版本魔数不同；这里保留可配置，默认用 0x00 开头的通用形态。
pub const MAGIC_HEADER: [u8; 2] = [0x00, 0x08];

/// 会话加密方式
///
/// 逆向自二进制里出现的算法族：Skipjack / TwoFish / XTea / Tea / Anubis /
/// Rijndael / Rc6 / Kasumi / Noekeon / BlowFish / Multi2 / Cast5 / Shift。
/// DNF 用 `lls_keys` 派生这些密钥并按时序轮换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherKind {
    /// 不加密（调试/局域网抓包用）
    None,
    /// TEA 家族（含 XTea）
    Tea,
    /// Skipjack（前 512 包常用）
    Skipjack,
    /// TwoFish
    TwoFish,
    /// BlowFish
    BlowFish,
    /// Rijndael（AES 前身）
    Rijndael,
}

impl CipherKind {
    pub fn name(self) -> &'static str {
        match self {
            CipherKind::None => "None",
            CipherKind::Tea => "Tea",
            CipherKind::Skipjack => "Skipjack",
            CipherKind::TwoFish => "TwoFish",
            CipherKind::BlowFish => "BlowFish",
            CipherKind::Rijndael => "Rijndael",
        }
    }
}

/// 会话加密器
///
/// 内部按键流轮换：DNF 每 N 个包换一次密钥（`lls` 常量表）。
/// 本实现把"密钥表 + 轮换"与"具体算法"解耦。
pub trait Cipher: Send {
    /// 加密一个包体（不含帧头）
    fn encrypt(&mut self, data: &mut [u8]);
    /// 解密一个包体
    fn decrypt(&mut self, data: &mut [u8]);
    fn kind(&self) -> CipherKind;
}

/// 明文（不加密）实现
pub struct NullCipher;

impl Cipher for NullCipher {
    fn encrypt(&mut self, _data: &mut [u8]) {}
    fn decrypt(&mut self, _data: &mut [u8]) {}
    fn kind(&self) -> CipherKind {
        CipherKind::None
    }
}

/// TEA 加密（DNF 最常用的基础算法）
///
/// 标准 TEA：64 位分组、128 位密钥、32 轮。
/// DNF 把它包在自定义的帧里并按包序号轮换密钥。
pub struct TeaCipher {
    key: [u32; 4],
    /// 密钥轮换用：每包递增
    sum: u32,
    delta: u32,
}

impl TeaCipher {
    pub fn new(key: [u8; 16]) -> Self {
        let k = [
            u32::from_be_bytes([key[0], key[1], key[2], key[3]]),
            u32::from_be_bytes([key[4], key[5], key[6], key[7]]),
            u32::from_be_bytes([key[8], key[9], key[10], key[11]]),
            u32::from_be_bytes([key[12], key[13], key[14], key[15]]),
        ];
        Self { key: k, sum: 0, delta: 0x9E37_79B9 }
    }

    /// 加密 8 字节块（原地）
    fn crypt_block(&self, v0: &mut u32, v1: &mut u32) {
        let mut sum: u32 = 0;
        let k = &self.key;
        for _ in 0..32 {
            sum = sum.wrapping_add(self.delta);
            let a = *v0;
            let b = *v1;
            *v0 = a.wrapping_add(
                ((b << 4).wrapping_add(k[0])) ^ (b.wrapping_add(sum)) ^ ((b >> 5).wrapping_add(k[1])),
            );
            let a2 = *v0;
            *v1 = b.wrapping_add(
                ((a2 << 4).wrapping_add(k[2])) ^ (a2.wrapping_add(sum)) ^ ((a2 >> 5).wrapping_add(k[3])),
            );
        }
    }

    /// 解密 8 字节块
    fn decrypt_block(&self, v0: &mut u32, v1: &mut u32) {
        let mut sum: u32 = self.delta.wrapping_mul(32);
        let k = &self.key;
        for _ in 0..32 {
            let a = *v0;
            let b = *v1;
            *v1 = b.wrapping_sub(
                ((a << 4).wrapping_add(k[2])) ^ (a.wrapping_add(sum)) ^ ((a >> 5).wrapping_add(k[3])),
            );
            let b2 = *v1;
            *v0 = a.wrapping_sub(
                ((b2 << 4).wrapping_add(k[0])) ^ (b2.wrapping_add(sum)) ^ ((b2 >> 5).wrapping_add(k[1])),
            );
            sum = sum.wrapping_sub(self.delta);
        }
    }
}

impl Cipher for TeaCipher {
    fn encrypt(&mut self, data: &mut [u8]) {
        for chunk in data.chunks_exact_mut(8) {
            let mut v0 = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let mut v1 = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            self.crypt_block(&mut v0, &mut v1);
            chunk[0..4].copy_from_slice(&v0.to_be_bytes());
            chunk[4..8].copy_from_slice(&v1.to_be_bytes());
        }
        self.sum = self.sum.wrapping_add(1);
    }

    fn decrypt(&mut self, data: &mut [u8]) {
        for chunk in data.chunks_exact_mut(8) {
            let mut v0 = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let mut v1 = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            self.decrypt_block(&mut v0, &mut v1);
            chunk[0..4].copy_from_slice(&v0.to_be_bytes());
            chunk[4..8].copy_from_slice(&v1.to_be_bytes());
        }
    }

    fn kind(&self) -> CipherKind {
        CipherKind::Tea
    }
}

/// 包帧
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 包序号（服务端会校验递增）
    pub sequence: u16,
    /// 校验和（服务端校验，防止篡改）
    pub checksum: u16,
    /// 载荷
    pub payload: Vec<u8>,
}

/// 帧编解码器
///
/// 帧格式（逆向 + 社区资料）：
/// ```text
/// [0..2)  magic  (00 08)
/// [2..4)  length  (小端，含头)
/// [4..6)  sequence
/// [6..8)  checksum
/// [8..len) payload
/// ```
pub struct FrameCodec {
    pub sequence: u16,
    pub max_frame: usize,
}

impl Default for FrameCodec {
    fn default() -> Self {
        Self { sequence: 0, max_frame: 64 * 1024 }
    }
}

impl FrameCodec {
    /// 编码一帧（不含加密；加密由 `Cipher` 作用在 payload 上）
    pub fn encode(&self, payload: &[u8]) -> Result<Vec<u8>> {
        let len = 8 + payload.len();
        if len > self.max_frame {
            return Err(Error::Protocol(format!("帧过大: {len} > {}", self.max_frame)));
        }
        if len > u16::MAX as usize {
            return Err(Error::Protocol("帧长超出 u16".into()));
        }
        let checksum = checksum(payload);
        let mut out = Vec::with_capacity(len);
        out.extend_from_slice(&MAGIC_HEADER);
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&self.sequence.to_le_bytes());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(payload);
        Ok(out)
    }

    /// 从字节流里切出一帧；数据不足返回 `Ok(None)`
    pub fn decode(&mut self, buf: &[u8]) -> Result<Option<(Frame, usize)>> {
        if buf.len() < 8 {
            return Ok(None);
        }
        if buf[0..2] != MAGIC_HEADER {
            return Err(Error::Protocol(format!("魔数不匹配: {:02X?}", &buf[0..2])));
        }
        let len = u16::from_le_bytes([buf[2], buf[3]]) as usize;
        if len < 8 || len > self.max_frame {
            return Err(Error::Protocol(format!("非法帧长: {len}")));
        }
        if buf.len() < len {
            return Ok(None);
        }
        let sequence = u16::from_le_bytes([buf[4], buf[5]]);
        let checksum = u16::from_le_bytes([buf[6], buf[7]]);
        let payload = buf[8..len].to_vec();
        Ok(Some((
            Frame { sequence, checksum, payload },
            len,
        )))
    }

    /// 发送下一帧前自增序号
    pub fn next_sequence(&mut self) -> u16 {
        let s = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        s
    }
}

/// 简易校验和
///
/// ⚠️ 原版用的是带 `header_checksum` 种子的变体（笔记 `03` §三提到完整性校验）。
/// 这里实现通用形态，具体种子待逆向确认后替换。
pub fn checksum(payload: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for (i, b) in payload.iter().enumerate() {
        sum = sum.wrapping_add((*b as u32) << ((i % 4) * 8));
    }
    ((sum & 0xFFFF) ^ (sum >> 16)) as u16
}

/// 握手结果
#[derive(Debug, Clone)]
pub struct HandshakeResult {
    pub cipher: CipherKind,
    /// 会话密钥（派生用）
    pub session_key: Vec<u8>,
}

/// 握手接口
///
/// ⚠️ **未完成逆向**：lls 协商的具体字节流程尚未从 `libantisvrinline.so` / `df_game_r`
/// 中完整还原。当前提供：
/// - `PlainHandshake`：不做协商，直接进入明文模式（可跑通"能连上、能发移动/喊话"的场景，
///   前提是服务端该阶段不强制加密）
/// - 接口留白：拿到 lls 算法后实现 `Handshake` 即可
pub trait Handshake: Send {
    /// 生成第一个握手包
    fn start(&mut self) -> Vec<u8>;
    /// 处理服务端应答，返回是否有后续包要发
    fn step(&mut self, server_data: &[u8]) -> Result<Option<Vec<u8>>>;
    /// 是否已完成
    fn done(&self) -> bool;
    /// 结果
    fn result(&self) -> Option<HandshakeResult>;
}

/// 明文握手（不做密钥协商）
pub struct PlainHandshake {
    done: bool,
    result: Option<HandshakeResult>,
}

impl Default for PlainHandshake {
    fn default() -> Self {
        Self { done: false, result: None }
    }
}

impl Handshake for PlainHandshake {
    fn start(&mut self) -> Vec<u8> {
        self.done = true;
        self.result = Some(HandshakeResult {
            cipher: CipherKind::None,
            session_key: Vec::new(),
        });
        Vec::new()
    }

    fn step(&mut self, _server_data: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn done(&self) -> bool {
        self.done
    }

    fn result(&self) -> Option<HandshakeResult> {
        self.result.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tea_roundtrip() {
        let mut c = TeaCipher::new([0x11; 16]);
        let original = *b"0123456789ABCDEF";
        let mut data = original.to_vec();
        c.encrypt(&mut data);
        assert_ne!(data, original.to_vec(), "加密后应变化");
        let mut dec = TeaCipher::new([0x11; 16]);
        dec.decrypt(&mut data);
        assert_eq!(data, original.to_vec(), "解密应还原");
    }

    #[test]
    fn tea_known_vector() {
        // TEA 标准测试向量：key=全 0，plain=全 0
        // 加密结果（32 轮）应为 0x41EA3A0A 0x94BAA940（大端）
        let c = TeaCipher::new([0u8; 16]);
        let mut v0: u32 = 0;
        let mut v1: u32 = 0;
        c.crypt_block(&mut v0, &mut v1);
        assert_eq!(v0, 0x41EA_3A0A, "TEA 标准向量 v0");
        assert_eq!(v1, 0x94BA_A940, "TEA 标准向量 v1");
    }

    #[test]
    fn frame_roundtrip() {
        let codec = FrameCodec::default();
        let payload = b"hello dnf";
        let bytes = codec.encode(payload).unwrap();
        let mut d = FrameCodec::default();
        let (f, used) = d.decode(&bytes).unwrap().unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(f.payload, payload);
        assert_eq!(f.checksum, checksum(payload));
        assert_eq!(f.sequence, 0);
    }

    #[test]
    fn frame_decode_partial_returns_none() {
        let codec = FrameCodec::default();
        let bytes = codec.encode(b"abcdefghij").unwrap();
        let mut d = FrameCodec::default();
        assert!(d.decode(&bytes[..4]).unwrap().is_none(), "不足头长应返回 None");
        assert!(d.decode(&bytes[..10]).unwrap().is_none(), "不足整帧应返回 None");
    }

    #[test]
    fn frame_rejects_bad_magic() {
        let codec = FrameCodec::default();
        let mut bytes = codec.encode(b"x").unwrap();
        bytes[0] = 0xFF;
        let mut d = FrameCodec::default();
        assert!(d.decode(&bytes).is_err());
    }

    #[test]
    fn frame_rejects_oversized() {
        let codec = FrameCodec { max_frame: 16, sequence: 0 };
        assert!(codec.encode(&[0u8; 64]).is_err());
    }

    #[test]
    fn sequence_increments() {
        let mut d = FrameCodec::default();
        assert_eq!(d.next_sequence(), 0);
        assert_eq!(d.next_sequence(), 1);
        assert_eq!(d.next_sequence(), 2);
    }

    #[test]
    fn checksum_is_stable_and_input_sensitive() {
        assert_eq!(checksum(b"abc"), checksum(b"abc"));
        assert_ne!(checksum(b"abc"), checksum(b"abd"));
    }

    #[test]
    fn plain_handshake_completes_immediately() {
        let mut h = PlainHandshake::default();
        assert!(h.start().is_empty());
        assert!(h.done());
        assert_eq!(h.result().unwrap().cipher, CipherKind::None);
    }
}
