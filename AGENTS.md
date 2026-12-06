# AGENTS.md — 项目工作规则

> 本文件是**全局规则**，每次会话都必须遵守。

---

## ★★★ 第一原则：坚决避免重复造轮子

**动手写代码前，必须先做三件事：**

### 1. 查本地已有资料

| 位置 | 内容 |
|---|---|
| `<PROJECT_DIR>tools\s3a3_src\` | 70端服务端源码 717 文件（协议实现） |
| `<PROJECT_DIR>tools\S4A12-github\` | 86JP 服务端（组队/副本完整实现） |
| `<PROJECT_DIR>tools\dnf-robot\` | 现有假人客户端 Rust 源码 |
| `<PROJECT_DIR>tools\dnf60-companion-src\` | 60端陪玩源码（PartyService 83KB） |
| `<PROJECT_DIR>40JP逆向源代码工程_完整交付包V2\` | 客户端 577K 行逆向 C++ |
| `D:\Download\BaiduNetdiskDownload\ACT12\` | ACT12 假人整合包（配置+日志） |
| `D:\Document\Obsidian\DNF\假人系统\` | 本项目 107 篇笔记（所有已验证结论） |

### 2. 查网上开源实现

**搜索关键词模板：**
- `DNF 70 服务端 <功能> 实现`
- `df_game_r <函数名>` / `<协议名> packet`
- `dnf server emulator <feature>`
- GitHub / Codeberg / ragezone / CSDN

**已确认有价值的仓库：**
- `codeberg.org/rewio/ServerS4A12` —— 含 `PartyInfoNotiBuilder.cs`、`PartyHandler.cs`（32KB）、`Dungeon-Flow-FG.cs`
- 其注释直接引用 `df_game_r` 函数地址，与本项目二进制一致

### 3. 优先复用，不重写

**能用现成实现的，绝不自己写。**

反例（走过的弯路）：
- ❌ 自己猜 Cast5 密钥编排 → 错了 6 次，最后对照 libgcrypt 才修好
- ❌ 自己猜 NOTI 9 结构 → 实际是 8 槽×5 字节，不是 4 槽×3 字节
- ❌ 自己猜副本数据走 10011 → 实际走 relay 7200

---

## 工作方式

### 方向性决策交给用户判断

**我可以自主规划任务、执行、验证。**
**但以下必须问用户：**
- 要不要做某个功能（优先级）
- 方案 A vs B 的取舍
- 涉及生产环境的操作（重启、改数据）
- 不可逆的改动

### 动手前先确认前提

**不要基于假设推进。** 先验证：
- 地址对不对（`nm` / `objdump`）
- 协议结构对不对（抓包）
- 结论从哪来（笔记编号 + 证据）

### 记录规则

**所有验证过的结论写进 Obsidian 笔记**（`D:\Document\Obsidian\DNF\假人系统\`），编号递增，含：
- 结论
- 证据（日志/抓包/反汇编）
- 证据边界（哪些未验证）
- 走过的弯路（避免重犯）

---

## 项目背景速览

**目标**：把 Windows `RobotOnLineServer1.exe` 假人系统重写为纯 Rust 单进程（Linux），体感像 2-4 个真实玩家组队。

**架构**：
```
df_game_r (10011)  ← 登录、城镇、组队、选图
df_relay_r (7200)  ← 副本内同步（已完全破解）
```

**已解决的三大技术难题**：
1. LLS 协议 + 14 种加密（Cast5 已修复）
2. relay 协议（`[u16 a][u16 len][u32][u32][u8 type][body]`）
3. 假人客户端登录/选角/进世界

**当前卡点**：组队邀请（服务端 `state` 门槛）

---

## 服务器信息

| 项 | 值 |
|---|---|
| 主机 | `root@<OLD_SERVER_IP>` |
| 生产频道 | `cain01` / 10011 |
| 测试频道 | `cain02` / 10031 |
| relay | 7200 |
| MySQL | `127.0.0.1:3306`（无密码） |
| 假人源码 | `<ROBOT_DIR>/`（服务器） / `<PROJECT_DIR>tools\dnf-robot\`（本地） |

**生产禁忌**：
- ❌ 绝对禁止 `gdb call` 任何函数（会 SIGABRT 崩溃）
- ✅ `gdb` 只读（`x/`、`printf` 读内存）安全
- ❌ 禁止 `kill` 未确认身份（`ps -p` + `/proc/PID/cwd`）的进程
