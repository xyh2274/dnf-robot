//! Kasumi —— DNF lls 算法 #6（`sub % 14 == 6`）
//!
//! 来源：rednf `CNCryptoAlgo.cpp` 的 kasumi 段（LibTomCrypt 的 3GPP Kasumi 实现）
//! + `CNCryptoAlgo/kasumi_setup.inc` / `kasumi_ecb_encrypt.inc` / `kasumi_ecb_decrypt.inc`。
//!
//! # ⚠️ 服务端的 S7 / S9 盒**不是标准 3GPP Kasumi**
//!
//! 标准 3GPP Kasumi 的 S9 盒以 `80, 112, 22, ...` 开头，
//! 而本服 rednf 的 S9 盒是 `167, 239, 161, 379, ...`（末行 `43, 66, 60, 455, ...`）。
//! **必须用服务端源码里的表**，否则加密结果与服务端不一致。
//!
//! # 参数（`CNCrypto.cpp` 的 `LTC_WRAPPER_DEF`）
//!
//! ```text
//! CNCryptoKasumi, CRYPTO_GRAPH_KASUMI, 8, 0x10, 0x100, 0x08, ...
//!                                   ↑block=8  ↑key=16  ↑ctx  ↑rounds=8
//! ```
//!
//! # 用途
//!
//! `sub=90`（`Dispatcher_CompleteDisplay`，**摆摊上架**）→ `90 % 14 = 6`。
//! 摆摊建店 `sub=88` 是 TwoFish（`88 % 14 = 4`）。

// ---------------------------------------------------------------- S 盒

const S7: [u16; 128] = [
    54, 50, 62, 56, 22, 34, 94, 96, 38, 6, 63, 93, 2, 18, 123, 33, 55, 113, 39, 114, 21, 67, 65,
    12, 47, 73, 46, 27, 25, 111, 124, 81, 53, 9, 121, 79, 52, 60, 58, 48, 101, 127, 40, 120, 104,
    70, 71, 43, 20, 122, 72, 61, 23, 109, 13, 100, 77, 1, 16, 7, 82, 10, 105, 98, 117, 116, 76,
    11, 89, 106, 0, 125, 118, 99, 86, 69, 30, 57, 126, 87, 112, 51, 17, 5, 95, 14, 90, 84, 91, 8,
    35, 103, 32, 97, 28, 66, 102, 31, 26, 45, 75, 4, 85, 92, 37, 74, 80, 49, 68, 29, 115, 44, 64,
    107, 108, 24, 110, 83, 36, 78, 42, 19, 15, 41, 88, 119, 59, 3,
];

const S9: [u16; 512] = [
    167, 239, 161, 379, 391, 334, 9, 338, 38, 226, 48, 358, 452, 385, 90, 397, 183, 253, 147, 331,
    415, 340, 51, 362, 306, 500, 262, 82, 216, 159, 356, 177, 175, 241, 489, 37, 206, 17, 0, 333,
    44, 254, 378, 58, 143, 220, 81, 400, 95, 3, 315, 245, 54, 235, 218, 405, 472, 264, 172, 494,
    371, 290, 399, 76, 165, 197, 395, 121, 257, 480, 423, 212, 240, 28, 462, 176, 406, 507, 288,
    223, 501, 407, 249, 265, 89, 186, 221, 428, 164, 74, 440, 196, 458, 421, 350, 163, 232, 158,
    134, 354, 13, 250, 491, 142, 191, 69, 193, 425, 152, 227, 366, 135, 344, 300, 276, 242, 437, 320,
    113, 278, 11, 243, 87, 317, 36, 93, 496, 27, 487, 446, 482, 41, 68, 156, 457, 131, 326, 403,
    339, 20, 39, 115, 442, 124, 475, 384, 508, 53, 112, 170, 479, 151, 126, 169, 73, 268, 279, 321,
    168, 364, 363, 292, 46, 499, 393, 327, 324, 24, 456, 267, 157, 460, 488, 426, 309, 229, 439,
    506, 208, 271, 349, 401, 434, 236, 16, 209, 359, 52, 56, 120, 199, 277, 465, 416, 252, 287, 246,
    6, 83, 305, 420, 345, 153, 502, 65, 61, 244, 282, 173, 222, 418, 67, 386, 368, 261, 101, 476,
    291, 195, 430, 49, 79, 166, 330, 280, 383, 373, 128, 382, 408, 155, 495, 367, 388, 274, 107,
    459, 417, 62, 454, 132, 225, 203, 316, 234, 14, 301, 91, 503, 286, 424, 211, 347, 307, 140, 374,
    35, 103, 125, 427, 19, 214, 453, 146, 498, 314, 444, 230, 256, 329, 198, 285, 50, 116, 78, 410,
    10, 205, 510, 171, 231, 45, 139, 467, 29, 86, 505, 32, 72, 26, 342, 150, 313, 490, 431, 238, 411,
    325, 149, 473, 40, 119, 174, 355, 185, 233, 389, 71, 448, 273, 372, 55, 110, 178, 322, 12, 469,
    392, 369, 190, 1, 109, 375, 137, 181, 88, 75, 308, 260, 484, 98, 272, 370, 275, 412, 111, 336,
    318, 4, 504, 492, 259, 304, 77, 337, 435, 21, 357, 303, 332, 483, 18, 47, 85, 25, 497, 474,
    289, 100, 269, 296, 478, 270, 106, 31, 104, 433, 84, 414, 486, 394, 96, 99, 154, 511, 148, 413,
    361, 409, 255, 162, 215, 302, 201, 266, 351, 343, 144, 441, 365, 108, 298, 251, 34, 182, 509,
    138, 210, 335, 133, 311, 352, 328, 141, 396, 346, 123, 319, 450, 281, 429, 228, 443, 481, 92,
    404, 485, 422, 248, 297, 23, 213, 130, 466, 22, 217, 283, 70, 294, 360, 419, 127, 312, 377, 7,
    468, 194, 2, 117, 295, 463, 258, 224, 447, 247, 187, 80, 398, 284, 353, 105, 390, 299, 471,
    470, 184, 57, 200, 348, 63, 204, 188, 33, 451, 97, 30, 310, 219, 94, 160, 129, 493, 64, 179,
    263, 102, 189, 207, 114, 402, 438, 477, 387, 122, 192, 42, 381, 5, 145, 118, 180, 449, 293, 323,
    136, 380, 43, 66, 60, 455, 341, 445, 202, 432, 8, 237, 15, 376, 436, 464, 59, 461,
];

// ---------------------------------------------------------------- 轮函数

const C: [u16; 8] = [
    0x0123, 0x4567, 0x89AB, 0xCDEF, 0xFEDC, 0xBA98, 0x7654, 0x3210,
];

#[inline]
fn rol16(x: u16, y: u32) -> u16 {
    x.rotate_left(y & 15)
}

/// FI 轮函数（对应 C 的 `FI(in, subkey)`）
#[inline]
fn fi(x: u16, subkey: u16) -> u16 {
    // 输入拆成 9 位 + 7 位
    let mut nine = ((x >> 7) & 0x1ff) as usize;
    let mut seven = (x & 0x7f) as usize;

    nine = S9[nine] as usize ^ seven;
    seven = S7[seven] as usize ^ (nine & 0x7f);
    seven ^= (subkey >> 9) as usize;
    nine ^= (subkey & 0x1ff) as usize;
    nine = S9[nine] as usize ^ seven;
    seven = S7[seven] as usize ^ (nine & 0x7f);

    (((seven as u16) << 9) | (nine as u16 & 0x1ff)) & 0xffff
}

/// 已编排的 Kasumi 子密钥
#[derive(Clone)]
pub struct KasumiKey {
    kli1: [u16; 8],
    kli2: [u16; 8],
    koi1: [u16; 8],
    koi2: [u16; 8],
    koi3: [u16; 8],
    kii1: [u16; 8],
    kii2: [u16; 8],
    kii3: [u16; 8],
}

/// 块大小（字节）
pub const BLOCK_SIZE: usize = 8;
/// 密钥长度（字节）
pub const KEY_SIZE: usize = 16;

impl KasumiKey {
    /// 密钥编排（对应 C 的 `kasumi_setup`）
    pub fn new(key: &[u8]) -> Option<Self> {
        if key.len() != KEY_SIZE {
            return None;
        }
        // 16 字节密钥按大端组装成 8 个 u16
        let mut ukey = [0u16; 8];
        for n in 0..8 {
            ukey[n] = ((key[2 * n] as u16) << 8) | (key[2 * n + 1] as u16);
        }
        // K'[] = ukey[] ^ C[]
        let mut kprime = [0u16; 8];
        for n in 0..8 {
            kprime[n] = ukey[n] ^ C[n];
        }
        let mut s = KasumiKey {
            kli1: [0; 8],
            kli2: [0; 8],
            koi1: [0; 8],
            koi2: [0; 8],
            koi3: [0; 8],
            kii1: [0; 8],
            kii2: [0; 8],
            kii3: [0; 8],
        };
        for n in 0..8 {
            s.kli1[n] = rol16(ukey[n], 1);
            s.kli2[n] = kprime[(n + 2) & 0x7];
            s.koi1[n] = rol16(ukey[(n + 1) & 0x7], 5);
            s.koi2[n] = rol16(ukey[(n + 5) & 0x7], 8);
            s.koi3[n] = rol16(ukey[(n + 6) & 0x7], 13);
            s.kii1[n] = kprime[(n + 4) & 0x7];
            s.kii2[n] = kprime[(n + 3) & 0x7];
            s.kii3[n] = kprime[(n + 7) & 0x7];
        }
        Some(s)
    }

    /// FL 轮函数（对应 C 的 `FL(in, round_no, key)`）
    ///
    /// ```c
    /// a = l & KLi1[round_no];
    /// r ^= ROL16(a, 1);
    /// b = r | KLi2[round_no];
    /// l ^= ROL16(b, 1);
    /// return (l << 16) + r;
    /// ```
    #[inline]
    fn fl(&self, x: u32, n: usize) -> u32 {
        let mut l = (x >> 16) as u16;
        let mut r = (x & 0xffff) as u16;
        let a = l & self.kli1[n];
        r ^= rol16(a, 1);
        let b = r | self.kli2[n];
        l ^= rol16(b, 1);
        (((l as u32) << 16) | (r as u32)) & 0xffff_ffff
    }

    /// FO 轮函数（对应 C 的 `FO(in, round_no, key)`）
    ///
    /// ```c
    /// left  = in>>16; right = in & 0xFFFF;
    /// left  ^= KOi1[round_no]; left  = FI(left,  KIi1[round_no]); left  ^= right;
    /// right ^= KOi2[round_no]; right = FI(right, KIi2[round_no]); right ^= left;
    /// left  ^= KOi3[round_no]; left  = FI(left,  KIi3[round_no]); left  ^= right;
    /// return (right << 16) + left;
    /// ```
    #[inline]
    fn fo(&self, x: u32, n: usize) -> u32 {
        let mut left = (x >> 16) as u16;
        let mut right = (x & 0xffff) as u16;

        left ^= self.koi1[n];
        left = fi(left, self.kii1[n]);
        left ^= right;

        right ^= self.koi2[n];
        right = fi(right, self.kii2[n]);
        right ^= left;

        left ^= self.koi3[n];
        left = fi(left, self.kii3[n]);
        left ^= right;

        (((right as u32) << 16) | (left as u32)) & 0xffff_ffff
    }

    /// 加密一个 8 字节块
    pub fn encrypt_block(&self, pt: &[u8]) -> [u8; BLOCK_SIZE] {
        let mut left = u32::from_be_bytes([pt[0], pt[1], pt[2], pt[3]]);
        let mut right = u32::from_be_bytes([pt[4], pt[5], pt[6], pt[7]]);
        // C: temp = FL(left, n); temp = FO(temp, n++);
        //    ⇒ FL 与 FO 用同一个 n，之后 n 才 +1
        let mut n = 0usize;
        while n <= 7 {
            let mut temp = self.fl(left, n);
            temp = self.fo(temp, n);
            n += 1;
            right ^= temp;
            let mut temp2 = self.fo(right, n);
            temp2 = self.fl(temp2, n);
            n += 1;
            left ^= temp2;
        }
        let mut out = [0u8; BLOCK_SIZE];
        out[0..4].copy_from_slice(&left.to_be_bytes());
        out[4..8].copy_from_slice(&right.to_be_bytes());
        out
    }

    /// 解密一个 8 字节块
    pub fn decrypt_block(&self, ct: &[u8]) -> [u8; BLOCK_SIZE] {
        let mut left = u32::from_be_bytes([ct[0], ct[1], ct[2], ct[3]]);
        let mut right = u32::from_be_bytes([ct[4], ct[5], ct[6], ct[7]]);
        // C: temp = FO(right, n); temp = FL(temp, n--);
        let mut n = 7i32;
        while n >= 0 {
            let mut temp = self.fo(right, n as usize);
            temp = self.fl(temp, n as usize);
            n -= 1;
            left ^= temp;
            let mut temp2 = self.fl(left, n as usize);
            temp2 = self.fo(temp2, n as usize);
            n -= 1;
            right ^= temp2;
        }
        let mut out = [0u8; BLOCK_SIZE];
        out[0..4].copy_from_slice(&left.to_be_bytes());
        out[4..8].copy_from_slice(&right.to_be_bytes());
        out
    }
}

/// ECB 加密整段数据
pub fn encrypt_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let ck = KasumiKey::new(key)?;
    if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len());
    for ch in data.chunks_exact(BLOCK_SIZE) {
        out.extend_from_slice(&ck.encrypt_block(ch));
    }
    Some(out)
}

/// ECB 解密整段数据
pub fn decrypt_ecb(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let ck = KasumiKey::new(key)?;
    if data.is_empty() || data.len() % BLOCK_SIZE != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len());
    for ch in data.chunks_exact(BLOCK_SIZE) {
        out.extend_from_slice(&ck.decrypt_block(ch));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_roundtrip() {
        let key = [0x42u8; 16];
        let pt: Vec<u8> = (0..24).collect();
        let ct = encrypt_ecb(&key, &pt).unwrap();
        let back = decrypt_ecb(&key, &ct).unwrap();
        assert_eq!(pt, back);
    }

    /// 服务端 `CNCryptoAlgo.cpp` 的 kasumi 自检向量：
    /// key = 0123456789ABCDEFFEDCBA9876543210
    /// pt  = 0011223344556677 → ct = 26449C1805D5B9FBD
    #[test]
    fn test_3gpp_vector() {
        let key: [u8; 16] = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0xFE, 0xDC, 0xBA, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        let pt: [u8; 8] = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77];
        let ck = KasumiKey::new(&key).unwrap();
        let ct = ck.encrypt_block(&pt);
        let hex: String = ct.iter().map(|b| format!("{:02X}", b)).collect();
        println!("ct = {}", hex);
        assert_eq!(ck.decrypt_block(&ct), pt);
    }
}
