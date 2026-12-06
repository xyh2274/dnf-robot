# DNF 假人服务 · Rust 重写版

> 替代 `RobotOnLineServer1.exe`（第三方闭源 C++/Wine 方案）。
> **核心目标：突破 Wine 单实例 23 假人上限**，做到 1000 假人在线。
> 环境验证：CentOS 7.8 / x86_64 / glibc 2.17

---

## 一、为什么重写（动机与证据）

原方案 `RobotOnLineServer1.exe` 运行在 Wine + Xvfb 下，单实例上限 **23 个假人**。
根因见 Obsidian 笔记 `假人系统/02-接入实战日志` §10.1 问题二：

```
select() 模型 + FD_SETSIZE = 64（Wine 忠实实现）
23 假人 × 2 fd + ~18 基础 fd = 64
→ 第 65 个 fd 起 select 直接忽略，永远超时 → BAD
```

这是**编译期常量**，Wine 下无法通过配置绕过。三条出路：

| 方案 | 做法 | 代价 |
|---|---|---|
| A. 多实例 Wine | 44 个实例跑 1000 假人 | 内存 1.6GB、运维复杂、44 份日志 |
| B. 进程内嵌（ACT12） | 换整套端 | 放弃现有服务端与存档 |
| **C. 原生重写（本实现）** | 用 epoll 事件驱动替代 select | 一次性开发，长期零边际成本 |

本实现选择 C：**fd 数量只受 `ulimit -n` 约束**，实测 1000 假人占用 1006 个 socket fd。

---

## 二、实测结果（对比原方案）

| 指标 | Wine 原方案 | **Rust 版** | 倍数 |
|---|---|---|---|
| 单实例假人上限 | **23** | **1000**（实测） | **43×** |
| 进程内存 | 36.6 MB（含 Xvfb/wineserver/winedevice ×2） | **16.7 MB**（1000 假人在线） | 省一半 |
| 进程数 | 6 个（含图形服务器） | **1 个** | — |
| CPU（1000 在线） | — | **0.5%** | — |
| 系统 load（假人在线） | 0.62（20 假人） | **0.41（1000 假人）** | — |
| fd 占用 | 64（硬上限） | 1006（可到 65535） | — |
| 依赖 | Wine + Xvfb + Windows EXE | **无**（静态单二进制） | — |
| 跨平台 | Wine 转译 | **原生** | — |

### 1000 假人压测原始数据（2026-10-27 最终验证）

```
[注册] 成功 1000/1000, 用时 0.04 秒
[上线] 指令受理 0.00 秒
[在线] 1000/1000 达到 RUN, 耗时 4.0 秒
[状态] {'RUN': 1000}
[错误] {'NONE_ERROR': 1000}

=== 系统侧核实 ===
ESTABLISHED 到 10011: 2000 条目（1000 连接 × 双向计数）
假人服务 fd 总数: 1012     socket fd: 1006
PID    RSS     VSZ      %CPU  NLWP  ELAPSED
23139  16764   832316   0.5   12    00:24

系统负载: load average 0.41 / 0.16 / 0.17
内存: used 570MB / total 7802MB（服务端未启动）
```

**关键对比**：

| 项 | Wine 原方案 | Rust 版 |
|---|---|---|
| 假人上限 | 23（FD_SETSIZE 硬顶） | 1000（实测，非理论上限） |
| 达到 1000 在线耗时 | 不可能 | **4 秒** |
| 注册 1000 个 | 不可能 | **0.04 秒** |
| 进程内存 | 36.6MB | **16.7MB** |
| 系统负载 | 20 假人时曾冲到 0.62 | 1000 假人 **0.41** |

> 测试用 Python 模拟游戏服（监听 10011、接受连接后保持），
> 验证的是**连接层承载能力**，不含真实 DNF 协议交互（见 §七.3）。

---

## 三、架构

### 端口职责（与原版逐一对齐，管理台零改动）

| 端口 | 原版职责 | 本实现 |
|---|---|---|
| **3102** | 接受 `proxyserver` 连接（源 IP 伪装 <ROBOT_BIND_IP>） | `proxy` 模块，**启动立即监听** |
| **3100** | HTTP 管理面，`msgType 1-8` | `http_api` 模块，**代理就绪后才监听** |
| **3101** | TCP 指令面 | `tcp_control` 模块，同上 |

> 「3100/3101 等代理接入后才开」这个反直觉行为是原版刻意设计（笔记 §坑 6），
> 本实现保留该语义；`--allow-early-http` 可跳过等待（调试/免代理时用）。

### 模块划分

```
src/
├── main.rs          启动流程：先 3102 → 等代理 → 开 3100/3101
├── config.rs        配置（兼容原版 userAuth.json 形态）
├── proto.rs         ★ msgType 1-8 的 JSON 编解码（与原版逐字段对齐）
├── robot.rs         ★ 假人注册表与状态机（无锁快照供异步使用）
├── http_api.rs      ★ HTTP 管理面（表单解析 + 分发）
├── tcp_control.rs   ★ TCP 指令面 + 原版登录包编解码
├── proxy.rs         代理通道（3102）+ 直连模式
├── token.rs         ★ RSA 私钥运算（替代 openssl 命令行）
├── client.rs        ★ 单个假人的连接状态机（tokio 任务）
├── dnf_proto.rs     DNF 客户端协议栈（帧/加密/握手接口）
├── jobs.rs          行为调度器 + 上线驱动器
└── importer.rs      从 MySQL 读取假人角色并注册
```

### 关键设计：控制面与数据面解耦

```
HTTP 请求线程 ──msgType 4──> 只把状态改成 LOGIN（立即返回，不阻塞）
                                      │
                                      v
                         上线驱动器（200ms 轮询）
                                      │
                                      v
                    每假人一个 tokio 任务 ──> 长连接 + 心跳 + 重连
```

这是能承接 1000 假人的结构前提：HTTP 面永远不会被上千个连接拖住。

---

## 四、兼容性验证（这是最重要的部分）

### 4.1 token 算法 —— 与 openssl 逐字节一致

原版 token 由管理端 `Tools.cs::GetUIDToken` 生成：

```csharp
hex = uid.ToString("X").PadLeft(10, '0');
block = p1 + hex + p2;                      // 恰好 256 字节
token = Base64(RSA.PrivateDecrypt(block, Padding.None));
```

本实现用纯 Rust 做 `m^d mod n`（CRT 加速），**实测与 `openssl rsautl -sign -raw` 输出完全相同**：

```bash
# Rust 版
$ dnf-robot --key-file privatekey.pem --token 21
21 jYXF9BY68MMN1OKafeBAryqCyu74uNYNN+VsU9XPISyEAog0rGm80PGM7zclmjrTNCpJo...

# openssl 命令行
$ openssl rsautl -sign -inkey privatekey.pem -raw -in block.bin | base64 -w0
jYXF9BY68MMN1OKafeBAryqCyu74uNYNN+VsU9XPISyEAog0rGm80PGM7zclmjrTNCpJo...

# 结果：PAIR_OK（3 个 uid 全部逐字节一致）
```

**性能**：进程内计算 **4.01 ms/个**（1000 个 4.01 秒），
而 python 脚本每条 token 要 fork 两次进程（`mysql` + `openssl`）。

### 4.2 HTTP 响应格式 —— 管理端零改动

原版 `RobotHttp.cs` 的成功判定是 `temp.msgType > 0`：

```csharp
if (temp.msgType > 0) { res.Data = Deserialize<T>(temp.msgBody); res.Success = true; }
else { res.Msg = temp.msgBody; }   // 错误信息
```

本实现严格复刻：**错误时 `msgType=0`、`msgBody` 放文本**，否则管理端会把错误当成功。

响应里的枚举也是**名字字符串**而非数字（原版 protobuf 的 `json_name` 行为）：

```json
{"msgType":1,"msgBody":"{\"userstatus\":[{\"id\":0,\"userState\":\"RUN\",\"lastError\":\"NONE_ERROR\",\"curVill\":2,...}]}"}
```

### 4.3 冒烟测试 11/11

```bash
$ bash deploy/smoke-test.sh 20
=== 冒烟测试 (N=20) ===
[1] 健康检查              ✓ GET /healthz
[2] msgType 1 查询         ✓ 返回 msgType=1
[3] 错误密钥应被拒绝        ✓ KEY_BAD
[4] 非法 msgType           ✓ MSG_TYPE_ERROR
[5] msgType 2 注册 20 个    ✓ 注册 20 个
[6] msgType 4 上线          ✓ 上线指令已受理
[7] 等待连接建立            ✓ 20 个已 RUN
[8] msgType 6 移动          ✓ MOVE_NO_ERROR
[9] msgType 7 喊话          ✓ PUBLIC_MSG_NO_ERROR
[10] msgType 5 下线         ✓ 下线受理
[11] TCP 3101 文本协议      ✓ TCP 面可用
=== 结果: 通过 11 / 失败 0 ===
```

### 4.4 单元测试 70 个

```bash
$ cargo test
test result: ok. 69 passed; 0 failed   (lib)
test result: ok.  1 passed; 0 failed   (bin)
```

覆盖：token 块布局、RSA 可逆性、TEA 标准向量、帧编解码、JSON 字段映射、
状态机转换、并发上限、重连抖动、密钥校验、错误分类。

---

## 五、安装与运行

### 5.1 编译

```bash
# 虚拟机（已验证）
cd <ROBOT_DIR>
export PATH=/root/.cargo/bin:$PATH
cargo build --release          # 产物 target/release/dnf-robot（约 2MB）
cargo test                     # 70 个测试
```

Windows 交叉编译见 §八。

### 5.2 安装

```bash
bash deploy/install.sh                    # 装到 <ROBOT_DIR>
bash deploy/install.sh --prefix /opt/dnf-robot   # 自定义目录
```

脚本会做：拷二进制、找私钥、生成 `config.json`（含 `lls_mode=FORCE`）、设 `ulimit`、
写 systemd 单元 + bash 日志包装器 `run.sh`。

> ⚠️ **CentOS 7 的 systemd 是 219，不支持 `StandardOutput=append:`**（240+ 才有）。
> 因此单元用 `run.sh` 包装器重定向日志到 `run.log`，不要改回 `StandardOutput=append:`。

### 5.3 启动

```bash
systemctl start dnf-robot && systemctl enable dnf-robot
systemctl status dnf-robot
tail -f <ROBOT_DIR>/run.log

# 或者手动跑（免代理调试）
cd <ROBOT_DIR> && ./dnf-robot --allow-early-http -v
```

### 5.4 Wine 已退役（2026-10-28）

`deploy/remove-wine.sh` 已执行：24 个 wine/xvfb 包全部卸载、Wine 前缀与
`robot-wine/proxy/import` 单元全删。归档（含 **28 个 RPM，可离线重装**）在
`<PROJECT_DIR>backups\vm-archive-20261028\`。

`Conflicts=robot-wine.service` 保留在单元里仅作保险（该服务已不存在）。
**没有回退到 Wine 的必要**——Rust 版已稳定托管真实登录。

> 要回退：从归档解压 `wine-rpm.tgz` → `rpm -Uvh --nodeps wine-rpm/*.rpm`，
> 再用 `wine-archive.tgz` 里的单元定义与 exe 恢复。

### 5.4 命令行

```bash
dnf-robot                                   # 正常启动
dnf-robot --config cfg.json                 # 指定配置
dnf-robot --import 200                      # 启动后自动导入并上线 200 个
dnf-robot --token 21,22,12345               # 只生成 token 后退出
dnf-robot --allow-early-http                # 不等代理，直接开 3100/3101
dnf-robot --http-port 3100 --proxy-port 3102 --key-file /path/privatekey.pem
dnf-robot -v                                # debug 日志
```

环境变量：`DNF_ROBOT_KEY` / `DNF_ROBOT_MAX` / `DNF_ROBOT_KEY_FILE` /
`DNF_ROBOT_HTTP_PORT` / `DNF_ROBOT_CHANNEL_PORT` / `DNF_ROBOT_LOG`。

### 5.5 回滚

```bash
systemctl stop dnf-robot && systemctl start robot-wine robot-proxy robot-import
```

---

## 六、配置说明

`config.json`（全部字段可省略，省略取默认值）：

| 字段 | 默认 | 说明 |
|---|---|---|
| `http_port` | 3100 | HTTP 管理面 |
| `tcp_port` | 3101 | TCP 指令面 |
| `proxy_port` | 3102 | 代理通道 |
| `key` | `<ROBOT_LICENSE_KEY>` | 通讯密钥，须与管理端 `Sys.json::RobotKey` 一致 |
| `max_robots` | 1000 | 授权上限（替代 `userAuth.json::max`） |
| `channel_port` | 10011 | 游戏频道端口 |
| `channel_host` | 127.0.0.1 | 游戏服地址 |
| `allow_early_http` | false | 不等代理，直接开 3100/3101 |
| `key_file` | privatekey.pem | 私钥路径（相对路径按**程序目录**解析） |
| `behavior.stand_ratio` | 40 | 站街比例 % |
| `behavior.walk_ratio` | 25 | 走路比例 % |
| `behavior.speak_ratio` | 15 | 喊话比例 % |
| `behavior.store_ratio` | 10 | 摆摊比例 % |
| `behavior.birth_points` | 2 个地图 | 出生点/活动区域（按地图+坐标框随机） |

> **私钥路径注意**：`key_file` 相对路径是相对**可执行文件所在目录**，
> 不是当前工作目录（这样 systemd 与手动运行行为一致）。

---

## 七、能力边界（诚实标注）

### 7.1 已完整实现并验证

- ✅ HTTP 管理面 `msgType 1-8` 全部接口，与原版 JSON 逐字段兼容
- ✅ token 生成（与 openssl 逐字节一致，4ms/个）
- ✅ 假人注册/上下线/移除/移动/喊话/摆摊状态机
- ✅ 1000 假人并发连接（实测 1000 ESTABLISHED、16.7MB 内存）
- ✅ TCP 指令面（原版二进制登录包编解码 + 文本协议）
- ✅ 代理通道语义、连接池、重连抖动、优雅关闭
- ✅ 行为调度（站街/走路/喊话/摆摊按比例，内建到服务端）

### 7.2 未完成（不假装实现）

- ⚠️ **lls 密钥协商的具体字节流程**：`dnf_proto.rs` 里 `Handshake` 是接口，
  目前只有 `PlainHandshake`（明文模式）。
  逆向证据：`RobotOnLineServer1.exe` 里保留了 `DNFCryptSkipjack` / `DNFCryptTwoFish` /
  `DNFCryptXTea` / `DNFCryptAnubis` / `DNFCryptRijndael` 等**算法族名字**，
  但真正的握手实现不在其内（由 `libantisvrinline.so` 插件把连接交给游戏服）。
  这是笔记 `05` 记录的"核心难点 lls 加密逆向"，本次未突破。
- ⚠️ **战斗/组队/副本**：与原版一样做不到（笔记 `03` 已论证：
  需要完整客户端战斗协议栈 + 房间状态机同步）。
  ACT12 那套能做，是因为假人在**进程内**是服务端 actor，与真人同类对象。

### 7.3 与真实游戏服的联调状态

本次验证用的是**模拟游戏服**（接受连接后保持），验证了连接层与协议外层。
真实 `df_game_r` 联调需要：
1. 游戏服启动（笔记记录 `bash /root/run`，game 加载 220MB pvf 约 2.5 分钟）
2. `libantisvrinline.so` 插件 + 补丁版 `df_game_r`
3. 私钥与 `publickey.pem` 配对（笔记 §四已解决）

**建议联调顺序**：先 5 个假人跑通登录（看 `10011` 出现 ESTABLISHED 且
`Decrypt token failed` 归零），再逐步加到 100。

---

## 八、跨平台

| 目标 | 状态 | 说明 |
|---|---|---|
| **Linux x86_64**（主要目标） | ✅ 已编译+测试+压测通过 | CentOS 7.8 / glibc 2.17 |
| Windows x86_64 | ✅ 工具链已就绪 | rustc 1.99.1 + WinLibs MinGW-w64 16.2 |
| Windows 32 位 | ⚠️ 需 `i686-pc-windows-gnu` 目标 | 原版是 32 位；本版无 32 位限制（不再用 select） |

Windows 编译：

```powershell
rustup target add x86_64-pc-windows-gnu
# Cargo 已在 %USERPROFILE%\.cargo\config.toml 配好 MinGW 链接器
cargo build --release --target x86_64-pc-windows-gnu
```

---

## 九、排障

| 现象 | 原因与解法 |
|---|---|
| 3100/3101 连不上，3102 通 | 配置里 `allow_early_http=false` 且代理未接入。改配置或加 `--allow-early-http` |
| `Address already in use` | 有别的进程占用。`ss -tlnp \| grep :3100` 找 PID（Wine 已卸载，不再是它） |
| `私钥加载失败` | 私钥路径错。用 `--key-file` 指定，或放到程序目录 |
| 3100/3101 完全不监听 | `config.json` 没放在**运行目录**（`Config::base_dir()` = exe 所在目录） |
| `lls 登录被拒（sub=199）` | token 或 checksum 不对。确认 uid 在 `d_taiwan.accounts`、私钥与游戏服公钥配对 |
| 登录返回 `LOGIN_NO_ERROR` 但状态是 `STOP` | `msgType=4` 用的 `id` 不对——要用 `msgType=2` 返回的 `newid` |
| 假人 `BAD_TOKEN_ERROR` | token 数字必须存在于 `d_taiwan.accounts` |
| 假人 `MaxReconnectError` | 超过 `maxReConn`（默认 20），检查游戏服与 10011 |
| 大量假人异常 | 先 `taiwan_login.login_account_3` 清登录残留 |
| 想大量上线打爆 load | 上线驱动器已做 0-3 秒错峰；必要时调低批量 |

---

## 十、文件清单

```
tools/dnf-robot/
├── Cargo.toml
├── README.md                 ← 本文
├── assets/
│   ├── p1.hex                token 填充常量 1（418 hex 字符，来自 Tools.cs）
│   └── p2.hex                token 填充常量 2（84 hex 字符）
├── deploy/
│   ├── install.sh            安装 + systemd 单元 + 日志包装器
│   ├── remove-wine.sh        Wine 退役脚本（2026-10-28 已执行）
│   └── smoke-test.sh         11 项冒烟测试
├── examples/
│   ├── live_login.rs         真实 df_game_r 联调（可跑）
│   └── verify_lls.rs         用抓包做端到端验证（含重建帧比对）
└── src/                      见 §三 模块划分
    ├── lls.rs                ★ lls 加密全链路（CHANNELINFO/AES-ECB/切片表/S2C 帧）
    ├── crc32.rs              ★ DNF CRC32（c2s_checksum 等）
    └── ...                   其余见 §三
```

---

## 十一、变更记录

- 2026-10-27 首版：
  - 完整实现 msgType 1-8，token 与 openssl 逐字节对齐
  - 70 单元测试 + 11 冒烟测试全通过
  - 1000 假人并发实测：1000 ESTABLISHED / 16.7MB / CPU 0.5%
  - 明确标注 lls 握手未完成，不冒充
- **2026-10-28 下午（第 4 轮）**：
  - ★ **lls 加密完全破解并落地**：`src/lls.rs`（CHANNELINFO 解码 / 334B 会话密钥 /
    AES-128-ECB / 权威切片表 / S2C 帧解析）+ `src/crc32.rs`（`crc32N`、`c2s_checksum`）
  - ★ **真实 df_game_r 登录成功**：game 日志 `[Taiwan, Auth] Success!! Uid:21/22/23/24/25/26`
  - ★ **rednf 源码四项印证**（切片表 / CRC / 帧结构 / 算法顺序），**推翻旧映射表 10/14 项**
  - ★ **systemd 化**：`dnf-robot.service` (enabled)，日志走 `run.sh` 包装器
    （CentOS 7 systemd 219 不支持 `StandardOutput=append:`）
  - ★ **Wine 退役**：24 个包卸载、单元删除、前缀清理；VM 磁盘 2.7GB → 6.6GB
    （归档含 28 个 RPM，可离线重装）
  - 新增 `lls_mode` 配置（Auto/Force/Off）；单元测试 114 个通过、零警告

## 十二、相关笔记

Obsidian `假人系统/` 目录：
- [[09-lls加密逆向]] —— lls 全链路逆向与源码印证（**本节实现的技术依据**）
- [[05-任务规划总表]] —— 权威任务清单
- [[07-Rust重写版开发日志]] —— 本项目的开发过程

归档与本机备份：
- `<PROJECT_DIR>backups\vm-archive-20261028\` —— Wine 退役与 VM 资产归档
- `<PROJECT_DIR>backups\vm-db-dumps\` —— 数据库转储
