# 42 · 2026-11-30 PacketGuard 构造的线程约束（关键限制）

> 承接 [[41-2026-11-30-注入方案完整验证]]
> **本轮发现一个必须绕过的硬约束：`PacketGuard` 只能在服务端自己的线程池里构造。**

---

## 一句话

**`PacketGuard` 的默认构造函数会遍历 9 个 `PacketPool`，用 `pthread_equal` 找当前线程对应的池。主线程（constructor 阶段）找不到 → 走失败路径 → 构造出空对象 → 一写数据就崩。所以发包逻辑必须跑在服务端自己的线程里。**

---

## 二、PacketGuard 的完整结构（反汇编还原）

### 2.1 对象布局（12 字节）

```asm
PacketGuard::PacketGuard() @ 0x0858dd4c:
  push %esi
  push %ebx
  sub  $0x30,%esp
  mov  0x8(%ebp),%eax            ; this
  mov  %eax,(%esp)
  call InterfacePacketBuf::InterfacePacketBuf()   ; 基类构造

  mov  0x8(%ebp),%eax
  movl $0x0,0x4(%eax)            ; this+4  = 0   (PacketBuf* = NULL)
  mov  0x8(%ebp),%eax
  movb $0x0,0x8(%eax)            ; this+8  = 0   (bool 标志)

  movl $0x0,-0xc(%ebp)           ; i = 0
  jmp  loop_check
loop:
  call pthread_self
  mov  %eax,%ebx                 ; 当前线程 id
  mov  -0xc(%ebp),%eax           ; i
  mov  0x940bd80(,%eax,4),%eax   ; ★ PacketPool* pools[9]
  mov  %eax,(%esp)
  call PacketPool::getThreadID()
  mov  %ebx,0x4(%esp)
  mov  %eax,(%esp)
  call pthread_equal             ; ★ 比较
  test %eax,%eax
  ...
loop_check:
  cmpl $0x8,-0xc(%ebp)           ; i <= 8  (9 个池)
  ...
```

**对象布局**：
| 偏移 | 内容 |
|---|---|
| 0 | `InterfacePacketBuf` 基类 |
| +4 | `PacketBuf*`（从池里 Acquire 的）|
| +8 | `bool`（是否拥有所有权）|

**池数组**：`0x940bd80`，共 **9 个** `PacketPool*`。

### 2.2 两条路径

**成功路径**：
```asm
858ddc8: mov 0x8(%ebp),%eax
858ddcb: mov 0x4(%eax),%eax       ; this->pool
858ddce: test %eax,%eax
858ddd0: je   858ddf1             ; 为 NULL → 失败路径
858ddd2: ...
858dddb: call PacketPool::Acquire()          ; ★ 从池拿 PacketBuf
858ddea: call InterfacePacketBuf::AcquirePacketBuf(buf)
858ddef: jmp  858de43             ; 正常返回
```

**失败路径**（找不到本线程的池）：
```asm
858ddf1: call pthread_self
858ddfa: movl $0x8cad5c0,0x10(%esp)
858de02: movl $0x3e5,0xc(%esp)    ; 行号 0x3e5 = 997
858de0a: movl $0x8cae2ef,0x8(%esp) ; "PacketGuard"
858de12: movl $0x8cad482,0x4(%esp)
858de1a: movl $0x1,(%esp)
858de21: call LogManager::logFormat(...)  ; ★ 记录错误
858de26: jmp  858de43             ; ★ 直接返回（空对象！）
```

**关键**：失败时**不抛异常、不返回错误**，只是打个日志然后返回。

**所以拿到的是一个 `PacketBuf*` 仍为 NULL 的废对象**，后续 `put_byte` 必然崩。

---

## 三、实测验证

### 3.1 主线程构造 → 崩溃

```c
__attribute__((constructor))
static void my_ctor(void) {
    fprintf(stderr, "[ctor] 线程 = %lu\n", pthread_self());
    unsigned char pg[64];
    memset(pg, 0, sizeof(pg));
    ((ctor0_fn)0x0858dd4c)(pg);      // 构造
    fprintf(stderr, "[ctor] ✅ 构造成功\n");
}
```

**实测输出**：
```
[ctor] 线程 = 4148104256 (主线程)
[ctor] 尝试构造 PacketGuard...
                     ← 崩溃，没有任何后续输出
```

### 3.2 为什么

`LD_PRELOAD` 的 constructor 跑在 **主线程**，而 `PacketPool` 的 9 个池是**服务端启动后**为它的工作线程创建的。

**主线程不在任何池里** → 走失败路径 → 空对象 → 崩。

---

## 四、解决方案

### 4.1 核心思路：在服务端线程里执行

必须让发包代码跑在**已注册到 PacketPool 的线程**上。

三种实现方式：

| 方式 | 做法 | 风险 |
|---|---|---|
| **A. hook 服务端函数**（推荐） | 在服务端线程调用的函数里插入逻辑 | 中（要保证 hook 稳定）|
| B. 把主线程注册进池 | 调 `PacketPool` 的注册接口 | 低（但可能有副作用）|
| C. 复用已有线程 | 找到服务端线程，post 任务给它 | 中 |

### 4.2 推荐的 hook 点

**首选：`GameWorld::reach_game_world(CUser*)` @ `0x086c4e50`**

理由：
- 在**服务端线程**上执行（有玩家进世界时触发）
- 天然带 `CUser*` 参数（正是我们要发包的对象）
- 类似 dp2 的 `Reach_GameWord` hook

**备选：`TimerDispatcher::dispatch(TimerEntry&)` @ `0x08632a18`**
- 高频（每次定时器触发）
- 但参数不含 user，需要自己找

### 4.3 实现方式

用 **inline hook**（改函数开头 5 字节为 `jmp`）或 **PLT hook**。

由于 `df_game_r` 非 PIE 且符号齐全，inline hook 可行：

```c
/* 伪代码 */
void* orig_reach = (void*)0x086c4e50;

void my_reach_game_world(void *self, void *user) {
    /* 1. 先调原函数 */
    ((void(*)(void*,void*))orig_reach)(self, user);

    /* 2. 现在在服务端线程里，可以安全构造 PacketGuard */
    unsigned char pg[64];
    memset(pg, 0, sizeof(pg));
    packet_guard_ctor(pg);          /* ✅ 这次能找到池 */
    put_byte(pg, ...);
    finalize(pg, 1);
    CUser_SendNotiPacket(user, ...);
    packet_guard_dtor(pg);
}
```

**但 inline hook 需要改代码段**（`mprotect` + 写入），有风险。

### 4.4 更保守的方案：先只验证"在服务端线程里能否构造"

不做 hook，先用**信号**打断服务端线程：

```c
/* 在 constructor 里注册信号处理，然后向服务端线程发信号 */
void sig_handler(int sig) {
    /* 这里在服务端线程上下文执行 */
    packet_guard_ctor(buf);   /* 测试能否成功 */
}
```

如果成功，就证明方案可行，再做正经 hook。

---

## 五、已拿到的完整地址表（累计）

### 5.1 验证可用的

| 函数 | 地址 | 状态 |
|---|---|---|
| `G_GameWorld()` | `0x080da3a7` | ✅ 实测 |
| `GameWorld::get_UserCount_InWorld()` | `0x086c4550` | ✅ 实测（464）|
| `GameWorld::find_session(uint)` | `0x086c4c24` | ✅ 实测 |
| `GameWorld::find_from_world(ushort)` | `0x086c4b9c` | ✅ 实测 |
| `GameWorld::find_user_by_charac_name(char*)` | `0x086c9464` | ✅ 实测 |

### 5.2 已定位但受线程约束

| 函数 | 地址 | 说明 |
|---|---|---|
| `PacketGuard::PacketGuard()` | `0x0858dd4c` | ⚠️ **需服务端线程** |
| `PacketGuard::PacketGuard(PacketBuf*)` | `0x0858de4a` | ⚠️ 同上 |
| `PacketGuard::~PacketGuard()` | `0x0858de80` | ⚠️ 同上 |
| `PacketPool::Acquire()` | `0x0828fdba` | 池分配 |
| `PacketPool` 数组 | `0x940bd80` | 9 个池 |
| `InterfacePacketBuf::put_byte(int)` | `0x080cb920` | 写 u8 |
| `InterfacePacketBuf::put_short(int)` | `0x080d9ea4` | 写 u16 |
| `InterfacePacketBuf::put_int(int)` | `0x080cb93c` | 写 u32 |
| `InterfacePacketBuf::put_binary(char*,int)` | `0x0811df08` | 写二进制 |
| `InterfacePacketBuf::put_header(int,int)` | `0x080cb8fc` | 写包头 |
| `InterfacePacketBuf::finalize(bool)` | `0x080cb958` | 封包 |
| `InterfacePacketBuf::clear()` | `0x080cb8e6` | 清空 |

### 5.3 发包接口

| 函数 | 地址 | 说明 |
|---|---|---|
| `CUser::SendPacket(eSendTarget, PacketGuard&)` | `0x0867b8fe` | **主发包入口** |
| `CUser::SendNotiPacket(eSendTarget, ENUM, int)` | `0x0867ba5c` | 发 NOTI |
| `CUser::SendNotiPacketMessage(char*, ENUM)` | `0x086886ce` | 发系统消息（最安全）|
| `CUser::Send(eESendTarget, PacketGuard&)` | `0x086485ba` | 单发 |
| `GameWorld::send_all(PacketGuard&, CUser*)` | `0x0813495c` | 全服广播 |

### 5.4 `SendPacket` 的分派逻辑（反汇编）

```asm
CUser::SendPacket(eSendTarget, PacketGuard&):
  cmp $0x2, %eax ; je ...   → 分支2
  cmp $0x3, %eax ; je ...   → CUser::Send(PacketGuard&)   单发
  ...
  分支0/1:
    call G_GameWorld()
    call GameWorld::send_all(PacketGuard&, CUser*)        全服广播
```

| `eSendTarget` | 行为 |
|---|---|
| 0 / 1 | 全服广播（`send_all`）|
| 2 | 其他分支 |
| **3** | **只发给自己**（`CUser::Send`）|

---

## 六、下一步

| 优先 | 任务 |
|---|---|
| **1** | 用信号方式验证"服务端线程里能否构造 PacketGuard" |
| 2 | 若成功，实现 inline hook `reach_game_world` |
| 3 | 发第一个真实的包（NOTI 12 聊天或 NOTI 40 掉落）|

## 七、证据边界

- `PacketGuard` 构造失败时**不报错只打日志**（这是设计缺陷，但也是我们观察到的）
- 池数组 `0x940bd80` 有 9 项（`i <= 8`）
- 未验证"9 个池分别对应哪些线程"
- 未实际生成过成功的 PacketGuard

## 八、坐标

| 内容 | 值 |
|---|---|
| VM | `<OLD_SERVER_IP>` |
| 测试 .so | `/tmp/pkt.so`、`/tmp/pkt2.so` |
| PacketPool 数组 | `0x940bd80`（9 项）|
| 日志行号标记 | `0x3e5` = 997 |

## 九、关联

- [[41-2026-11-30-注入方案完整验证]] —— 上一轮（三函数验证）
- [[40-2026-11-30-重大突破自建注入方案]] —— 方案奠基
- [[37-2026-11-30-VM实测70端NOTI权威枚举表]] —— NOTI 编号
- [[36-2026-11-30-dp2实战范式]] —— dp2 是怎么解决这个问题的（它有 hook 框架）
