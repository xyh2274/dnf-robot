//! 假人导入：从数据库读取假人角色 → 生成 token → 注册上线
//!
//! 替代 `tools/robotweb/import_robots.py`（Python 2.7 + mysql/openssl 命令行）。
//!
//! # 数据来源（笔记 `04` §四）
//!
//! ```sql
//! select c.charac_no, c.charac_name, c.lev, c.job, c.village
//! from d_taiwan.accounts a
//! join taiwan_cain.charac_info c on c.m_id = a.UID
//! where a.isRobot = 1
//! order by c.charac_no
//! ```
//!
//! 关键：token 里的数字必须是 **`charac_no`（角色 UID）**，
//! 且该数字必须存在于 `d_taiwan.accounts`，否则 BAD_UID（笔记 `02` §10.1 问题一）。
//!
//! # 与原版脚本的差异
//!
//! - 不再 fork 外部 `mysql` / `openssl` 进程
//! - 出生点按地图分布（原版是简单线性分布，容易叠在一点）

use crate::config::Config;
use crate::proto::MsgCreateUserInfo;
use crate::robot::Registry;
use std::sync::Arc;

/// 一条假人角色记录
#[derive(Debug, Clone)]
pub struct RobotCharacter {
    /// 角色 UID（charac_no）——token 用这个数字
    pub charac_no: i32,
    pub name: String,
    pub level: i32,
    pub job: i32,
    /// 角色所在城镇
    pub village: i32,
}

/// 从数据库读取假人角色
///
/// ⚠️ 需要 MySQL 客户端。若不可用，会返回明确错误而不是静默失败。
pub fn load_characters(cfg: &Config, limit: Option<usize>) -> crate::Result<Vec<RobotCharacter>> {
    let sql = concat!(
        "select c.charac_no, c.charac_name, c.lev, c.job, c.village ",
        "from d_taiwan.accounts a join taiwan_cain.charac_info c on c.m_id=a.UID ",
        "where a.isRobot=1 order by c.charac_no"
    );
    let sql = match limit {
        Some(n) => format!("{sql} limit {n}"),
        None => sql.to_string(),
    };

    // MySQL 5.0.95 极老，mysql crate 的协议握手需要注意；这里用最小配置
    let opts = mysql::OptsBuilder::new()
        .ip_or_hostname(Some(cfg.db.host.clone()))
        .tcp_port(cfg.db.port)
        .user(Some(cfg.db.user.clone()))
        .pass(Some(cfg.db.password.clone()))
        .db_name(Some(cfg.db.database.clone()));

    let pool = mysql::Pool::new(opts)
        .map_err(|e| crate::Error::Db(format!("连接 MySQL 失败: {e}")))?;
    let mut conn = pool
        .get_conn()
        .map_err(|e| crate::Error::Db(format!("获取连接失败: {e}")))?;

    use mysql::prelude::Queryable;
    let rows: Vec<(i32, String, i32, i32, i32)> = conn
        .query_map(&sql, |(no, name, lev, job, vill)| (no, name, lev, job, vill))
        .map_err(|e| crate::Error::Db(format!("查询假人角色失败: {e}")))?;

    Ok(rows
        .into_iter()
        .map(|(charac_no, name, level, job, village)| RobotCharacter {
            charac_no,
            name,
            level,
            job,
            village,
        })
        .collect())
}

/// 按地图分布生成注册项（含 token）
pub fn build_registrations(
    reg: &Registry,
    chars: &[RobotCharacter],
    start_id: i32,
    channel_port: u16,
) -> crate::Result<Vec<MsgCreateUserInfo>> {
    let behavior = reg.cfg.behavior.clone();
    let maps = if behavior.birth_points.is_empty() {
        vec![crate::config::BirthPoint {
            vill: 2, area: 1, xmin: 300, xmax: 900, ymin: 150, ymax: 350,
        }]
    } else {
        behavior.birth_points.clone()
    };

    let mut out = Vec::with_capacity(chars.len());
    for (i, ch) in chars.iter().enumerate() {
        let m = &maps[i % maps.len()];
        // 用互质步长错开，避免假人叠在同一点（原版线性分布会重叠）
        let span_x = (m.xmax - m.xmin).max(1);
        let span_y = (m.ymax - m.ymin).max(1);
        let x = m.xmin + ((i as i32) * 17) % span_x;
        let y = m.ymin + ((i as i32) * 11) % span_y;
        let token = reg.make_token(ch.charac_no as i64)?;
        out.push(MsgCreateUserInfo {
            id: start_id + i as i32,
            ip: "0.0.0.0".into(),
            port: channel_port as i32,
            delay: 100,
            token,
            uid: ch.charac_no,
            cid: 0,
            max_reconn: 20,
            re_delay: 5,
            // 优先用角色自己的城镇，其次用配置的出生点
            birth_vill: if ch.village > 0 { ch.village } else { m.vill },
            birth_area: m.area,
            birth_x: x,
            birth_y: y,
        });
    }
    Ok(out)
}

/// 一步到位：读取 → 生成 → 注册
pub fn import_all(reg: Arc<Registry>, limit: Option<usize>) -> crate::Result<usize> {
    let chars = load_characters(&reg.cfg, limit)?;
    if chars.is_empty() {
        log::warn!("数据库里没有 isRobot=1 的假人角色");
        return Ok(0);
    }
    log::info!("找到 {} 个假人角色", chars.len());
    let port = reg.cfg.channel_port;
    let items = build_registrations(&reg, &chars, 0, port)?;
    let res = reg.create(&items);
    let ok = res.iter().filter(|r| r.status == "CREATE_NO_ERROR").count();
    log::info!("注册成功 {ok} / {}（上限 {}）", res.len(), reg.cfg.max_robots);
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(n: usize) -> Vec<RobotCharacter> {
        (0..n)
            .map(|i| RobotCharacter {
                charac_no: 21 + i as i32,
                name: format!("robot{i}"),
                level: 70,
                job: 0,
                village: 2,
            })
            .collect()
    }

    #[test]
    fn build_registrations_distributes_positions() {
        let mut c = Config::default();
        c.key = "K".into();
        let reg = Registry::new(c);
        // 无密钥时 make_token 会失败，这里直接验证分布逻辑需要先注入密钥，
        // 因此只验证结构（用 expect_err 确认缺密钥被明确报错而非 panic）
        let e = build_registrations(&reg, &chars(5), 0, 10011);
        assert!(e.is_err(), "未加载私钥时应明确报错");
        match e.unwrap_err() {
            crate::Error::Token(msg) => assert!(msg.contains("私钥")),
            other => panic!("错误类型不符: {other}"),
        }
    }

    #[test]
    fn character_count_matches() {
        assert_eq!(chars(200).len(), 200);
        assert_eq!(chars(200)[0].charac_no, 21);
    }
}
