//! DNF 专用 CRC32（`Encryption::crc32` / `crc32N`）
//!
//! 逆向自 `df_game_r` 反汇编（证据见 Obsidian `09-lls加密逆向` §7.13）。
//! **权威反汇编**（`Encryption::crc32` @ 0x848d472）：
//!
//! ```asm
//! 848d483: notl 0x8(%ebp)        ; crc = ~seed
//! ...                            ; 逐字节: crc = table[(crc ^ b) & 0xff] ^ (crc >> 8)
//! 848d4c3: not  %eax             ; ★ return ~crc   ← 末尾取反（关键，易漏）
//! ```
//!
//! 所以 `crc32` 是**标准 init/xorout 结构**，只是多项式是自定义的 `0x4DB89129`：
//!
//! ```c
//! u32 crc32(u32 seed, const u8* buf, int len) {
//!     u32 c = ~seed;
//!     while (len--) c = table[(c ^ *buf++) & 0xff] ^ (c >> 8);
//!     return ~c;                  // ← 末尾取反
//! }
//!
//! // MakeChecksumTo1Byte(u8* p): 把 4 字节折进低字节
//! p[0] = p[0] ^ p[1] ^ p[2] ^ p[3] ^ 0x18;
//!
//! // Encryption::crc32N(buf, len):
//! u32 c = crc32(0, NULL, 0);     // = 0x00000000（~0 后再取反）
//! c = crc32(c, buf, len);        // 起始位再次 = ~0 = 0xFFFFFFFF
//! MakeChecksumTo1Byte(&c);
//! return c;
//! ```
//!
//! # 用途
//!
//! **C2S 帧的 checksum = `crc32N(u16le(seq) ‖ 解密后的明文载荷)`**，
//! 实测两个真实样本（uid21 / uid22）全部命中。

/// CRC 多项式（与美服参考项目 `frame.py` 的 `CRC_POLY` 一致）
pub const CRC_POLY: u32 = 0x4DB89129;

/// 反射式 CRC32 表（与 `make_crc_table` 逐字节等价，已与 game 运行时表比对：0 差异）
fn make_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut c: u32 = 1;
    let mut i: usize = 128;
    while i != 0 {
        if c & 1 != 0 {
            c = (c >> 1) ^ CRC_POLY;
        } else {
            c >>= 1;
        }
        let mut j = 0usize;
        while j < 256 {
            table[i + j] = table[j] ^ c;
            j += 2 * i;
        }
        i >>= 1;
    }
    table
}

/// `Encryption::crc32(seed, buf, len)`
///
/// 起始 `~seed`，逐字节反射更新，**末尾取反**。
pub fn crc32(seed: u32, data: &[u8]) -> u32 {
    let table = make_table();
    let mut crc = !seed;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// `MakeChecksumTo1Byte(&c)`：低字节换成四字节异或再异或 0x18，高 3 字节保留
pub fn make_checksum_to_1_byte(c: u32) -> u32 {
    let fold = (c ^ (c >> 8) ^ (c >> 16) ^ (c >> 24)) & 0xFF;
    (c & 0xFFFF_FF00) | (fold ^ 0x18)
}

/// `Encryption::crc32N(buf, len)`
///
/// `crc32(0, []) == 0`，把它当作下一轮 seed → 起始位再变回 `0xFFFFFFFF`。
pub fn crc32n(data: &[u8]) -> u32 {
    let seed = crc32(0, b""); // = 0
    let c = crc32(seed, data);
    make_checksum_to_1_byte(c)
}

/// C2S 帧的 checksum：`crc32N(u16le(seq) ‖ 明文载荷)`
pub fn c2s_checksum(seq: u16, plaintext: &[u8]) -> u32 {
    let mut buf = Vec::with_capacity(2 + plaintext.len());
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(plaintext);
    crc32n(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表自检：与 game 侧 `table[1] = 0x7F11230A` 对齐
    #[test]
    fn table_matches_game() {
        let t = make_table();
        assert_eq!(t[1], 0x7F11230A, "table[1] 必须与 game 一致");
        assert_eq!(t[0], 0, "table[0] 必须为 0");
    }

    /// crc32N(b"") —— game 实测应为 0x00000018
    #[test]
    fn crc32n_empty_matches_game() {
        assert_eq!(crc32n(b""), 0x0000_0018);
    }

    #[test]
    fn crc32_starts_from_not_seed() {
        // 起始 = ~seed，末尾再取反 → seed=0 时两抵消
        assert_eq!(crc32(0, b""), 0x0000_0000);
        // seed=0xFFFFFFFF 时起始位=0，末尾取反 → 全 1
        assert_eq!(crc32(0xFFFF_FFFF, b""), 0xFFFF_FFFF);
    }

    /// ★ game 实测向量：在 game 进程里直接调用 `Encryption::crc32N` 得到
    ///
    /// 取证脚本：`/root/rev/compare_crc.py`
    #[test]
    fn crc32n_matches_game_vectors() {
        // 空 → 0x00000018
        assert_eq!(crc32n(b""), 0x0000_0018, "空输入与 game 不符");
        // "abc" → 0xCFFFB36A
        assert_eq!(crc32n(b"abc"), 0xCFFF_B36A, "\"abc\" 与 game 不符");
        // "0123456789abcdef"（16 字节）→ 0xF8FC7C3F
        assert_eq!(
            crc32n(b"0123456789abcdef"),
            0xF8FC_7C3F,
            "16 字节向量与 game 不符"
        );
    }

    #[test]
    fn make_checksum_folds_low_byte() {
        let v = 0x12345678u32;
        let expect_fold = (0x12 ^ 0x34 ^ 0x56 ^ 0x78) ^ 0x18;
        let got = make_checksum_to_1_byte(v);
        assert_eq!(got & 0xFFFFFF00, v & 0xFFFFFF00, "高 3 字节必须保留");
        assert_eq!((got & 0xFF) as u32, expect_fold as u32);
    }

    /// ★ 真实数据测试：从抓包抽出的两个 C2S 帧向量
    ///
    /// 向量来源：`/root/rev/crc_vector.json`（uid21 / uid22 的 413B 登录帧）
    #[test]
    fn c2s_checksum_matches_real_capture() {
        // uid21 帧：seq=0，明文 400 字节，期望 checksum = 0xEB9EE4D8
        let pt21 = hex::decode(concat!(
            "00000000580100006a59584639425936384d4d4e314f4b61666542417279714379753734754e594e4e2b567355395850",
            "49537945416f673072476d383050474d377a636c6d6a72544e43704a6f314a46766f5149456d4437354e30674a69736a",
            "6133366d4c4a3672395041735765626a68466e675a5578375a307361784c6c597a37396a6b5a314a41563749434b6e31",
            "3438537536556f2b374a723958445352683445456243793434676b47597a585259636150543249527730517546743357",
            "31546272786f754f4e57776f5266474b596163587a444b426771632f6b686a496442505071413674694666646e4b5176",
            "6f56496137764652597a5a4b6752384b77436667505970586132685063326c7944416132366a6f62585244596d5a4f61",
            "456b447235797870446b55792f6730565839456d557a664f4a4f707a3048507431517751353765516741767447446264",
            "6f6b6f794a6a7136574d456443513d3d00000000000000000008000000f20322cf104e91d022673201c93fab01030001",
            "00000000000000000000000000000000",
        ))
        .expect("uid21 明文 hex 解析失败");
        assert_eq!(pt21.len(), 400, "明文必须是 400 字节");
        let cs21 = c2s_checksum(0, &pt21);
        assert_eq!(
            cs21, 0xEB9E_E4D8,
            "uid21 的 checksum 必须命中（实际 0x{cs21:08X}）"
        );

        // uid22 帧：seq=0，期望 checksum = 0x8B74974C
        let pt22 = hex::decode(concat!(
            "00000000580100006c715276534f45716b4235766a773637633942744f6c65724d2b72494d75756d",
            "70594b494e3677684e3641543161684230484e53754f776b687a50413138774c566935637a497443",
            "655068654b5243344f6c6b67654f673168513462576175615650664d4665656451636c3166704149",
            "716e446a67616c355779414167433753644c5965634d4773642f493773483247564f304b594d5a30",
            "64356239413330507153656144736a7547336a5747354e6f3155356572333472614d594977566a49",
            "534b466f36524f6547514148304132546e4b38714331706b7656364453727349544c43376c305a31",
            "772b312b332b6b4c446a4a6f792f75774638647441482f63617456476f644c556377774246794d69",
            "326b6a6466656e354a474d74443779577856344667674d38617035654b7a586e726a4e58794e7266",
            "6c554343637142735458556330643252626958576e6731725a516a7a76773d3d0000000000000000",
            "0008000000f20322cf104e91d022673201c93fab0103000100000000000000000000000000000000",
        ))
        .expect("uid22 明文 hex 解析失败");
        assert_eq!(pt22.len(), 400, "明文必须是 400 字节");
        let cs22 = c2s_checksum(0, &pt22);
        assert_eq!(
            cs22, 0x8B74_974C,
            "uid22 的 checksum 必须命中（实际 0x{cs22:08X}）"
        );
    }

    #[test]
    fn c2s_checksum_changes_with_seq() {
        let pt = vec![0xABu8; 32];
        let a = c2s_checksum(0, &pt);
        let b = c2s_checksum(1, &pt);
        assert_ne!(a, b, "序号参与校验，改变 seq 必然改变 checksum");
    }

    #[test]
    fn c2s_checksum_changes_with_data() {
        let a = c2s_checksum(0, &[0u8; 32]);
        let b = c2s_checksum(0, &[1u8; 32]);
        assert_ne!(a, b);
    }
}
