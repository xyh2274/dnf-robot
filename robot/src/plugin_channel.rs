//! 插件通道 —— 让游戏服【自己】造假人（复刻 Windows 那套的核心机制）
//!
//! # 拓扑（详见 docs/假人开发笔记.md §19.5）
//!
//! ```text
//! [C# 管理端 / gmweb]
//!        │ 3100 HTTP / 3101 TCP        ← 现有，不动
//!        v
//!   [dnf-robot] ──── 本模块 ──── 3103 ────> [libantisvrinline.so]
//!        ▲                                        │ dlopen
//!        └────── MsgOnLineRespond ────────────────┤
//!                                                 v
//!                                          [df_game_r 内部]
//!                                     直接创建假人会话/选角/进图/摆摊
//! ```
//!
//! # 与「模拟客户端」路径的本质区别
//!
//! | | 模式 A：`client.rs`（现有） | 模式 B：本模块（插件通道） |
//! |---|---|---|
//! | 假人由谁创建 | 我们从外部连 10011 冒充客户端 | 游戏服内部自己创建 |
//! | 登录/选角/进图 | 自己发 sub=1/4/38，逐步逆向 | 插件代做，无需发包 |
//! | 摆摊 | 自己发 sub=88 → 等回复 → sub=90 | `storeOpen/storeTitle/storeInfo` 随指令下发 |
//! | 背包 | 必须自己往 DB blob 写商品（且长度必须 15189） | 插件按 `index` 槽位自己处理 |
//! | 已知卡点 | 进图后收不到服务端推送 → 无法确认建店 | 不存在（不走 LLS） |
//!
//! # 协议
//!
//! 帧：`00 08 00 <len_lo> <len_hi> <MsgOnLineRequest 的 protobuf>`
//! （与原版 `RobotHttp.cs::GetLongCode` 逐字节同构，见 `plugin_proto`）
//!
//! # 连接方向
//!
//! ★ 与直觉相反：**插件是 connect 方，本模块是 listen 方**。
//!   插件在 `df_game_r` 启动时 `dlopen` 加载，读
//!   `useronline-<频道端口>.cfg` 的 `RobotIP`/`RobotPort` 后主动连过来。
//!   所以本模块只需 accept 并登记，不主动外连。
//!
//! # 部署前提（本机已核实）
//!
//! - `df_game_r` 已被 `df_game_r_patch.exe` 打过补丁（会 `dlopen libantisvrinline.so`）
//! - `/home/dxf/game/useronline-10011.cfg` 存在，`Init success!` 已写入日志
//! - `libprotobuf.so.14` 就位
//! - ★ 需把该 cfg 的 `RobotPort` 从 3101 改成本模块的 3103，并重启游戏服
//!   （插件 Init 时连接失败后不再重试，所以「先起 dnf-robot，再重启游戏服」）

use crate::plugin_proto::{decode_respond, encode_request, unwrap_frame, wrap_frame, PluginResult};
use crate::robot::Registry;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// 一条已接入的插件连接
///
/// ★★ 读写必须用**两个独立 fd**（`try_clone`）★★
///
/// 插件平时几乎不发包，读线程会长时间阻塞在 `read` 上。
/// 如果读线程和下发路径共用一个 `Mutex<TcpStream>`，
/// 读线程持锁阻塞 → `send_raw` 拿不到锁 → **下发永久卡死**
/// （实测：测试二进制挂 14 分钟不退出）。
///
/// `TcpStream::try_clone` 复制的是同一个 socket 的文件描述符副本，
/// 两者可独立阻塞，互不干扰。
struct PluginConn {
    id: u64,
    peer: String,
    /// 只用于**写**（下发指令）
    sink: Arc<Mutex<TcpStream>>,
}

/// 插件连接中心
///
/// 生命周期：插件 connect → 本模块 accept → 登记 → 双向：
///   - 出向：`broadcast()` 把 `MsgOnLineRequest` 写给所有插件
///   - 入向：每连接一个读线程，收 `MsgOnLineRespond` 打日志
pub struct PluginHub {
    conns: Mutex<Vec<PluginConn>>,
    next_id: AtomicU64,
    stop: Arc<AtomicBool>,
    /// 注册表（用于把插件回报的状态写回假人）
    reg: Arc<Registry>,
}

impl PluginHub {
    pub fn new(reg: Arc<Registry>, stop: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            conns: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            stop,
            reg,
        })
    }

    /// 当前在线插件数
    pub fn count(&self) -> usize {
        self.conns.lock().map(|v| v.len()).unwrap_or(0)
    }

    pub fn is_connected(&self) -> bool {
        self.count() > 0
    }

    /// 把一帧原始字节写给所有插件连接，返回成功条数
    fn send_raw(&self, frame: &[u8]) -> usize {
        let mut ok = 0usize;
        // 先快照，避免持锁做阻塞 IO
        let snapshot: Vec<(u64, Arc<Mutex<TcpStream>>)> = self
            .conns
            .lock()
            .map(|v| v.iter().map(|c| (c.id, Arc::clone(&c.sink))).collect())
            .unwrap_or_default();
        for (id, s) in snapshot {
            match s.lock() {
                Ok(mut g) => {
                    if g.write_all(frame).is_ok() && g.flush().is_ok() {
                        ok += 1;
                    } else {
                        log::warn!("插件 #{id} 写入失败，摘除");
                        self.drop_conn(id);
                    }
                }
                Err(_) => self.drop_conn(id),
            }
        }
        ok
    }

    /// 下发「上线 + 摆摊」指令（`MsgOnLineRequest`）
    ///
    /// ★ 这就是 Windows 那套里 C# 管理端做的事，只不过我们现在直接对接插件。
    pub fn dispatch_online(
        &self,
        key: &str,
        items: &[crate::proto::MsgOnlineUserInfo],
    ) -> crate::Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        if !self.is_connected() {
            return Err(crate::Error::Protocol(
                "插件通道未接入（检查 useronline-*.cfg 的 RobotIP/RobotPort 与本模块端口是否一致，\
                 以及游戏服是否在 dnf-robot 启动之后重启过）"
                    .into(),
            ));
        }
        let payload = encode_request(key, items);
        let frame = wrap_frame(&payload);
        log::info!(
            "→ 插件下发 MsgOnLineRequest：{} 个假人，帧 {} 字节",
            items.len(),
            frame.len()
        );
        log::debug!("→ 帧 hex: {}", hex::encode_upper(&frame));
        Ok(self.send_raw(&frame))
    }

    fn drop_conn(&self, id: u64) {
        if let Ok(mut v) = self.conns.lock() {
            v.retain(|c| c.id != id);
        }
    }

    /// ★ 接手一条已建立的插件连接（来自 3101 的探测分流）
    ///
    /// 原版链路里管理端与插件连**同一个端口**，由服务端中转。
    /// `tcp_control` 用"1.5 秒无首包"判别出插件后移交到这里，
    /// 与 `serve()` 的 accept 路径共用同一个登记/读循环。
    pub fn serve_plugin_stream(self: Arc<Self>, stream: TcpStream) -> crate::Result<()> {
        let peer = stream
            .peer_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| "unknown".into());
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        log::info!("插件 #{id} 接入（来自 3101 分流）: {peer}");
        self.handle_conn(id, stream, peer);
        Ok(())
    }

    /// 监听插件端口并接收接入
    ///
    /// 与 `tcp_control` 同构：非阻塞 accept + 每连接一线程（插件通常只有 1~2 条，
    /// 开销可忽略）。★ 模式 B 的插件是惰性连接（见模块头注释），
    /// 所以这个端口平时等不到连接 —— 真正的接入点在 3101 的分流。
    pub fn serve(self: Arc<Self>, port: u16) -> crate::Result<()> {
        let addr = format!("0.0.0.0:{port}");
        let listener = TcpListener::bind(&addr)
            .map_err(|e| crate::Error::Config(format!("插件端口监听 {addr} 失败: {e}")))?;
        listener
            .set_nonblocking(true)
            .map_err(crate::Error::Io)?;
        log::info!("PluginChannel listening on {addr}（等待游戏服插件接入）");

        while !self.stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, peer)) => {
                    let _ = stream.set_nonblocking(false);
                    let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                    log::info!("插件 #{id} 接入: {peer}");
                    let hub = Arc::clone(&self);
                    std::thread::spawn(move || hub.handle_conn(id, stream, peer.to_string()));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => {
                    log::warn!("插件 accept 失败: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
        }
        log::info!("插件通道退出");
        Ok(())
    }

    /// 单条插件连接：登记 + 读回包
    fn handle_conn(self: Arc<Self>, id: u64, stream: TcpStream, peer: String) {
        // ★ 读写分离：读线程长时间阻塞，绝不能占住下发用的那把锁
        //   （实测共用一把 Mutex 时，下发永久卡死，测试挂 14 分钟）
        let writer = match stream.try_clone() {
            Ok(w) => w,
            Err(e) => {
                log::warn!("插件 #{id} try_clone 失败: {e}");
                return;
            }
        };
        let sink = Arc::new(Mutex::new(writer));
        // 读侧用**短超时轮询**而不是长超时：
        // 否则 `systemctl stop` 要等到超时才能退出
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));

        if let Ok(mut v) = self.conns.lock() {
            v.push(PluginConn {
                id,
                peer: peer.clone(),
                sink,
            });
        }
        log::info!("插件 #{id} ({peer}) 已登记，当前接入数 {}", self.count());

        // 读循环：收 MsgOnLineRespond
        let mut acc: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        let mut stream = stream;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let n = match stream.read(&mut buf) {
                Ok(n) => n,
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    log::debug!("插件 #{id} 读错误: {e}");
                    break;
                }
            };
            if n == 0 {
                log::info!("插件 #{id} ({peer}) 断开");
                break;
            }
            acc.extend_from_slice(&buf[..n]);
            loop {
                match unwrap_frame(&acc) {
                    Some((payload, used)) if used > 0 => {
                        acc.drain(0..used);
                        // ★ 收到的可能是两种消息：
                        //   - MsgOnLineRespond（我们下发指令后的回报）
                        //   - MsgOnLineRequest（插件主动发来的查询/创建请求）
                        // 反汇编证实插件会 connect 后主动 send（3440: socket+connect，
                        // 4d2b: SerializeToArray 后调用它），所以两种都要处理。
                        let (key, users) = crate::plugin_proto::decode_request(&payload);
                        if !users.is_empty() {
                            log::info!(
                                "插件 #{id} 发来 MsgOnLineRequest：key={}... {} 个假人 {}",
                                &key[..key.len().min(8)],
                                users.len(),
                                users.iter()
                                    .map(|u| format!("uid={}", u.uid))
                                    .collect::<Vec<_>>()
                                    .join(",")
                            );
                            self.on_plugin_request(id, &key, users);
                        } else {
                            self.on_respond(id, &payload);
                        }
                    }
                    _ => break,
                }
            }
            if acc.len() > 4 * 1024 * 1024 {
                log::warn!("插件 #{id} 缓冲超限，丢弃");
                acc.clear();
            }
        }
        self.drop_conn(id);
    }

    /// ★ 处理插件主动发来的请求（`MsgOnLineRequest`）
    ///
    /// 反汇编证实（3440: socket+connect；4d2b: SerializeToArray 后调用它）：
    /// 插件是 **connect 后主动 send** 的一方 —— 游戏服调它的
    /// `GetAntiBotInterfaceAll` 时，它会连 `RobotIP:RobotPort` 发请求。
    ///
    /// 所以模式 B 的正确语义是：**我们是服务端，等插件来问**。
    /// 收到请求后，把待上线假人编成 `MsgOnLineRespond` 回给它
    /// （status=ONLINE_NO_ERROR 表示"同意创建"）。
    fn on_plugin_request(
        &self,
        id: u64,
        key: &str,
        users: Vec<crate::proto::MsgOnlineUserInfo>,
    ) {
        // 校验通讯密钥（与 3101/3100 面一致）
        if key != self.reg.cfg.key {
            log::warn!("插件 #{id} 请求密钥不匹配，忽略");
            return;
        }
        // 回 ONLINE_NO_ERROR：告诉插件"这些假人批准创建"
        let reply: Vec<PluginResult> = users
            .iter()
            .map(|u| PluginResult { id: u.id, status: crate::plugin_proto::ONLINE_NO_ERROR })
            .collect();
        let frame = wrap_frame(&crate::plugin_proto::encode_respond(&reply));
        log::info!("→ 回复插件 #{id}：{} 个假人批准创建", reply.len());
        self.send_raw(&frame);
    }

    /// 处理插件回包（`MsgOnLineRespond`）
    fn on_respond(&self, id: u64, payload: &[u8]) {
        let results: Vec<PluginResult> = decode_respond(payload);
        if results.is_empty() {
            log::debug!("插件 #{id} 回包无法解析（{} 字节）: {}",
                payload.len(), hex::encode_upper(payload));
            return;
        }
        for r in &results {
            log::info!(
                "插件 #{id} 回报 id={} status={} ({})",
                r.id,
                r.status,
                if r.status == crate::plugin_proto::ONLINE_NO_ERROR {
                    "ONLINE_NO_ERROR"
                } else {
                    "ONLINE_MAX_REACHED"
                }
            );
            // 状态回写注册表（id 是管理端分配的假人 id）
            if r.status == crate::plugin_proto::ONLINE_NO_ERROR {
                self.reg.set_state_by_plugin_ok(r.id);
            }
        }
    }
}

/// 供 `Weak` 引用场景（主程序持有 Hub，其它模块只观察存活）
pub type HubRef = Weak<PluginHub>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_starts_empty() {
        let reg = Registry::new(crate::config::Config::default());
        let hub = PluginHub::new(reg, Arc::new(AtomicBool::new(false)));
        assert_eq!(hub.count(), 0);
        assert!(!hub.is_connected());
    }

    #[test]
    fn dispatch_without_plugin_errors() {
        let reg = Registry::new(crate::config::Config::default());
        let hub = PluginHub::new(reg, Arc::new(AtomicBool::new(false)));
        let items = vec![crate::proto::MsgOnlineUserInfo {
            id: 1,
            uid: 7,
            store_open: 1,
            store_title: "结晶专营".into(),
            ..Default::default()
        }];
        let e = hub.dispatch_online("KEY", &items).unwrap_err();
        assert!(format!("{e}").contains("插件通道未接入"));
    }

    /// 端到端：本地起 Hub，模拟一条插件连接，验证帧能原样送达且可被解回
    #[test]
    fn frame_reaches_connected_plugin() {
        let reg = Registry::new(crate::config::Config::default());
        let stop = Arc::new(AtomicBool::new(false));
        let hub = PluginHub::new(Arc::clone(&reg), Arc::clone(&stop));

        // 找一个空闲端口
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let h = Arc::clone(&hub);
        std::thread::spawn(move || {
            let _ = h.serve(port);
        });
        std::thread::sleep(std::time::Duration::from_millis(300));

        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // 等登记完成
        for _ in 0..20 {
            if hub.is_connected() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(hub.is_connected(), "插件连接未被登记");

        let items = vec![crate::proto::MsgOnlineUserInfo {
            id: 3,
            uid: 7,
            port: 10011,
            store_open: 1,
            store_title: "结晶专营".into(),
            store_info: vec![crate::proto::MsgOnlineStoreItem {
                index: 105,
                box_type: 0,
                box_index: 0,
                price: 45000,
                count: 1,
            }],
            ..Default::default()
        }];
        let sent = hub.dispatch_online("KEY123", &items).unwrap();
        assert_eq!(sent, 1);

        // 客户端侧收帧并解回
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let mut acc: Vec<u8> = Vec::new();
        let mut b = [0u8; 1024];
        let (key, users) = loop {
            let n = client.read(&mut b).unwrap();
            assert!(n > 0);
            acc.extend_from_slice(&b[..n]);
            if let Some((payload, _used)) = unwrap_frame(&acc) {
                if !payload.is_empty() {
                    break crate::plugin_proto::decode_request(&payload);
                }
            }
        };
        assert_eq!(key, "KEY123");
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].uid, 7);
        assert_eq!(users[0].store_title, "结晶专营");
        assert_eq!(users[0].store_info[0].index, 105);
        assert_eq!(users[0].store_info[0].price, 45000);

        stop.store(true, Ordering::Relaxed);
    }
}
