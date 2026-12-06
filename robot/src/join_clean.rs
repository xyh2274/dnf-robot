//! 登录前置清理 —— 解决「同一账号第二次登录必被拒」的坑
//!
//! # 背景（笔记 §19.5.13，2026-11-01 实测）
//!
//! 服务端 `DB_Login::IsThisIPLoginPermissionGranted` 每次登录都执行：
//!
//! ```sql
//! INSERT INTO member_join_info(m_id, reg_date, ip) VALUES (...)
//! ```
//!
//! 而 `member_join_info.m_id` 是 **PRIMARY KEY**（每账号只能一条）。
//! ⇒ 同一账号第二次登录 → 主键冲突 → exec 失败 → 返回 0 → **登录被拒**
//!   （客户端 `lls 登录被拒 sub=199`，服务端 `DisConnSig: send(0:199), recv(1)`）。
//!
//! 真人不会重复登录同一账号，服务端从不清理这张表；
//! 假人每次重启都要重登 ⇒ **必须自己清**。
//!
//! # 为什么用 `mysql` 子进程而不是 `mysql` crate（2026-11-01 校验结论）
//!
//! `Cargo.toml` 里的 `mysql` crate v25 默认走 8.0 协议，连本机 MySQL 5.0.95
//! 会直接失败：
//!
//! ```text
//! MySqlError { ERROR 1193 (HY000): Unknown system variable 'socket' }
//! ```
//!
//! ★ 顺带发现 `importer.rs::load_characters` 用的也是同一个 crate + 同样写法，
//!   **它其实也从来没有连通过**（`--import` 功能一直是坏的）。
//!   这正是 `排查方法论` 规则 13 的漏洞：把"看上去像参照实现"的代码
//!   当成已验证，结果复制了同样的坑。
//!
//! 改用**命令行客户端子进程**，与 gmweb 的 `robot.py` 一致（那条路是生产验证过的）。
//! `Command::arg` 不经过 shell，密码里的 `!` `^` `%` 不会被解释。
//!
//! 实测性能（100 个 m_id 批量，2026-11-01）：
//!   - 单条 DELETE：3.6 ms
//!   - 批量 100 个（345 字节 SQL）：16.3 ms
//!   - 出错时 rc=1 且 stderr 带 `ERROR nnnn`，可识别
//!
//! # 为什么放在上线驱动器里
//!
//! `Registry::login()` 是纯内存同步函数（HTTP 线程里调用，不能阻塞做 IO）。
//! 驱动器每 200ms 一轮，且 `ids_needing_task()` 只返回
//! `state == Login && task_handle.is_none()` 的假人 ——
//! 登录成功转 Run 后就不再进入，所以**正常运行期间不会反复打库**。

use crate::robot::Registry;
use std::process::Command;

/// 本机 mysql 客户端绝对路径
///
/// ★ 必须绝对路径：dnf-robot 由 systemd 启动，PATH 可能不含 /usr/local/mysql/bin。
///   该客户端是 2011 年版，与 5.0.95 服务端配套（已验证可执行）。
const MYSQL_BIN: &str = "/usr/local/mysql/bin/mysql";

/// 为一批待上线假人的账号清理 `member_join_info`
///
/// 返回 `true` 表示 SQL 执行成功（rc=0）。
/// 失败只记日志、不阻断上线（最坏退回旧行为：该假人重连 2 次后转 WRONG）。
pub fn clean_join_info(reg: &Registry, ids: &[i32]) -> bool {
    if ids.is_empty() {
        return false;
    }
    // 取账号 id（m_id）——注意**不是** charac_no（RobotEntry.uid 里存的是 m_id）
    let mids: Vec<i32> = ids
        .iter()
        .filter_map(|id| reg.snapshot(*id).map(|s| s.uid))
        .filter(|m| *m > 0)
        .collect();
    if mids.is_empty() {
        return false;
    }

    // ★ 表在 d_taiwan 库（不是 cfg.database 指向的 taiwan_cain）
    let list = mids
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!("DELETE FROM d_taiwan.member_join_info WHERE m_id IN ({list})");

    let db = &reg.cfg.db;
    let out = Command::new(MYSQL_BIN)
        .arg(format!("-u{}", db.user))
        .arg(format!("-p{}", db.password))
        // -h/-P 显式传入：配置文件里的 host/port 可能不是本机默认
        .arg("-h")
        .arg(&db.host)
        .arg("-P")
        .arg(db.port.to_string())
        // -N: 不给列名；-B: 批处理模式（避免交互式警告）
        .arg("-N")
        .arg("-B")
        .arg("-e")
        .arg(&sql)
        .output();

    match out {
        Ok(o) if o.status.success() => {
            log::debug!("已清理 {} 个账号的 member_join_info", mids.len());
            true
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            log::warn!(
                "清理 member_join_info 失败（rc={}）：{}（不阻断上线）",
                o.status.code().unwrap_or(-1),
                err.trim()
            );
            false
        }
        Err(e) => {
            log::warn!("清理 member_join_info：无法执行 {MYSQL_BIN}：{e}（不阻断上线）");
            false
        }
    }
}

/// 同一账号只保留第一个假人，其余标记为跳过
///
/// # 为什么需要
///
/// `member_join_info.m_id` 是主键，同一账号**同时只能有一个角色在线**
/// （服务端 `m_sessionList` 按 acc_id 索引，`reach_game_world()` 里
/// `m_sessionList.find(accId) != end()` 会直接返回 false）。
///
/// 实测 `m_id=1` 这个账号下有 **17 个角色** —— 不筛的话后续角色必然反复失败，
/// 还会把已经成功的那个挤下线。
///
/// ★ 注：`Registry::create()` 已按 uid 复用 id（不会注册出同账号多条），
///   所以这层是**防御性冗余**：万一将来有调用方绕过 create（直接注入 entries），
///   它要能挡住。
///
/// 返回 `(保留的 id, 被跳过的 id)`
pub fn dedup_by_account(reg: &Registry, ids: &[i32]) -> (Vec<i32>, Vec<i32>) {
    use std::collections::HashSet;
    let mut seen: HashSet<i32> = HashSet::new();
    let mut keep = Vec::new();
    let mut skip = Vec::new();
    for id in ids {
        match reg.snapshot(*id) {
            Some(s) => {
                if seen.insert(s.uid) {
                    keep.push(*id);
                } else {
                    skip.push(*id);
                }
            }
            None => skip.push(*id),
        }
    }
    (keep, skip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::proto::MsgCreateUserInfo;

    fn reg_with(entries: &[i32]) -> std::sync::Arc<Registry> {
        // entries: uid（即 m_id）
        let r = Registry::new(Config::default());
        let infos: Vec<MsgCreateUserInfo> = entries
            .iter()
            .map(|uid| MsgCreateUserInfo {
                id: 0,
                ip: "0.0.0.0".into(),
                port: 10011,
                delay: 100,
                token: "T".into(),
                uid: *uid,
                cid: 0,
                max_reconn: 2,
                re_delay: 5,
                birth_vill: 1,
                birth_area: 0,
                birth_x: 300,
                birth_y: 250,
            })
            .collect();
        r.create(&infos);
        r
    }

    #[test]
    fn dedup_keeps_one_per_account() {
        // `Registry::create()` 本身已按 uid 复用 id，所以构造不出同账号多条
        let r = reg_with(&[1, 1, 1, 2, 3]);
        let ids: Vec<i32> = r.all_ids();
        assert_eq!(ids.len(), 3, "create 应已按 uid 去重");
        let (keep, skip) = dedup_by_account(&r, &ids);
        assert_eq!(keep.len(), 3);
        assert_eq!(skip.len(), 0, "已去重的输入不应再有跳过项");
        let mut uids = std::collections::HashSet::new();
        for id in &keep {
            assert!(uids.insert(r.snapshot(*id).unwrap().uid));
        }
    }

    #[test]
    fn dedup_skips_duplicate_ids() {
        let r = reg_with(&[7, 12]);
        let ids: Vec<i32> = r.all_ids();
        let mut twice = ids.clone();
        twice.extend(ids.clone());
        let (keep, skip) = dedup_by_account(&r, &twice);
        assert_eq!(keep.len(), 2, "两个不同账号各保留一次");
        assert_eq!(skip.len(), 2, "重复传入的 2 条应被跳过");
    }

    #[test]
    fn clean_on_empty_ids_is_noop() {
        let r = Registry::new(Config::default());
        assert!(!clean_join_info(&r, &[]), "空列表不应执行 SQL");
    }
}
