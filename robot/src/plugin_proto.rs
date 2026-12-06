//! 插件通道的 protobuf 编解码（`MsgOnLine*`）
//!
//! # 为什么需要这个模块
//!
//! Windows 那套假人系统的真实架构是（§19.5 已完全查清）：
//!
//! ```text
//! [C# 管理端] --MsgOnLineRequest--> [RobotOnLineServer:3101]
//!                                          |
//!                                          v  (同一条 3101，方向相反)
//!                     [df_game_r 内的 UserOnLine 插件 libantisvrinline.so]
//! ```
//!
//! 插件 `dlopen` 进游戏服，自己 `connect(RobotIP:RobotPort)`，
//! 收到 `MsgOnLineRequest` 后**在服务端内部**创建假人会话
//! —— 选角、进图、摆摊、走动全由服务端负责，不走 LLS 协议。
//!
//! 这就绕开了我们从外部模拟客户端踩的整类坑：
//! 选角被拒、sub=88 读不到回复、背包 blob 长度校验、Kasumi 载荷……
//!
//! # 权威字段号（从 exe 内嵌 FileDescriptorProto 解析，见 docs/pd.py）
//!
//! ```protobuf
//! message MsgOnLineStoreItem { index=1; boxType=2; boxIndex=3; price=4; count=5; }
//! message MsgOnLineUserInfo  { id=1; ip=2; port=3; delay=4; token=5; uid=6; cid=7;
//!                              maxReConn=8; reDelay=9; birthVill=10; birthArea=11;
//!                              birthX=12; birthY=13; disOpen=14; disCost=15;
//!                              storeOpen=16; storeTitle=17; repeated storeInfo=18; }
//! message MsgOnLineResult    { id=1; status=2; }
//! message MsgOnLineRequest   { key=1; repeated userinfos=2; }
//! message MsgOnLineRespond   { repeated userstatus=1; }
//! enum    MsgOnLineStatus    { ONLINE_NO_ERROR=0; ONLINE_MAX_REACHED=-1; }
//! ```
//!
//! # 帧封装
//!
//! 原版 `RobotHttp.cs::GetLongCode` 产出的是
//! `00 08 00 <len_lo> <len_hi> <MsgOnLineRequest 的 protobuf 字节>`，
//! 其中长度字段**含这 5 字节头**。本模块提供 `wrap_frame` / `unwrap_frame`。
//!
//! ★ 注意：C# 里 `yy = total - 0x138` 是把「整包长度减固定头」当 `userinfos`
//!   的长度前缀用，这只在 key 为 40 字节时成立。本实现**直接算子消息长度**，
//!   不再依赖那个巧合。

use crate::proto::{MsgOnlineStoreItem, MsgOnlineUserInfo};

/// `MsgOnLineResult`（protobuf 侧）
///
/// ★ 与 JSON 侧的 `MsgCreateResult`/`MsgIdResult` 不同：那边的 `status`
///   是字符串（`CREATE_NO_ERROR`），protobuf 侧是 **enum 整数**
///   （`ONLINE_NO_ERROR=0` / `ONLINE_MAX_REACHED=-1`），故单独定义。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginResult {
    pub id: i32,
    pub status: i32,
}

/// `MsgOnLineStatus` 枚举值
pub const ONLINE_NO_ERROR: i32 = 0;
pub const ONLINE_MAX_REACHED: i32 = -1;

// ── wire type ───────────────────────────────────────────────────────────────
const WT_VARINT: u32 = 0;
const WT_LEN: u32 = 2;

/// 写 varint（protobuf 标准，小端 7 位分组）
pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// 写带符号 int32（protobuf int32 用 64 位符号扩展的 varint）
fn put_int32(out: &mut Vec<u8>, v: i32) {
    put_varint(out, v as i64 as u64);
}

/// 写 `field = varint`
fn tag(out: &mut Vec<u8>, field: u32, wt: u32) {
    put_varint(out, ((field << 3) | wt) as u64);
}

fn put_field_varint(out: &mut Vec<u8>, field: u32, v: i32) {
    tag(out, field, WT_VARINT);
    put_int32(out, v);
}

fn put_field_bytes(out: &mut Vec<u8>, field: u32, v: &[u8]) {
    tag(out, field, WT_LEN);
    put_varint(out, v.len() as u64);
    out.extend_from_slice(v);
}

fn put_field_string(out: &mut Vec<u8>, field: u32, v: &str) {
    put_field_bytes(out, field, v.as_bytes());
}

fn put_field_msg(out: &mut Vec<u8>, field: u32, body: &[u8]) {
    put_field_bytes(out, field, body);
}

// ── 读 ──────────────────────────────────────────────────────────────────────

/// 读 varint，返回 (值, 新偏移)
pub fn get_varint(buf: &[u8], i: usize) -> Option<(u64, usize)> {
    let mut shift = 0u32;
    let mut val = 0u64;
    let mut j = i;
    loop {
        let b = *buf.get(j)?;
        j += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((val, j));
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// 一个已解析的 protobuf 字段
#[derive(Debug, Clone)]
pub struct PField {
    pub field: u32,
    pub wt: u32,
    /// wire=0 时为 varint 值；wire=2 时为字节切片
    pub v: PValue,
}

#[derive(Debug, Clone)]
pub enum PValue {
    Var(u64),
    Bytes(Vec<u8>),
}

impl PValue {
    pub fn as_i32(&self) -> i32 {
        match self {
            PValue::Var(v) => *v as u32 as i32,
            PValue::Bytes(_) => 0,
        }
    }
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            PValue::Bytes(b) => b,
            PValue::Var(_) => &[],
        }
    }
    pub fn as_str(&self) -> String {
        String::from_utf8_lossy(self.as_bytes()).into_owned()
    }
}

/// 迭代一条消息的所有字段
pub fn fields(buf: &[u8]) -> Vec<PField> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < buf.len() {
        let (key, j) = match get_varint(buf, i) {
            Some(x) => x,
            None => break,
        };
        let field = (key >> 3) as u32;
        let wt = (key & 7) as u32;
        if field == 0 {
            break;
        }
        match wt {
            WT_VARINT => match get_varint(buf, j) {
                Some((v, k)) => {
                    out.push(PField { field, wt, v: PValue::Var(v) });
                    i = k;
                }
                None => break,
            },
            WT_LEN => match get_varint(buf, j) {
                Some((ln, k)) => {
                    let ln = ln as usize;
                    if k + ln > buf.len() {
                        break;
                    }
                    out.push(PField {
                        field,
                        wt,
                        v: PValue::Bytes(buf[k..k + ln].to_vec()),
                    });
                    i = k + ln;
                }
                None => break,
            },
            5 => {
                if j + 4 > buf.len() {
                    break;
                }
                out.push(PField { field, wt, v: PValue::Bytes(buf[j..j + 4].to_vec()) });
                i = j + 4;
            }
            1 => {
                if j + 8 > buf.len() {
                    break;
                }
                out.push(PField { field, wt, v: PValue::Bytes(buf[j..j + 8].to_vec()) });
                i = j + 8;
            }
            _ => break,
        }
    }
    out
}

// ── 编码 ────────────────────────────────────────────────────────────────────

/// 编 `MsgOnLineStoreItem`
pub fn encode_store_item(it: &MsgOnlineStoreItem) -> Vec<u8> {
    let mut b = Vec::new();
    put_field_varint(&mut b, 1, it.index);
    put_field_varint(&mut b, 2, it.box_type);
    put_field_varint(&mut b, 3, it.box_index);
    put_field_varint(&mut b, 4, it.price);
    put_field_varint(&mut b, 5, it.count);
    b
}

/// 编 `MsgOnLineUserInfo`
pub fn encode_user_info(u: &MsgOnlineUserInfo) -> Vec<u8> {
    let mut b = Vec::new();
    put_field_varint(&mut b, 1, u.id);
    put_field_string(&mut b, 2, &u.ip);
    put_field_varint(&mut b, 3, u.port);
    put_field_varint(&mut b, 4, u.delay);
    put_field_string(&mut b, 5, &u.token);
    put_field_varint(&mut b, 6, u.uid);
    put_field_varint(&mut b, 7, u.cid);
    put_field_varint(&mut b, 8, u.max_reconn);
    put_field_varint(&mut b, 9, u.re_delay);
    put_field_varint(&mut b, 10, u.birth_vill);
    put_field_varint(&mut b, 11, u.birth_area);
    put_field_varint(&mut b, 12, u.birth_x);
    put_field_varint(&mut b, 13, u.birth_y);
    put_field_varint(&mut b, 14, u.dis_open);
    put_field_varint(&mut b, 15, u.dis_cost);
    put_field_varint(&mut b, 16, u.store_open);
    if !u.store_title.is_empty() {
        put_field_string(&mut b, 17, &u.store_title);
    }
    for it in &u.store_info {
        put_field_msg(&mut b, 18, &encode_store_item(it));
    }
    b
}

/// 编 `MsgOnLineRequest`
pub fn encode_request(key: &str, userinfos: &[MsgOnlineUserInfo]) -> Vec<u8> {
    let mut b = Vec::new();
    put_field_string(&mut b, 1, key);
    for u in userinfos {
        put_field_msg(&mut b, 2, &encode_user_info(u));
    }
    b
}

/// 原版帧封装：`00 08 00 <len_lo> <len_hi> <payload>`，长度含 5 字节头
pub fn wrap_frame(payload: &[u8]) -> Vec<u8> {
    let total = 5 + payload.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&[0x00, 0x08, 0x00]);
    out.push((total & 0xFF) as u8);
    out.push(((total >> 8) & 0xFF) as u8);
    out.extend_from_slice(payload);
    out
}

/// 解帧：返回 (payload, 消耗字节数)。长度不足返回 None（等更多数据）。
pub fn unwrap_frame(buf: &[u8]) -> Option<(Vec<u8>, usize)> {
    if buf.len() < 5 {
        return None;
    }
    if buf[0..3] != [0x00, 0x08, 0x00] {
        return Some((Vec::new(), 0)); // 由调用方决定如何处置非本格式帧
    }
    let total = (buf[3] as usize) | ((buf[4] as usize) << 8);
    if total < 5 {
        return None;
    }
    if buf.len() < total {
        return None;
    }
    Some((buf[5..total].to_vec(), total))
}

/// 编 `MsgOnLineRespond`：`repeated MsgOnLineResult userstatus = 1`
///
/// 供插件通道回复"批准创建"用（插件是主动发请求的一方，
/// 我们是应答方 —— 见 `plugin_channel::on_plugin_request`）。
pub fn encode_respond(results: &[PluginResult]) -> Vec<u8> {
    let mut body = Vec::new();
    for r in results {
        let mut f = Vec::new();
        put_field_varint(&mut f, 1, r.id);
        put_field_varint(&mut f, 2, r.status);
        put_field_msg(&mut body, 1, &f);
    }
    body
}

/// 解 `MsgOnLineRespond` → Vec<PluginResult>
pub fn decode_respond(payload: &[u8]) -> Vec<PluginResult> {
    let mut out = Vec::new();
    for f in fields(payload) {
        if f.field == 1 && f.wt == WT_LEN {
            let mut r = PluginResult::default();
            for g in fields(f.v.as_bytes()) {
                match g.field {
                    1 => r.id = g.v.as_i32(),
                    2 => r.status = g.v.as_i32(),
                    _ => {}
                }
            }
            out.push(r);
        }
    }
    out
}

/// 解 `MsgOnLineRequest`（用于 dnf-robot 扮演插件侧、或回放排障）
pub fn decode_request(payload: &[u8]) -> (String, Vec<MsgOnlineUserInfo>) {
    let mut key = String::new();
    let mut users = Vec::new();
    for f in fields(payload) {
        match f.field {
            1 => key = f.v.as_str(),
            2 => users.push(decode_user_info(f.v.as_bytes())),
            _ => {}
        }
    }
    (key, users)
}

fn decode_user_info(b: &[u8]) -> MsgOnlineUserInfo {
    let mut u = MsgOnlineUserInfo::default();
    for f in fields(b) {
        match f.field {
            1 => u.id = f.v.as_i32(),
            2 => u.ip = f.v.as_str(),
            3 => u.port = f.v.as_i32(),
            4 => u.delay = f.v.as_i32(),
            5 => u.token = f.v.as_str(),
            6 => u.uid = f.v.as_i32(),
            7 => u.cid = f.v.as_i32(),
            8 => u.max_reconn = f.v.as_i32(),
            9 => u.re_delay = f.v.as_i32(),
            10 => u.birth_vill = f.v.as_i32(),
            11 => u.birth_area = f.v.as_i32(),
            12 => u.birth_x = f.v.as_i32(),
            13 => u.birth_y = f.v.as_i32(),
            14 => u.dis_open = f.v.as_i32(),
            15 => u.dis_cost = f.v.as_i32(),
            16 => u.store_open = f.v.as_i32(),
            17 => u.store_title = f.v.as_str(),
            18 => {
                let mut it = MsgOnlineStoreItem::default();
                for g in fields(f.v.as_bytes()) {
                    match g.field {
                        1 => it.index = g.v.as_i32(),
                        2 => it.box_type = g.v.as_i32(),
                        3 => it.box_index = g.v.as_i32(),
                        4 => it.price = g.v.as_i32(),
                        5 => it.count = g.v.as_i32(),
                        _ => {}
                    }
                }
                u.store_info.push(it);
            }
            _ => {}
        }
    }
    u
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MsgOnlineUserInfo {
        MsgOnlineUserInfo {
            id: 0,
            ip: "0.0.0.0".into(),
            port: 10011,
            delay: 100,
            token: "TOKENBASE64".into(),
            uid: 7,
            cid: 0,
            max_reconn: 20,
            re_delay: 5,
            birth_vill: 1,
            birth_area: 0,
            birth_x: 300,
            birth_y: 250,
            dis_open: 0,
            dis_cost: 0,
            store_open: 1,
            store_title: "结晶专营".into(),
            store_info: vec![
                MsgOnlineStoreItem { index: 105, box_type: 0, box_index: 0, price: 45000, count: 1 },
                MsgOnlineStoreItem { index: 106, box_type: 0, box_index: 1, price: 2500, count: 1 },
            ],
        }
    }

    #[test]
    fn varint_matches_csharp_intconverthex() {
        // C# IntConvertHex(10011) = "9B4E"，与标准 protobuf varint 一致
        let mut b = Vec::new();
        put_int32(&mut b, 10011);
        assert_eq!(hex::encode_upper(&b), "9B4E");
        // uid=7 → "07"
        let mut c = Vec::new();
        put_int32(&mut c, 7);
        assert_eq!(hex::encode_upper(&c), "07");
    }

    #[test]
    fn request_roundtrip() {
        let users = vec![sample()];
        let enc = encode_request("<ROBOT_LICENSE_KEY>", &users);
        let (key, got) = decode_request(&enc);
        assert_eq!(key, "<ROBOT_LICENSE_KEY>");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].uid, 7);
        assert_eq!(got[0].store_open, 1);
        assert_eq!(got[0].store_title, "结晶专营");
        assert_eq!(got[0].store_info.len(), 2);
        assert_eq!(got[0].store_info[0].index, 105);
        assert_eq!(got[0].store_info[1].price, 2500);
    }

    #[test]
    fn frame_roundtrip() {
        let f = wrap_frame(&[0xAA, 0xBB, 0xCC]);
        assert_eq!(&f[0..3], &[0x00, 0x08, 0x00]);
        let (p, used) = unwrap_frame(&f).unwrap();
        assert_eq!(p, vec![0xAA, 0xBB, 0xCC]);
        assert_eq!(used, f.len());
        // 半包要返回 None
        assert!(unwrap_frame(&f[..f.len() - 1]).is_none());
    }

    #[test]
    fn respond_decodes() {
        // MsgOnLineRespond { userstatus: [ {id:3, status:0}, {id:4, status:-1} ] }
        let mut b = Vec::new();
        let mut r1 = Vec::new();
        put_field_varint(&mut r1, 1, 3);
        put_field_varint(&mut r1, 2, 0);
        put_field_msg(&mut b, 1, &r1);
        let mut r2 = Vec::new();
        put_field_varint(&mut r2, 1, 4);
        put_field_varint(&mut r2, 2, -1);
        put_field_msg(&mut b, 1, &r2);
        let got = decode_respond(&b);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, 3);
        assert_eq!(got[0].status, 0);
        assert_eq!(got[1].status, -1);
    }
}
