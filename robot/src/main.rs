//! 主程序：启动三个端口 + 行为调度
//!
//! # 启动顺序（严格复刻原版，见笔记 `02` 坑 6）
//!
//! ```
//! 1. 先监听 3102（proxy），打印 "Proxy Waiting Connect..."
//! 2. 等 proxyserver 接入（accept 成功）
//! 3. 才监听 3100（HTTP）与 3101（TCP）
//! ```
//!
//! 原版之所以这样，是因为 3100/3101 只有在代理就绪后才有意义；
//! 如果提前开，管理端会连上但对端是死的，表现为"连上又断"。
//! **本实现保留该语义**，`--allow-early-http` 可跳过等待（调试用）。
//!
//! # 命令行
//!
//! ```text
//! dnf-robot                     # 正常启动
//! dnf-robot --config cfg.json   # 指定配置
//! dnf-robot --import 200        # 启动后自动导入 200 个假人并上线
//! dnf-robot --token 21          # 只生成 uid=21 的 token 然后退出
//! ```

use dnf_robot::config::Config;
use dnf_robot::proto::RobotState;
use dnf_robot::robot::Registry;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 先加载配置（日志级别来自配置）
    let cfg_path = arg_value(&args, "--config").unwrap_or_else(|| {
        Config::base_dir().join("config.json").display().to_string()
    });
    let mut cfg = match Config::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("配置加载失败: {e}");
            std::process::exit(1);
        }
    };

    // 命令行覆盖
    if let Some(v) = arg_value(&args, "--http-port") {
        if let Ok(n) = v.parse() {
            cfg.http_port = n;
        }
    }
    if let Some(v) = arg_value(&args, "--proxy-port") {
        if let Ok(n) = v.parse() {
            cfg.proxy_port = n;
        }
    }
    if args.iter().any(|a| a == "--allow-early-http") {
        cfg.allow_early_http = true;
    }
    if let Some(v) = arg_value(&args, "--key-file") {
        cfg.key_file = std::path::PathBuf::from(v);
    }

    // 日志
    let level = if args.iter().any(|a| a == "-v" || a == "--verbose") {
        "debug"
    } else {
        cfg.log_level.as_str()
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level))
        .format_timestamp(Some(env_logger::TimestampPrecision::Seconds))
        .init();

    // 只生成 token 的模式（替代 openssl 命令行）
    if let Some(v) = arg_value(&args, "--token") {
        let reg = Registry::new(cfg.clone());
        if let Err(e) = reg.load_key() {
            eprintln!("加载私钥失败: {e}");
            std::process::exit(1);
        }
        let uids: Vec<i64> = v
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if uids.is_empty() {
            eprintln!("--token 需要至少一个数字 uid");
            std::process::exit(1);
        }
        for uid in uids {
            match reg.make_token(uid) {
                Ok(t) => println!("{} {}", uid, t),
                Err(e) => eprintln!("uid={} 生成失败: {e}", uid),
            }
        }
        return;
    }

    println!("=== DNF 假人服务 (Rust) ===");
    println!("配置: {}", cfg_path);
    println!(
        "端口: proxy={} http={} tcp={}",
        cfg.proxy_port, cfg.http_port, cfg.tcp_port
    );
    println!(
        "密钥: {}...  授权上限: {}",
        &cfg.key[..cfg.key.len().min(8)],
        cfg.max_robots
    );

    let reg = Registry::new(cfg.clone());

    // 加载私钥
    match reg.load_key() {
        Ok(()) => println!("私钥: {} 已加载", cfg.resolved_key_file().display()),
        Err(e) => {
            eprintln!("⚠️  私钥加载失败: {e}");
            eprintln!("   注册与 token 生成将不可用；可用 --key-file 指定路径");
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = Arc::clone(&stop);

    // 源 IP 别名就绪检查（重启后别名会丢，这是最常见的"服务在跑但假人全掉"原因）
    if let Err(e) = dnf_robot::netalias::ensure_bind_ip(&cfg.channel_bind_ip) {
        eprintln!("⚠️  源 IP 别名检查失败: {e}");
        eprintln!("   假人会连接后被立即断开（NORMAL_DROP_ERROR），请先修好再上线");
    }

    // SIGINT/SIGTERM 优雅退出
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4))
        .build()
        .expect("创建 tokio 运行时");

    rt.block_on(async move {
        // ① 代理通道（3102）先起
        let proxy = dnf_robot::proxy::ProxyServer::new(Arc::clone(&reg), Arc::clone(&stop));
        let proxy_ready = proxy.ready_flag();
        let proxy_task = tokio::spawn(async move {
            if let Err(e) = proxy.run().await {
                log::error!("代理通道异常退出: {e}");
            }
        });

        // ② 等代理就绪（或允许早开）
        if !cfg.allow_early_http {
            println!("Proxy Waiting Connect...");
            loop {
                if proxy_ready.load(Ordering::SeqCst) {
                    println!("Proxy Socket Accept OK");
                    break;
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        } else {
            println!("⚠️  --allow-early-http：跳过等待代理，直接监听 3100/3101");
        }

        // ③ HTTP 与 TCP 面
        let http_reg = Arc::clone(&reg);
        let http_stop = Arc::clone(&stop);
        let http_port = cfg.http_port;
        let http_task = tokio::task::spawn_blocking(move || {
            if let Err(e) = dnf_robot::http_api::serve(http_port, http_reg, http_stop) {
                log::error!("HTTP 服务退出: {e}");
            }
        });

        let tcp_reg = Arc::clone(&reg);
        let tcp_stop = Arc::clone(&stop);
        let tcp_port = cfg.tcp_port;
        let tcp_task = tokio::task::spawn_blocking(move || {
            let s = dnf_robot::tcp_control::TcpControl::new(tcp_reg, tcp_stop);
            if let Err(e) = s.serve(tcp_port) {
                log::error!("TCP 指令面退出: {e}");
            }
        });

        // ④ 行为调度器
        let sched_reg = Arc::clone(&reg);
        let sched_stop = Arc::clone(&stop);
        let sched_task = tokio::spawn(async move {
            dnf_robot::jobs::run_scheduler(sched_reg, sched_stop).await;
        });

        // ④c ★ 模式 B：插件通道（让游戏服自己造假人）
        //
        // 与 ④b 的 LLS 驱动器互斥并行：`via_plugin` 的假人只会被这里捞到。
        // 详见 docs/假人开发笔记.md §19.5 与 `plugin_channel` 模块头注释。
        let hub = dnf_robot::plugin_channel::PluginHub::new(Arc::clone(&reg), Arc::clone(&stop));
        // ★ 必须注入回注册表，否则 msgType 11/12 与 plugin_push 都会
        //   报「插件通道未启用」（注册表只持有 Weak 引用）
        reg.attach_plugin(&hub);
        let mut plugin_task = None;
        let mut plugin_drv = None;
        if cfg.plugin_enabled {
            let h = Arc::clone(&hub);
            let pport = cfg.plugin_port;
            plugin_task = Some(tokio::task::spawn_blocking(move || {
                if let Err(e) = h.serve(pport) {
                    log::error!("插件通道退出: {e}");
                }
            }));
            let h2 = Arc::clone(&hub);
            let pd_reg = Arc::clone(&reg);
            let pd_stop = Arc::clone(&stop);
            plugin_drv = Some(tokio::spawn(async move {
                dnf_robot::jobs::run_plugin_driver(pd_reg, h2, pd_stop).await;
            }));
            println!(
                "插件通道: 端口 {}（游戏服 useronline-*.cfg 的 RobotPort 指到这里即可启用模式 B）",
                cfg.plugin_port
            );
        }

        // ④b 上线驱动器：把 LOGIN 状态的假人拉成真实连接
        let drv_reg = Arc::clone(&reg);
        let drv_stop = Arc::clone(&stop);
        let drv_opts = dnf_robot::client::ClientOptions::default();
        let drv_task = tokio::spawn(async move {
            dnf_robot::jobs::run_login_driver(drv_reg, drv_stop, drv_opts).await;
        });

        // ⑤ 可选：启动后自动导入（对应笔记待办"启动后自动导入"）
        if let Some(v) = arg_value(&args, "--import") {
            let limit = v.parse::<usize>().ok().filter(|n| *n > 0);
            let imp_reg = Arc::clone(&reg);
            tokio::task::spawn_blocking(move || {
                match dnf_robot::importer::import_all(imp_reg, limit) {
                    Ok(n) => {
                        println!("自动导入完成: {n} 个假人已注册");
                        // 注册后自动上线
                        log::info!("自动导入 {n} 个假人");
                    }
                    Err(e) => eprintln!("自动导入失败: {e}"),
                }
            })
            .await
            .ok();
        }

        // ⑥ 等待退出信号（Ctrl+C 或 SIGTERM；Windows 上只有 Ctrl+C）
        wait_for_shutdown().await;
        println!("\n正在停止...");

        stop2.store(true, Ordering::SeqCst);

        // 给后台任务一点时间收尾
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut handles: Vec<tokio::task::JoinHandle<()>> =
                vec![proxy_task, http_task, tcp_task, sched_task, drv_task];
            if let Some(t) = plugin_task {
                handles.push(t);
            }
            if let Some(t) = plugin_drv {
                handles.push(t);
            }
            for h in handles {
                let _ = h.await;
            }
        })
        .await;

        println!("已停止。共注册 {} 个假人。", reg.count());
        // 统计在线数
        let online = reg
            .list()
            .iter()
            .filter(|r| r.user_state == RobotState::Run.as_str())
            .count();
        println!("在线: {online}");
    });
}

/// 等待退出信号
///
/// - Unix：`Ctrl+C` 或 `SIGTERM`（`systemctl stop` 发的是 SIGTERM）
/// - Windows：只有 `Ctrl+C` / `Ctrl+Break`
///
/// 用统一函数封装，避免平台分支污染主流程。
async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// 取 `--name value` 的值
fn arg_value(args: &[String], name: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{name}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arg_value_parses_both_forms() {
        let a: Vec<String> = vec!["--import".into(), "200".into(), "--config=cfg.json".into()];
        assert_eq!(arg_value(&a, "--import"), Some("200".into()));
        assert_eq!(arg_value(&a, "--config"), Some("cfg.json".into()));
        assert_eq!(arg_value(&a, "--missing"), None);
    }
}
