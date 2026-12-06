//! Skipjack 分组密码（NSA 1998 年解密，80-bit 密钥 / 64-bit 块）
//!
//! # 用途
//!
//! DNF 的 `CryptoType = sub % 14`，其中 `11 = Skipjack`。
//! 关键命令：
//! - `CMD 11`（`RESPONSE_PEER`，接受组队邀请）
//! - `sub 53`（登录成功回复）
//!
//! # 实现来源
//!
//! 严格按 "SKIPJACK and KEA Algorithm Specifications" Version 2.0 (1998-05-29)：
//! - F 表：规范 Section II.B.7（256 字节置换表）
//! - 轮规则：8×A + 8×B + 8×A + 8×B（共 32 步）
//! - G 置换：4 轮 Feistel，每轮用 1 字节密钥
//!
//! 移植自 Python 参考实现（tamnd/algorithm，MIT），
//! 已用 NIST 官方向量验证：`key=00998877665544332211, pt=33221100ddccbbaa → ct=2587cae27a12d300`
//!
//! # 证据边界
//!
//! - ✅ 单块加解密符合 NIST 向量
//! - ❓ 未验证 DNF 服务端实际使用的 Skipjack 变体是否完全一致
//!   （DNF 可能只用了标准 ECB，也可能有自己的填充规则）

/// 分组大小（字节）
pub const BLOCK_SIZE: usize = 8;
/// 密钥大小（字节）
pub const KEY_SIZE: usize = 10;

/// 规范 Section II.B.7 的 F 表（256 字节置换）
const F: [u8; 256] = [
    0xa3, 0xd7, 0x09, 0x83, 0xf8, 0x48, 0xf6, 0xf4, 0xb3, 0x21, 0x15, 0x78, 0x99, 0xb1, 0xaf, 0xf9,
    0xe7, 0x2d, 0x4d, 0x8a, 0xce, 0x4c, 0xca, 0x2e, 0x52, 0x95, 0xd9, 0x1e, 0x4e, 0x38, 0x44, 0x28,
    0x0a, 0xdf, 0x02, 0xa0, 0x17, 0xf1, 0x60, 0x68, 0x12, 0xb7, 0x7a, 0xc3, 0xe9, 0xfa, 0x3d, 0x53,
    0x96, 0x84, 0x6b, 0xba, 0xf2, 0x63, 0x9a, 0x19, 0x7c, 0xae, 0xe5, 0xf5, 0xf7, 0x16, 0x6a, 0xa2,
    0x39, 0xb6, 0x7b, 0x0f, 0xc1, 0x93, 0x81, 0x1b, 0xee, 0xb4, 0x1a, 0xea, 0xd0, 0x91, 0x2f, 0xb8,
    0x55, 0xb9, 0xda, 0x85, 0x3f, 0x41, 0xbf, 0xe0, 0x5a, 0x58, 0x80, 0x5f, 0x66, 0x0b, 0xd8, 0x90,
    0x35, 0xd5, 0xc0, 0xa7, 0x33, 0x06, 0x65, 0x69, 0x45, 0x00, 0x94, 0x56, 0x6d, 0x98, 0x9b, 0x76,
    0x97, 0xfc, 0xb2, 0xc2, 0xb0, 0xfe, 0xdb, 0x20, 0xe1, 0xeb, 0xd6, 0xe4, 0xdd, 0x47, 0x4a, 0x1d,
    0x42, 0xed, 0x9e, 0x6e, 0x49, 0x3c, 0xcd, 0x43, 0x27, 0xd2, 0x07, 0xd4, 0xde, 0xc7, 0x67, 0x18,
    0x89, 0xcb, 0x30, 0x1f, 0x8d, 0xc6, 0x8f, 0xaa, 0xc8, 0x74, 0xdc, 0xc9, 0x5d, 0x5c, 0x31, 0xa4,
    0x70, 0x88, 0x61, 0x2c, 0x9f, 0x0d, 0x2b, 0x87, 0x50, 0x82, 0x54, 0x64, 0x26, 0x7d, 0x03, 0x40,
    0x34, 0x4b, 0x1c, 0x73, 0xd1, 0xc4, 0xfd, 0x3b, 0xcc, 0xfb, 0x7f, 0xab, 0xe6, 0x3e, 0x5b, 0xa5,
    0xad, 0x04, 0x23, 0x9c, 0x14, 0x51, 0x22, 0xf0, 0x29, 0x79, 0x71, 0x7e, 0xff, 0x8c, 0x0e, 0xe2,
    0x0c, 0xef, 0xbc, 0x72, 0x75, 0x6f, 0x37, 0xa1, 0xec, 0xd3, 0x8e, 0x62, 0x8b, 0x86, 0x10, 0xe8,
    0x08, 0x77, 0x11, 0xbe, 0x92, 0x4f, 0x24, 0xc5, 0x32, 0x36, 0x9d, 0xcf, 0xf3, 0xa6, 0xbb, 0xac,
    0x5e, 0x6c, 0xa9, 0x13, 0x57, 0x25, 0xb5, 0xe3, 0xbd, 0xa8, 0x3a, 0x01, 0x05, 0x59, 0x2a, 0x46,
];

/// 已编排的 Skipjack 密钥
#[derive(Clone)]
pub struct SkipjackKey {
    cv: [u8; KEY_SIZE],
}

impl SkipjackKey {
    /// 密钥编排（Skipjack 直接用密钥，无需扩展）
    pub fn new(key: &[u8]) -> Option<Self> {
        if key.len() != KEY_SIZE {
            return None;
        }
        let mut cv = [0u8; KEY_SIZE];
        cv.copy_from_slice(key);
        Some(SkipjackKey { cv })
    }

    /// G 置换（规范 Section II.B.4：4 轮 Feistel）
    #[inline]
    fn g(&self, word: u16, k: usize) -> u16 {
        let g1 = (word >> 8) as u8;
        let g2 = (word & 0xFF) as u8;
        let g3 = F[(g2 ^ self.cv[(4 * k) % 10]) as usize] ^ g1;
        let g4 = F[(g3 ^ self.cv[(4 * k + 1) % 10]) as usize] ^ g2;
        let g5 = F[(g4 ^ self.cv[(4 * k + 2) % 10]) as usize] ^ g3;
        let g6 = F[(g5 ^ self.cv[(4 * k + 3) % 10]) as usize] ^ g4;
        ((g5 as u16) << 8) | (g6 as u16)
    }

    /// G⁻¹ 置换（解密用）
    #[inline]
    fn g_inv(&self, word: u16, k: usize) -> u16 {
        let g5 = (word >> 8) as u8;
        let g6 = (word & 0xFF) as u8;
        let g4 = F[(g5 ^ self.cv[(4 * k + 3) % 10]) as usize] ^ g6;
        let g3 = F[(g4 ^ self.cv[(4 * k + 2) % 10]) as usize] ^ g5;
        let g2 = F[(g3 ^ self.cv[(4 * k + 1) % 10]) as usize] ^ g4;
        let g1 = F[(g2 ^ self.cv[(4 * k) % 10]) as usize] ^ g3;
        ((g1 as u16) << 8) | (g2 as u16)
    }

    /// 加密一个 8 字节块
    pub fn encrypt_block(&self, pt: &[u8]) -> [u8; BLOCK_SIZE] {
        let mut w1 = u16::from_be_bytes([pt[0], pt[1]]);
        let mut w2 = u16::from_be_bytes([pt[2], pt[3]]);
        let mut w3 = u16::from_be_bytes([pt[4], pt[5]]);
        let mut w4 = u16::from_be_bytes([pt[6], pt[7]]);

        // 8×A + 8×B + 8×A + 8×B
        for k in 0..32 {
            let counter = (k + 1) as u16;
            let rule_a = (k / 8) % 2 == 0; // 0-7 A, 8-15 B, 16-23 A, 24-31 B
            if rule_a {
                let gw = self.g(w1, k);
                let new = (gw ^ w4 ^ counter, gw, w2, w3);
                w1 = new.0;
                w2 = new.1;
                w3 = new.2;
                w4 = new.3;
            } else {
                let gw = self.g(w1, k);
                let new = (w4, gw, w1 ^ w2 ^ counter, w3);
                w1 = new.0;
                w2 = new.1;
                w3 = new.2;
                w4 = new.3;
            }
        }

        let mut out = [0u8; BLOCK_SIZE];
        out[0..2].copy_from_slice(&w1.to_be_bytes());
        out[2..4].copy_from_slice(&w2.to_be_bytes());
        out[4..6].copy_from_slice(&w3.to_be_bytes());
        out[6..8].copy_from_slice(&w4.to_be_bytes());
        out
    }

    /// 解密一个 8 字节块
    pub fn decrypt_block(&self, ct: &[u8]) -> [u8; BLOCK_SIZE] {
        let mut w1 = u16::from_be_bytes([ct[0], ct[1]]);
        let mut w2 = u16::from_be_bytes([ct[2], ct[3]]);
        let mut w3 = u16::from_be_bytes([ct[4], ct[5]]);
        let mut w4 = u16::from_be_bytes([ct[6], ct[7]]);

        for k in (0..32).rev() {
            let counter = (k + 1) as u16;
            let rule_a = (k / 8) % 2 == 0;
            let x1 = self.g_inv(w2, k);
            if rule_a {
                let new = (x1, w3, w4, w1 ^ w2 ^ counter);
                w1 = new.0;
                w2 = new.1;
                w3 = new.2;
                w4 = new.3;
            } else {
                let new = (x1, x1 ^ w3 ^ counter, w4, w1);
                w1 = new.0;
                w2 = new.1;
                w3 = new.2;
                w4 = new.3;
            }
        }

        let mut out = [0u8; BLOCK_SIZE];
        out[0..2].copy_from_slice(&w1.to_be_bytes());
        out[2..4].copy_from_slice(&w2.to_be_bytes());
        out[4..6].copy_from_slice(&w3.to_be_bytes());
        out[6..8].copy_from_slice(&w4.to_be_bytes());
        out
    }
}

/// ECB 加密（补齐到 8 字节倍数，补 0）
pub fn encrypt_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let ck = SkipjackKey::new(key)?;
    if data.is_empty() {
        return Some(Vec::new());
    }
    let mut buf = data.to_vec();
    while buf.len() % BLOCK_SIZE != 0 {
        buf.push(0);
    }
    let mut out = Vec::with_capacity(buf.len());
    for ch in buf.chunks_exact(BLOCK_SIZE) {
        out.extend_from_slice(&ck.encrypt_block(ch));
    }
    Some(out)
}

/// ECB 解密（不做去填充）
pub fn decrypt_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let ck = SkipjackKey::new(key)?;
    if data.is_empty() {
        return Some(Vec::new());
    }
    let mut buf = data.to_vec();
    while buf.len() % BLOCK_SIZE != 0 {
        buf.push(0);
    }
    let mut out = Vec::with_capacity(buf.len());
    for ch in buf.chunks_exact(BLOCK_SIZE) {
        out.extend_from_slice(&ck.decrypt_block(ch));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hexs(b: &[u8]) -> String {
        b.iter().map(|x| format!("{:02x}", x)).collect()
    }

    /// ★ NIST 官方标准测试向量（"Skipjack and KEA Specification" v2.0 附录）
    #[test]
    fn nist_standard_vector() {
        let key = hex("00998877665544332211");
        let pt = hex("33221100ddccbbaa");
        let want = "2587cae27a12d300";

        let ct = encrypt_ecb(&key, &pt).expect("encrypt");
        assert_eq!(hexs(&ct), want, "NIST 标准向量不符");

        let back = decrypt_ecb(&key, &ct).expect("decrypt");
        assert_eq!(hexs(&back), hexs(&pt), "解密应还原明文");
    }

    /// 自洽性：随机数据加解密往返
    #[test]
    fn roundtrip() {
        let key = [0x11u8; 10];
        let data: Vec<u8> = (0..64u8).collect();
        let ct = encrypt_ecb(&key, &data).expect("encrypt");
        let pt = decrypt_ecb(&key, &ct).expect("decrypt");
        assert_eq!(&pt[..data.len()], &data[..], "往返应还原");
    }

    /// F 表抽样校验（规范首尾值）
    #[test]
    fn f_table_spot_check() {
        assert_eq!(F[0], 0xa3);
        assert_eq!(F[1], 0xd7);
        assert_eq!(F[255], 0x46);
        assert_eq!(F.len(), 256);
    }

    /// 密钥长度必须 10 字节
    #[test]
    fn key_len() {
        assert!(SkipjackKey::new(&[0u8; 9]).is_none());
        assert!(SkipjackKey::new(&[0u8; 10]).is_some());
        assert!(SkipjackKey::new(&[0u8; 16]).is_none());
    }
}
