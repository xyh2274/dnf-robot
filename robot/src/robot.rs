//! 假人注册表与状态机
//!
//! # 原版语义（逆向 `MsgList*` / `MsgCreate*` / 实测笔记 §9.7）
//!
//! - `msgType 2` 注册假人，分配一个**服务内 ID**（`id`，从 0 递增），
//!   而不是角色 UID（`uid`）。管理端后续所有操作都用这个 `id`。
//! - `msgType 4` 让已注册的假人上线，`msgType 5` 下线，`msgType 3` 删除。
//! - 注册 ≠ 上线：注册只是把"通道"准备好，上线才真正连游戏服。
//! - 授权上限 `max` 只约束**注册数**（`CREATE_MAX_REACHED`）。
//!
//! # 本实现
//!
//! 与原版一致，但把"真正连游戏服"的部分交给 `client` 模块，
//! 且**并发不受限**（原版受 select FD_SETSIZE 限制，Wine 下实测 23）。

use crate::config::Config;
use crate::proto::*;
use crate::token::TokenGen;
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 单个假人的运行时记录
#[derive(Debug)]
pub struct RobotEntry {
    /// 服务内 ID（msgType 2 返回的 newid，后续操作用它）
    pub id: i32,
    /// 角色 UID（charac_no）
    pub uid: i32,
    pub cid: i32,
    pub ip: String,
    pub port: u16,
    pub token: String,
    pub max_reconn: i32,
    pub re_delay: i32,
    /// 出生/当前城镇
    pub cur_vill: i32,
    pub cur_area: i32,
    pub cur_x: i32,
    pub cur_y: i32,
    pub state: RobotState,
    pub last_error: RobotError,
    pub conn_count: i32,
    /// 上线时刻（用于 runTime）
    pub started_at: Option<Instant>,
    /// 上次移动/喊话时刻（用于行为调度）
    pub last_move: Option<Instant>,
    pub last_speak: Option<Instant>,
    /// 摆摊配置
    pub store_open: bool,
    pub store_title: String,
    /// 分解配置
    pub dis_open: bool,
    pub dis_cost: i32,
    /// 是否由本服务主动停止（避免重连）
    pub stopped_by_user: bool,
    /// ★ 模式 B：该假人交给【游戏服插件】创建，而不是本服务模拟 LLS 客户端
    ///
    /// true 时：
    ///   - 登录驱动器**不**为它拉起 `client.rs` 的连接任务
    ///   - 改由 `plugin_channel` 把 `MsgOnLineRequest` 下发给插件
    ///   - 假人的选角/进图/摆摊/走动全在服务端内部完成
    ///
    /// 为什么要两条路：摆摊这类功能需要「发指令 → 读服务端回复」，
    /// 而实测我们从外部模拟时**进图后收不到服务端推送**（见笔记 §十九·六），
    /// 导致摊位永远停在「准备中」。插件通道绕开了整个问题。
    pub via_plugin: bool,
    /// 该假人的连接任务句柄（用于下线时中止）
    pub task_handle: Option<tokio::task::JoinHandle<()>>,
    /// ★ 上次向插件下发指令的时刻（模式 B 用）
    ///
    /// 用途是**抑制重复下发**：`msgType 11 push=true` 会立即发一帧，
    /// 而 `mark_via_plugin(on)` 又把状态打回 Login 等驱动器捞 ——
    /// 结果同一假人被下发两次（实测插件侧收到 2 帧）。
    /// 插件若不做幂等，就会创建出两个假人。
    pub last_plugin_push: Option<Instant>,
}

impl RobotEntry {
    fn new(id: i32, info: &MsgCreateUserInfo) -> Self {
        Self {
            id,
            uid: info.uid,
            cid: info.cid,
            ip: if info.ip.is_empty() { "0.0.0.0".into() } else { info.ip.clone() },
            port: info.port as u16,
            token: info.token.clone(),
            max_reconn: if info.max_reconn > 0 { info.max_reconn } else { 20 },
            re_delay: if info.re_delay > 0 { info.re_delay } else { 5 },
            cur_vill: info.birth_vill,
            cur_area: info.birth_area,
            cur_x: info.birth_x,
            cur_y: info.birth_y,
            state: RobotState::Stop,
            last_error: RobotError::NoneError,
            conn_count: 0,
            started_at: None,
            last_move: None,
            last_speak: None,
            store_open: false,
            store_title: String::new(),
            dis_open: false,
            dis_cost: 0,
            stopped_by_user: false,
            via_plugin: false,
            last_plugin_push: None,
            task_handle: None,
        }
    }

    pub fn run_time(&self) -> i32 {
        self.started_at.map(|t| t.elapsed().as_secs() as i32).unwrap_or(0)
    }

    pub fn to_result(&self) -> MsgListResult {
        MsgListResult {
            id: self.id,
            ip: self.ip.clone(),
            port: self.port as i32,
            uid: self.uid,
            cid: self.cid,
            conn_count: self.conn_count,
            max_reconn: self.max_reconn,
            user_state: self.state.as_str().to_string(),
            last_error: self.last_error.as_str().to_string(),
            cur_vill: self.cur_vill,
            cur_area: self.cur_area,
            cur_x: self.cur_x,
            cur_y: self.cur_y,
            run_time: self.run_time(),
        }
    }
}

/// 假人注册表
pub struct Registry {
    pub cfg: Config,
    /// id → 假人（BTreeMap 保证 msgType 1 输出顺序稳定，便于前端比对）
    robots: RwLock<BTreeMap<i32, RobotEntry>>,
    /// 下一个可分配的 id
    next_id: AtomicI32,
    /// token 生成器（延迟初始化，私钥缺失时服务仍可启动但注册会失败）
    tokens: RwLock<Option<TokenGen>>,
    /// 共享位置表：id → (vill, area, x, y)
    ///
    /// 每个假人发包时更新自己的坐标，选目标点时读取其他人的坐标。
    /// 用途：
    ///   - `Solitary` 偏好：挑离别人最远的点（真实玩家会特意站到空处，
    ///     方便朋友点自己邀请组队）
    ///   - `Crowded` 偏好：凑向人多的地方
    ///   - 分离力：DNF 允许重叠，但完全重叠看着假，加一点排斥
    positions: RwLock<std::collections::HashMap<i32, (i32, i32, i32, i32)>>,
    /// ★ 模式 B 的插件通道（`Weak` 避免与 `PluginHub` 互相持有 Arc 造成泄漏）
    ///
    /// 由 `main` 在创建 Hub 后 `attach_plugin()` 注入；未注入时
    /// 所有走插件的请求都返回「插件通道未启用」。
    plugin: RwLock<Option<std::sync::Weak<crate::plugin_channel::PluginHub>>>,
}

impl Registry {
    pub fn new(cfg: Config) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            robots: RwLock::new(BTreeMap::new()),
            next_id: AtomicI32::new(0),
            tokens: RwLock::new(None),
            positions: RwLock::new(std::collections::HashMap::new()),
            plugin: RwLock::new(None),
        })
    }

    /// 更新某假人的当前位置（由 client 层发包后调用）
    pub fn set_position(&self, id: i32, vill: i32, area: i32, x: i32, y: i32) {
        self.positions.write().insert(id, (vill, area, x, y));
    }

    /// 移除某假人的位置记录（下线时调用）
    pub fn clear_position(&self, id: i32) {
        self.positions.write().remove(&id);
    }

    /// 取与 `(vill, area)` 同区域的其他假人坐标（排除自己）
    ///
    /// 用于站立偏好的选点：`Solitary` 要避开这些点，`Crowded` 要靠近它们。
    pub fn others_in_area(
        &self,
        self_id: i32,
        vill: i32,
        area: i32,
    ) -> Vec<(i32, i32)> {
        self.positions
            .read()
            .iter()
            .filter(|(id, (v, a, _, _))| **id != self_id && *v == vill && *a == area)
            .map(|(_, (_, _, x, y))| (*x, *y))
            .collect()
    }

    /// 尝试加载私钥；成功返回 true。失败不致命（可先起服务再补密钥）。
    pub fn load_key(&self) -> crate::Result<()> {
        let path = self.cfg.resolved_key_file();
        let tg = TokenGen::from_file(&path)?;
        *self.tokens.write() = Some(tg);
        Ok(())
    }

    pub fn has_key(&self) -> bool {
        self.tokens.read().is_some()
    }

    /// 为 uid 生成 token（用于 importer / 页面预览）
    pub fn make_token(&self, uid: i64) -> crate::Result<String> {
        let guard = self.tokens.read();
        match guard.as_ref() {
            Some(tg) => tg.make(uid),
            None => Err(crate::Error::Token("私钥未加载".into())),
        }
    }

    pub fn count(&self) -> usize {
        self.robots.read().len()
    }

    /// msgType 1：列出全部假人
    pub fn list(&self) -> Vec<MsgListResult> {
        self.robots.read().values().map(|r| r.to_result()).collect()
    }

    /// msgType 2：注册假人
    ///
    /// 超过授权上限时，每个超出项返回 `CREATE_MAX_REACHED` 且 `newid = 0`，
    /// 与原版 protobuf 语义一致（逐项返回状态，不是整体失败）。
    pub fn create(&self, infos: &[MsgCreateUserInfo]) -> Vec<MsgCreateResult> {
        let mut guard = self.robots.write();
        let mut out = Vec::with_capacity(infos.len());
        for info in infos {
            if guard.len() >= self.cfg.max_robots {
                out.push(MsgCreateResult {
                    status: "CREATE_MAX_REACHED".into(),
                    newid: 0,
                });
                continue;
            }
            // 同一 uid 重复注册时，复用已存在的 id（避免管理端重复导入产生幽灵条目）
            if let Some(existing) = guard.values().find(|r| r.uid == info.uid) {
                out.push(MsgCreateResult {
                    status: "CREATE_NO_ERROR".into(),
                    newid: existing.id,
                });
                continue;
            }
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let mut entry = RobotEntry::new(id, info);
            // ★ 新假人的默认路由（plugin_default=false 时保持现状走 LLS）
            entry.via_plugin = self.default_via_plugin();
            guard.insert(id, entry);
            out.push(MsgCreateResult {
                status: "CREATE_NO_ERROR".into(),
                newid: id,
            });
        }
        out
    }

    /// msgType 3：删除假人（先中止任务再删）
    pub fn remove(&self, ids: &[i32]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        ids.iter()
            .map(|id| {
                let ok = match guard.remove(id) {
                    Some(mut r) => {
                        if let Some(h) = r.task_handle.take() {
                            h.abort();
                        }
                        true
                    }
                    None => false,
                };
                MsgIdResult {
                    status: if ok { "REMOVE_NO_ERROR" } else { "REMOVE_ID_WRONG" }.into(),
                }
            })
            .collect()
    }

    /// msgType 4：上线（把状态推到 LOGIN，真正的连接由 `jobs::login_driver` 拉起）
    pub fn login(&self, ids: &[i32]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        ids.iter()
            .map(|id| match guard.get_mut(id) {
                Some(r) => {
                    r.stopped_by_user = false;
                    r.last_error = RobotError::NoneError;
                    if r.state != RobotState::Run {
                        // 重置重连计数：管理端重新上线视为一次全新会话
                        r.conn_count = 0;
                        r.state = RobotState::Login;
                        r.started_at = Some(Instant::now());
                        // 中止旧任务，确保由 driver 重新拉起
                        if let Some(old) = r.task_handle.take() {
                            old.abort();
                        }
                    }
                    MsgIdResult { status: "LOGIN_NO_ERROR".into() }
                }
                None => MsgIdResult { status: "LOGIN_ID_WRONG".into() },
            })
            .collect()
    }

    /// msgType 5：下线（中止连接任务 + 标记停止）
    pub fn logout(&self, ids: &[i32]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        ids.iter()
            .map(|id| match guard.get_mut(id) {
                Some(r) => {
                    r.stopped_by_user = true;
                    r.state = RobotState::Stop;
                    r.started_at = None;
                    if let Some(h) = r.task_handle.take() {
                        h.abort();
                    }
                    MsgIdResult { status: "LOGOUT_NO_ERROR".into() }
                }
                None => MsgIdResult { status: "LOGOUT_ID_WRONG".into() },
            })
            .collect()
    }

    /// msgType 6：移动（更新期望坐标，由 client 发包）
    pub fn move_to(&self, items: &[MsgMoveUserInfo]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        items
            .iter()
            .map(|m| match guard.get_mut(&m.id) {
                Some(r) => {
                    if m.village > 0 {
                        r.cur_vill = m.village;
                    }
                    if m.area > 0 {
                        r.cur_area = m.area;
                    }
                    // 原版 protobuf 无 x/y；管理端会带，带了就更新
                    if m.x != 0 || m.y != 0 {
                        r.cur_x = m.x;
                        r.cur_y = m.y;
                    }
                    r.last_move = Some(Instant::now());
                    MsgIdResult { status: "MOVE_NO_ERROR".into() }
                }
                None => MsgIdResult { status: "MOVE_ID_WRONG".into() },
            })
            .collect()
    }

    /// msgType 7：喊话
    pub fn speak(&self, items: &[MsgPublicMsgUserInfo]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        items
            .iter()
            .map(|s| match guard.get_mut(&s.id) {
                Some(r) => {
                    r.last_speak = Some(Instant::now());
                    MsgIdResult { status: "PUBLIC_MSG_NO_ERROR".into() }
                }
                None => MsgIdResult { status: "PUBLIC_MSG_ID_WRONG".into() },
            })
            .collect()
    }

    /// msgType 8：带摆摊/分解参数的完整上线
    pub fn online(&self, items: &[MsgOnlineUserInfo]) -> Vec<MsgIdResult> {
        let mut guard = self.robots.write();
        items
            .iter()
            .map(|o| match guard.get_mut(&o.id) {
                Some(r) => {
                    r.store_open = o.store_open != 0 && o.dis_open == 0;
                    r.store_title = o.store_title.clone();
                    r.dis_open = o.dis_open != 0;
                    r.dis_cost = o.dis_cost;
                    // ★ 修 bug：`area = 0` 是**合法值**（城镇街道/入口区），
                    // 旧代码用 `> 0` 判断会把 area=0 当作"未设置"跳过，
                    // 导致配置 area=0 的假人永远停留在服务端默认的 gate area
                    // （= 赛丽亚房间，m_areaType==1，进人不广播 → 玩家看不到）。
                    // 正确语义：只要给了城镇（vill>0）就接受配套的 area（含 0）。
                    if o.birth_vill > 0 {
                        r.cur_vill = o.birth_vill;
                        // area 允许 0；仅当调用方显式传负数时才保留原值
                        if o.birth_area >= 0 {
                            r.cur_area = o.birth_area;
                        }
                    }
                    r.stopped_by_user = false;
                    r.last_error = RobotError::NoneError;
                    if r.state != RobotState::Run {
                        r.state = RobotState::Login;
                        r.started_at = Some(Instant::now());
                    }
                    MsgIdResult { status: "ONLINE_NO_ERROR".into() }
                }
                None => MsgIdResult { status: "ONLINE_NO_ERROR".into() },
            })
            .collect()
    }

    /// 由 client 层回写运行状态（连接成功 / 失败 / 掉线）
    pub fn set_state(&self, id: i32, state: RobotState, err: RobotError) {
        if let Some(r) = self.robots.write().get_mut(&id) {
            r.state = state;
            r.last_error = err;
            if state == RobotState::Stop {
                r.started_at = None;
            }
        }
    }

    /// 插件通道回报「该假人已由服务端成功创建」时的状态回写
    ///
    /// ★ 与 `set_state` 分开的原因：走插件通道的假人**没有我们自己的
    ///   tokio 连接任务**（假人是游戏服内部生成的），所以不能走
    ///   `client.rs` 那套 Login→Run 的状态机，否则会误判为掉线并重连，
    ///   反而把服务端创建的会话冲掉。
    ///
    /// 这里只把状态标成 Run 并清掉错误，不登记 task_handle。
    pub fn set_state_by_plugin_ok(&self, id: i32) {
        if let Some(r) = self.robots.write().get_mut(&id) {
            r.state = RobotState::Run;
            r.last_error = RobotError::NoneError;
            r.stopped_by_user = false;
            if r.started_at.is_none() {
                r.started_at = Some(Instant::now());
            }
        }
    }

    /// 登记一个假人的连接任务句柄（下线时用于中止）
    ///
    /// 每个假人对应一个 tokio 任务；重复 login 时先中止旧任务再起新的，
    /// 避免"同一个人被登录两次"造成的服务端状态错乱。
    pub fn register_task(&self, id: i32, handle: tokio::task::JoinHandle<()>) {
        let mut guard = self.robots.write();
        if let Some(r) = guard.get_mut(&id) {
            if let Some(old) = r.task_handle.take() {
                old.abort();
            }
            r.task_handle = Some(handle);
        }
    }

    /// 中止一个假人的连接任务
    pub fn abort_task(&self, id: i32) {
        let mut guard = self.robots.write();
        if let Some(r) = guard.get_mut(&id) {
            if let Some(h) = r.task_handle.take() {
                h.abort();
            }
        }
    }

    /// 中止全部连接任务（服务退出时）
    pub fn abort_all_tasks(&self) {
        let mut guard = self.robots.write();
        for r in guard.values_mut() {
            if let Some(h) = r.task_handle.take() {
                h.abort();
            }
        }
    }

    /// 有哪些 id 需要启动连接任务
    ///
    /// 判据：处于 `LOGIN` 状态、未被用户停止、且没有活跃任务句柄。
    ///
    /// 只认 `LOGIN`（不认 `INIT`）：`INIT` 表示"已断线、等待重连"，
    /// 这类假人由 `run_robot` 自己的循环负责重连，**不应被驱动器重复拉起**，
    /// 否则会出现两条任务同时抢同一个假人的连接。
    pub fn ids_needing_task(&self) -> Vec<i32> {
        self.robots
            .read()
            .values()
            .filter(|r| {
                r.state == RobotState::Login
                    && !r.stopped_by_user
                    && r.task_handle.is_none()
                    // ★ 模式 B 的假人由插件创建，不该被 LLS 驱动器拉起
                    && !r.via_plugin
            })
            .map(|r| r.id)
            .collect()
    }

    /// ★ 模式 B：待下发给插件的假人 id 列表
    ///
    /// 与 `ids_needing_task` 互斥 —— 同一个假人只走一条路。
    ///
    /// ★★ 冷却：距上次下发不足 `PUSH_COOLDOWN` 的不再重复下发 ★★
    ///   否则会出现「驱动器推一帧 + msgType 11 push=true 又推一帧」，
    ///   插件若不做幂等就会创建出两个假人（实测确实收到 2 帧）。
    pub fn pending_plugin_ids(&self) -> Vec<i32> {
        self.robots
            .read()
            .values()
            .filter(|r| {
                r.via_plugin
                    && r.state == RobotState::Login
                    && !r.stopped_by_user
                    && !Self::in_plugin_cooldown(r)
            })
            .map(|r| r.id)
            .collect()
    }

    /// 模式 B 的下发冷却窗口
    const PUSH_COOLDOWN: Duration = Duration::from_secs(20);

    fn in_plugin_cooldown(r: &RobotEntry) -> bool {
        match r.last_plugin_push {
            Some(t) => t.elapsed() < Self::PUSH_COOLDOWN,
            None => false,
        }
    }

    /// 记录「已向插件下发过」—— 供冷却判定
    pub fn note_plugin_push(&self, ids: &[i32]) {
        let now = Instant::now();
        let mut g = self.robots.write();
        for id in ids {
            if let Some(r) = g.get_mut(id) {
                r.last_plugin_push = Some(now);
            }
        }
    }

    /// 清除下发记录（下线/改回模式 A 时用，保证下次能立刻重推）
    pub fn reset_plugin_push(&self, ids: &[i32]) {
        let mut g = self.robots.write();
        for id in ids {
            if let Some(r) = g.get_mut(id) {
                r.last_plugin_push = None;
            }
        }
    }

    /// 设置/清除某假人的「走插件通道」标记
    pub fn set_via_plugin(&self, id: i32, on: bool) {
        if let Some(r) = self.robots.write().get_mut(&id) {
            r.via_plugin = on;
        }
    }

    /// ★ msgType 12：列出每个假人的路由
    pub fn routes(&self) -> Vec<crate::proto::RobotRoute> {
        self.robots
            .read()
            .values()
            .map(|r| crate::proto::RobotRoute { id: r.id, via_plugin: r.via_plugin })
            .collect()
    }

    /// 批量设置标记，返回实际生效的 id
    pub fn mark_via_plugin(&self, ids: &[i32], on: bool) -> Vec<i32> {
        let mut g = self.robots.write();
        let mut done = Vec::new();
        for id in ids {
            if let Some(r) = g.get_mut(id) {
                r.via_plugin = on;
                // 从 LLS 路切到插件路时，中止可能已在跑的连接任务，
                // 否则会出现「我们模拟的会话」和「插件创建的会话」同时存在
                if on {
                    if let Some(h) = r.task_handle.take() {
                        h.abort();
                    }
                    r.state = RobotState::Login;
                    // ★ 显式切换路由 = 管理员意图，应当立刻下发，
                    //   不能被上一轮的冷却窗口挡住（否则最长要等 20 秒）
                    r.last_plugin_push = None;
                } else {
                    r.last_plugin_push = None;
                }
                done.push(*id);
            }
        }
        done
    }

    /// 全局默认路由：新注册的假人是否默认走插件
    pub fn default_via_plugin(&self) -> bool {
        self.cfg.plugin_enabled && self.cfg.plugin_default
    }

    /// ★ 注入插件通道句柄（`main` 创建 Hub 后调用）
    pub fn attach_plugin(&self, hub: &Arc<crate::plugin_channel::PluginHub>) {
        *self.plugin.write() = Some(Arc::downgrade(hub));
    }

    /// 插件通道是否已接入（无 Hub 或未接入都返回 false）
    pub fn plugin_connected(&self) -> bool {
        self.plugin
            .read()
            .as_ref()
            .and_then(|w| w.upgrade())
            .map(|h| h.is_connected())
            .unwrap_or(false)
    }

    /// 取 Hub 的强引用（tcp_control 把插件连接移交进来时用）
    pub fn plugin_hub_arc(&self) -> Option<Arc<crate::plugin_channel::PluginHub>> {
        self.plugin.read().as_ref().and_then(|w| w.upgrade())
    }

    /// 已接入的插件连接数
    pub fn plugin_count(&self) -> usize {
        self.plugin
            .read()
            .as_ref()
            .and_then(|w| w.upgrade())
            .map(|h| h.count())
            .unwrap_or(0)
    }

    /// 立即把指定假人下发给插件（msgType 11 的 `push` 动作用）
    pub fn plugin_push(&self, ids: &[i32]) -> crate::Result<usize> {
        let hub = self
            .plugin
            .read()
            .as_ref()
            .and_then(|w| w.upgrade())
            .ok_or_else(|| {
                crate::Error::Protocol("插件通道未启用（plugin_enabled=false）".into())
            })?;
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(u) = self.plugin_userinfo(*id) {
                items.push(u);
            }
        }
        if items.is_empty() {
            return Ok(0);
        }
        let n = hub.dispatch_online(&self.cfg.key, &items)?;
        if n > 0 {
            let pushed: Vec<i32> = items.iter().map(|u| u.id).collect();
            // ★ 先记冷却，再改状态 —— 否则驱动器会在同一轮里重复下发
            self.note_plugin_push(&pushed);
            for id in &pushed {
                self.set_state_by_plugin_ok(*id);
            }
        }
        Ok(n)
    }

    pub fn bump_conn(&self, id: i32) {
        if let Some(r) = self.robots.write().get_mut(&id) {
            r.conn_count += 1;
        }
    }

    /// 当前连接次数（用于 max_reconn 判定）
    pub fn list_conn_count(&self, id: i32) -> i32 {
        self.robots.read().get(&id).map(|r| r.conn_count).unwrap_or(0)
    }

    /// 需要行为调度的假人（在线中）
    pub fn running_ids(&self) -> Vec<i32> {
        self.robots
            .read()
            .values()
            .filter(|r| r.state == RobotState::Run)
            .map(|r| r.id)
            .collect()
    }

    /// 按角色 UID 反查服务内 ID
    pub fn find_id_by_uid(&self, uid: i32) -> Option<i32> {
        self.robots
            .read()
            .values()
            .find(|r| r.uid == uid)
            .map(|r| r.id)
    }

    /// 取一份快照（避免持锁跨 await）
    pub fn snapshot(&self, id: i32) -> Option<RobotSnapshot> {
        self.robots.read().get(&id).map(|r| RobotSnapshot {
            id: r.id,
            uid: r.uid,
            cid: r.cid,
            port: r.port,
            token: r.token.clone(),
            cur_vill: r.cur_vill,
            cur_area: r.cur_area,
            cur_x: r.cur_x,
            cur_y: r.cur_y,
            max_reconn: r.max_reconn,
            re_delay: r.re_delay,
            stopped_by_user: r.stopped_by_user,
            store_open: r.store_open,
            store_title: r.store_title.clone(),
            dis_open: r.dis_open,
            dis_cost: r.dis_cost,
            via_plugin: r.via_plugin,
        })
    }

    /// ★ 模式 B：把假人打包成插件指令项 `MsgOnLineUserInfo`
    ///
    /// 字段号与语义取自 exe 内嵌 descriptor（笔记 §19.5.6）。
    /// `storeInfo` 这里留空 —— 商品由 `stall_config.json` 那套 DB 写入流程
    /// 负责（插件按 `index` 槽位回查背包，与我们走的是同一份数据）。
    pub fn plugin_userinfo(&self, id: i32) -> Option<crate::proto::MsgOnlineUserInfo> {
        let s = self.snapshot(id)?;
        Some(crate::proto::MsgOnlineUserInfo {
            id: s.id,
            ip: "0.0.0.0".into(),
            port: s.port as i32,
            delay: 100,
            token: s.token.clone(),
            uid: s.uid,
            cid: s.cid,
            max_reconn: s.max_reconn,
            re_delay: s.re_delay,
            birth_vill: s.cur_vill,
            birth_area: s.cur_area,
            birth_x: s.cur_x,
            birth_y: s.cur_y,
            dis_open: s.dis_open as i32,
            dis_cost: s.dis_cost,
            store_open: s.store_open as i32,
            store_title: s.store_title.clone(),
            store_info: vec![],
        })
    }

    /// 所有需要上线的假人 id
    pub fn pending_login_ids(&self) -> Vec<i32> {
        self.robots
            .read()
            .values()
            .filter(|r| r.state == RobotState::Login && !r.stopped_by_user)
            .map(|r| r.id)
            .collect()
    }

    pub fn all_ids(&self) -> Vec<i32> {
        self.robots.read().keys().copied().collect()
    }
}

/// 无锁快照，供 client 任务使用
#[derive(Debug, Clone)]
pub struct RobotSnapshot {
    pub id: i32,
    pub uid: i32,
    pub cid: i32,
    pub port: u16,
    pub token: String,
    pub cur_vill: i32,
    pub cur_area: i32,
    pub cur_x: i32,
    pub cur_y: i32,
    pub max_reconn: i32,
    pub re_delay: i32,
    pub stopped_by_user: bool,
    pub store_open: bool,
    pub store_title: String,
    pub dis_open: bool,
    pub dis_cost: i32,
    /// ★ 该假人走「插件通道」（true = 由游戏服内部创建，本服务不模拟 LLS）
    ///
    /// 行为调度器据此跳过走路/喊话等 LLS 动作 —— 那些包只有走 `client.rs`
    /// 的假人才能发；给插件通道的假人发只会写进没人消费的状态。
    pub via_plugin: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(uid: i32) -> MsgCreateUserInfo {
        MsgCreateUserInfo {
            id: 0,
            ip: "0.0.0.0".into(),
            port: 10011,
            delay: 100,
            token: "T".into(),
            uid,
            cid: 0,
            max_reconn: 20,
            re_delay: 5,
            birth_vill: 2,
            birth_area: 1,
            birth_x: 300,
            birth_y: 150,
        }
    }

    fn reg(max: usize) -> Arc<Registry> {
        let mut cfg = Config::default();
        cfg.max_robots = max;
        Registry::new(cfg)
    }

    #[test]
    fn create_assigns_sequential_ids_from_zero() {
        let r = reg(10);
        let res = r.create(&[info(21), info(22), info(23)]);
        assert_eq!(res.iter().map(|x| x.newid).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert!(res.iter().all(|x| x.status == "CREATE_NO_ERROR"));
        assert_eq!(r.count(), 3);
    }

    #[test]
    fn create_respects_max_and_reports_max_reached() {
        let r = reg(2);
        let res = r.create(&[info(21), info(22), info(23)]);
        assert_eq!(res[2].status, "CREATE_MAX_REACHED");
        assert_eq!(res[2].newid, 0);
        assert_eq!(r.count(), 2);
    }

    #[test]
    fn duplicate_uid_reuses_id() {
        let r = reg(10);
        let a = r.create(&[info(21)]);
        let b = r.create(&[info(21)]);
        assert_eq!(a[0].newid, b[0].newid, "同 uid 重复注册应复用 id");
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn login_sets_state_and_runtime() {
        let r = reg(10);
        r.create(&[info(21)]);
        r.login(&[0]);
        let l = r.list();
        assert_eq!(l[0].user_state, "LOGIN");
        assert_eq!(l[0].run_time, 0);
    }

    #[test]
    fn logout_clears_runtime_and_marks_stopped() {
        let r = reg(10);
        r.create(&[info(21)]);
        r.login(&[0]);
        r.logout(&[0]);
        let l = r.list();
        assert_eq!(l[0].user_state, "STOP");
        assert!(r.snapshot(0).unwrap().stopped_by_user);
    }

    #[test]
    fn wrong_id_reports_business_error() {
        let r = reg(10);
        assert_eq!(r.login(&[99])[0].status, "LOGIN_ID_WRONG");
        assert_eq!(r.logout(&[99])[0].status, "LOGOUT_ID_WRONG");
        assert_eq!(r.remove(&[99])[0].status, "REMOVE_ID_WRONG");
        assert_eq!(r.move_to(&[MsgMoveUserInfo {
            id: 99, village: 1, area: 1, r#type: 5, speed: 100, x: 0, y: 0
        }])[0].status, "MOVE_ID_WRONG");
        assert_eq!(r.speak(&[MsgPublicMsgUserInfo { id: 99, msg: "hi".into() }])[0].status, "PUBLIC_MSG_ID_WRONG");
    }

    #[test]
    fn move_updates_position_when_coords_given() {
        let r = reg(10);
        r.create(&[info(21)]);
        r.move_to(&[MsgMoveUserInfo {
            id: 0, village: 3, area: 2, r#type: 5, speed: 100, x: 416, y: 167,
        }]);
        let l = r.list();
        assert_eq!((l[0].cur_vill, l[0].cur_area), (3, 2));
        assert_eq!((l[0].cur_x, l[0].cur_y), (416, 167));
    }

    #[test]
    fn move_keeps_position_when_coords_absent() {
        // 原版 protobuf 不带 x/y，此时不应把坐标清零
        let r = reg(10);
        r.create(&[info(21)]);
        r.move_to(&[MsgMoveUserInfo { id: 0, village: 0, area: 0, r#type: 5, speed: 100, x: 0, y: 0 }]);
        let l = r.list();
        assert_eq!((l[0].cur_x, l[0].cur_y), (300, 150));
    }

    #[test]
    fn online_enables_store_but_decompose_wins() {
        let r = reg(10);
        r.create(&[info(21)]);
        r.online(&[MsgOnlineUserInfo {
            id: 0, ip: String::new(), port: 0, delay: 0, token: String::new(),
            uid: 21, cid: 0, max_reconn: 0, re_delay: 0,
            birth_vill: 2, birth_area: 1, birth_x: 0, birth_y: 0,
            dis_open: 0, dis_cost: 0, store_open: 1, store_title: "收装备".into(),
            store_info: vec![],
        }]);
        let s = r.snapshot(0).unwrap();
        assert!(s.store_open, "storeOpen=1 应开启摆摊");
        assert_eq!(s.store_title, "收装备");

        // 分解优先：两者同时开时摆摊关闭（原版 DecStore 语义）
        r.online(&[MsgOnlineUserInfo {
            id: 0, ip: String::new(), port: 0, delay: 0, token: String::new(),
            uid: 21, cid: 0, max_reconn: 0, re_delay: 0,
            birth_vill: 2, birth_area: 1, birth_x: 0, birth_y: 0,
            dis_open: 1, dis_cost: 500, store_open: 1, store_title: "收装备".into(),
            store_info: vec![],
        }]);
        let s = r.snapshot(0).unwrap();
        assert!(!s.store_open, "分解开启时摆摊应关闭");
        assert!(s.dis_open);
        assert_eq!(s.dis_cost, 500);
    }

    #[test]
    fn remove_deletes_entry() {
        let r = reg(10);
        r.create(&[info(21)]);
        assert_eq!(r.remove(&[0])[0].status, "REMOVE_NO_ERROR");
        assert_eq!(r.count(), 0);
    }

    /// ★ 模式 A / 模式 B 必须互斥：同一个假人不能既被 LLS 驱动器
    ///   又被插件驱动器捞到，否则会「我们模拟的会话」和
    ///   「插件创建的会话」同时存在
    #[test]
    fn plugin_route_is_exclusive_with_lls_task() {
        let r = reg(10);
        r.create(&[info(21), info(22)]);
        // 都置为待上线
        r.login(&[0, 1]);

        // 默认都走模式 A
        assert_eq!(r.ids_needing_task().len(), 2);
        assert_eq!(r.pending_plugin_ids().len(), 0);

        // 把 id=0 切到模式 B
        r.mark_via_plugin(&[0], true);
        assert_eq!(r.ids_needing_task(), vec![1], "模式 B 的不应再被 LLS 驱动器捞");
        assert_eq!(r.pending_plugin_ids(), vec![0]);

        // 切回来
        r.mark_via_plugin(&[0], false);
        assert!(r.ids_needing_task().contains(&0));
        assert!(r.pending_plugin_ids().is_empty());
    }

    /// ★ 冷却：刚下发过的假人不应被重复下发
    ///
    /// 回归用例 —— 之前驱动器自己调 `hub.dispatch_online()` 而漏记冷却，
    /// 与 `msgType 11 push=true` 叠加后同一假人被下发两次，
    /// 插件不做幂等就会创建出两个假人。
    #[test]
    fn plugin_push_cooldown_suppresses_duplicate() {
        let r = reg(10);
        r.create(&[info(21)]);
        r.mark_via_plugin(&[0], true);
        assert_eq!(r.pending_plugin_ids(), vec![0], "刚切换路由应立即可下发");

        // 模拟一次成功下发
        r.note_plugin_push(&[0]);
        r.set_state_by_plugin_ok(0);
        assert!(
            r.pending_plugin_ids().is_empty(),
            "冷却窗口内不应重复下发（否则会创建出两个假人）"
        );

        // 显式再次切换路由 = 管理员意图，应清掉冷却立刻可重发
        r.mark_via_plugin(&[0], true);
        assert_eq!(r.pending_plugin_ids(), vec![0], "显式切换应绕过冷却");
    }

    /// 切到模式 B 时若已有 LLS 连接任务，必须中止它
    #[test]
    fn switching_to_plugin_aborts_lls_task() {
        let r = reg(10);
        r.create(&[info(21)]);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let handle = rt.spawn(async {
            // 一个长任务，模拟正在跑的 LLS 连接循环
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
        r.register_task(0, handle);
        // 已登记任务的假人不该被驱动器重复拉起
        assert!(!r.ids_needing_task().contains(&0));

        // 切到模式 B：任务句柄必须被 take + abort
        r.mark_via_plugin(&[0], true);
        assert!(r.pending_plugin_ids().contains(&0));
        // 再切回模式 A：因为旧任务已被中止、句柄已清空，
        // 所以此时它应当重新变成「需要拉起任务」——
        // 反过来说，若 mark 时没 abort，句柄仍在，就不会出现在这里。
        r.mark_via_plugin(&[0], false);
        r.set_state(0, RobotState::Login, RobotError::NoneError);
        assert!(
            r.ids_needing_task().contains(&0),
            "切回模式 A 时应可重新拉起任务（说明 LLS 句柄已被释放）"
        );
    }

    #[test]
    fn list_is_ordered_by_id() {
        let r = reg(10);
        r.create(&[info(21), info(22), info(23)]);
        let ids: Vec<i32> = r.list().iter().map(|x| x.id).collect();
        assert_eq!(ids, vec![0, 1, 2]);
    }

    #[test]
    fn pending_login_excludes_stopped() {
        let r = reg(10);
        r.create(&[info(21), info(22)]);
        r.login(&[0, 1]);
        r.logout(&[1]);
        assert_eq!(r.pending_login_ids(), vec![0]);
    }
}
