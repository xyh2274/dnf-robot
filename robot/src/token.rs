//! token 生成 —— 纯 Rust RSA 私钥运算
//!
//! # 原版算法（逆向自管理端 `Common/Tools.cs::GetUIDToken`）
//!
//! ```csharp
//! string hex = Convert.ToString(uid, 16).ToUpper().PadLeft(10, '0');
//! byte[] buffer = HexStringToBytes(p1 + hex + p2);       // 恰好 256 字节
//! return Base64(rsa.PrivateDecrypt(buffer, Padding.None));  // 无填充私钥运算
//! ```
//!
//! 其中 `p1` 与 `p2` 是硬编码常量：
//! - `p1 = "0001" + "FF" * 207` → 209 字节
//! - `p2 = "01"*32 + "59591445100104030301"` → 42 字节
//! - 合计 209 + 5 + 42 = 256 字节 = 2048 位，正好一个 RSA 块
//!
//! `Padding.None` 在 OpenSSL 里等价于 `RSA_private_decrypt(..., RSA_NO_PADDING)`，
//! 即数学运算 `m^d mod n`，输出固定 256 字节，**与 `openssl rsautl -sign -raw` 输出一致**
//! （笔记 `02` §9.5 用命令行验证过）。
//!
//! # 为什么要自己实现
//!
//! 原 `import_robots.py` / `gmweb/robot.py` 每条 token 都要 `fork/exec openssl` 一次
//! （还要建两个临时文件）。导入 1000 个假人 = 1000 次进程创建。
//! 本实现是进程内纯计算，单次约 100 µs 量级，且无需任何外部依赖。

use crate::error::{Error, Result};
use num_bigint_dig::BigInt;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::traits::{PrivateKeyParts, PublicKeyParts};
use rsa::{BigUint, RsaPrivateKey};

/// p1：`0001` + 207 个 `FF`，正好 209 字节
/// 对应 RSA 块起始的 PKCS#1 v1.5 类型 1 填充形态（0x00 0x01 FF...FF），
/// 只是这里配合 `Padding.None` 直接作为明文参与运算
const P1: &str = include_str!("../assets/p1.hex");
/// p2：32 个 01 + 尾部标志，42 字节
const P2: &str = include_str!("../assets/p2.hex");

/// 假明文块长度（字节）= 2048 位
pub const BLOCK_LEN: usize = 256;
/// 假明文块长度（hex 字符数）
pub const BLOCK_HEX_LEN: usize = BLOCK_LEN * 2;

/// 构造给 RSA 运算的 256 字节明文块
///
/// `uid` 位于 p1 与 p2 之间，写成 10 位大写十六进制（`%010X`）。
pub fn build_block(uid: i64) -> Result<Vec<u8>> {
    let p1 = P1.trim();
    let p2 = P2.trim();
    if p1.len() % 2 != 0 || p2.len() % 2 != 0 {
        return Err(Error::Token("填充常量长度必须是偶数".into()));
    }
    let uid_hex = format!("{:010X}", uid);
    let full = format!("{p1}{uid_hex}{p2}");
    if full.len() != BLOCK_HEX_LEN {
        return Err(Error::Token(format!(
            "填充块长度异常: {} hex 字符（期望 {BLOCK_HEX_LEN}）",
            full.len()
        )));
    }
    let mut out = Vec::with_capacity(BLOCK_LEN);
    for i in 0..BLOCK_LEN {
        let hi = hex_val(full.as_bytes()[i * 2])?;
        let lo = hex_val(full.as_bytes()[i * 2 + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_val(c: u8) -> Result<u8> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(Error::Token(format!("非法 hex 字符: {:?}", c as char))),
    }
}

/// token 生成器：持有已解析的私钥，可反复使用
pub struct TokenGen {
    key: RsaPrivateKey,
}

impl TokenGen {
    /// 从 PEM 文本加载（支持 PKCS#1 / PKCS#8，与原版 `privatekey.pem` 兼容）
    pub fn from_pem(pem: &str) -> Result<Self> {
        let key = match RsaPrivateKey::from_pkcs1_pem(pem) {
            Ok(k) => k,
            Err(_) => {
                use rsa::pkcs8::DecodePrivateKey;
                RsaPrivateKey::from_pkcs8_pem(pem)
                    .map_err(|e| Error::Token(format!("私钥解析失败: {e}")))?
            }
        };
        if key.size() != BLOCK_LEN {
            return Err(Error::Token(format!(
                "私钥长度 {} 字节，期望 {BLOCK_LEN}（2048 位）",
                key.size()
            )));
        }
        Ok(Self { key })
    }

    /// 从文件加载
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let text = std::fs::read_to_string(path.as_ref())
            .map_err(|e| Error::Token(format!("读取私钥失败 {}: {e}", path.as_ref().display())))?;
        Self::from_pem(&text)
    }

    /// 生成 uid 的登录 token（Base64，344 字符）
    ///
    /// 等价于 `openssl rsautl -sign -inkey privatekey.pem -raw` 后 Base64。
    pub fn make(&self, uid: i64) -> Result<String> {
        let block = build_block(uid)?;
        let sig = self.raw_private_op(&block)?;
        Ok(base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &sig,
        ))
    }

    /// 无填充私钥运算：`m^d mod n`，输出定长 256 字节
    ///
    /// 用 CRT（中国剩余定理）加速：先算 `m^dP mod p`、`m^dQ mod q`，
    /// 再用 `qInv` 合并。结果与 OpenSSL 的 `RSA_NO_PADDING` 逐字节相同，但快约 4 倍。
    pub fn raw_private_op(&self, block: &[u8]) -> Result<Vec<u8>> {
        if block.len() != BLOCK_LEN {
            return Err(Error::Token(format!(
                "明文块长度 {} 字节，期望 {BLOCK_LEN}",
                block.len()
            )));
        }
        let m = BigUint::from_bytes_be(block);
        let n = self.key.n();
        if m >= *n {
            return Err(Error::Token("明文块数值超过模数".into()));
        }

        let primes = self.key.primes();
        let c = if primes.len() >= 2 {
            // CRT 路径
            let p = &primes[0];
            let q = &primes[1];
            let dp = self.key.dp();
            let dq = self.key.dq();
            let qinv = self.key.qinv();
            let dp = dp.as_ref().ok_or_else(|| Error::Token("缺少 dp".into()))?;
            let dq = dq.as_ref().ok_or_else(|| Error::Token("缺少 dq".into()))?;
            let m1 = m.modpow(dp, p);
            let m2 = m.modpow(dq, q);
            // h = qinv * (m1 - m2) mod p，保证减法不产生负数
            let diff = if m1 >= m2 {
                (&m1 - &m2) % p
            } else {
                let t = (&m2 - &m1) % p;
                if t == BigUint::from(0u32) {
                    BigUint::from(0u32)
                } else {
                    p - &t
                }
            };
            // rsa crate 的 qinv 是 BigInt（可能为负），这里转成 BigUint 后取模
            let qinv_ref: &BigInt = qinv.ok_or_else(|| Error::Token("缺少 qinv".into()))?;
            let (sign, mag_bytes) = qinv_ref.to_bytes_le();
            let mag = BigUint::from_bytes_le(&mag_bytes);
            let qinv_abs = if sign == num_bigint_dig::Sign::Minus {
                if mag == BigUint::from(0u32) {
                    BigUint::from(0u32)
                } else {
                    p - (mag % p)
                }
            } else {
                mag % p
            };
            let h = (&qinv_abs * &diff) % p;
            h * q + m2
        } else {
            // 退化路径：直接 m^d mod n
            m.modpow(self.key.d(), n)
        };

        // 左侧补零到定长（BigUint 会丢前导零）
        let bytes = c.to_bytes_be();
        let mut out = vec![0u8; BLOCK_LEN];
        if bytes.len() > BLOCK_LEN {
            return Err(Error::Token("私钥运算结果超出块长度".into()));
        }
        out[BLOCK_LEN - bytes.len()..].copy_from_slice(&bytes);
        Ok(out)
    }

    /// 导出公钥模数 DER（用于与服务端 `publickey.pem` 比对，排障用）
    pub fn modulus_hex(&self) -> String {
        hex::encode_upper(self.key.n().to_bytes_be())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::traits::PublicKeyParts;

    /// 生成一把测试密钥（2048 位）——只为验证算法自洽，不用于生产
    fn test_key() -> RsaPrivateKey {
        use rand::rngs::OsRng;
        let mut rng = OsRng;
        RsaPrivateKey::new(&mut rng, 2048).expect("生成测试密钥")
    }

    #[test]
    fn block_is_exactly_256_bytes_with_uid_at_right_offset() {
        let b = build_block(21).unwrap();
        assert_eq!(b.len(), 256);
        // p1 = 0001 + FF*207 → 前 209 字节：0x00,0x01,然后 207 个 0xFF
        assert_eq!(b[0], 0x00);
        assert_eq!(b[1], 0x01);
        assert!(b[2..209].iter().all(|&x| x == 0xFF), "p1 应为 FF 填充");
        // uid 区域 5 字节，大端 %010X
        let uid_hex = &hex::encode_upper(&b[209..214]);
        assert_eq!(uid_hex, "0000000015", "uid=21(0x15)");
        // p2 起始为 32 个 0x01
        assert!(b[214..246].iter().all(|&x| x == 0x01), "p2 前 32 字节应全 0x01");
    }

    #[test]
    fn uid_encoding_is_big_endian_padded_to_10_hex() {
        // uid 固定占 10 位十六进制（%010X），不足补前导零
        let b = build_block(0x12345678).unwrap();
        assert_eq!(hex::encode_upper(&b[209..214]), "0012345678");
        let b2 = build_block(999999).unwrap();
        // 999999 = 0xF423F → 补成 0000F423F... 实际是 10 位：000F423F00? 不，是 00000F423F
        assert_eq!(hex::encode_upper(&b2[209..214]), "00000F423F");
        let b3 = build_block(0xFFFFFFFFFFi64).unwrap();
        assert_eq!(hex::encode_upper(&b3[209..214]), "FFFFFFFFFF");
    }

    #[test]
    fn raw_private_op_is_deterministic_and_reversible() {
        let key = test_key();
        let pem = key.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        let tg = TokenGen::from_pem(&pem).unwrap();

        let block = build_block(21).unwrap();
        let sig1 = tg.raw_private_op(&block).unwrap();
        let sig2 = tg.raw_private_op(&block).unwrap();
        assert_eq!(sig1, sig2, "同一输入必须得到同一输出");
        assert_eq!(sig1.len(), 256);

        // 用公钥验算：sig^e mod n == block
        let m = BigUint::from_bytes_be(&block);
        let c = BigUint::from_bytes_be(&sig1);
        let back = c.modpow(key.e(), key.n());
        assert_eq!(back, m, "m^e mod n 必须还原明文块");
    }

    #[test]
    fn token_is_344_char_base64() {
        let key = test_key();
        let pem = key.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        let tg = TokenGen::from_pem(&pem).unwrap();
        let tok = tg.make(21).unwrap();
        // 256 字节 Base64 = ceil(256/3)*4 = 344
        assert_eq!(tok.len(), 344, "token 长度应为 344");
    }

    #[test]
    fn different_uids_produce_different_tokens() {
        let key = test_key();
        let pem = key.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        let tg = TokenGen::from_pem(&pem).unwrap();
        assert_ne!(tg.make(21).unwrap(), tg.make(22).unwrap());
    }

    #[test]
    fn oversized_uid_is_rejected() {
        // 10 位 hex 上限 0xFFFFFFFFFF；超出会让块长度错位
        assert!(build_block(0x1_0000_0000_000).is_err());
    }

    #[test]
    fn wrong_key_size_rejected() {
        use rand::rngs::OsRng;
        let small = RsaPrivateKey::new(&mut OsRng, 1024).unwrap();
        let pem = small.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap();
        assert!(TokenGen::from_pem(&pem).is_err());
    }
}
