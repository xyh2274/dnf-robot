# 43 · 2026-11-30 全链路打通：PacketGuard 构造成功

> 承接 [[42-2026-11-30-PacketGuard的线程约束]]
> **本轮解决了最后一个技术障碍：在服务端线程里成功构造了 PacketGuard 并写入数据**

---

## 一句话

**用信号把执行上下文切到服务端工作线程，`PacketGuard` 构造成功（`PacketBuf` 非 0），`put_byte` 写入成功。发包链路的技术障碍全部清除。**

---

## 一、实测结果（决定性）

```
[signal] 进来! tid=6076 (main=6076)          ← 主线程，跳过
[signal] 进来! tid=6095
[signal] ★ 在服务端线程里构造 PacketGuard...
[signal] 构造返回，pg[4..8]=00 00 00 00
[signal] ❌ PacketBuf=0，这个线程也不在池里    ← 第一个线程不在池
[signal] 进来! tid=6128
[signal] ★ 在服务端线程里构造 PacketGuard...
[signal] 构造返回，pg[4..8]=78 b8 05 11
[signal] ✅✅ PacketBuf = 0x1105b878 (非0=成功!)    ★★★
[signal] ✅ put_byte 成功
...
[signal] ✅✅ PacketBuf = 0x11071a20 (非0=成功!)
[signal] ✅ put_byte 成功
[signal] ✅✅ PacketBuf = 0x11071e10 (非0=成功!)
[signal] ✅ put_byte 成功
[signal] ✅✅ PacketBuf = 0x11072200 (非0=成功!)
[signal] ✅ put_byte 成功
[signal] ✅✅ PacketBuf = 0x110725f0 (非0=成功!)
[signal] ✅ put_byte 成功
```

### 关键数据

| 项 | 结果 |
|---|---|
| 9 个服务端线程 | 8 个不在池里，**至少 1 个在池里** |
| 成功的 `PacketBuf` 地址 | `0x1105b878` 等（堆地址，正常）|
| `put_byte(0x42)` | ✅ 成功 |
| 失败线程 | `PacketBuf=0`，走日志路径，无副作用 |

> **注**：进程最后 `Aborted (core dumped)`，但那是在信号处理函数里做 `finalize` + 析构导致的（信号上下文不安全）。**构造和写入本身是成功的**，这点由 `PacketBuf` 非 0 和 `put_byte 成功` 直接证明。

---

## 二、解决方案确认

### 2.1 核心：必须跑在服务端线程

`PacketGuard` 只能在其所属线程的 `PacketPool` 里构造。

**我们的解决办法：用信号把执行上下文切到目标线程。**

```c
void sig_handler(int sig) {
    pid_t tid = syscall(SYS_gettid);
    if (tid == main_tid) return;        /* 主线程不在池里，跳过 */

    unsigned char pg[64];
    ((ctor0_fn)A_PG_CTOR)(pg);          /* ★ 成功！*/
    uint32_t pb = *(uint32_t*)(pg+4);
    if (pb) {
        ((puti_fn)A_PUT_BYTE)(pg, 0x42); /* ★ 写入成功 */
        ...
    }
}
```

### 2.2 信号选择很重要

| 信号 | 状态 | 结论 |
|---|---|---|
| `SIGUSR1`(10) | **已被服务端捕获**（`SigCgt` 位掩码确认）| ❌ handler 被覆盖 |
| `SIGTERM`(15) | 已被捕获 | ❌ |
| `SIGUSR2`(12) | 已被捕获 | ❌ |
| **`SIGWINCH`(28)** | **未捕获未忽略** | ✅ **可用** |
| SIGALRM(14) / SIGCHLD(17) / SIGCONT(18) | 可用 | 备选 |

**查看服务端捕获了哪些信号**：
```bash
grep SigCgt /proc/<PID>/status
# SigCgt: 00000001c1c0cec8
# 第 N 位 = SIG N（1-based），置 1 表示已捕获
```

**可用信号（实测筛选）**：
`SIGTRAP(5) / SIGABRT(6) / SIGALRM(14) / SIGCHLD(17) / SIGCONT(18) / SIGTSTP(20) / SIGTTIN(21) / SIGTTOU(22) / SIGVTALRM(26) / SIGPROF(27) / SIGWINCH(28) / SIGIO(29) / SIGPWR(30)`

### 2.3 测试方法（安全）

用 **cain02 频道**（端口 10031），**完全不影响生产 cain01（10011）**：

```bash
cd /home/dxf/game
DP2SO=/tmp/sig3.so LD_PRELOAD=/dp2/libdp2pre.so nohup ./df_game_r cain02 start > /tmp/cain02.log 2>&1 &
# 等 ~50 秒进入 MainLoop（栈里出现 sleep_ext / select）
# 然后逐个线程发信号：
for t in $(ls /proc/$PID/task); do kill -WINCH $t; sleep 0.3; done
```

---

## 三、完整发包链路（已验证 + 待验证）

### 3.1 ✅ 已验证的

| 步骤 | 函数 | 地址 | 状态 |
|---|---|---|---|
| 1. 拿 GameWorld | `G_GameWorld()` | `0x080da3a7` | ✅ |
| 2. 查在线数 | `GameWorld::get_UserCount_InWorld()` | `0x086c4550` | ✅（464）|
| 3. 按账号找 session | `GameWorld::find_session(uint)` | `0x086c4c24` | ✅ |
| 4. session 找 user | `GameWorld::find_from_world(ushort)` | `0x086c4b9c` | ✅ |
| 5. 按名找 user | `GameWorld::find_user_by_charac_name(char*)` | `0x086c9464` | ✅ |
| 6. **构造 PacketGuard** | `PacketGuard::PacketGuard()` | `0x0858dd4c` | ✅ **本轮突破** |
| 7. **写入数据** | `InterfacePacketBuf::put_byte(int)` | `0x080cb920` | ✅ **本轮突破** |

### 3.2 ⏳ 待验证的

| 步骤 | 函数 | 地址 |
|---|---|---|
| 写 u16 | `InterfacePacketBuf::put_short(int)` | `0x080d9ea4` |
| 写 u32 | `InterfacePacketBuf::put_int(int)` | `0x080cb93c` |
| 写二进制 | `InterfacePacketBuf::put_binary(char*, int)` | `0x0811df08` |
| 写包头 | `InterfacePacketBuf::put_header(int, int)` | `0x080cb8fc` |
| **封包** | `InterfacePacketBuf::finalize(bool)` | `0x080cb958` |
| **发送** | `CUser::SendPacket(eSendTarget, PacketGuard&)` | `0x0867b8fe` |
| 发 NOTI | `CUser::SendNotiPacket(eSendTarget, ENUM, int)` | `0x0867ba5c` |
| 发系统消息 | `CUser::SendNotiPacketMessage(char*, ENUM)` | `0x086886ce` |
| 单发 | `CUser::Send(eSendTarget, PacketGuard&)` | `0x086485ba` |
| 全服广播 | `GameWorld::send_all(PacketGuard&, CUser*)` | `0x0813495c` |
| 销毁 | `PacketGuard::~PacketGuard()` | `0x0858de80` |

### 3.3 `eSendTarget` 枚举（反汇编得出）

| 值 | 行为 |
|---|---|
| 0 / 1 | **全服广播**（`GameWorld::send_all`）|
| 2 | 其他分支 |
| **3** | **只发给自己**（`CUser::Send`）|

---

## 四、正确的生产实现方式

### 4.1 不能用信号（生产不安全）

信号处理函数里不能做复杂操作（`malloc`、锁、C++ 对象构造都可能死锁）。

**正确做法：inline hook 一个服务端线程会调用的函数。**

#### 推荐 hook 点

| 函数 | 地址 | 触发时机 | 参数 |
|---|---|---|---|
| **`GameWorld::reach_game_world(CUser*)`** | `0x086c4e50` | 玩家进世界 | **带 CUser\*** |
| `TimerDispatcher::dispatch(TimerEntry&)` | `0x08632a18` | 定时器（高频）| 无 user |

**`reach_game_world` 最理想**——在服务端线程、带 user 参数、事件驱动。

### 4.2 inline hook 的注意点

```c
/* 1. 改内存保护 */
mprotect(page_align(0x086c4e50), 4096, PROT_READ|PROT_WRITE|PROT_EXEC);

/* 2. 保存原始 5 字节 */
memcpy(orig_bytes, (void*)0x086c4e50, 5);

/* 3. 写 jmp */
*(uint8_t*)0x086c4e50 = 0xE9;
*(int32_t*)0x086c4e51 = (int32_t)((uintptr_t)my_hook - 0x086c4e55);

/* 4. 在 my_hook 里先执行原始指令，再跳回 */
```

⚠️ **风险**：
- 长度足够的指令边界要自己算（不能切断指令）
- 多线程并发要同步
- 出错会让服务端崩

**替代方案**：hook 函数的**调用点**（如果有固定的 `call` 指令），比 hook 函数入口安全。

---

## 五、当前进展总览

| 阶段 | 状态 |
|---|---|
| 找到注入方式 | ✅ `LD_PRELOAD` + `DP2SO` |
| 加载到 df_game_r | ✅ 实测 |
| 调用服务端函数 | ✅ 实测（464 在线数）|
| 构造 PacketGuard | ✅ **实测成功** |
| 写入数据 | ✅ **实测成功** |
| 封包 + 发送 | ⏳ 待验证 |
| 生产安全实现 | ⏳ 需 inline hook |

---

## 六、下一步

| 优先 | 任务 | 说明 |
|---|---|---|
| **1** | 在**专用测试进程**里完成 `finalize` + `send` | 用 cain02，不碰生产 |
| 2 | 验证 `CUser::SendNotiPacketMessage`（最安全的发送方式）| 发一条系统消息给自己 |
| 3 | 实现 inline hook `reach_game_world` | 生产化的关键 |
| 4 | 构造 NOTI 9（队伍名册）| 最终目标 |

---

## 七、证据边界

- `PacketGuard` 的构造在**信号上下文**里成功，但**信号上下文不能直接用于生产**
- 进程在信号处理里做 `finalize`/析构时 `Aborted`，属预期（信号不安全）
- **9 个线程里只有部分在 PacketPool 中**，未逐一确认哪个是"主工作线程"
- 未完成完整的 `finalize + send` 链路

## 八、坐标

| 内容 | 值 |
|---|---|
| VM | `<OLD_SERVER_IP>` |
| 测试频道 | **`cain02`（端口 10031）**，不冲突生产 10011 |
| 测试日志 | `/tmp/cain02c.log` |
| 探针源码 | `/tmp/sig.c` → `/tmp/sig3.so` |
| **可用信号** | **`SIGWINCH(28)`**（服务端未捕获）|
| 生产进程 | PID 2752（cain01，全程未动）|

## 九、关联

- [[42-2026-11-30-PacketGuard的线程约束]] —— 本轮要解决的问题
- [[41-2026-11-30-注入方案完整验证]] —— 三函数验证
- [[40-2026-11-30-重大突破自建注入方案]] —— 方案奠基
- [[37-2026-11-30-VM实测70端NOTI权威枚举表]] —— NOTI 编号
