//! 行为调度器
//!
//! 复刻管理端的"假人行为"参数（笔记 `03` §一 的建议值）：
//! 站街 / 走路 / 喊话 / 摆摊按比例分配，按间隔触发。
//!
//! # 为什么放在服务端而不是管理端
//!
//! 原版由管理端 `XJY.DFOTool.exe` 定时调用 HTTP 接口下发动作。
//! 缺点：管理端一关，假人就全部静止；且 1000 个假人靠管理端轮询会打满网络。
//!
//! 本实现把调度**内建到假人服务**：
//! - 无外部依赖，管理端只负责开关和参数
//! - 单进程内按间隔分片处理，没有 1000 次 HTTP 往返
//! - 仍完全兼容：管理端随时可以覆盖式下发 `msgType 6/7`

use crate::client::ClientOptions;
use crate::proto::{MsgMoveUserInfo, MsgPublicMsgUserInfo};
use crate::robot::Registry;
use rand::seq::SliceRandom;
use rand::Rng;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 启动行为调度循环
///
/// 每 1 秒 tick 一次，内部按各假人自己的 `last_move` / `last_speak` 判定是否该动作。
/// 这样 1000 个假人的动作天然错峰，不会同一秒集中发包。
pub async fn run_scheduler(reg: Arc<Registry>, stop: Arc<AtomicBool>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    // 第一次 tick 立即触发，跳过
    ticker.tick().await;

    loop {
        ticker.tick().await;
        if stop.load(Ordering::Relaxed) {
            log::info!("行为调度器退出");
            return;
        }

        let ids = reg.running_ids();
        if ids.is_empty() {
            continue;
        }

        let cfg = reg.cfg.behavior.clone();
        let mut rng = rand::thread_rng();

        for id in ids {
            let snap = match reg.snapshot(id) {
                Some(s) => s,
                None => continue,
            };

            // 各行为的触发概率由比例决定；这里用"是否命中"近似
            let walk_p = cfg.walk_ratio.min(100);
            let speak_p = cfg.speak_ratio.min(100);

            // 走路
            if rng.gen_range(0..100) < walk_p {
                if let Some(bp) = cfg.birth_points.choose(&mut rng) {
                    if snap.cur_vill == bp.vill && snap.cur_area == bp.area {
                        let span_x = (bp.xmax - bp.xmin).max(1);
                        let span_y = (bp.ymax - bp.ymin).max(1);
                        let nx = bp.xmin + rng.gen_range(0..span_x);
                        let ny = bp.ymin + rng.gen_range(0..span_y);
                        reg.move_to(&[MsgMoveUserInfo {
                            id,
                            village: snap.cur_vill,
                            area: snap.cur_area,
                            r#type: 5,
                            speed: 100,
                            x: nx,
                            y: ny,
                        }]);
                    }
                }
            }

            // 喊话
            if rng.gen_range(0..100) < speak_p {
                if let Some(line) = cfg.speak_lines.choose(&mut rng) {
                    reg.speak(&[MsgPublicMsgUserInfo {
                        id,
                        msg: line.clone(),
                    }]);
                }
            }
        }
    }
}

/// 上线驱动器：把处于 LOGIN 状态、但还没有连接任务的假人拉起
///
/// # 为什么要单独一个 driver
///
/// 管理端的 `msgType 4`（上线）是在 HTTP 请求线程里处理的，
/// 那个线程不能直接 `await` 上千个连接（会把 HTTP 面拖住）。
/// 所以 HTTP 层只把状态改成 `LOGIN`，由这里异步拉起任务。
///
/// 这是本实现能承接 1000 假人的关键结构：**控制面与数据面解耦**。
#[allow(clippy::needless_range_loop)]
pub async fn run_login_driver(reg: Arc<Registry>, stop: Arc<AtomicBool>, opts: ClientOptions) {
    let mut ticker = tokio::time::interval(Duration::from_millis(200));
    ticker.tick().await;

    loop {
        ticker.tick().await;
        if stop.load(Ordering::Relaxed) {
            reg.abort_all_tasks();
            log::info!("上线驱动器退出");
            return;
        }

        let ids = reg.ids_needing_task();
        if ids.is_empty() {
            continue;
        }

        // ★★★ 上线前两项必要前置（2026-11-01 实测，缺一必挂）★★★
        //
        // ① 同账号去重：`member_join_info.m_id` 是主键（每账号一条），
        //    同一账号同时只能有一个角色在线（服务端 `m_sessionList` 按 acc_id
        //    索引，`reach_game_world()` 撞上就直接返回 false）。
        //    实测 `m_id=1` 有 17 个角色 —— 不筛的话后续角色全部失败，
        //    还会把已成功的那个挤下线。
        //
        // ② 清理 member_join_info：服务端登录时 INSERT，主键冲突 → 拒绝登录。
        //    假人每次重启都要重登，所以必须先清。
        //    （这两步放这里而不是 `Registry::login()`：login 在 HTTP 线程里
        //      同步执行，不能做 DB IO。）
        let (keep, skip) = crate::join_clean::dedup_by_account(&reg, &ids);
        if !skip.is_empty() {
            log::warn!(
                "同账号重复，跳过 {} 个假人（账号已有一个角色在线）",
                skip.len()
            );
            for id in &skip {
                reg.set_state(*id, crate::proto::RobotState::Stop, crate::proto::RobotError::NoneError);
            }
        }
        if keep.is_empty() {
            continue;
        }
        crate::join_clean::clean_join_info(&reg, &keep);

        log::debug!("驱动器拉起 {} 个连接任务", keep.len());

        let mut rng = rand::thread_rng();
        for id in keep {
            let mut o = opts.clone();
            // 错峰：把 start_delay 打散在 0..3 秒内，避免同一毫秒建千条连接
            o.start_delay_ms = if opts.start_delay_ms > 0 {
                opts.start_delay_ms
            } else {
                rng.gen_range(0..3000)
            };
            let r = Arc::clone(&reg);
            // 先把句柄占位（用 abort handle 的方式：先 spawn，再登记）
            let handle = tokio::spawn(async move {
                crate::client::run_robot(r, id, o).await;
            });
            reg.register_task(id, handle);
        }
    }
}

/// 按比例给假人分配初始"角色"（站街/走路/喊话/摆摊）
///
/// 用于导入时决定谁摆摊、谁多喊话，让城里看起来更自然。
pub fn assign_roles(count: usize, cfg: &crate::config::BehaviorConfig) -> Vec<RobotRole> {
    let mut roles = Vec::with_capacity(count);
    let stand = count * cfg.stand_ratio as usize / 100;
    let walk = count * cfg.walk_ratio as usize / 100;
    let speak = count * cfg.speak_ratio as usize / 100;
    for i in 0..count {
        roles.push(if i < stand {
            RobotRole::Stand
        } else if i < stand + walk {
            RobotRole::Walk
        } else if i < stand + walk + speak {
            RobotRole::Speak
        } else {
            RobotRole::Store
        });
    }
    roles
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RobotRole {
    Stand,
    Walk,
    Speak,
    Store,
}

/// ★ 模式 B 驱动器：把 `via_plugin` 的假人下发给游戏服插件
///
/// 与 `run_login_driver`（模式 A：自己模拟 LLS 客户端）**互斥并行**：
/// 同一个假人只会被其中一个捞到，因为
/// `ids_needing_task()` 排除 `via_plugin`，
/// `pending_plugin_ids()` 只要 `via_plugin`。
///
/// ★★ 下发统一走 `Registry::plugin_push()` ★★
///   这样「记录冷却 + 改状态」只有一处实现。
///   若这里自己调 `hub.dispatch_online()`，就会漏记冷却，
///   与 `msgType 11 push=true` 叠加后同一假人被下发两次
///   （实测插件侧收到 2 帧；插件不做幂等就会创建出两个假人）。
pub async fn run_plugin_driver(
    reg: Arc<Registry>,
    hub: Arc<crate::plugin_channel::PluginHub>,
    stop: Arc<AtomicBool>,
) {
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.tick().await;

    loop {
        ticker.tick().await;
        if stop.load(Ordering::Relaxed) {
            log::info!("插件驱动器退出");
            return;
        }

        if !hub.is_connected() {
            // 插件没接入是常态（游戏服未重启/端口没对上），按秒刷没意义
            let n = reg.pending_plugin_ids().len();
            if n > 0 {
                log::debug!("插件未接入，{n} 个假人暂不下发");
            }
            continue;
        }

        let ids = reg.pending_plugin_ids();
        if ids.is_empty() {
            continue;
        }

        match reg.plugin_push(&ids) {
            Ok(n) if n > 0 => log::info!("已下发 {n} 个假人给插件（模式 B）"),
            Ok(_) => {}
            Err(e) => log::warn!("插件下发失败: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::proto::{RobotError, RobotState};

    #[test]
    fn roles_follow_configured_ratios() {
        let cfg = Config::default().behavior;
        let roles = assign_roles(100, &cfg);
        let stand = roles.iter().filter(|r| **r == RobotRole::Stand).count();
        let walk = roles.iter().filter(|r| **r == RobotRole::Walk).count();
        let speak = roles.iter().filter(|r| **r == RobotRole::Speak).count();
        let store = roles.iter().filter(|r| **r == RobotRole::Store).count();
        assert_eq!(stand, 40);
        assert_eq!(walk, 25);
        assert_eq!(speak, 15);
        assert_eq!(store, 20, "余量归摆摊");
        assert_eq!(roles.len(), 100);
    }

    #[test]
    fn roles_handle_small_counts() {
        let cfg = Config::default().behavior;
        let roles = assign_roles(3, &cfg);
        assert_eq!(roles.len(), 3);
    }

    #[tokio::test]
    async fn scheduler_exits_on_stop() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        let stop = Arc::new(AtomicBool::new(true));
        // 已置 stop，应立即返回
        tokio::time::timeout(
            Duration::from_secs(5),
            run_scheduler(reg, stop),
        )
        .await
        .expect("调度器应在 stop 后退出");
    }

    #[test]
    fn running_ids_empty_when_nothing_logged_in() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        assert!(reg.running_ids().is_empty());
    }

    #[test]
    fn state_transition_to_run_is_tracked() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        reg.create(&[crate::proto::MsgCreateUserInfo {
            id: 0, ip: String::new(), port: 10011, delay: 0, token: "T".into(),
            uid: 21, cid: 0, max_reconn: 0, re_delay: 0,
            birth_vill: 2, birth_area: 1, birth_x: 1, birth_y: 1,
        }]);
        assert!(reg.running_ids().is_empty(), "LOGIN 状态不算运行");
        reg.set_state(0, RobotState::Run, crate::proto::RobotError::NoneError);
        assert_eq!(reg.running_ids(), vec![0]);
    }
}
