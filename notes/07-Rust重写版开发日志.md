# 07 · Rust 重写版假人服务开发日志（dnf-robot）

> 更新：2026-10-27 晚
> 承接 [[02-假人系统接入实战日志]] §10.1（Wine 单实例 23 上限的根因）。
> 本篇是**开发过程日志**；接口速查见 [[06-服务端机制速查]] §十，权威待办见 [[../05-任务规划总表]] §三。
> 完整技术文档（架构/兼容性/压测/排障）：`<PROJECT_DIR>tools\dnf-robot\README.md`

---

## 一、动机：为什么必须重写

[[02-假人系统接入实战日志]] §10.1 问题二已给出根因：

```
RobotOnLineServer1.exe 是 Windows select() 模型
FD_SETSIZE = 64（Wine 忠实实现）
23 假人 × 2 fd + ~18 基础 fd = 64
→ 第 65 个 fd 起 select 直接忽略 → 永远超时 → BAD
```

✅ **这是编译期常量，Wine 下任何配置都改不动**（三次全套重启/分批/清 DB 全部稳定卡在 22–23，数据完美吻合）。

三条出路对比：

| 方案 | 做法 | 代价 | 结论 |
|---|---|---|---|
| A. 多实例 Wine | 44 实例跑 1000 | 内存 1.6GB、44 份日志、运维复杂 | 🔍 技术上可行但笨重 |
| B. Go 原生重写 | 用户 2026-10-27 白天拍板"暂缓" | 估 1–2 个月（lls 逆向） | 被 Rust 版取代 |
| **C. Rust 原生重写** | epoll 事件驱动替代 select | 一次性开发，长期零边际成本 | ✅ **已落地** |

选 Rust 而非 Go 的理由：零 GC（假人是长连接、低频动作，GC 抖动无意义但可避免）、
无运行时、单静态二进制、tokio 的 epoll 成熟度。

---

## 二、逆向核实：重写的边界在哪

动手前先用字符串分析确认三个闭源二进制的职责，避免"重写了不该重写的部分"。

### 2.1 `RobotOnLineServer1.exe`（假人服务本体，2.7MB）

🔍 提取到 31284 条字符串，关键发现：

- **HTTP 层**：`HTTP/1.0` / `HTTP/1.1` / `Content-Length` / `application/x-www-form-urlencoded` / `msgType` / `msgBody` → 确认对外是表单+JSON，不是 protobuf
- **内部用 protobuf**：`MsgCreate.proto` / `MsgLogin.proto` / `MsgOnLine.proto` 等完整 descriptor，字段名齐全（`port` / `delay` / `token` / `uid` / `cid` / `maxReConn` / `reDelay` / `birthVill` / `birthArea` / `birthX` / `birthY` / `disOpen` / `disCost` / `storeOpen` / `storeTitle` / `storeInfo`）
- **加密算法族残留**：`DNFCryptBase` / `DNFPacketRecv` / `DNFPacketSend` / `DNFCryptSkipjack` / `DNFCryptTwoFish` / `DNFCryptXTea` / `DNFCryptTea` / `DNFCryptAnubis` / `DNFCryptKhazad` / `DNFCryptRijndael` / `CRijndael` / `DNFCryptRc6` / `DNFCryptKasumi` / `DNFCryptNoekeon` / `DNFCryptBlowFish` / `DNFCryptMulti2` / `DNFCryptCast5` / `DNFCryptShift`
- **但没有真正的握手实现** → 印证 [[03-假人能力边界与替代方案]] 的判断：连接由插件交给游戏服

### 2.2 `proxyserver`（85KB，64 位）

🔍 全部 433 条字符串基本是 **libuv API 符号**：`uv_tcp_init` / `uv_tcp_connect` / `uv_read_start` / `uv_write` / `uv_loop_new` / `uv_timer_start`，
类名 `LibuvITProxy` / `LibuvCommand` / `LibuvNetwork` / `LibuvData`，协议常量仅 `SERVER_BEAT` / `CLIENT_BEAT`。

**结论**：它就是一个**纯转发器**（源 IP 伪装 <ROBOT_BIND_IP>），不含 DNF 协议逻辑。

### 2.3 `libantisvrinline.so`（114KB，32 位）

🔍 关键字符串：
- 配置读取：`useronline-%d.cfg` / `IsOpen=%d` / `AllowStand=%d` / `InnerIP=%s` / `RobotIP=%s` / `RobotPort=%d` / `Key=%s`
- 私钥：`privatekey.pem` / `ERROR: privatekey.pem not found!` / `ERROR: privatekey.pem format error!`
- 只带 `MsgOnLine.pb.h`（一个 proto，不是全套）
- **`dlsym` 加载 `./libantisvrimport.so`** → 与防外挂 SDK 同族

### 2.4 边界结论（决定重写范围）

```
┌────────────────────────────────────────────────────────┐
│ 需要重写的：假人服务本体（HTTP 管理面 + 连接管理 + 状态机） │
│ 不需要重写的：proxyserver（纯转发，可继续用）              │
│ 不可能重写的：lls 握手算法（二进制里没有实现，需另找证据）   │
└────────────────────────────────────────────────────────┘
```

---

## 三、实现过程与关键决策

### 3.1 模块划分

| 模块 | 文件 | 职责 |
|---|---|---|
| 入口 | `main.rs` | 启动顺序、信号、命令行 |
| 配置 | `config.rs` | 兼容原版 `userAuth.json` 形态 |
| 协议 | `proto.rs` | ★ msgType 1-8 的 JSON 编解码 |
| 状态机 | `robot.rs` | ★ 假人注册表（无锁快照供异步） |
| HTTP 面 | `http_api.rs` | ★ 表单解析 + msgType 分发 |
| TCP 面 | `tcp_control.rs` | ★ 原版二进制登录包编解码 |
| 代理 | `proxy.rs` | 3102 通道 + 直连模式 |
| token | `token.rs` | ★ RSA 私钥运算（替代 openssl） |
| 客户端 | `client.rs` | ★ 单假人连接状态机 |
| DNF 协议 | `dnf_proto.rs` | 帧/加密/握手接口 |
| 调度 | `jobs.rs` | 行为调度 + 上线驱动器 |
| 导入 | `importer.rs` | MySQL 读取假人角色 |

代码量 **4492 行**（含测试），14 个源文件。

### 3.2 决策一：不引入 protobuf 依赖

🔍 证据：原版对外是 JSON（`RobotHttp.cs` 用 `JsonConvert.DeserializeObject<T>` 解析 `msgBody`），
protobuf 只在其内部用于网络包。所以直接用 serde 定义等价结构即可，**省掉整个 protobuf 运行时**。

### 3.3 决策二：错误响应必须置 `msgType=0`

🔍 证据：`RobotHttp.cs`：
```csharp
if (temp.msgType > 0) { res.Data = Deserialize<T>(temp.msgBody); res.Success = true; }
else { res.Msg = temp.msgBody; }   // 错误信息
```

如果错误时保留 `msgType=4`，管理端会把错误当成功。**这是最容易踩的兼容性坑**。

### 3.4 决策三：枚举序列化成名字字符串

🔍 证据：`tools/robotweb/app.py` 的注释——"服务端实际返回的是枚举名字符串，不是数字"，
且 `robot.py::STATE_CN` 用字符串做键。本实现严格跟随：`"userState":"RUN"`、`"lastError":"NONE_ERROR"`。

### 3.5 决策四：控制面与数据面解耦（关键架构）

```
HTTP 请求线程 ──msgType 4──> 只把状态改成 LOGIN（立即返回，不阻塞）
                                      │
                                      v
                         上线驱动器（200ms 轮询）
                                      │
                                      v
                    每假人一个 tokio 任务 ──> 长连接 + 心跳 + 重连
```

**为什么必须这样**：如果 HTTP 线程直接 `await` 上千个连接，1000 假人上线会把管理面拖死。
这个结构是能承接 1000 假人的前提。

### 3.6 决策五：token 用纯 Rust 实现，不 fork openssl

原 `import_robots.py` 每条 token 要 fork 两次进程（`mysql` + `openssl`）+ 建两个临时文件。
本实现进程内计算，**4.01 ms/个**（1000 个 4.01 秒）。

---

## 四、兼容性验证（重点：逐字节）

### 4.1 token 与 openssl 逐字节一致 ✅

```bash
$ dnf-robot --key-file privatekey.pem --token 21
21 jYXF9BY68MMN1OKafeBAryqCyu74uNYNN+VsU9XPISyEAog0rGm80PGM7zclmjrTNCpJo...

$ openssl rsautl -sign -inkey privatekey.pem -raw -in block.bin | base64 -w0
jYXF9BY68MMN1OKafeBAryqCyu74uNYNN+VsU9XPISyEAog0rGm80PGM7zclmjrTNCpJo...

结果：PAIR_OK（uid=21/22/12345 三个全部逐字节一致）
```

填充常量从 `Tools.cs` 精确提取（曾踩坑：手工抄多 8 个 FF，导致块长度 264 而非 256）：

| 常量 | 长度 | 内容 |
|---|---|---|
| `p1` | 418 hex 字符 | `0001` + 207 个 `FF` |
| `p2` | 84 hex 字符 | 32 个 `01` + `59591445100104030301` |
| + uid | 10 hex 字符 | `%010X` 大写 |
| **合计** | **512 hex = 256 字节** | 正好一个 RSA 块 |

### 4.2 冒烟测试 11/11 ✅

```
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

### 4.3 单元测试 70 个 ✅ 零警告编译

`cargo test` → 69 (lib) + 1 (bin) 全通过。覆盖 token 块布局/RSA 可逆性/TEA 标准向量/
帧编解码/JSON 字段映射/状态机转换/并发上限/重连抖动/密钥校验。

---

## 五、压测：1000 假人实测数据

```bash
$ bash deploy/smoke-test.sh 20          # 冒烟
$ # 然后 1000 个压测
[注册] 成功 1000/1000, 用时 0.04 秒
[上线] 指令受理 0.00 秒
[在线] 1000/1000 达到 RUN, 耗时 4.0 秒
[状态] {'RUN': 1000}   [错误] {'NONE_ERROR': 1000}

=== 系统侧核实 ===
ESTABLISHED 到 10011: 2000 条目（1000 连接 × 双向计数）
假人服务 fd 总数: 1012     socket fd: 1006
PID    RSS     VSZ      %CPU  NLWP
23139  16764   832316   0.5   12

系统负载: load average 0.41 / 0.16 / 0.17
```

### 对比表

| 指标 | Wine 原方案 | **Rust 版** | 倍数 |
|---|---|---|---|
| 单实例假人上限 | **23** | **1000**（实测） | **43×** |
| 达到 1000 在线耗时 | 不可能 | **4 秒** | — |
| 注册 1000 个 | 不可能 | **0.04 秒** | — |
| 进程内存 | 36.6 MB（6 进程含 Xvfb） | **16.7 MB**（1 进程） | 省一半 |
| CPU（1000 在线） | — | **0.5%** | — |
| 系统 load | 0.62（20 假人时） | **0.41（1000 假人）** | — |
| fd 占用 | 64（硬顶） | 1006（可到 65535） | — |
| 依赖 | Wine + Xvfb + Windows EXE | **无**（静态单二进制） | — |

⚠️ **重要限定**：压测用的是 **Python 模拟游戏服**（监听 10011、接受连接后保持），
验证的是**连接层承载能力**，不含真实 DNF 协议交互。

---

## 六、开发中踩的坑

| # | 现象 | 根因 | 解法 |
|---|---|---|---|
| 1 | token 块长 264 字节 | 手工抄 `p1` 多了 8 个 FF | 用正则从 `Tools.cs` 精确提取，校验总长 512 hex |
| 2 | 登录包整体错位、乱码 | 原版把魔数 `000800` 当**hex 文本**拼，decode 后是 3 字节（00 08 00），我却按字节直接拼 | 先拼 hex 片段统一 decode，魔数与长度单独写字节 |
| 3 | 假人不进 RUN（连接建了但状态回 STOP） | `tokio::select!` 里用 `sleep` 做 500ms 下线检查，每轮重建，压过读分支 | 改用 `interval` + `into_split()` 分离读写 |
| 4 | 假人连接存在但无任务 | `login` 只改状态，没有代码真正拉起连接任务 | 新增 `jobs::run_login_driver` 驱动器 |
| 5 | 1000 个同时上线冲击 | 无错峰 | 驱动器按 0–3 秒随机打散 `start_delay_ms` |
| 6 | `pkill -f dnf-robot` 杀掉自己 | 命令含关键词，匹配到执行它的 shell（[[02-假人系统接入实战日志]] 坑 2 同一坑） | 用 `ss -tlnp` 找 PID 再 kill |
| 7 | Windows 编译失败 | `tokio::signal::unix` 在非 Unix 不存在 | 抽出 `wait_for_shutdown()` 统一两个 cfg 分支 |

---

## 七、当前状态与缺口（诚实标注）

### 7.1 已完成并验证 ✅

- HTTP 管理面 `msgType 1-8` 全部接口，与原版 JSON 逐字段兼容
- token 生成（与 openssl 逐字节一致，4ms/个）
- 假人注册/上下线/移除/移动/喊话/摆摊状态机
- **1000 假人并发连接实测**（1000 ESTABLISHED、16.7MB、CPU 0.5%）
- TCP 指令面（原版二进制登录包编解码 + 文本协议）
- 代理通道语义、连接池、重连抖动、优雅关闭
- 行为调度（站街/走路/喊话/摆摊按比例，**内建到服务端**，不再依赖管理端轮询）

### 7.2 未完成 ⚠️（不假装实现）

**lls 加密核心尚未突破 —— 假人能连上 10011 但无法完成登录握手。**

直接后果（实测）：Rust 版假人连接被 game 收下 TCP 后**立即 FIN**，状态停在
`NORMAL_DROP_ERROR` 无限重连；而同一环境下 Wine 原版假人能到 `RUN`。
差异就在 lls 握手层。

- 本实现提供 `Handshake` trait + `PlainHandshake`（明文），接口留白
- 一旦拿到 lls 算法，只需实现 `Handshake::negotiate`，其余状态机/并发/管理面**全部无需改动**
- 这也是 [[../05-任务规划总表]] 里"真实 df_game_r 联调"的前置

> 逆向已到哪一步、卡在哪，见 [[09-lls加密逆向]]（本篇的配套逆向日志）。

### 7.3 部署状态

| 项 | 状态 |
|---|---|
| 源码 | `<ROBOT_DIR>/`（含 assets/deploy/README） |
| 运行目录 | `<ROBOT_DIR>/`（二进制 + config.json + privatekey.pem） |
| 二进制 | 3.2MB（release，静态） |
| systemd 单元 | ⚠️ **未安装**（`deploy/install.sh` 已就绪但未跑）——当前是手动 nohup 进程 |
| 当前进程 | 已停止（压测后清理） |
| 与 Wine 版关系 | 端口互斥；`install.sh` 生成的 systemd 单元已配 `Conflicts=robot-wine.service` |

### 7.4 联调建议顺序

1. 起游戏服（`bash /root/run`，game 加载 220MB pvf 约 2.5 分钟）
2. 先 **5 个假人**跑通登录：看 `10011` 出现 `<ROBOT_BIND_IP>` 的 ESTABLISHED、`Decrypt token failed` 归零
3. 逐步加到 20 → 100，每步观察 load 与 Swap（[[02-假人系统接入实战日志]] §10.4 纪律）

---

## 八、可复用命令

```bash
# 编译与测试
cd <ROBOT_DIR>
export PATH=/root/.cargo/bin:$PATH
cargo build --release
cargo test

# 安装（含 systemd，与 Wine 版互斥）
bash deploy/install.sh

# 冒烟测试
bash deploy/smoke-test.sh 20

# 手动运行（免代理调试）
cd <ROBOT_DIR> && ./dnf-robot --allow-early-http -v

# 只生成 token（替代 openssl 命令行）
./dnf-robot --key-file privatekey.pem --token 21,22,12345

# 自动导入并上线 200 个
./dnf-robot --import 200

# 停服务（不要用 pkill -f，会自杀）
PID=$(ss -tlnp | grep ":3100" | grep -oP "pid=\K[0-9]+" | head -1); kill -TERM $PID

# 回滚到 Wine 版
systemctl stop dnf-robot && systemctl start robot-wine robot-proxy robot-import
```

---

## 九、相关笔记

- [[00-总览]] —— 假人系统导航与状态速查
- [[02-假人系统接入实战日志]] —— Wine 版完整踩坑史（本文动机来源 §10.1）
- [[03-假人能力边界与替代方案]] —— 为什么战斗/组队做不到（本文 §2.1 逆向结论印证）
- [[../05-任务规划总表]] —— 权威待办（lls 逆向、systemd 切换、联调）
- [[06-服务端机制速查]] —— §十 是本文的接口速查版
- 外部：`<PROJECT_DIR>tools\dnf-robot\README.md` —— 完整技术文档
