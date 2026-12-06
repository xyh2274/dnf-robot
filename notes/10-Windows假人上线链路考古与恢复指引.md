---
tags: [DNF, 假人系统, Windows, 链路考古, 2026-11-01]
status: 记录整理（未做任何改动）
---

# 06 · Windows 假人上线链路考古与恢复指引（2026-11-01）

> 背景：假人系统已由另一个 agent 迁移到 Linux。用户反馈 **Windows 端的假人管理系统现在上线不了角色**。
> 本文只做记录整理与因果分析，**未改动任何配置**。恢复操作见 §5。

> ## ✅ **状态更新：本文 §5 的恢复清单已于 2026-11-01 17:2x 执行完毕**
>
> 已恢复：RobotIP → <HOST_NAT_IP>、proxyserver 参数 → <ROBOT_BIND_IP> <HOST_NAT_IP> 3102、
> 清 login_account_3(15) + member_join_info(124)、按坑 6 顺序重启。
> 结果：**TCPRobotServer running 出现、134 假人在线、源 IP 伪装 <ROBOT_BIND_IP> 成功**。
>
> ⚠️ **§5 步骤 1（Windows 防火墙规则）实际不必需** —— 实测不加规则端口照样 LISTEN 且连接通。
>
> 细节与当日其它成果见 [[假人系统/11-2026-11-01-Windows通路恢复与Cast5修复]]。

## 〇、先说当前主线（重要语境）

Windows 假人服务（Wine）**不是坏了，是被有意退役的**：

| 项 | 状态（2026-10-28 起） |
|---|---|
| 主线假人服务 | **Rust 版 `dnf-robot`**（Linux 原生，epoll 替代 select），`<ROBOT_DIR>/` + 运行目录 `<ROBOT_DIR>/`，systemd `dnf-robot.service` |
| 性能 | **单实例实测 1000 假人**（Wine 上限 23 的 43 倍），16.7MB 内存 / CPU 0.5% |
| Wine 版 | **已彻底退役并卸载**（robot-wine/proxy/import 停用，磁盘释放 2.7G→6.6G） |
| lls 加密 | **已完全破解**（[[假人系统/09-lls加密逆向]]），Rust 版真实登录成功 |
| Windows 防火墙待办 | 已废弃（Rust 版不经 Windows） |

所以"Windows 上不了角色"的直接答案是：**它的 proxy 桥和插件指向在 10-27 晚被切到 Linux，10-28 起 Linux 主线也不再需要它**。若确要恢复 Windows 版（例如对比测试），需先停 `dnf-robot.service`（cfg 的 RobotIP 与 proxyserver 只能指向一方），步骤见 §5。
开发过程与 1000 压测详见 [[假人系统/07-Rust重写版开发日志]]。

---

## 一、Windows 能上线时（10-27）的完整链路

```
┌─ Windows <HOST_NAT_IP> ──────────────┐      ┌─ Linux <OLD_SERVER_IP> ─────────────┐
│ RobotOnLineServer1.exe               │      │ df_game_r（内嵌 libantisvrinline）   │
│  ├─ 3102  ←── Linux proxyserver ────┼──────┤  ↑ 假人流量以 <ROBOT_BIND_IP> 源伪装进 game │
│  ├─ 3100  ←── 管理端 HTTP ───────────┤      │  │                                   │
│  └─ 3101  ←── game 插件 TCP ─────────┼──────┤  │ cfg: RobotIP=<HOST_NAT_IP>        │
│ XJY.DFOTool ──HTTP 3100──┘           │      │  └─ cfg: InnerIP=<ROBOT_BIND_IP>           │
└──────────────────────────────────────┘      └─────────────────────────────────────┘
```

**四条腿，缺一条假人就不上线：**

| # | 通道 | 成功时代的配置 | 作用 |
|---|---|---|---|
| 1 | **Proxy 通道** | Linux `proxyserver <ROBOT_BIND_IP> <HOST_NAT_IP> 3102`（Linux 主动连 Windows:3102） | 假人流量经它以 `<ROBOT_BIND_IP>` 源伪装进 game:10011 |
| 2 | **插件控制通道** | game 的 `useronline-10011.cfg`：`RobotIP=<HOST_NAT_IP>`（插件主动连 Windows:3101） | 插件与假人服务握手、下发授权 |
| 3 | **管理通道** | XJY 管理端 Sys.json：`RobotIP=<HOST_NAT_IP>, RobotPort=3100`；或 robotweb `ROBOT_HOST=<HOST_NAT_IP>` | 下发注册/上线指令 |
| 4 | **密钥** | `privatekey.pem`（A'，10-27 15:13 版，在 `D:\DNF_Robot\`）与 game 目录 publickey.pem 配对 | token 加解密 |

**启动顺序铁律**（02 日志坑 6）：
```bash
killall -9 proxyserver            # ① 先停代理
# ② 启动 Windows 假人服务（run.bat），窗口显示 Proxy Waiting Connect...
cd /root/proxyserver && nohup ./proxyserver <ROBOT_BIND_IP> <HOST_NAT_IP> 3102 &   # ③ 再起代理
```
验证标志：三端口 LISTEN + `Proxy Socket Accept OK` **且没有** `Lose Connect` + `TCPRobotServer running` 出现。

---

## 二、成功时代 vs 现在的日志对比（Windows 侧原始证据）

### 成功（10-27，`1793086343.log` 516KB）

```
07:32:23 Proxy Waiting Connect...
07:33:01 Proxy Socket Accept OK: <OLD_SERVER_IP>
07:33:01 HTTPRobotServer running...
07:33:01 TCPRobotServer running...      ← 两个服务都起
07:33:05 HTTP Request from <HOST_NAT_IP>:49935   ← 管理端指令涌入
```

### 现在（11-01，`1793522873.log` 260B / `1793522998.log` 60B）

```
08:47:53 Proxy Waiting Connect...
08:49:58 Proxy Socket Accept OK: <OLD_SERVER_IP>
08:49:58 Proxy Socket Lose Connect!     ← 连上立即断！
08:49:58 HTTPRobotServer running...
（没有 TCPRobotServer running            ← 3101 指令通道没起）
（没有任何 HTTP Request                  ← 没有管理端指令进来）
```

### 中间态（10-28，`1793197980.log` 203KB）——断裂的准确时刻

```
14:33:02 Accept OK → HTTP + TCP 都正常，916 次 HTTP Request（全是 msgType 1 查状态）
15:36:34 Proxy Socket Lose Connect!     ← 全日志仅此 1 次，之后服务停摆
```

**15:36 前后 = 另一个 agent 的工作时段**（`gmweb-src.bak-20261028_151642` 备份于 15:16）。
即：**10-28 15:36 起 proxyserver 被切走（改连 Linux 假人服务），Windows 假人失去 proxy 桥，此后再没恢复过**。

---

## 三、迁移时改了什么（Windows 上不了的因果链）

| # | 位置 | 成功时代 | 迁移后 | 影响 |
|---|---|---|---|---|
| 1 | Linux `/home/dxf/game/useronline-10011.cfg` → `RobotIP` | `<HOST_NAT_IP>` | **`127.0.0.1`** | 插件控制通道改连 Linux 本机 |
| 2 | Linux `/root/proxyserver/` 启动参数第 2 段 | `<HOST_NAT_IP>` | **`127.0.0.1`** | proxy 通道改连 Linux 假人服务 |
| 3 | robotweb/gmweb `ROBOT_HOST` | `<HOST_NAT_IP>` | **`127.0.0.1`** | 管理指令不再发往 Windows |
| 4 | **Windows 防火墙** | （原始部署时可能放过） | **3100-3102 入站未放行**（加规则需管理员，PowerShell 已被拒） | 即使把 1-3 全改回，Linux→Windows 仍连不通 |
| 5 | XJY 管理端 Sys.json | `RobotIP=<HOST_NAT_IP>:3100` | 未改 | 但 3100 不开（proxy 不来）→ XJY 连不上 |

**次要（DB 侧，当时实验改动，均已留备份）**：
- `taiwan_login.login_account_3` 被清过（登录状态残留）
- `member_play_info` 假人行被清后补插
- accounts 插入过影子账号 206-220、`usp_create_account` 建了空壳
- coserver 空转重启过一次

---

## 四、"现在 Windows 上不了线"的完整因果

1. Windows 假人服务**本身能启动**（今天的日志证明 3102 能 Accept）
2. 但 Linux 的 proxyserver **连接后立即断开**（`Lose Connect`），且其主配置连的是 Linux 假人服务——Windows 拿不到稳定的 proxy 桥
3. `TCPRobotServer`（3101）不起 → game 插件（即使 RobotIP 指回来）也握手失败
4. 3100 虽起但无人下发指令；就算下发，假人流量没有 `<ROBOT_BIND_IP>` 伪装路径 → game 插件不认 → 表现为"上线不了角色"
5. 另：game 的 cfg `RobotIP=127.0.0.1` 与 DB 侧登录残留（`login_account_3`）在切回 Windows 前也要一并处理

**待 Linux 侧验证**（给负责 Linux 的 agent）：
- 当前 `robot-proxy.service` 的实际参数（10-28 之后被改过几次）
- `<ROBOT_BIND_IP>` 别名是否还在（`run-proxy.sh` 里的 `ifconfig eth0:0 <ROBOT_BIND_IP> up` 重启后会丢）
- 11-01 的 `Accept OK → Lose`：proxyserver accept 后初始化的哪一步失败

---

## 五、恢复 Windows 通路的步骤清单（按序执行，未执行）

1. **Windows**：管理员 PowerShell 放行端口（10-27 尝试时被拒，需真正的管理员）
   ```powershell
   New-NetFirewallRule -DisplayName "DNF Robot Ports" -Direction Inbound -Protocol TCP -LocalPort 3100-3102 -Action Allow
   ```
2. **Linux**：`useronline-10011.cfg` 的 `RobotIP` 改回 `<HOST_NAT_IP>`（当前值 127.0.0.1，改动前备份）
3. **Linux**：proxyserver 参数改回 `<ROBOT_BIND_IP> <HOST_NAT_IP> 3102`（robot-proxy.service 或手动；同时确认 `<ROBOT_BIND_IP>` 别名存在）
4. **按坑 6 顺序重启**：停 proxyserver → 重启 Windows 假人服务 → 起 proxyserver
5. **验证**：Windows 日志出现 `TCPRobotServer running` 且**无** `Lose Connect`
6. **game 重启**（插件重读 cfg）
7. 清 `login_account_3` 中假人的登录残留
8. 管理端切回 Windows：XJY 本来就指 <HOST_NAT_IP>；robotweb/gmweb 的 `ROBOT_HOST` 改回并重启
9. 上线验证；若 BAD_UID，按 02 日志 §10 的三个根因逐个排查（accounts 存在性 / login 残留 / game 首轮）

## 六、与 Linux 方案的关系

- 两条通路**互斥使用**（proxyserver / cfg RobotIP / 管理端指向只能选一边）
- Linux 方案的天花板：Wine select FD_SETSIZE=64 → 单实例 23 假人（详见 02 §10）
- 若要并存：Windows 用 3100-3102，Linux 实例用错开的端口段（3110+），且 game 插件的 RobotIP 只能指向其一
