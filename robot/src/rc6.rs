//! RC6 —— DNF lls 算法 #3（`sub % 14 == 3`）
//!
//! 来源：rednf `CNCryptoAlgo/rc6_key_setup.inc` + `rc6_block_encrypt.inc`，
//! 由 ORIG 二进制 `rc6_key_setup 0x80b5b48` / `rc6_block_encrypt 0x80b5d6e`
//! 逐指令转写而来。
//!
//! # ⚠️ 这是 ORIG 自创变体，**不是**标准 RC6
//!
//! 与 RFC 5652 标准 RC6 的差异：
//!
//! 1. **轮密钥区固定 44 字节**（`0x2c`），`K[0] = 0x63`，`K[i] = K[i-1] - 0x47`
//!    （K 是 `u8` 数组，不是标准 RC6 的 `u32 P[]/S[]` 表）
//! 2. 混合轮：`K[i] = (u8)rol32(K[i]+B+A, 3)`、`L[j] = rotl32(L[j]+B+A, (B+A)&0x1f)`，
//!    轮数 `3*max(44, keyWords)`
//! 3. 加密预加 `B += K[0]`、`D += K[1]`；收尾 `A += K[0x2a]`、`C += K[0x2b]`
//! 4. 轮内 `t/u = ror32((x*2+1)*x, 0x1b)` —— **注意要乘 x**（等价 `rol5(x*(2x+1))`）
//!
//! # 参数（`CNCrypto.cpp` 的 `LTC_WRAPPER_DEF`）
//!
//! block = 16 字节，key = 60 字节（`keyWords = 15`）
//!
//! # 用途
//!
//! `sub=17`（`DisPatcher_SendMess`，聊天/喊话）等 `sub%14 == 3` 的帧。

const K_LEN: usize = 0x2c; // 44 字节轮密钥区
const P32: u32 = 0xb7e1_5163;
const Q32: u32 = 0x9e37_79b9;

/// 块大小（字节）
pub const BLOCK_SIZE: usize = 16;
/// 密钥长度（字节）
pub const KEY_SIZE: usize = 60;

#[inline]
fn rol32(x: u32, n: u32) -> u32 {
    x.rotate_left(n & 31)
}

#[inline]
fn ror32(x: u32, n: u32) -> u32 {
    x.rotate_right(n & 31)
}

/// 已编排的 RC6 轮密钥（44 字节，对应 C 的 `RC6_ALG_INFO::K`）
#[derive(Clone)]
pub struct Rc6Key {
    k: [u8; K_LEN],
}

impl Rc6Key {
    /// 密钥编排（对应 C 的 `rc6_key_setup`）
    ///
    /// # ★ 关键：服务端 `CNCryptoRc6::Initialize` 只取前 **32 字节** 做密钥
    ///
    /// ```c
    /// // CNCrypto/Initialize_4.inc
    /// std::memcpy(c->key, key, 0x20);    // 只复制前 32 字节
    /// rc6_key_setup(c, 0x20);            // keylen = 32，不是 60！
    /// ```
    ///
    /// 所以虽然 `Cipher::Initialize` 传了 60 字节（KEY_SLICES[3]），
    /// `rc6_key_setup` 实际拿到的 keylen = 32，`keyWords = 8`。
    pub fn new(key: &[u8]) -> Option<Self> {
        // ★ 只取前 32 字节（服务端 Initialize_4.inc 的 memcpy(c->key, key, 0x20)）
        let effective_len = 0x20;
        let key = if key.len() > effective_len { &key[..effective_len] } else { key };
        let keylen = key.len();
        if keylen == 0 {
            return None;
        }
        // keyWords = (keylen + 3) / 4 = 8（对 32 字节密钥）
        let key_words = (keylen + 3) / 4;
        if key_words == 0 || key_words > 64 {
            return None;
        }
        let mut l = [0u32; 64];

        // for (i = keylen-1; i >= 0; --i) L[i/4] = (L[i/4] << 8) | key[i];
        for i in (0..keylen).rev() {
            let idx = i / 4;
            l[idx] = (l[idx] << 8) | (key[i] as u32);
        }

        let mut k = [0u8; K_LEN];
        k[0] = 0x63;
        for i in 1..K_LEN {
            k[i] = k[i - 1].wrapping_sub(0x47);
        }

        let mut a: u32 = 0;
        let mut b: u32 = 0;
        let mut i = 0usize;
        let mut j = 0usize;

        let mut rounds = K_LEN;
        if key_words > rounds {
            rounds = key_words;
        }
        rounds *= 3;

        for _r in 1..=rounds {
            // K[i] = (u8)rol32(K[i] + B + A, 3)
            let x = (k[i] as u32).wrapping_add(b).wrapping_add(a);
            k[i] = (rol32(x, 3) & 0xff) as u8;
            b = k[i] as u32;
            // L[j] = rotl32(L[j] + B + A, (B+A)&0x1f)
            let y = l[j].wrapping_add(b).wrapping_add(a);
            let sh = b.wrapping_add(a) & 0x1f;
            l[j] = if sh != 0 { rol32(y, sh) } else { y };
            a = l[j];
            i = (i + 1) % K_LEN;
            j = (j + 1) % key_words;
        }

        Some(Rc6Key { k })
    }

    /// 加密一个 16 字节块（对应 C 的 `rc6_block_encrypt`）
    pub fn encrypt_block(&self, pt: &[u8]) -> [u8; BLOCK_SIZE] {
        let k = &self.k;
        let rd = |o: usize| -> u32 {
            u32::from_le_bytes([pt[o], pt[o + 1], pt[o + 2], pt[o + 3]])
        };
        let mut a = rd(0);
        let mut b = rd(4).wrapping_add(k[0] as u32);
        let mut c = rd(8);
        let mut d = rd(12).wrapping_add(k[1] as u32);

        let mut r = 2usize;
        while r <= 0x28 {
            let t = ror32(b.wrapping_mul(2).wrapping_add(1).wrapping_mul(b), 0x1b);
            let u = ror32(d.wrapping_mul(2).wrapping_add(1).wrapping_mul(d), 0x1b);
            a = rol32(a ^ t, u & 0x1f).wrapping_add(k[r] as u32);
            c = rol32(c ^ u, t & 0x1f).wrapping_add(k[r + 1] as u32);
            let tmp = a;
            a = b;
            b = c;
            c = d;
            d = tmp;
            r += 2;
        }

        let mut out = [0u8; BLOCK_SIZE];
        out[0..4].copy_from_slice(&a.wrapping_add(k[0x2a] as u32).to_le_bytes());
        out[4..8].copy_from_slice(&b.to_le_bytes());
        out[8..12].copy_from_slice(&c.wrapping_add(k[0x2b] as u32).to_le_bytes());
        out[12..16].copy_from_slice(&d.to_le_bytes());
        out
    }

    /// 解密一个 16 字节块（加密的逆过程）
    ///
    /// 加密每轮：`(A,B,C,D) → (B, C_new, D, A_new)`，其中
    /// `t=f(B)`、`u=f(D)`、`A_new=rol32(A^t,u&1f)+K[r]`、`C_new=rol32(C^u,t&1f)+K[r+1]`。
    ///
    /// 逆推（已知新状态 A1,B1,C1,D1）：
    /// - `B0=A1`、`D0=C1`，故 `t=f(A1)`、`u=f(C1)`
    /// - `A0 = ror32(D1-K[r], u&1f) ^ t`
    /// - `C0 = ror32(B1-K[r+1], t&1f) ^ u`
    /// - 恢复 `(A0, B0, C0, D0)`
    ///
    /// 再逆收尾（`A-=K[0x2a]`、`C-=K[0x2b]`）与逆预加（`B-=K[0]`、`D-=K[1]`）。
    pub fn decrypt_block(&self, ct: &[u8]) -> [u8; BLOCK_SIZE] {
        let k = &self.k;
        let rd = |o: usize| -> u32 {
            u32::from_le_bytes([ct[o], ct[o + 1], ct[o + 2], ct[o + 3]])
        };
        // 逆收尾
        let mut a = rd(0).wrapping_sub(k[0x2a] as u32);
        let mut b = rd(4);
        let mut c = rd(8).wrapping_sub(k[0x2b] as u32);
        let mut d = rd(12);

        // 逆轮循环：r 从 0x28 递减到 2
        let mut r = 0x28usize;
        while r >= 2 {
            // t = f(A1) = f(当前 a，因为当前 a = 旧 b)
            let t = ror32(a.wrapping_mul(2).wrapping_add(1).wrapping_mul(a), 0x1b);
            // u = f(C1) = f(当前 c，因为当前 c = 旧 d)
            let u = ror32(c.wrapping_mul(2).wrapping_add(1).wrapping_mul(c), 0x1b);
            // A0 = ror32(D1 - K[r], u&1f) ^ t
            let a0 = ror32(d.wrapping_sub(k[r] as u32), u & 0x1f) ^ t;
            // C0 = ror32(B1 - K[r+1], t&1f) ^ u
            let c0 = ror32(b.wrapping_sub(k[r + 1] as u32), t & 0x1f) ^ u;
            // 恢复：A0, B0(=当前a), C0, D0(=当前c)
            let (new_a, new_b, new_c, new_d) = (a0, a, c0, c);
            a = new_a;
            b = new_b;
            c = new_c;
            d = new_d;
            r -= 2;
        }

        // 逆预加
        b = b.wrapping_sub(k[0] as u32);
        d = d.wrapping_sub(k[1] as u32);

        let mut out = [0u8; BLOCK_SIZE];
        out[0..4].copy_from_slice(&a.to_le_bytes());
        out[4..8].copy_from_slice(&b.to_le_bytes());
        out[8..12].copy_from_slice(&c.to_le_bytes());
        out[12..16].copy_from_slice(&d.to_le_bytes());
        out
    }
}

/// ECB 加密整段数据（长度补 0 到 16 的倍数）
pub fn encrypt_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let ck = Rc6Key::new(key)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 自检：加密后长度正确、块数匹配
    #[test]
    fn block_roundtrip_shape() {
        let key = [0u8; KEY_SIZE];
        let ck = Rc6Key::new(&key).expect("key");
        let pt = [0u8; BLOCK_SIZE];
        let ct = ck.encrypt_block(&pt);
        assert_eq!(ct.len(), BLOCK_SIZE);
        assert_ne!(ct, pt, "加密结果不应等于明文");
    }

    /// ECB 补齐行为
    #[test]
    fn ecb_pads_to_block() {
        let key = [1u8; KEY_SIZE];
        let out = encrypt_ecb(&key, &[1, 2, 3]).expect("ecb");
        assert_eq!(out.len(), BLOCK_SIZE);
    }

    /// 轮密钥区首字节固定为 0x63，后续递减 0x47（纯初始化校验——
    /// 该值在混合轮后会被覆写，这里只验证 K_LEN 与常量定义一致）
    #[test]
    fn constants_match_source() {
        assert_eq!(K_LEN, 0x2c);
        assert_eq!(P32, 0xb7e1_5163);
        assert_eq!(Q32, 0x9e37_79b9);
    }
}
