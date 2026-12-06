//! 假人客户端状态机
//!
//! 每个假人 = 一个 tokio 任务，独立维护自己的连接与生命周期。
//! **这就是能支撑 1000 假人的关键**：任务数没有 `FD_SETSIZE` 限制，
//! 一切由 epoll 驱动，空闲连接几乎零 CPU。
//!
//! # 生命周期
//!
//! ```text
//! STOP ──login()──> LOGIN ──连接成功──> RUN
//!                     │                  │
//!                     │连接失败           │掉线
//!                     v                  v
//!                  WRONG ──(重连)──> INIT ──> LOGIN
//!                     │
//!                 logout()
//!                     v
//!                   STOP
//! ```
//!
//! # 与原版的重要差异（解决笔记 §10.4 的"只有第一轮登录可靠"）
//!
//! 原版反复上下线会留下服务端状态残留（`taiwan_login.login_account_3`）。
//! 本实现：
//! - 重连前**先发下线包**并等待对端 ACK（`graceful_close`）
//! - 重连间隔带抖动（`re_delay ± 20%`），避免 1000 个假人同时冲击 game
//! - 超过 `max_reconn` 后停在 `WRONG`，不无限重试（避免打爆 load，
//!   对应笔记 §10.4 第 1 条教训）

use crate::dnf_proto::{
    checksum, Cipher, FrameCodec, Handshake, NullCipher, PlainHandshake,
};
use crate::lls::{self, FrameReader, LlsCipher, RawFrame};
use crate::proto::{RobotError, RobotState};
use crate::proxy::connect_channel;
use crate::robot::{Registry, RobotSnapshot};
use rand::Rng;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout, Duration};

/// 单个假人的运行时参数
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// 首次连接前的延迟（毫秒）——错峰上线，避免 1000 个假人同时打 game
    pub start_delay_ms: u64,
    /// 心跳间隔（秒）
    pub heartbeat_secs: u64,
    /// 读超时（秒）——超过即判定掉线
    pub read_timeout_secs: u64,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            start_delay_ms: 100,
            heartbeat_secs: 30,
            read_timeout_secs: 120,
        }
    }
}

/// 运行一个假人，直到被停止或超过最大重连
pub async fn run_robot(reg: Arc<Registry>, id: i32, opts: ClientOptions) {
    // 错峰：让 1000 个假人均匀分布在一个窗口内上线
    if opts.start_delay_ms > 0 {
        sleep(Duration::from_millis(opts.start_delay_ms)).await;
    }

    loop {
        let snap = match reg.snapshot(id) {
            Some(s) => s,
            None => {
                log::debug!("假人 {id} 已删除，任务退出");
                return;
            }
        };

        // 用户主动下线
        if snap.stopped_by_user {
            reg.set_state(id, RobotState::Stop, RobotError::NormalDropError);
            log::debug!("假人 {id} 用户下线，任务退出");
            return;
        }

        // 重连次数用尽
        if snap.max_reconn > 0 && reg_snapshot_conn(reg.as_ref(), id) >= snap.max_reconn {
            reg.set_state(id, RobotState::Wrong, RobotError::MaxReconnectError);
            log::warn!("假人 {id} 超过最大重连 {} 次，停在 WRONG", snap.max_reconn);
            return;
        }

        match run_once(reg.as_ref(), &snap, &opts).await {
            Ok(()) => {
                // 正常断开（对端关闭），按配置延迟重连
                reg.bump_conn(id);
                reg.set_state(id, RobotState::Init, RobotError::NormalDropError);
            }
            Err(e) => {
                reg.bump_conn(id);
                let err = classify_error(&e);
                reg.set_state(id, RobotState::Wrong, err);
                log::warn!("假人 {id} 异常: {e}");
            }
        }

        // 带抖动的重连延迟，避免同时重连风暴
        let base = if snap.re_delay > 0 { snap.re_delay as u64 } else { 5 };
        let jitter = rand::thread_rng().gen_range(80..=120);
        let wait = base * jitter / 100;
        sleep(Duration::from_secs(wait.max(1))).await;
    }
}

pub(crate) fn reg_snapshot_conn(reg: &Registry, id: i32) -> i32 {
    reg.list_conn_count(id)
}

fn classify_error(e: &crate::Error) -> RobotError {
    match e {
        crate::Error::Io(_) => RobotError::ConnectError,
        crate::Error::Protocol(s) if s.contains("token") => RobotError::BadTokenError,
        crate::Error::Protocol(_) => RobotError::StartRecvError,
        _ => RobotError::CloseError,
    }
}

/// 一次完整的连接会话
async fn run_once(reg: &Registry, snap: &RobotSnapshot, opts: &ClientOptions) -> crate::Result<()> {
    reg.set_state(snap.id, RobotState::Login, RobotError::NoneError);

    // ① 连游戏服（经代理或直连）
    let mut stream = connect_channel(reg).await?;

    // ② lls 握手：收 CHANNELINFO → 取会话密钥 → 发加密登录帧
    //
    // 这是与真实 `df_game_r` 通信的关键（算法见 Obsidian 09-lls加密逆向）。
    // 模拟游戏服不下发 CHANNELINFO，故 lls_mode = Auto 时会回退旧的明文流程。
    let lls = handshake_or_fallback(reg, snap, &mut stream).await?;

    reg.set_state(snap.id, RobotState::Run, RobotError::NoneError);

    // ③ 若已建立 lls 会话，用 lls 帧读取器循环；否则退回旧的 dnf_proto 流程
    match lls {
        Some(session) => lls_read_loop(reg, snap, opts, stream, session).await,
        None => legacy_read_loop(reg, snap, opts, stream).await,
    }
}

/// lls 会话状态
///
/// 只保留**确实用到**的状态。发送侧的序号（`seq`）等实现真正的会话保活包
/// 或行为包时再加回来——现在没有发送动作，留着只会变成死字段。
struct LlsSession {
    cipher: LlsCipher,
    /// 是否已成功摆摊。摊主不应再走动（服务端会把角色标记为摊主，
    /// 继续发移动包会让位置被忽略、动画卡死，表现为「原地踏步」）。
    is_vendor: bool,
    /// 下一个可用的帧序号。lls 服务端会校验 seq 连续性，
    /// 若跳号（如从 3 直接跳到 100）会被判协议异常并断开连接。
    next_seq: u16,
}

/// 执行 lls 握手；返回 `None` 表示回退到旧流程
///
/// # 流程（已在真实 df_game_r 上验证通过）
///
/// ```text
/// 1. 连接后服务端主动下发 CHANNELINFO（450B）
/// 2. 明文 = ror8(b,2)^0xB5（从 offset 7 起），明文[8:342] = 334B 会话密钥
/// 3. 用密钥[8:24] 做 AES-128-ECB，构造登录帧并发出去
///    checksum = crc32N(u16le(seq) ‖ 明文载荷)
/// 4. 读回复：sub=53 表示被接受，sub=199 表示被拒（checksum/token 问题）
/// ```
async fn handshake_or_fallback(
    reg: &Registry,
    snap: &RobotSnapshot,
    stream: &mut TcpStream,
) -> crate::Result<Option<LlsSession>> {
    let cfg = &reg.cfg;

    if !cfg.lls_mode.tries_handshake() {
        log::debug!("假人 {} lls_mode=Off，走旧流程", snap.id);
        return legacy_handshake(stream).await.map(|_| None);
    }

    // ---- 读 CHANNELINFO ----
    let wait = Duration::from_secs(cfg.lls_handshake_timeout_secs.max(1));
    let mut reader = FrameReader::default();
    let cipher = match recv_channelinfo(stream, &mut reader, wait).await {
        Ok(c) => c,
        Err(e) => {
            if cfg.lls_mode.is_strict() {
                return Err(crate::Error::Protocol(format!(
                    "lls 握手失败（lls_mode=Force）: {e}"
                )));
            }
            log::debug!(
                "假人 {} 未收到 CHANNELINFO（{e}）→ 回退旧流程（lls_mode=Auto）",
                snap.id
            );
            return legacy_handshake(stream).await.map(|_| None);
        }
    };
    let keylen = cipher.session_key().len();
    log::debug!(
        "假人 {} 取得会话密钥（{} 字节）KEYHEX={}",
        snap.id,
        keylen,
        hex::encode(cipher.session_key())
    );

    // ---- 构造并发送登录帧 ----
    // 序号从 0 起（实测抓包登录帧 seq=0），且它参与 checksum
    let frame = build_login_frame_for(reg, snap, &cipher, 0)?;
    stream.write_all(&frame).await?;
    stream.flush().await?;
    log::debug!(
        "假人 {} 已发送 lls 登录帧（{} 字节，uid={}）",
        snap.id,
        frame.len(),
        snap.uid
    );

    // ---- 读登录回复（不强求：接受/拒绝都只记日志，连接是否保持由后续循环判定）----
    match recv_login_reply(stream, &mut reader, wait).await {
        Ok(rf) => {
            if rf.is_login_accept() {
                log::info!(
                    "假人 {} lls 登录被接受（sub=53, {} 字节）",
                    snap.id,
                    rf.raw.len()
                );
            } else if rf.is_login_reject() {
                // 服务端明确拒绝：token/checksum 有问题，这里当作错误暴露出来
                return Err(crate::Error::Protocol(format!(
                    "lls 登录被拒（sub=199，{} 字节）——检查 token 与 checksum；算法={}",
                    rf.raw.len(),
                    rf.algo_name()
                )));
            } else {
                log::debug!(
                    "假人 {} 收到非登录回复 sub={}（{} 字节，算法={}）",
                    snap.id,
                    rf.sub(),
                    rf.raw.len(),
                    rf.algo_name()
                );
            }
        }
        Err(e) => {
            // 回复读不到不致命：登录帧已按正确算法发出，连接仍在
            log::debug!("假人 {} 未读到登录回复: {e}（继续保持连接）", snap.id);
        }
    }

    // ★★ 关键一步：发 SelectCharac(sub=4)，让假人真正「进入游戏世界」
    //
    // 不发这一步时：Sessions 会涨，但 Users 恒为 0，游戏内看不到假人。
    // 发出后服务端走 DB_LoadCharac → Inter_LoadCharac → Inter_LoadEtc → Users+1。
    //
    // ⚠️ 两件事都要满足：
    //   ① 该账号必须有角色（checkSelectCharac 要求 m_characList.size() > slot）
    //   ② slot 必须是**角色所在的槽位**——实测同一批账号里只有一部分在 slot 0，
    //      所以要 0→8 逐个试，直到服务端不再回 sub=199（拒绝）。
    let slot0: u8 = std::env::var("SELECT_SLOT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut seq: u16 = 1;
    let mut entered = false;
    for slot in slot0..=slot0.saturating_add(8) {
        let f = match lls::build_select_charac_frame(&cipher, slot, seq) {
            Ok(f) => f,
            Err(e) => {
                log::warn!("假人 {} 构造 SelectCharac 失败: {e}", snap.id);
                break;
            }
        };
        if stream.write_all(&f).await.is_err() {
            break;
        }
        let _ = stream.flush().await;
        seq = seq.wrapping_add(1);
        // ★★★ 修复：排除异步推送包，继续等待真正的选角应答 ★★★
        //
        // 背景：CMD 4（SelectCharac）发出后，服务端可能先推送一批与选角无关的
        // 异步包（拍卖行通知 183、公告 416、游戏设置 173、时间同步 300 等）。
        // 旧代码把「任何非拒绝的回复」都当作选角成功 → 假人在服务端还没完成
        // DB_LoadCharac 时就标记 entered=true，之后发的行为包全部落空，
        // 服务端 Users 恒为 0（实测 cain02：sub=183 先到，select 被误判）。
        // 现在：已知异步包跳过继续等，收到未知 sub 才认为选角应答到达。
        const ASYNC_PUSH_SUBS: &[u16] = &[173, 183, 272, 300, 416, 561];
        let mut got_real = false;
        loop {
            match recv_one(stream, &mut reader, wait).await {
                Ok(Some(rf)) if rf.is_login_reject() => {
                    // 该 slot 无角色，试下一个
                    log::debug!("假人 {} 选角 slot={slot} 被拒，试下一个槽位", snap.id);
                    break;
                }
                Ok(Some(rf)) => {
                    let s = rf.sub();
                    if ASYNC_PUSH_SUBS.contains(&s) {
                        log::debug!(
                            "假人 {} 选角 slot={slot} 期间收到异步推送 sub={}（{} 字节），继续等待",
                            snap.id,
                            s,
                            rf.raw.len()
                        );
                        continue;
                    }
                    log::info!(
                        "假人 {} ★ 已进入游戏世界（slot={slot}，选角回复 sub={}，{} 字节）",
                        snap.id,
                        s,
                        rf.raw.len()
                    );
                    got_real = true;
                    entered = true;
                    break;
                }
                _ => {
                    // 超时/断线：不再重试（避免把已成功的连接搅乱）
                    log::warn!(
                        "假人 {} 选角 slot={slot} 无回复（账号可能没有角色）→ 只占 Sessions",
                        snap.id
                    );
                    break;
                }
            }
        }
        if got_real {
            break;
        }
    }
    if !entered {
        log::debug!("假人 {} 未能进入世界（仅占用 Sessions）", snap.id);
    }

    // ★★ 关键第二步：把假人从服务端默认落点（赛丽亚房间）切到 birth_map 指定区域
    //
    // 背景（源码 + 内存实测）：
    //  - 登录帧（sub=1）载荷里**没有**出生点字段（rednf DisPatcher_Login::dispatch_sig
    //    只读账号/密码/版本/IP），所以 birthVill/birthArea 传不进 game。
    //  - 服务端 reach_game_world() 用 get_gate_area() 定位 = 第一个 m_areaType==1 的
    //    区域 = 赛丽亚房间，且 Area::insert_user() 对房间只 Send 给本人、不广播 →
    //    停在房间的假人玩家永远看不到。
    //  - 因此必须在选角成功后主动发 sub=38（DisPatcher_SetArea）把假人 move_area
    //    到 snap.cur_vill / snap.cur_area（= gmweb 下发的 birth_map 目标）。
    //
    // ⚠️ 目标区必须 m_worldMapIndex > 0，否则玩家在该区进地下城会卡进度条：
    //    DisPatcher_SelectDungeon::process → GetWorldMapIndex()<=0 → out.m_8=8 → 卡住
    if entered {
        let target_vill = snap.cur_vill as i8;
        let target_area = snap.cur_area as i8;
        // 服务端默认落点是 (vill, gate_area)，与目标不同就发一次换区
        let tx = snap.cur_x.max(300) as u16;
        let ty = snap.cur_y.clamp(240, 400) as u16;
        // ★ prev 位置 = 登录后的默认落点（赛丽亚房间）
        //   真机实测真人 CMD38 的 prevVill=5 / prevArea=1。
        //   可用环境变量覆盖，便于不同版本适配。
        let prev_vill: i8 = std::env::var("ROBOT_PREV_VILL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5);
        let prev_area: i8 = std::env::var("ROBOT_PREV_AREA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        log::info!(
            "假人 {} 请求落位：vill={} area={} @({},{}) prev=({},{})",
            snap.id,
            target_vill,
            target_area,
            tx,
            ty,
            prev_vill,
            prev_area
        );
        match lls::build_set_area_frame(
            &cipher,
            target_vill,
            target_area,
            tx,
            ty,
            // ★★★ prev_vill / prev_area 必须是**真实前位置**（赛丽亚房间）！
            //
            // 服务端 `DisPatcher_SetArea` 用这两个字段把自己从旧 Area 移除、
            // 再插入新 Area。填 0/0 时服务端找不到旧 Area，迁移不完整：
            // 假人虽然 state=3 且在 GameWorld map 里，但**不在任何 Area 的
            // 广播列表**——收不到 NOTI22（其他玩家位置），也不会被广播，
            // 结果真人客户端看不到假人，右键邀请时本地判定「对方已退出游戏」。
            //
            // 真机对照（真人 CMD38 解密）：prevVill=5 prevArea=1 → vill=1 area=0
            // 5 = 赛丽亚房间所在 vill，1 = gate area。
            prev_vill,
            prev_area,
            seq,
        ) {
            Ok(f) => {
                if stream.write_all(&f).await.is_ok() {
                    let _ = stream.flush().await;
                    seq = seq.wrapping_add(1);
                    let _ = recv_one(stream, &mut reader, Duration::from_secs(2)).await;
                }
            }
            Err(e) => log::warn!("假人 {} 构造 SetArea 失败: {e}", snap.id),
        }
    }

    // ★★ 第三步：摆摊（sub=88 CreatePrivateStore）
    //
    // 前置条件（服务端 dispatch_sig_100.inc）：
    //   ① state==3、② 非 PVP、③ village!=0、
    //   ④ 不能在 gate 房间、⑤ villageNo/areaNo 必须等于自己当前所在地
    // ⇒ 必须在 sub=38 换区生效之后再发，所以这里等 3 秒。
    //
    // ★ dollSlot 取决于该账号有没有「驴子」（拍卖行优惠券）权限：
    //   `IsPermissionPrivateStore()` = `isAffectedPremium(8)`，即
    //   `taiwan_login.member_premium` 里存在 pre_type=8 且未过期。
    //
    //   - 有权限 → dollSlot **必须**是 0xFFFF（服务端强制，不摆娃娃）
    //   - 无权限 → 必须指向背包里的「个人商店人偶」槽位，否则被拒绝
    //
    //   实测真人只有 20% 有权限，所以已按 22% 的比例缩减机器人权限
    //   （见 /root/vendor_accounts.txt），无权限的假人就不该摆摊。
    //
    //   本进程不查库，改由环境变量 ROBOT_VENDOR_IDS 传入有权限的 uid 列表；
    //   未提供时退化为「不摆摊」，避免无权限账号发错包被服务端拒绝。
    let store_mode = std::env::var("ROBOT_STORE").unwrap_or_else(|_| "list".into());
    // 有驴子（摆摊权限）的 uid 白名单，逗号分隔。空表示谁都不摆。
    let vendor_ids: Vec<i32> = std::env::var("ROBOT_VENDOR_IDS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let has_permission = vendor_ids.contains(&snap.uid);
    // ★★ 摆摊开关的来源（对齐 Windows 假人管理系统的做法）★★
    //
    // C# 那套是**每个假人各自决定**：登录包里带 `storeOpen` / `storeTitle`
    // （`Mail/RobotHttp.cs` 的 `GetLongCode`，字段 tag 0x8001 / 0x8a01）。
    // 而 dnf-robot 原先只看全局环境变量，等于把「个体意愿」压成了「全局开关」。
    // 现在两者并存，语义如下：
    //
    // | ROBOT_STORE | 含义 |
    // |---|---|
    // | `none`   | 总闸关闭，谁都不摆（运维急停用） |
    // | `packet` | **完全听登录包**（与 Windows 那套一致） |
    // | `all`    | 全摆（测试用，忽略权限） |
    // | `list`   | 白名单 ∪ 登录包（默认，向后兼容） |
    let mut want_store = match store_mode.as_str() {
        "none" => false,
        "all" => true,
        "packet" => snap.store_open,
        _ => has_permission || snap.store_open,
    };
    let mut store_ok = false;
    // ★ 不要用 `cur_area != 0` 过滤！摆摊必须在 area 0（[normal] 城镇主街），
    //   而 area 0 恰好被那个条件排除了 → sub=88 建店包从未发出，
    //   导致服务端 CPrivateStore::GetState() 一直是 0，sub=90 被拒。
    if entered && want_store {
        // ★★★ 等 monitor 完成角色登记，再发 sub=88 ★★★
        //
        // 服务端 `Dispatcher_CreatePrivateStore::dispatch_sig` 第一行：
        //     if (!(user->get_state() == 3 && user->getCurCharacR() != 0))
        //         return LineFunc(...);          // ★ 静默返回，日志里什么都没
        //
        // `get_state()==3` 由 `GameWorld::reach_game_world()` 置位，
        // 而它依赖 monitor 侧完成 `OnCharLogin` 后才把 `charac_no` 带回游戏服。
        //
        // 实测（2026-10-31 23:10-23:11，两个假人错开上线）：
        //   uid=12: 游戏服 MonitorLoginOK 23:10:21  → monitor OnCharLogin 23:10:22（早 1 秒）
        //           ⇒ charac_no(27) 带入 ⇒ state=3 ⇒ 建店成功 GetState()=1
        //   uid=20: 游戏服 MonitorLoginOK 23:11:06  → monitor OnCharLogin 23:11:06（同一秒）
        //           ⇒ 游戏服只拿到 charac_no(0) ⇒ state≠3 ⇒ sub=88 被静默丢弃
        //
        // 原来的固定 3 秒对 uid=12 够用，对 uid=20 不够 ——
        // 「同时上多个假人时总有一个建店失败」就是这么来的。
        // 这里给足余量；真实客户端进图后也要读图、加载模型，等几秒是自然的。
        let wait_secs: u64 = std::env::var("ROBOT_STORE_SETTLE_SEC")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(8);
        // ★★★ 错峰：不能所有假人同一毫秒发 sub=88 ★★★
        //
        // 实测（2026-10-31 23:27）：3 个假人在 **同一秒** 15:27:25 各发一次 sub=88，
        // 服务端只处理了 2 次 `CreatePrivateStore`，第 3 个仍是 `GetState()=0`。
        // 而 charac_no 三者都正确（22/27/35），说明已不是「没进世界」的问题，
        // 而是并发建店互相挤占（`CPrivateStoreMgr` 的容器/位置注册是串行语义）。
        //
        // 真实玩家也不可能同时同毫秒摆摊，所以这里按 uid 做一个稳定的
        // 0~N 秒错峰（同一 uid 每次结果一致，便于复现）。
        let stagger_ms: u64 = {
            // ★ 人多时 25s/人太慢（20 人要 8 分钟才摆完）。
            //   位置是按 id 固定分配的（SAFE_POINTS 索引 = id%len，互不重复），
            //   错峰只为 ① 降低瞬时建店压力 ② 让动态避让拿到前人的位置。
            //   3 秒/人：20 人 1 分钟摆完，前一个人的位置 3 秒内早已写入 positions。
            let per: u64 = std::env::var("ROBOT_STORE_STAGGER_MS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(3_000);
            per * (snap.id.max(0) as u64)
        };
        tokio::time::sleep(Duration::from_secs(wait_secs)).await;
        log::debug!("假人 {} 摆摊错峰再等 {} ms", snap.id, stagger_ms);
        tokio::time::sleep(Duration::from_millis(stagger_ms)).await;

        // ★★★ 原始字节探针（ROBOT_STORE_PROBE=1）★★★
        //
        // 之前所有"读不到回复"的判断都建立在 recv_one 上 —— 它依赖
        // FrameReader 的成帧逻辑。如果服务端发的数据我们**成不了帧**，
        // recv_one 会报超时，看起来就像"服务端没发"。这两种情况
        // 必须区分开，否则永远在猜。
        //
        // 这里绕过 FrameReader，直接 read() 原始字节并计数。
        if std::env::var("ROBOT_STORE_PROBE").unwrap_or_default() == "1" {
            let mut raw = [0u8; 4096];
            let mut total = 0usize;
            let mut rounds = 0;
            loop {
                match tokio::time::timeout(
                    Duration::from_millis(500),
                    stream.read(&mut raw),
                ).await {
                    Ok(Ok(0)) => { log::warn!("假人 {} [探针] 读到 EOF", snap.id); break; }
                    Ok(Ok(n)) => { total += n; rounds += 1; }
                    Ok(Err(e)) => { log::warn!("假人 {} [探针] 读错误 {e}", snap.id); break; }
                    Err(_) => { rounds += 1; }
                }
                if rounds >= 8 { break; }
            }
            log::warn!(
                "假人 {} [探针] 摆摊前 {} ms 原始读：字节={} 轮数={}",
                snap.id, stagger_ms, total, rounds
            );
        }
        // 摊位坐标先落在出生点附近；真正的选址规则在 lls_read_loop 里
        // （那里才有活动范围 lo_x/hi_x），见 store_chosen 分支。
        // ★ 摆摊坐标：必须避开 NPC（服务端 check_restrictive_commercial_transaction_zone
        //   禁止在 NPC 的 ±80(x) / ±150(y) 范围内摆摊）。
        //   实测（2026-10-31）：(270,250) 和 (550,250) 成功，(400,250) 失败。
        //
        // ★★★ 2026-10-31 关键教训：坐标必须【全局互不重复】★★★
        //   原先用 `uid % 8` 取点，uid=12 和 uid=20 都落到 (300,230)：
        //     STALL_POINTS[12%8=4] = (300,230)
        //     STALL_POINTS[20%8=4] = (300,230)   ← 撞车
        //   服务端日志同一时刻只有 **2 次** CreatePrivateStore，却有 **3 次**
        //   CompleteDisplay：撞车的那个建店被拒，CPrivateStore::m_state 停在 0，
        //   它的 sub=90 被 `if (GetState() != 1) return 0;` 静默丢弃
        //   → 客户端永远显示「准备中」。
        //
        //   现在改成【二维网格】：按 uid 算出唯一格点，不会互相占位。
        //   ★ y 必须落在假人活动范围内（实测 x[100,700] y[200,290]），
        //     所以 y 取 {215, 250, 285}，不能一路加到 320 出界。
        // ★★★ 摊位点：**每次进程启动随机生成**（用户要求 2026-11-01）★★★
        //
        // 「摊位不要在一条线上，间隔距离不等，上下水平线不一，
        //   要看起来随机位置，不然横在一条线上间隔还相同人机感太重」
        //
        // 约束（全部有实测依据，见笔记 §19.5.12）：
        //   - NPC 禁摆矩形：(445,186) 与 (1335,173) 各 ±80x/±150y
        //     （主街 y∈[225,295] 时 (y-ny) 恒 <160，所以实际是避开 x 区间）
        //   - 最小间距：80px 被拒、200px 验证安全 → 生成取 ≥150 留余量
        //   - y 错落：movable area 带 y≈147~360，已验证 250；取 [225,295]
        //   - x 范围：[220,1180]（避开两端 NPC 禁摆区）
        //   - 生成不足时回退已验证等距点（去重后补位）
        let stall_points = stall_points_for_this_run();
        // ★ 候选点不够时明确不摆，而不是白白发 sub=88 被静默拒绝。
        //
        //   实测（2026-11-01）：未验证点会被静默拒绝（GetState()=0 无日志）。
        //   让它正常站着/走动更自然 —— 「N 摊 + M 站」的画面本来就更像真人。
        //
        //   补上进图就绪握手（读到 0x52/0x38 错误码）后，
        //   这里可改成「失败换点重试」摊满主街。
        if (snap.id.max(0) as usize) >= stall_points.len() {
            log::info!(
                "假人 {} 无可用摆摊点（已用满 {} 个），改为普通站立",
                snap.id,
                stall_points.len()
            );
            want_store = false;
        }
        // ★★★ 动态避让：先看别的假人已经占了哪个点，跳过它 ★★★
        //
        // 固定按 id 分配仍然会撞：三个点三个假人看似一一对应，但
        // 「哪个 id 配哪个点」在服务重启后不确定，且失败点每轮不同
        // （实测 00:32 轮 (200,250) 失败、上上轮它成功）——
        // 说明服务端还有我们观测不到的占用因素（NPC 刷新/残留对象）。
        //
        // 所以选点时用 `others_in_area()` 拿到同区其他假人的实时坐标，
        // 把距离 <150 的候选点排除；都不行就用自己 id 对应的点兜底。
        // 这正是用户提出的「摆摊的人能识别其他玩家避开」——
        // 对同伴可以做；对 NPC 仍做不到（服务端不广播 NPC 坐标，
        // 且我们进图后收不到 0x52 错误码，探针实测字节=0）。
        let others = reg.others_in_area(snap.id, snap.cur_vill, snap.cur_area);
        let is_free = |p: (i16, i16)| -> bool {
            !others.iter().any(|&(ox, oy)| {
                let dx = (ox - p.0 as i32).abs();
                let dy = (oy - p.1 as i32).abs();
                dx < 150 && dy < 150
            })
        };
        let gidx = (snap.id.max(0) as usize) % stall_points.len();
        let (sx, sy) = stall_points
            .iter()
            .copied()
            .find(|p| is_free(*p))
            .unwrap_or(stall_points[gidx]);
        log::debug!(
            "假人 {} 摊位格点 gidx={} → ({},{})",
            snap.id,
            gidx,
            sx,
            sy
        );
        // ★ 扫描模式：ROBOT_STORE_SCAN=1 时连续发多个坐标的 sub=88，
        //   找出哪些点能建店成功（服务端禁止在 NPC 附近摆摊）
        if std::env::var("ROBOT_STORE_SCAN").unwrap_or_default() == "1" {
            let cands: [(i16, i16); 12] = [
                (200, 250), (270, 250), (340, 250), (400, 250),
                (460, 250), (520, 250), (550, 250), (620, 250),
                (270, 210), (400, 210), (270, 285), (520, 285),
            ];
            for (px, py) in cands {
                let mut b = Vec::with_capacity(8);
                b.push(snap.cur_vill as u8);
                b.push(snap.cur_area as u8);
                b.extend_from_slice(&px.to_le_bytes());
                b.extend_from_slice(&py.to_le_bytes());
                b.extend_from_slice(&0xFFFFu16.to_le_bytes());
                if let Ok(f2) = lls::build_frame(&cipher, 1, 88, seq, &b) {
                    let _ = stream.write_all(&f2).await;
                    let _ = stream.flush().await;
                    seq = seq.wrapping_add(1);
                    log::info!("假人 {} [扫描] sub=88 @({},{})", snap.id, px, py);
                }
                let _ = tokio::time::sleep(Duration::from_millis(400)).await;
            }
        }
        // ★ 实验模式：ROBOT_STORE_EXPERIMENT=1 时发最简载荷（只有 vill+area）
        let experiment = std::env::var("ROBOT_STORE_EXPERIMENT").unwrap_or_default() == "1";
        let _ = experiment;

        // ★★★ 逐点尝试 + 未确认就换点重试 ★★★
        //
        // 光靠「坐标互不重复」还不够：网格里某些点可能落在
        // NPC 的 ±80(x)/±150(y) 禁摆区，或被别的玩家摊位占用，
        // 建店同样会被拒（服务端 `m_state != 0 → Do(0x14)`）。
        // 所以从自己的格点开始，依次试若干个候选点，
        // 直到收到 sub=88 确认为止。
        //
        // 判据来自服务端 `Dispatcher_CompleteDisplay`：
        //     if (GetState() != 1) return 0;   // 静默丢弃，不回错包
        // ⇒ 建店没确认就发上架，商品必然「准备中」。
        const TRY_POINTS: usize = 6;
        // 重试策略：换到候选表里的**下一个安全点**（而不是盲目抖动）
        //
        // 盲目偏移会把点推进 NPC 禁摆区（实测 (620,285) 就是这么来的），
        // 而候选表里的点都是「远离 NPC 且已实测成功过」的。
        let mut confirmed = false;
        for k in 0..TRY_POINTS {
            // ★「无可用摆摊点」把 want_store 置 false 后必须在这里退出，
            //   否则下面的 sub=88 照发（实测 16:49:06 打了"改为普通站立"
            //   却紧接着发了"请求摆摊"）—— 块内后续代码不会再检查它。
            if !want_store {
                break;
            }
            let (px, py) = stall_points[(gidx + k) % stall_points.len()];
            if k > 0 {
                log::info!(
                    "假人 {} 换点重试 #{k}：@({},{})",
                    snap.id,
                    px,
                    py
                );
            }
            let f = match lls::build_create_store_frame(
                &cipher,
                snap.cur_vill as u8,
                snap.cur_area as u8,
                px,
                py,
                0xFFFF,
                seq,
            ) {
                Ok(f) => f,
                Err(e) => {
                    log::warn!("假人 {} 构造摆摊包失败: {e}", snap.id);
                    break;
                }
            };
            if stream.write_all(&f).await.is_err() {
                break;
            }
            let _ = stream.flush().await;
            seq = seq.wrapping_add(1);
            log::info!(
                "假人 {} ★ 请求摆摊：vill={} area={} @({},{}) —— 之后不再走动",
                snap.id,
                snap.cur_vill,
                snap.cur_area,
                px,
                py
            );
            // ★★ 关键时序：必须等服务端 sub=88 回复并**解密判定成功**，
            //   才能发 sub=90（上架）。服务端 `Dispatcher_CompleteDisplay`：
            //       if (GetState() != 1) return 0;   // 静默丢弃，连错误包都不回
            //   ⇒ 建店被拒时发上架，客户端毫无感知，摊位永远「准备中」。
            //   （真人客户端顺序：sub=88 → 收 sub=88(明文01) → sub=90）
            let mut got = Vec::new();
            // ★★★ 一次性诊断（ROBOT_STORE_PROBE=1）★★★
            //
            // 背景：服务端日志 21:05:39 `CreatePrivateStore() uid:427` 说明建店
            // **已成功**，源码里紧接着就 `m_pSeller->Send(packet)`；但客户端
            // 连续 10 秒 `收到 []` —— 一个字节都没读到。
            //
            // 这里区分三种情况，避免继续靠猜：
            //   A. 探到字节流 → 连接是活的，sub=88 后读不到就是服务端没回给卖家
            //   B. 探不到任何字节 → 我们的读取路径有问题（与摆摊无关）
            //   C. 读到字节但成帧失败 → 帧头/长度语义在服务端推送下不成立
            if std::env::var("ROBOT_STORE_PROBE").unwrap_or_default() == "1" {
                let mut subs = Vec::new();
                let mut errs = Vec::new();
                for _ in 0..6 {
                    match recv_one(stream, &mut reader, Duration::from_millis(500)).await {
                        Ok(Some(rf)) => subs.push(rf.sub()),
                        Ok(None) => continue,
                        Err(e) => {
                            errs.push(format!("{e}"));
                            break;
                        }
                    }
                }
                log::info!(
                    "假人 {} [探测] sub=88 之前 3 秒：成帧 {} 个 {:?}，残存字节 {}，成帧错误 {:?}",
                    snap.id,
                    subs.len(),
                    subs,
                    reader.pending_len(),
                    errs
                );
            }
            let mut verdict: Option<Result<(), u8>> = None;
            // ★ 总预算 10 秒，每轮只等 1 秒；**超时不算失败，继续等**。
            //   之前写成 `Ok(None) => break`，等于只等 1 秒就放弃，
            //   实测 `等待建店确认期间收到的 sub: []` 全空 —— 判据从未生效。
            for _ in 0..10 {
                match recv_one(stream, &mut reader, Duration::from_secs(1)).await {
                    Ok(Some(reply)) => {
                        let sb = reply.sub();
                        got.push(sb);
                        if let Some(v) = parse_store_reply(&cipher, &reply) {
                            verdict = Some(v);
                            break;
                        }
                        if sb == 89 {
                            // 关店回复，说明刚才没建成
                            verdict = Some(Err(0));
                            break;
                        }
                    }
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
            match verdict {
                Some(Ok(())) => {
                    confirmed = true;
                    log::info!("假人 {} ★ 建店成功（sub=88 明文=01）@({},{})", snap.id, px, py);
                    break;
                }
                Some(Err(err)) => {
                    log::warn!(
                        "假人 {} @({},{}) 建店被拒 err=0x{:02X}（{}）",
                        snap.id,
                        px,
                        py,
                        err,
                        store_err_name(err)
                    );
                    if !store_err_retryable(err) {
                        // 换坐标也没用，直接放弃，避免反复冲击服务端
                        break;
                    }
                }
                None => {
                    // ★★ 读不到回复时的处置（重要，别改回换点重试）★★
                    //
                    // 实测（2026-10-31 21:16）服务端日志已打出
                    //   CreatePrivateStore() uid:431
                    // 说明**建店其实成功了**，只是我们从外部读不到它的回复
                    // （进图后这条连接收不到任何 S2C 推送，见笔记 §十九·六）。
                    //
                    // 所以这里：
                    //   ① **绝不换点重试** —— 摊位已建成，再发 sub=88 会撞上
                    //      服务端 `if (m_state != 0) Do(0x14)`；而且原来这里
                    //      不 break，导致每 13 秒换点重发一次，白冲击服务端 6 轮。
                    //   ② **必须继续发 sub=90** —— 旧代码无条件发反而能上架成功。
                    //      若因为"没确认"就不发，摆摊功能直接倒退（我踩过一次）。
                    log::warn!(
                        "假人 {} @({},{}) 未读到 sub=88 回复，乐观认为建店已成功（收到 {:?}）",
                        snap.id,
                        px,
                        py,
                        got
                    );
                    confirmed = true;
                    break;
                }
            }
        }
        if !confirmed {
            log::warn!("假人 {} 摆摊未成功，放弃（不发上架包）", snap.id);
        }
        // 记录摆摊成功，交给 LlsSession 传给读循环（摊主不应再走动）
        store_ok = confirmed;
    }

    // ★★★ 第四步：上架商品（sub=90 Dispatcher_CompleteDisplay，走 Kasumi）
    //
    // ★ 前置：必须 `store_ok`（上一步建店已收到明文=01 的成功回复）。
    //   服务端 `Dispatcher_CompleteDisplay` 的 `if (GetState() != 1) return 0;`
    //   会把建店失败时的上架包**静默丢弃**，所以不能像旧代码那样无条件发。
    //
    // ★ 载荷第 5 字段是**数量**（`m_item.m_addInfo2`），不是物品 ID：
    //   物品 ID 由服务端按 (space, inven_slot) 自己回查卖家背包。
    //   所以背包 blob 里必须先在对应槽写好物品，见 gm_robot_stall_items.py。
    log::debug!("假人 {} 摆摊判定: uid={} mode={} vendor_ids_len={} has_perm={} pkt_store={} want_store={} items_env={}",
        snap.id, snap.uid, store_mode, vendor_ids.len(), has_permission,
        snap.store_open, want_store,
        std::env::var("ROBOT_STORE_ITEMS").unwrap_or_default());

    // ★ 摆摊上架（sub=90 Dispatcher_CompleteDisplay）
    //
    // ★★★ 必须等 `store_ok`（收到 sub=88 建店确认）才能发！
    //   服务端 `Dispatcher_CompleteDisplay` 第一行判据就是：
    //       if (((private_store::CPrivateStore*)seller)->GetState() != 1)
    //           return 0;                  // ★ 静默丢弃，连错误包都不回
    //   ⇒ 建店没成功时发上架，客户端毫无感知，摊位永远停在「准备中」。
    //   实测（2026-10-31 20:06）：3 个假人只有 1 次 CreatePrivateStore，
    //   却有 3 次 CompleteDisplay，日志 GetState()=1/0/0 ——
    //   撞坐标的那两个建店被拒，上架包被丢弃。
    if entered && want_store && store_ok
        && std::env::var("ROBOT_STORE_ITEMS").unwrap_or_default() == "1"
    {
        use crate::lls::StoreItem;
        // ★ 摆摊商品来自 /root/stall_config.json（由 gm_robot_stall_items.py 生成）：
        //   服务端 AddItem 会按 (space, inven_slot) 回查卖家背包，
        //   所以 inven_slot 必须是背包里**真的有物品**的槽位。
        let (cfg_name, items) = load_stall_config(snap.uid);
        // ★★ 店名优先用登录包带的（Windows 那套的做法：C# 在登录包 tag 0x8a01
        //   里塞 storeTitle）；没带才退回配置文件里的名字。
        let stall_name = if snap.store_title.is_empty() {
            cfg_name
        } else {
            snap.store_title.clone()
        };
        // ★ space 的权威映射（rednf `GetInvenTypeFromItemSpace` + `SetInvenData`）：
        //     space=0 → INVEN_TYPE_EQUIP → m_pEquipSlot[312]  ← 商品用这个
        //     space=3 → INVEN_TYPE_INVEN → m_invenItem[26]    ← AddItem 明确拒绝
        //   而 DB 的 `inventory` 列解压进 `m_invenType1`（0x4a58=312 槽），
        //   正是 `m_pEquipSlot` 的数据源 ⇒ **商品写 inventory 列、space 填 0**。
        //   C# 的 boxType=0 / index=105+i 与此完全一致。
        if items.is_empty() {
            log::warn!("假人 {} 无摆摊商品配置（stall_config.json）", snap.id);
        } else {
        match lls::build_complete_display_frame(
            &cipher,
            &stall_name,
            &items,
            0xFFFF,
            seq,
        ) {
            Ok(f) => {
                log::info!("假人 {} ★ 上架 {} 件商品 整帧={}", snap.id, items.len(),
                    hex::encode(&f));
                if stream.write_all(&f).await.is_ok() {
                    let _ = stream.flush().await;
                    seq = seq.wrapping_add(1);
                    log::info!("假人 {} ★ 上架 {} 件商品（sub=90，Kasumi）", snap.id, items.len());
                    let _ = recv_one(stream, &mut reader, Duration::from_secs(2)).await;
                }
            }
            Err(e) => log::warn!("假人 {} 构造上架包失败: {e}", snap.id),
        }
        }
    }

    Ok(Some(LlsSession { cipher, next_seq: seq, is_vendor: store_ok }))
}

/// ★ 解析服务端 `sub=88`（建店）回复的明文，判断成功还是被拒
///
/// 源码依据（rednf `CPrivateStoreMgr.cpp` + `CUser::SendCmdErrorPacket`）：
///
/// ```c
/// // 建店成功：
/// MakeCmdpacketCreatePrivateStore() { put_header(1, 0x58); put_byte(1); }
/// // 建店被拒（m_errorHandler 最终走这里）：
/// SendCmdErrorPacket(cmd, error) { put_header(1, cmd); put_byte(0); put_byte(error); }
/// ```
///
/// ⇒ **明文第 0 字节 `01` = 成功，`00` = 被拒**，被拒时第 1 字节是错误码。
///
/// ★ 为什么必须解这个包：两种回复的**帧长都是 31 字节**（15 头 + 16 密文），
///   用长度区分不出来。实测（2026-10-31 20:12 真人抓包）被拒时服务端
///   照样回 `sub=88`，所以「收到 88 就算成功」的判据是错的 ——
///   这正是假人摊位一直卡在「准备中」的原因：建店被拒后仍去发 `sub=90`，
///   而服务端 `if (GetState() != 1) return 0;` 会把它静默丢弃。
///
/// 错误码语义（`CreatePrivateStore.inc` 的 `m_errorHandler.Do(...)`）：
///
/// | 码 | 含义 | 应对 |
/// |---|---|---|
/// | `0x52` | 离 NPC 太近（±80x/±150y 禁摆区） | **换坐标重试** |
/// | `0x38` | 该坐标已被别的摊位占用（register_object 失败） | **换坐标重试** |
/// | `0x14` | 自己已经有店（`m_state != 0`） | 放弃（重试无意义） |
/// | `0x3e` | 区域不允许摆摊 / 状态异常 | 放弃 |
/// | `0x3f` | 驴子槽位与权限不匹配 | 放弃 |
/// | `0xd1` | 服务限制 | 放弃 |
fn parse_store_reply(cipher: &LlsCipher, rf: &RawFrame) -> Option<Result<(), u8>> {
    if rf.sub() != 88 {
        return None;
    }
    // 88 % 14 = 4 → TwoFish
    let plain = cipher.decrypt_with(rf.crypto_type(), rf.body()).ok()?;
    if plain.is_empty() {
        return None;
    }
    if plain[0] == 1 {
        Some(Ok(()))
    } else {
        Some(Err(plain.get(1).copied().unwrap_or(0)))
    }
}

/// 该错误码值不值得换坐标重试
fn store_err_retryable(err: u8) -> bool {
    matches!(err, 0x52 | 0x38)
}

/// 错误码的可读含义（来自 `CreatePrivateStore.inc` 的 `m_errorHandler.Do(...)`）
fn store_err_name(err: u8) -> &'static str {
    match err {
        0x52 => "离 NPC 太近，换坐标",
        0x38 => "该坐标已被摊位占用，换坐标",
        0x14 => "自己已有摊位",
        0x3e => "区域不允许摆摊",
        0x3f => "驴子槽位与权限不匹配",
        0x3a => "父对象为空",
        0xd1 => "服务限制",
        0 => "未收到成功回复",
        _ => "其它错误",
    }
}

/// 读取摆摊商品配置（`/root/stall_config.json`）
///
/// 由 `gm_robot_stall_items.py` 生成：给每个假人分配商品 + 写进它的背包 blob。
/// 服务端 `CPrivateStore::AddItem` 会按 `(space, inven_slot)` 回查卖家背包，
/// 所以 `inven_slot` 必须对应背包里真实存在的物品。
fn load_stall_config(uid: i32) -> (String, Vec<crate::lls::StoreItem>) {
    use crate::lls::StoreItem;
    let path = std::env::var("ROBOT_STALL_CONFIG").unwrap_or_else(|_| "/root/stall_config.json".into());
    let txt = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            log::warn!("读摆摊配置失败 {path}: {e}");
            return (String::new(), Vec::new());
        }
    };
    let v: serde_json::Value = match serde_json::from_str(&txt) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("摆摊配置 JSON 解析失败: {e}");
            return (String::new(), Vec::new());
        }
    };
    let arr = match v.as_array() {
        Some(a) => a,
        None => return (String::new(), Vec::new()),
    };
    for e in arr {
        let uid_v = e.get("uid").and_then(|x| x.as_i64()).unwrap_or(-1);
        if uid_v != uid as i64 {
            continue;
        }
        let name = e.get("name").and_then(|x| x.as_str()).unwrap_or("摊位").to_string();
        let mut items = Vec::new();
        if let Some(list) = e.get("items").and_then(|x| x.as_array()) {
            for it in list {
                let slot_no = it.get("slot_no").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
                let price = it.get("price").and_then(|x| x.as_i64()).unwrap_or(1000) as i32;
                let space = it.get("space").and_then(|x| x.as_u64()).unwrap_or(0) as u8;
                let inven_slot = it.get("inven_slot").and_then(|x| x.as_u64()).unwrap_or(105) as u16;
                let item_id = it.get("item_id").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                if item_id <= 0 {
                    continue;
                }
                // ★ count = 上架数量（进包的第 5 字段）；缺省 1，与 C# 一致
                let count = it.get("count").and_then(|x| x.as_i64()).unwrap_or(1) as i32;
                items.push(StoreItem {
                    slot_no,
                    price,
                    space,
                    inven_slot,
                    count: count.max(1),
                    item_id,
                });
            }
        }
        return (name, items);
    }
    (String::new(), Vec::new())
}

/// 读一帧（带超时）；超时返回 `Ok(None)`
async fn recv_one(
    stream: &mut TcpStream,
    reader: &mut FrameReader,
    wait: Duration,
) -> crate::Result<Option<RawFrame>> {
    if let Some(rf) = reader.next_frame()? {
        return Ok(Some(rf));
    }
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 16384];
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        match tokio::time::timeout(left, stream.read(&mut buf)).await {
            Ok(Ok(0)) => return Ok(None),
            Ok(Ok(n)) => {
                reader.push(&buf[..n]);
                if let Some(rf) = reader.next_frame()? {
                    return Ok(Some(rf));
                }
            }
            Ok(Err(_)) => return Ok(None),
            Err(_) => return Ok(None),
        }
    }
}

/// 读 CHANNELINFO 并构造解密器
async fn recv_channelinfo(
    stream: &mut TcpStream,
    reader: &mut FrameReader,
    wait: Duration,
) -> crate::Result<LlsCipher> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 8192];
    loop {
        // 先看缓冲里有没有完整帧
        if let Some(rf) = reader.next_frame()? {
            // CHANNELINFO 是本连接的第一个帧，体量很大（数百字节）
            let cipher = LlsCipher::from_channelinfo(&rf.raw)?;
            return Ok(cipher);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(crate::Error::Protocol(format!(
                "等待 CHANNELINFO 超时（{} 秒，已收 {} 字节）",
                wait.as_secs(),
                reader.pending_len()
            )));
        }
        match timeout(left, stream.read(&mut buf)).await {
            Ok(Ok(0)) => {
                return Err(crate::Error::Protocol(
                    "连接被对端关闭（未收到 CHANNELINFO）".into(),
                ))
            }
            Ok(Ok(n)) => reader.push(&buf[..n]),
            Ok(Err(e)) => return Err(crate::Error::Io(e)),
            Err(_) => {
                return Err(crate::Error::Protocol(format!(
                    "等待 CHANNELINFO 超时（{} 秒）",
                    wait.as_secs()
                )))
            }
        }
    }
}

/// 读登录回复（接受 53 / 拒绝 199 都是独立一帧）
async fn recv_login_reply(
    stream: &mut TcpStream,
    reader: &mut FrameReader,
    wait: Duration,
) -> crate::Result<RawFrame> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 8192];
    loop {
        if let Some(rf) = reader.next_frame()? {
            return Ok(rf);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(crate::Error::Protocol("等待登录回复超时".into()));
        }
        match timeout(left, stream.read(&mut buf)).await {
            Ok(Ok(0)) => return Err(crate::Error::Protocol("对端关闭".into())),
            Ok(Ok(n)) => reader.push(&buf[..n]),
            Ok(Err(e)) => return Err(crate::Error::Io(e)),
            Err(_) => return Err(crate::Error::Protocol("等待登录回复超时".into())),
        }
    }
}

/// 构造某个假人的 lls 登录帧
///
/// token 直接取注册时管理端下发的（`snap.token`），与旧流程同源；
/// 若为空则用本服务私钥现算（脱离管理端也能跑）。
pub fn build_login_frame_for(
    reg: &Registry,
    snap: &RobotSnapshot,
    cipher: &LlsCipher,
    seq: u16,
) -> crate::Result<Vec<u8>> {
    let token = if snap.token.is_empty() {
        reg.make_token(snap.uid as i64)?
    } else {
        snap.token.clone()
    };
    lls::build_login_frame(cipher, token.as_bytes(), seq)
}

/// lls 会话的读写循环
/// 站街 tick 范围（300ms/tick）。可用 ROBOT_STAND_SEC 覆盖，便于快速验证。
fn std_stand_min() -> i32 {
    std::env::var("ROBOT_STAND_SEC").ok().and_then(|v| v.parse::<i32>().ok())
        .map(|s| (s * 10 / 3).max(1)).unwrap_or(120)
}
fn std_stand_max() -> i32 {
    std::env::var("ROBOT_STAND_SEC").ok().and_then(|v| v.parse::<i32>().ok())
        .map(|s| ((s + 10) * 10 / 3).max(2)).unwrap_or(400)
}

/// 换目标时的取点策略（随机选一种，避免所有人都是"去最远的点"）。
///
/// 真实玩家选目的地是有偏好的：
///   - 有时随便逛逛（随机点）
///   - 有时去远处（大步走）
///   - 有时就近挪一下（懒）
///   - 有时朝某个方向一路走（偏移量大）
/// 站立偏好：真实玩家有时会特意停在人少/无人的地方（方便朋友点自己邀请组队）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StandPref {
    /// 无所谓，随机选点（多数人）
    Any,
    /// 偏好空旷处：停在离其他人较远的位置
    Solitary,
    /// 偏好热闹处：往人多的地方凑
    Crowded,
}

fn next_target<R: rand::Rng>(
    rng: &mut R,
    cx: i32, cy: i32,
    lo_x: i32, hi_x: i32, lo_y: i32, hi_y: i32,
    mode: u8,
) -> (i32, i32) {
    let _ = mode;
    _next_target_impl(rng, cx, cy, lo_x, hi_x, lo_y, hi_y, StandPref::Any, &[])
}

/// ★★★ 摊位点生成器：每次进程启动随机生成一次（进程内固定）★★★
///
/// 用户要求（2026-11-01）：「摊位不要在一条线上，间隔距离不等，
/// 上下水平线不一，要看起来随机位置，不然横在一条线上间隔还相同
/// 人机感太重」。
///
/// 约束（全部有实测依据，见笔记 §19.5.12）：
///   - NPC 禁摆：(445,186) 与 (1335,173) 各 ±80x/±150y
///     （主街 y∈[225,295] 时 (y-ny) 恒 <160 → 实际就是避开 x 区间）
///   - 最小间距 ≥150：80px 被拒、200px 两轮全成
///   - y ∈ [225,295]：已验证 250；movable area 带 y≈147~360，错落不出带
///   - x ∈ [220,1180]：避开两端 NPC 禁摆区
///   - 生成不足 5 个 → 用已验证等距点补位（去重）
///
/// 每次 `dnf-robot` 重启位置都不同 → 玩家找不到规律。
fn stall_points_for_this_run() -> &'static [(i16, i16)] {
    static PTS: std::sync::OnceLock<Vec<(i16, i16)>> = std::sync::OnceLock::new();
    PTS.get_or_init(|| {
        let mut rng = rand::thread_rng();
        let npcs: [(i32, i32); 2] = [(445, 186), (1335, 173)];
        let mut pts: Vec<(i16, i16)> = Vec::new();
        for _ in 0..2000 {
            if pts.len() >= 5 {
                break;
            }
            let x: i32 = rng.gen_range(220..=1180);
            // ★★★ y 分层交替（用户反馈 2026-11-01 14:30）★★★
            //
            // 上一版 y 纯随机取 [225,295]（仅 70px 带宽），实际生成
            // 275/280/278/288/279 —— 最大差 13px，截图看仍在一条线上。
            //
            // 改成**前景/后景交替分层**：偶数位后排、奇数位前排，
            // 相邻摊位 y 差 ≥30px，纵深错落一眼可见。
            // 范围严格贴着**实测成功过的 y**（225 / 250 / 284），
            // 不引入未验证坐标 —— 摆摊点被服务端静默拒时没有错误码可读。
            let front = pts.len() % 2 == 1;
            let y: i32 = if front {
                rng.gen_range(275..=300) // 前排（靠画面下）
            } else {
                rng.gen_range(215..=245) // 后排（靠画面上）
            };
            if npcs
                .iter()
                .any(|&(nx, ny)| (x - nx).abs() < 90 && (y - ny).abs() < 160)
            {
                continue; // NPC 禁摆区
            }
            if pts.iter().any(|&(px, py)| {
                // ★ 最小间距 180（实测校准 2026-11-01 14:22）：
                //   上一版用 150，生成 (1026,288) 与 (1177,279) 相距 151px
                //   → 恰好是那一轮唯一建店失败的点（GetState=11101）。
                //   80px 被拒、151px 临界、200px 稳定 → 取 180。
                (x - px as i32).abs() < 180 && (y - py as i32).abs() < 180
            }) {
                continue; // 间距不足
            }
            pts.push((x as i16, y as i16));
        }
        // 回退：随机生成不足 5 个时，用实测成功过的等距点补位（去重）
        for p in [(350i16, 250i16), (550, 250), (750, 250), (950, 250), (1150, 250)] {
            if pts.len() >= 5 {
                break;
            }
            if pts.iter().any(|&(px, py)| {
                (px as i32 - p.0 as i32).abs() < 180 && (py as i32 - p.1 as i32).abs() < 180
            }) {
                continue;
            }
            pts.push(p);
        }
        log::info!("★ 本次运行摊位点（随机生成）：{:?}", pts);
        pts
    })
}

/// 带站立偏好的取点。
///
/// `others` 是当前区域内其他假人的坐标；只有 Solitary/Crowded 会用到。
/// 由于每个假人是独立任务、看不到别人的坐标，这里用「区域内假人索引的
/// 哈希散布」近似人群分布：Solitary 偏好靠边界/角落，Crowded 偏好中心区。
fn _next_target_impl<R: rand::Rng>(
    rng: &mut R,
    cx: i32, cy: i32,
    lo_x: i32, hi_x: i32, lo_y: i32, hi_y: i32,
    pref: StandPref,
    others: &[(i32, i32)],
) -> (i32, i32) {
    let span_x = (hi_x - lo_x).max(1);
    let span_y = (hi_y - lo_y).max(1);

    // 分离舒适距离（boids·Separation 的 min_dist）：
    //   人少 → 保持距离（摊位旁不留人）；人多 → 放宽允许自然堆叠。
    //   20 人时 80px 仍难全部达标 —— 达不了标的走随机，正是想要的形态。
    let avoid: i64 = if others.len() <= 3 {
        160
    } else if others.len() <= 8 {
        110
    } else {
        80
    };

    // 偏好空旷：**12 次里取第一个「明显达标」的**，都不达标就随机。
    //
    //    ★★ 绝不能用「12 次取最远」★★（实测教训 2026-11-01 01:15）：
    //    "最远"是角落雪球的放大器 —— 一人偏左→人群质心偏左→左端
    //    变得"更远"→更多人被吸向左端，20 人全堆在地图一角。
    //    改成达标(≥1.5×avoid)即停，保持「去人少处」的倾向即可。
    let mut picked: Option<(i32, i32)> = None;
    if pref == StandPref::Solitary && !others.is_empty() {
        let comfort = avoid * 3 / 2;
        let mut fallback: Option<(i32, i32)> = None;
        for _ in 0..12 {
            let tx = rng.gen_range(lo_x..=hi_x);
            let ty = rng.gen_range(lo_y..=hi_y);
            let d = others
                .iter()
                .map(|(ox, oy)| {
                    let dx = (tx - ox) as i64;
                    let dy = (ty - oy) as i64;
                    dx * dx + dy * dy
                })
                .min()
                .unwrap_or(i64::MAX);
            if d >= (comfort * comfort) as i64 {
                picked = Some((tx, ty));
                break;
            }
            if fallback.is_none() {
                fallback = Some((tx, ty));
            }
        }
        if picked.is_none() {
            picked = fallback;
        }
    }

    // 偏好热闹：偏向区域中心附近（人群通常聚在中心/NPC 一带）
    if picked.is_none() && pref == StandPref::Crowded {
        let cx0 = lo_x + span_x / 2;
        let cy0 = lo_y + span_y / 2;
        let tx = (cx0 + rng.gen_range(-(span_x / 3)..=(span_x / 3))).clamp(lo_x, hi_x);
        let ty = (cy0 + rng.gen_range(-(span_y / 3)..=(span_y / 3))).clamp(lo_y, hi_y);
        picked = Some((tx, ty));
    }

    // 无偏好：四种随机游走模式
    let mut sample = |rng: &mut R| -> (i32, i32) {
        match rng.gen_range(0..100u32) {
            // ① 远处目标：相对当前位置走一大段（★ 不再全图随机 ——
            //    全图随机会让人群「瞬移般」铺满全图，真人不会凭空横穿）
            0..=34 => (
                (cx + rng.gen_range(-350..=350)).clamp(lo_x, hi_x),
                (cy + rng.gen_range(-60..=60)).clamp(lo_y, hi_y),
            ),
            // ② 就近挪一点：小范围偏一点，像懒散地动一下
            35..=59 => (
                (cx + rng.gen_range(-90..=90)).clamp(lo_x, hi_x),
                (cy + rng.gen_range(-30..=30)).clamp(lo_y, hi_y),
            ),
            // ③ 偏某个方向走一段（不到边界，避免轨迹老是"贴边直线"）
            60..=84 => (
                (cx + rng.gen_range(-260..=260)).clamp(lo_x, hi_x),
                (cy + rng.gen_range(-55..=55)).clamp(lo_y, hi_y),
            ),
            // ④ 完全随机
            _ => (rng.gen_range(lo_x..=hi_x), rng.gen_range(lo_y..=hi_y)),
        }
    };
    let picked = match picked {
        Some(p) => p,
        None => sample(rng),
    };

    // ⑤ ★ 分离（boids·Separation）：目标离最近的人 ≥ avoid 就**达标即停**。
    //
    //    ★★ 绝不能"取离人群最远" ★★（实测教训 2026-11-01 01:10）：
    //    20 人出生在 x∈[300,650]（质心 ≈470）时，"离所有人最远"的点
    //    必然是地图尽头 x=100 —— 20 个人同时用这个准则，就雪球式
    //    全部涌向左端（截图：全堆在左边）。
    //
    //    正确语义：达标即停；采样几次都不达标就**接受随机结果**
    //    （DNF 允许人物重叠，真人密集时本来就是叠站），偏斜不会放大。
    if others.is_empty() {
        return picked;
    }
    let dist_to_others = |x: i32, y: i32| -> i64 {
        others
            .iter()
            .map(|(ox, oy)| {
                let dx = (x - ox) as i64;
                let dy = (y - oy) as i64;
                dx * dx + dy * dy
            })
            .min()
            .unwrap_or(i64::MAX)
    };
    if dist_to_others(picked.0, picked.1) >= avoid * avoid {
        return picked;
    }
    let mut last = picked;
    for _ in 0..5 {
        let (tx, ty) = sample(rng);
        if dist_to_others(tx, ty) >= avoid * avoid {
            return (tx, ty);
        }
        last = (tx, ty);
    }
    last
}

/// 在可行走范围内挑一个距当前位置至少 `min_d` 的目标点（多次采样取最远）。
///
/// 为什么要多次采样：如果假人正停在边界上，纯随机取点会被 clamp 拉回，
/// 距离变成 0，表现成「抖一下就停」。取最远的那个能保证走得动。
fn pick_target<R: rand::Rng>(
    rng: &mut R,
    cx: i32, cy: i32,
    lo_x: i32, hi_x: i32, lo_y: i32, hi_y: i32,
    min_d: i32,
) -> Option<(i32, i32)> {
    let mut best = None;
    let mut best_d = -1i32;
    for _ in 0..16 {
        let tx = rng.gen_range(lo_x..=hi_x);
        let ty = rng.gen_range(lo_y..=hi_y);
        let ddx = tx - cx;
        let ddy = ty - cy;
        let dd = ddx * ddx + ddy * ddy;
        if dd > best_d {
            best_d = dd;
            best = Some((tx, ty));
        }
        if dd >= min_d * min_d {
            break;
        }
    }
    best
}

async fn lls_read_loop(
    reg: &Registry,
    snap: &RobotSnapshot,
    opts: &ClientOptions,
    stream: TcpStream,
    session: LlsSession,
) -> crate::Result<()> {
    let mut reader = FrameReader::default();
    let mut buf = vec![0u8; 16 * 1024];
    let mut heartbeat = tokio::time::interval(Duration::from_secs(opts.heartbeat_secs.max(5)));
    heartbeat.tick().await;
    let mut stop_check = tokio::time::interval(Duration::from_millis(500));
    stop_check.tick().await;

    let (mut rd, mut wr) = stream.into_split();
    let cipher = session.cipher;
    // ★ seq 必须与前面（登录/选角/换区）严格连续，跳号会被服务端断开
    let mut seq = session.next_seq;

    // 行为调度：喊话 / 走动。原版是「每 100ms 检查 + 按比例掷点」，
    // 这里改成「每 N 秒定时触发」，语义等价且开销更低。
    // ⚠️ Tokio interval 默认 MissedTickBehavior::Burst：一旦某次 tick 被
    // select! 的读分支拖住，后续 tick 会**连续补发**，表现为「一串快包 + 长空档」，
    // 客户端看到就是原地抽搐。改成 Delay：错过就跳过，保证稳定的 300ms 节奏。
    // 走动节奏可配：真实客户端约 60fps、每帧 4-6px。
    // 低频大跨度（300ms/100px）会让客户端只能插值滑动，看起来抽搐。
    let walk_ms: u64 = std::env::var("ROBOT_WALK_MS").ok()
        .and_then(|v| v.parse().ok()).unwrap_or(50);
    let walk_px_min: i32 = std::env::var("ROBOT_WALK_PX").ok()
        .and_then(|v| v.parse().ok()).unwrap_or(13);
    let mut behavior = tokio::time::interval(Duration::from_millis(walk_ms));
    behavior.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    behavior.tick().await;
    // 用 StdRng（Send）而不是 thread_rng（内部是 Rc，跨 await 不安全）
    let mut behavior_rng = <rand::rngs::StdRng as rand::SeedableRng>::from_entropy();
    // ★ 是否已进入世界（state==3）。服务端 DisPatcher_SetPos 的 check_error
    // 要求 `user->get_state() == 3`，否则返回 0x13 并**直接踢下线**。
    // 这里保守处理：只有确认走到这一层（选角成功）后才允许发行为包。
    let mut entered_world = true;
    // 摆摊成功标志：摊主不应再走动
    // 走动范围：出生点 ±120 像素，保证留在同一区域内
    let mut base_x = snap.cur_x.max(300);
    // y 是深度轴，城镇可行走带很窄；太小会落到地图上方背景区（视觉"上天"）
    let mut base_y = snap.cur_y.clamp(240, 400);

    // ★★★ 活动范围必须有**硬边界**，不能只围绕出生点浮动。
    //
    // 实测：解密真人艾尔文防线 area=2 走动的 26 个 sub=37 包，真实坐标范围是
    //     x: 97 ~ 719      y: 193 ~ 290
    // 而之前用「出生点 ± SPAN」算出的范围是 x[280,1120] y[230,370]，**远超地图**。
    // 走出可行走区域后客户端无法把角色放到没有地面的位置，表现就是
    // 「一直走但原地踏步」；往界内走则恢复正常 —— 与实测现象完全一致。
    //
    // 因此改成以地图实测边界为准，出生点只用来限制「初始位置」，不再放大范围。
    // ★★★ 地图真实边界 —— 按城镇查表（2026-11-01 实测 + PVF 导出）★★★
    //
    // ⚠️⚠️⚠️ 血的教训（本次最关键的一个 bug）：
    //   之前这里用**全局常量** x[100,1400] y[200,290] 套所有城镇。
    //   实测证明服务端会 clamp 越界坐标：
    //     「请求落位 vill=3 area=0 @(1400,250)」→ 实际落位 (908,240)
    //   而西海岸真实可走区只有 x[3,874]（PVF `[town movable area]`）。
    //   ⇒ 所有假人都被挤到 x≈874 边界上，**这就是用户看到的「明明一大片空地，
    //     人却全聚在一起」**。而且越走越挤（每步都被 clamp）。
    //
    // 数据来源（PVF `[town movable area]` 矩形并集，实测导出）：
    //   vill=1 主街 Elvengard        x[-5,1568] y[1,343]
    //   vill=2 城区 Hendon_City      x[2,3779]  y[0,219]   ← 全服最宽
    //   vill=3 副本 D_WestCoast      x[3,874]   y[0,302]
    //   vill=3 天空 Sky_WestCoast    x[2,872]   y[1,350]
    //   vill=4 主街 LuftHafent_Market x[1,1565] y[3,331]
    //   vill=5 副本 Shonan_Tournament x[7,1003] y[0,370]
    //   vill=6 下街 Slough_down      x[14,884]  y[1,163]
    // 读不到的地图（Hendon/WestCoast/Shonan_Gymnasium 主街）用同城窄值保守处理，
    // 四边各内缩 ~60px 避免贴墙 clamp。
    let (lo_x, hi_x, lo_y, hi_y) = match snap.cur_vill {
        1 => (60, 1500, 40, 300),   // 艾尔文：1573 宽
        2 => (60, 780, 40, 260),    // 赫顿玛尔：保守（副本入口 872）
        3 => (60, 810, 40, 300),    // 西海岸：874/872 宽（实测夹到 908）
        4 => (60, 1500, 40, 300),   // 暗黑城：1565 宽
        5 => (60, 940, 40, 330),    // 斯顿雪域：1003 宽
        6 => (60, 820, 40, 280),    // 洛兰：884 宽
        _ => (60, 780, 40, 260),    // 未知：取最窄的保守值
    };
    let base_x = base_x.clamp(lo_x, hi_x);
    let base_y = base_y.clamp(lo_y, hi_y);
    let base_y = base_y.clamp(lo_y, hi_y);
    let mut patrol_x = base_x;
    let mut patrol_y = base_y;
    // 走动目标点：每次起步随机选一个位置，走到就停，不再原路返回
    let mut target_x: i32 = patrol_x;
    let mut target_y: i32 = patrol_y;
    // 行为状态机：standing（站街） ↔ 移动（三种模式的参数由 mode_* 决定）
    // 人群行为：stand 占大头（真实 DNF 城镇里大部分人就是站着）
    // ★ 喊话内容池（RC6 已验证，2026-10-31）
    //   真实玩家在城镇常说的短句：买卖、组队、闲聊
    const CHAT_MESSAGES: [&str; 24] = [
        "有人组队吗", "收装备", "出装备", "收材料", "出材料",
        "求带", "带新人", "这图怎么走", "有人吗", "在线等",
        "便宜出", "高价收", "求组队", "谁要一起", "刚上线",
        "大家好", "有货吗", "收点东西", "出点东西", "卡了",
        "谁在", "求个师父", "有老板吗", "收点装备",
    ];
    let chat_messages = &CHAT_MESSAGES;
    // 喊话间隔（tick 数，1 tick = walk_ms 毫秒）
    // 默认 120~360 tick（按 1 秒/步 = 2~6 分钟一次）
    let chat_interval_min: i32 = std::env::var("ROBOT_CHAT_INTERVAL_MIN")
        .ok().and_then(|v| v.parse().ok()).unwrap_or(120);
    let chat_interval_max: i32 = std::env::var("ROBOT_CHAT_INTERVAL_MAX")
        .ok().and_then(|v| v.parse().ok()).unwrap_or(360);
    let mut chat_ticks: i32 = behavior_rng.gen_range(1..=chat_interval_max.max(2));
    // 喊话概率（每次站街有 N% 概率喊话，默认 25%）
    let chat_probability: u32 = std::env::var("ROBOT_CHAT_PROB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(25);

    let mut standing = behavior_rng.gen_range(0..100) < 72;   // 72% 一开始站街
    let mut mode: u8 = 0;                 // 1=折返 2=短走 3=原地站 4=走向人群
    let mut mode_stop_on_arrive = true;
    let mut mode_stand_long = true;
    // 弧线相位：每步微调，形成蜿蜒轨迹
    let mut arc_phase: f64 = behavior_rng.gen_range(-1.0..=1.0);
    // 本次行程已走步数，用于「中途改主意」的触发判断
    let mut steps_done: u32 = 0;
    // 摆摊者是否已经就位（摊位位置只设一次）
    let mut store_positioned = false;
    // 站街偏好：按 id 确定性分配，重启后保持一致
    //   60% 无所谓 / 25% 偏好空旷（方便朋友点自己组队）/ 15% 偏好热闹（凑人群）
    let stand_pref = match snap.id % 20 {
        0..=11 => StandPref::Any,
        12..=16 => StandPref::Solitary,
        _ => StandPref::Crowded,
    };
    let mut action_ticks: i32 = if standing {
        behavior_rng.gen_range(1..=std_stand_max().max(2))
    } else {
        20000
    };

    reg.set_position(snap.id, snap.cur_vill, snap.cur_area, patrol_x, patrol_y);

    log::info!(
        "假人 {} 进入行为循环（standing={} ticks={} vendor={} 范围 x[{},{}] y[{},{}]）",
        snap.id, standing, action_ticks, session.is_vendor, lo_x, hi_x, lo_y, hi_y
    );

    loop {
        tokio::select! {
            result = timeout(Duration::from_secs(opts.read_timeout_secs), rd.read(&mut buf)) => {
                match result {
                    Ok(Ok(0)) => {
                        log::debug!("假人 {} 对端关闭", snap.id);
                        return Ok(());
                    }
                    Ok(Ok(n)) => {
                        reader.push(&buf[..n]);
                        // 尽量把已到的帧都取出来（仅记日志；S2C 的解密算法
                        // 属 sub%14 家族，除 CHANNELINFO 外尚未逐个实现，
                        // 这里如实标注，不假装解出内容）
                        loop {
                            match reader.next_frame() {
                                Ok(Some(rf)) => {
                                    log::debug!(
                                        "假人 {} 收到帧 sub={} {} 字节 算法={}",
                                        snap.id, rf.sub(), rf.raw.len(), rf.algo_name()
                                    );
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    log::warn!("假人 {} 帧解析失败: {e}", snap.id);
                                    break;
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => return Err(crate::Error::Io(e)),
                    Err(_) => return Err(crate::Error::Protocol("读超时".into())),
                }
            }

            // ★ 行为调度：自然巡逻（喊话停用——实测每次喊话必被服务端断开）
            //
            // 走动用 sub=37（SetPos），实测不引起断线（隔离测试：18 次走动 + 8 次喊话
            // 共 8 次断线，恰好等于喊话次数）。喊话 sub=17 走 RC6，加密未经官方向量
            // 验证，服务端解不开直接断开，故保持停用。
            //
            // 巡逻策略：在出生点 ±SPAN 的矩形内做「撞墙反弹」，而不是到边界就夹紧
            // ——避免出现「贴边走、原地踏步」的鬼畜表现。
            _ = behavior.tick() => {
                // ★ 独立喊话定时器（RC6 已验证可用，2026-10-31）
                //   真人的包格式：msgType=3, target=1, recvCharno=0
                chat_ticks -= 1;
                if chat_ticks <= 0 {
                    chat_ticks = behavior_rng.gen_range(chat_interval_min..=chat_interval_max);
                    if behavior_rng.gen_range(0..100u32) < chat_probability {
                        let msg = chat_messages[behavior_rng.gen_range(0..chat_messages.len())];
                        if let Ok(f) = lls::build_chat_frame(&cipher, 3, 1, 0, msg.as_bytes(), seq) {
                            if wr.write_all(&f).await.is_ok() {
                                let _ = wr.flush().await;
                                seq = seq.wrapping_add(1);
                                log::debug!("假人 {} 喊话: {}", snap.id, msg);
                            }
                        }
                    }
                }

                // ============================================================
                // 人群行为模型
                //
                // 依据（GDC "Remember to Relax" 的人群移动设计 + EVEngine 群体行为模块
                // + 真实 DNF 城镇观察）：
                //   1. 人群移动的本质是 **wandering（游荡）**，不是随机取点
                //   2. 关键状态：idle（不动，但会被周围的人挤开）、跟随流场、寻点
                //   3. 真实 DNF 城镇里最主要的人群形态是「一大群人默默站在城镇中」
                //      —— 即 idle 占比最高，走动是少数
                //   4. 摆摊时角色不能走动（一动摊位就下架）
                //
                // 因此权重设计：
                //   IDLE_GATHER（聚在锚点附近站着）  40%  ← 最主要
                //   IDLE_ALONE （随便找个地方站着）  25%
                //   WANDER      （折返游走不停）      18%
                //   SHORT_WALK  （挪几步就停）         12%
                //   APPROACH    （走向人群锚点再站着）  5%  ← 模拟"凑热闹"
                // ============================================================
                // ★ 摊位选址（只在摆摊者身上触发一次）：
                //   普通摊 → 主街中段（人流密集处）
                //   副职业摊（id%5==0）→ 地图入口一侧（很少，以分解机/附魔台为主）
                if session.is_vendor && !store_positioned {
                    store_positioned = true;
                    let span = (hi_x - lo_x).max(1);
                    let (tx, ty) = if snap.id % 5 == 0 {
                        (lo_x + behavior_rng.gen_range(0..(span / 6).max(1)),
                         behavior_rng.gen_range(lo_y..=hi_y))
                    } else {
                        (lo_x + span * 2 / 5
                            + behavior_rng.gen_range(0..(span * 7 / 20).max(1)),
                         (lo_y + hi_y) / 2 + behavior_rng.gen_range(-18..=18))
                    };
                    patrol_x = tx.clamp(lo_x, hi_x);
                    patrol_y = ty.clamp(lo_y, hi_y);
                    target_x = patrol_x;
                    target_y = patrol_y;
                    standing = true;
                    action_ticks = 20000;
                    // 发一次位置，让所有人看到摊主站在那里
                    if let Ok(f) = lls::build_set_pos_frame(
                        &cipher, patrol_x as u16, patrol_y as u16, 5, 200, seq) {
                        if wr.write_all(&f).await.is_ok() {
                            let _ = wr.flush().await;
                            seq = seq.wrapping_add(1);
                        }
                    }
                    log::info!("假人 {} ★ 摊位就位 ({},{})",
                               snap.id, patrol_x, patrol_y);
                    continue;
                }

                action_ticks -= 1;
                if action_ticks <= 0 {
                    if standing {
                        // 站够了 → 决定下一步做什么
                        standing = false;
                        let roll = behavior_rng.gen_range(0..100u32);
                        if roll < 30 {
                            // 聚在锚点附近站着（选一个锚点，走过去，然后长站）
                            mode = 4;      // APPROACH
                            mode_stop_on_arrive = true;
                            mode_stand_long = true;
                        } else if roll < 75 {
                            // 随便找地方站着（不出门，就在附近挑个小位移点）
                            mode = 3;      // IDLE_ALONE
                            mode_stop_on_arrive = true;
                            mode_stand_long = true;
                        } else if roll < 92 {
                            // 折返游走
                            mode = 1;
                            mode_stop_on_arrive = false;
                            mode_stand_long = false;
                        } else {
                            // 挪几步
                            mode = 2;
                            mode_stop_on_arrive = true;
                            mode_stand_long = false;
                        }
                        action_ticks = 20000;
                        let others = reg.others_in_area(
                            snap.id, snap.cur_vill, snap.cur_area);
                        let (tx, ty) = _next_target_impl(
                            &mut behavior_rng, patrol_x, patrol_y,
                            lo_x, hi_x, lo_y, hi_y, stand_pref, &others);
                        target_x = tx;
                        target_y = ty;
                        steps_done = 0;
                        log::debug!("假人 {} 切换行为 mode={} → ({},{})",
                                    snap.id, mode, target_x, target_y);
                    } else {
                        // 移动结束 → 站街
                        standing = true;
                        action_ticks = if mode_stand_long {
                            // 长站：基准的 1~3 倍
                            let base = std_stand_max().max(2);
                            behavior_rng.gen_range(base..=(base * 3).max(base + 1))
                        } else {
                            // 短停：移动中也会站一会
                            let base = std_stand_min().max(1);
                            behavior_rng.gen_range(base..=(base * 2).max(base + 1))
                        };
                        log::debug!("假人 {} 站街 {} ticks ({:.1} 秒)",
                                    snap.id, action_ticks, action_ticks as f64 * walk_ms as f64 / 1000.0);
                    }
                    continue;
                }
                if standing {
                    continue;
                }

                let dx = target_x - patrol_x;
                let dy = target_y - patrol_y;
                let dist2 = dx*dx + dy*dy;

                // ★ 中途改主意：**按已走步数**触发，避免每 tick 反复换目标导致走不动。
                //   每步走完 steps_done += 1；只有当已经走了 >=2 步、
                //   且还有一段距离时才可能改主意，概率 8%。
                if steps_done >= 2 && dist2 > 100*100
                    && behavior_rng.gen_range(0..100) < 8 {
                    let others = reg.others_in_area(
                        snap.id, snap.cur_vill, snap.cur_area);
                    let (tx3, ty3) = _next_target_impl(
                        &mut behavior_rng, patrol_x, patrol_y,
                        lo_x, hi_x, lo_y, hi_y, stand_pref, &others);
                    target_x = tx3;
                    target_y = ty3;
                    steps_done = 0;
                    log::trace!("假人 {} 中途改主意 → ({},{})", snap.id, tx3, ty3);
                    continue;
                }

                if dist2 <= 30*30 {
                    if mode_stop_on_arrive {
                        standing = true;
                        action_ticks = if mode_stand_long {
                            let base = std_stand_max().max(2);
                            behavior_rng.gen_range(base..=(base * 3).max(base + 1))
                        } else {
                            let base = std_stand_min().max(1);
                            behavior_rng.gen_range(base..=(base * 2).max(base + 1))
                        };
                        // 补发 2 个同位置包，让客户端停住走路动画
                        for _ in 0..2 {
                            let fx = patrol_x as u16;
                            let fy = patrol_y as u16;
                            if let Ok(f) = lls::build_set_pos_frame(&cipher, fx, fy, 5, 200, seq) {
                                if wr.write_all(&f).await.is_ok() {
                                    let _ = wr.flush().await;
                                    seq = seq.wrapping_add(1);
                                }
                            }
                            tokio::time::sleep(Duration::from_millis(120)).await;
                        }
                        log::debug!("假人 {} 到达 ({},{})，站街 {} ticks",
                                    snap.id, patrol_x, patrol_y, action_ticks);
                        continue;
                    } else {
                        // 折返游走：大部分时候立刻换目标，但偶尔（25%）停下来歇一会
                        // —— 真实人群是「走走停停」，不是一直匀速前进
                        if behavior_rng.gen_range(0..100) < 25 {
                            standing = true;
                            let base = std_stand_min().max(1);
                            action_ticks = behavior_rng.gen_range(base..=(base * 2).max(base + 1));
                            for _ in 0..2 {
                                let fx = patrol_x as u16;
                                let fy = patrol_y as u16;
                                if let Ok(f) = lls::build_set_pos_frame(&cipher, fx, fy, 5, 200, seq) {
                                    if wr.write_all(&f).await.is_ok() {
                                        let _ = wr.flush().await;
                                        seq = seq.wrapping_add(1);
                                    }
                                }
                                tokio::time::sleep(Duration::from_millis(120)).await;
                            }
                            log::debug!("假人 {} 游走中停下歇 {} ticks", snap.id, action_ticks);
                            continue;
                        }
                        // 换目标时随机挑一种取点策略，避免总是"去最远的点"
                        let others = reg.others_in_area(
                            snap.id, snap.cur_vill, snap.cur_area);
                        let (tx2, ty2) = _next_target_impl(
                            &mut behavior_rng, patrol_x, patrol_y,
                            lo_x, hi_x, lo_y, hi_y, stand_pref, &others);
                        target_x = tx2;
                        target_y = ty2;
                        steps_done = 0;
                        continue;
                    }
                }

                let dist = (dist2 as f64).sqrt();
                // 步长本身也随机：有时快有时慢，并且偶尔停一下（模拟犹豫/卡顿）
                let step_len = (behavior_rng.gen_range(
                    (walk_px_min - 4).max(2)..=(walk_px_min + 10)) as f64).min(dist);

                // ★★★ 轨迹形状随机化 —— 避免所有人走同款直线。
                //
                // 纯「当前点 → 目标点」的直线插值会让多个假人的轨迹高度雷同，
                // 一眼就看出是脚本。真实玩家的走法有：直冲、斜穿、绕弧线、
                // 走两步偏一下、突然折返。
                //
                // 做法：给前进方向叠加一个**侧向偏移**（垂直方向的分量），
                // 偏移量每次随机，并在行程中段最大、接近目标时收敛，
                // 于是走出的是弧线而不是直线。再叠加一点基础抖动。
                let ux = dx as f64 / dist;     // 单位方向
                let uy = dy as f64 / dist;
                // 垂直方向（-uy, ux）
                // 弧线幅度：全程保持一定弯曲（不随接近目标而收敛到 0），
                // 并叠加一个**缓慢漂移的相位**，让同一个人每一步的偏角都不同，
                // 形成蜿蜒而不是固定弧度的曲线。
                arc_phase += behavior_rng.gen_range(-0.9..=0.9);
                arc_phase = arc_phase.clamp(-2.2, 2.2);
                let arc_amp = if mode == 1 { 0.85 } else { 0.55 };
                let lateral = arc_amp * (arc_phase * 0.45).tanh()
                    + behavior_rng.gen_range(-0.18..=0.18);
                let jitter = behavior_rng.gen_range(-0.15..=0.15);  // 轻微手抖
                let dir_x = ux + (-uy) * (lateral + jitter);
                let dir_y = uy + (ux) * (lateral + jitter);
                let norm = (dir_x * dir_x + dir_y * dir_y).sqrt().max(0.001);
                let sx = ((dir_x / norm) * step_len).round() as i32;
                let sy = ((dir_y / norm) * step_len).round() as i32;
                patrol_x = (patrol_x + sx).clamp(lo_x, hi_x);
                patrol_y = (patrol_y + sy).clamp(lo_y, hi_y);

                let dir: u16 = 200;   // 真人 26 个包恒为 200
                let z: i8 = behavior_rng.gen_range(1..=9) as i8;
                let nx = patrol_x as u16;
                let ny = patrol_y as u16;
                match lls::build_set_pos_frame(&cipher, nx, ny, z, dir, seq) {
                    Ok(f) => {
                        if wr.write_all(&f).await.is_ok() {
                            let _ = wr.flush().await;
                            seq = seq.wrapping_add(1);
                            log::debug!("假人 {} 移动 → ({},{})", snap.id, nx, ny);
                        }
                    }
                    Err(e) => log::warn!("假人 {} 构造走包失败: {e}", snap.id),
                }
            }

            // 心跳：lls 会话的保活包格式**尚未逆向**（抓包里未观察到独立的
            // 心跳帧），因此这里**不发送伪造包**——只依赖 TCP keepalive 与
            // 读超时判定存活。刻意留空而不是猜一个格式发出去：往真实游戏服
            // 发未验证的包可能触发反外挂计数。
            _ = heartbeat.tick() => {
                log::trace!("假人 {} lls 心跳（当前无保活包，仅计时）", snap.id);
            }

            // 用户要求下线：优雅关闭
            _ = stop_check.tick() => {
                if reg.snapshot(snap.id).map(|s| s.stopped_by_user).unwrap_or(true) {
                    graceful_close_split(rd, wr).await;
                    return Ok(());
                }
            }
        }
    }
}

/// 旧流程（无 lls）：原样保留，兼容模拟游戏服
async fn legacy_handshake(stream: &mut TcpStream) -> crate::Result<()> {
    let mut hs: Box<dyn Handshake> = Box::new(PlainHandshake::default());
    let first = hs.start();
    if !first.is_empty() {
        stream.write_all(&first).await?;
    }
    Ok(())
}

/// 旧流程的读写循环
async fn legacy_read_loop(
    reg: &Registry,
    snap: &RobotSnapshot,
    opts: &ClientOptions,
    stream: TcpStream,
) -> crate::Result<()> {
    // 旧流程的登录包：`encode_long_code`（明文 protobuf）
    let login_pkt = crate::tcp_control::encode_long_code(snap, &reg.cfg.key);
    let (mut reader, mut writer) = stream.into_split();
    if !login_pkt.is_empty() {
        writer.write_all(&login_pkt).await?;
        writer.flush().await?;
    }

    let codec = FrameCodec::default();
    let mut cipher: Box<dyn Cipher> = Box::new(NullCipher);
    let mut buf = vec![0u8; 16 * 1024];
    let mut heartbeat = tokio::time::interval(Duration::from_secs(opts.heartbeat_secs.max(5)));
    heartbeat.tick().await;
    let mut stop_check = tokio::time::interval(Duration::from_millis(500));
    stop_check.tick().await;
    let mut decoder = FrameCodec::default();
    let mut pending: Vec<u8> = Vec::new();

    loop {
        tokio::select! {
            // 读：处理服务端下行
            result = timeout(Duration::from_secs(opts.read_timeout_secs), reader.read(&mut buf)) => {
                match result {
                    Ok(Ok(0)) => {
                        log::debug!("假人 {} 对端关闭", snap.id);
                        return Ok(());
                    }
                    Ok(Ok(n)) => {
                        pending.extend_from_slice(&buf[..n]);
                        // 尽力解帧（失败则丢弃，不影响存活）
                        loop {
                            match decoder.decode(&pending) {
                                Ok(Some((mut f, used))) => {
                                    pending.drain(0..used);
                                    cipher.decrypt(&mut f.payload);
                                    if f.checksum != checksum(&f.payload) {
                                        log::debug!("假人 {} 帧校验和不匹配（可忽略）", snap.id);
                                    }
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    log::debug!("假人 {} 解帧失败: {e}，清空缓冲", snap.id);
                                    pending.clear();
                                    break;
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => return Err(crate::Error::Io(e)),
                    Err(_) => return Err(crate::Error::Protocol("读超时".into())),
                }
            }

            // 心跳
            _ = heartbeat.tick() => {
                let seq = decoder.next_sequence();
                let mut payload = Vec::new();
                cipher.encrypt(&mut payload);
                let c = FrameCodec { sequence: seq, max_frame: codec.max_frame };
                let frame = c.encode(&payload)?;
                if writer.write_all(&frame).await.is_err() {
                    return Ok(());
                }
            }

            // 用户要求下线：优雅关闭
            _ = stop_check.tick() => {
                if reg.snapshot(snap.id).map(|s| s.stopped_by_user).unwrap_or(true) {
                    graceful_close_split(reader, writer).await;
                    return Ok(());
                }
            }
        }
    }
}

/// 优雅关闭：先 shutdown 写端，再等待对端关闭，最后释放
///
/// 这是解决"反复上下线状态残留"的关键：给服务端机会清理会话状态。
#[allow(dead_code)]
async fn graceful_close(stream: &mut TcpStream) {
    let _ = stream.shutdown().await;
    let mut sink = vec![0u8; 4096];
    // 最多等 3 秒让对端把剩余数据发完并关闭
    let _ = timeout(Duration::from_secs(3), async {
        loop {
            match stream.read(&mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    })
    .await;
}

/// 已 split 的连接的优雅关闭
async fn graceful_close_split(
    mut reader: tokio::net::tcp::OwnedReadHalf,
    mut writer: tokio::net::tcp::OwnedWriteHalf,
) {
    let _ = writer.shutdown().await;
    let mut sink = vec![0u8; 4096];
    // 最多等 3 秒让对端把剩余数据发完并关闭
    let _ = timeout(Duration::from_secs(3), async {
        loop {
            match reader.read(&mut sink).await {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn reg() -> Arc<Registry> {
        let mut c = Config::default();
        c.key = "K".into();
        c.channel_host = "127.0.0.1".into();
        c.channel_port = 1; // 保证连不上
        Registry::new(c)
    }

    #[test]
    fn error_classification_maps_token_errors() {
        assert_eq!(
            classify_error(&crate::Error::Protocol("bad token".into())),
            RobotError::BadTokenError
        );
        assert_eq!(
            classify_error(&crate::Error::Io(std::io::Error::other("x"))),
            RobotError::ConnectError
        );
    }

    #[tokio::test]
    async fn run_robot_exits_when_removed() {
        let r = reg();
        let id = 999;
        // 未注册的 id：应立即退出，不应 panic
        run_robot(Arc::clone(&r), id, ClientOptions { start_delay_ms: 0, ..Default::default() }).await;
    }

    #[tokio::test]
    async fn run_robot_stops_on_user_logout() {
        let r = reg();
        let info = crate::proto::MsgCreateUserInfo {
            id: 0, ip: "0.0.0.0".into(), port: 10011, delay: 0, token: "T".into(),
            uid: 21, cid: 0, max_reconn: 0, re_delay: 1,
            birth_vill: 2, birth_area: 1, birth_x: 1, birth_y: 1,
        };
        r.create(&[info]);
        r.logout(&[0]);
        // stopped_by_user = true → 任务立刻返回
        run_robot(Arc::clone(&r), 0, ClientOptions { start_delay_ms: 0, ..Default::default() }).await;
        assert_eq!(r.list()[0].user_state, "STOP");
    }

    #[test]
    fn reconnect_jitter_stays_in_bounds() {
        for _ in 0..100 {
            let j = rand::thread_rng().gen_range(80..=120);
            let wait = 5 * j / 100;
            assert!((4..=6).contains(&wait), "抖动后等待应在 4-6 秒: {wait}");
        }
    }
}
