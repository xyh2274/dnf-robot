# 114 · 2026-12-02 ★★★★★★★★★★ 最终根因：反作弊插件 hook 了 CUser::Send，对假人丢弃所有发包

> 承接 [[113-2026-12-02-定位到发送链在AntibotSend后丢失]]
> **这是困扰整个假人项目的最终根因。找到它之后，假人立刻能收到全部服务端广播。**

---

## 一、★★★★★★★★★★ 根因

**服务端加载的 `libantisvrinline.so`（反作弊插件）在运行时把 `CUser::Send` 的入口改成了跳转，
跳进自己的代码，并在那里「对假人不发送」——直接丢弃。**

### 1.1 决定性证据：运行时字节 ≠ 文件字节

```asm
; 文件里（原始代码）
086485ba: 55                push ebp
086485bc: 89 e5             mov  esp, ebp
086485be: 53                push ebx
086485bf: 83 ec 34          sub  esp, 0x34

; 运行时（被插件改过）
086485ba: b8 98 95 33 e0     mov  eax, 0xe0339598   ← 插件的 hook 函数地址
086485bf: ff e0              jmp  eax               ← 跳过去
```

**`0xe0339598` 的归属：**
```
e0336000-e0351000 r-xp  /home/dxf/game/libantisvrinline.so
```

**⇒ `CUser::Send` 被反作弊插件完全接管。**

### 1.2 为什么之前所有观测都矛盾

| 观测 | 现象 | 解释 |
|---|---|---|
| `CUser::Send` hook | 被调用 45 万次、返回 1 | 我们 hook 在入口，但实际执行的是插件代码；返回 1 是插件给的"已处理" |
| `AntibotSend` hook | 0 次 | 插件丢弃时不调用原逻辑 |
| `CNetwork::send_packet` hook | 0 次 | 同上 |
| libc `send/write` | 0 字节 | 确实一个字节都没写 |
| 假人 `bytes_received` | 恒为 535 | 只有登录阶段（那时还没 CUser，走别的路径）|

### 1.3 ★ 插件的 hook 是「延迟安装」的

第一次尝试接管时读到的是原始字节：
```
[T] entry bytes=55 89 e5 53 83 ec 34
[T] 入口未被劫持，放弃
```

**`libantisvrinline.so` 在服务启动后若干秒才安装 hook。**
frida 脚本在启动早期执行，那时还没被劫持 → 必须**轮询等待**。

---

## 二、★★★★★ 修复方案（已验证生效）

在 frida 脚本里：

1. **轮询**读取 `CUser::Send` 入口字节（每 2 秒）
2. 发现 `b8 <addr> ff e0` 形态 → 取出插件 hook 地址
3. `Interceptor.replace` 接管那个 hook 函数
4. 在接管函数里按 `acc_id` 分流：
   - `acc_id >= 6`（假人）→ **直接调用 `CNetwork::send_packet` 原始发送**
   - 否则（真人）→ `orig()` 透传给插件原逻辑（加密等，完全不受影响）

### 2.1 关键地址与偏移（全部实测）

| 项 | 值 |
|---|---|
| `CUser::Send` | `0x086485ba` |
| **`CNetwork` 在 CUser 中的偏移** | **`+0xE0`** |
| `CNetwork<4096,450000>::send_packet(char*, int)` | `0x08698744` |
| `CUser::get_acc_id()` | `0x080da36e` |
| `InterfacePacketBuf::get()` | `0x0822b766` |
| `PacketBuf::get_packet(int)` | `0x0822b702` |
| `PacketBuf::get_len()` | `0x0858da52` |
| `PacketBuf::is_finallized()` | `0x0848f390` |
| `_NS_PI_2ND_SendHash_SC(pkt, u16len, CUser*)` | `0x082751ee` |
| 插件 hook 函数地址 | **每次启动不同**（如 0xe0339598 / 0xe032c598），必须动态读取 |

### 2.2 核心代码

```javascript
var orig = Interceptor.replace(hookAddr, new NativeCallback(function (cuser, guard) {
    var accId = get_acc_id(cuser);
    if (accId >= 6) {                                   // 假人
        var pbuf = ipb_get(guard);
        if (is_fin(pbuf) === 0) return 0;
        var pkt = get_packet(pbuf, 0);
        var len = get_len(pbuf);
        hash_sc(pkt, len & 0xffff, cuser);              // 打反作弊 hash
        return send_packet(cuser.add(0xE0), pkt, len);  // 原始发送
    }
    return orig(cuser, guard);                          // 真人 → 插件原逻辑
}, 'int', ['pointer', 'pointer']));
```

**对真人零影响**：`orig()` 完整保留插件的加密/校验流程。

---

## 三、★★★★★ 修复效果（实测）

### 3.1 假人立刻收到全部广播

```
[T] ★ 检测到插件hook @0xe032c598（第 1 次检查）
[T] 接管成功
[T] RAW acc=226 len=28 ret=28     ← send_packet 返回 28 = 全部写出
[T] SUM raw=60914 real=496
```

**假人接收字节：535 → 13459 → 持续增长**

**假人收帧统计：**
```
stand : 105,959 帧（其中 NOTI 22 位置广播 52,889）
store :  20,642 帧
decomp:     199 帧
```

**全部正常解析，零校验错误：**
```
假人 92 收到帧 sub=22 28 字节 算法=Noekeon     ← NOTI 22 玩家位置
假人 143 收到帧 sub=9 50 字节 算法=Khazad      ← NOTI 9 组队名册
```

### 3.2 端到端验证：组队广播能被假人收到

造队伍（真人位+假人位）+ `send_party_info_to_all(gw, party, 0)` 后：
```
stand : sub=9 累计 339 次
store : sub=9 累计  82 次
decomp: sub=9 累计  41 次
```

---

## 四、这解释了此前所有「未解之谜」

| 之前的现象 | 真正原因 |
|---|---|
| 假人只收 489/512/535 字节就再无数据 | 登录阶段无 CUser，走别的发送路径；进世界后全被插件丢 |
| 假人收不到 NOTI 22 | 同左 |
| 假人收不到 NOTI 7，无法自动接受组队 | 同左 |
| 真人客户端看不到假人 | 假人的位置广播发不出去（但 CMD37 能被服务端接受并转发给真人，所以真人能看到假人）|
| 真人邀请假人无响应 | 服务端发的 NOTI 7 被插件丢弃 |
| `option_1` 修复后客户端仍不发 CMD10 | 与此无关（那是客户端侧）|

---

## 五、★★ 附带修正的两个自身错误

### 5.1 Lua 成员函数 this 传错（[[113]] 已记录）

`snow_party(p, gw, 0)` ❌ → `send_party(gw, p, 0)` ✅
导致 `get_member_count()` 读到垃圾、函数入口即返回。

### 5.2 frida 的 JS 引擎不支持 `Array.from`

本环境的 frida QuickJS 里 `Array.from` 未定义，必须手写循环。

---

## 六、当前状态

| 项 | 状态 |
|---|---|
| 服务端 | ✅ PID 125003，Users 464/600 |
| frida 补丁 | ✅ 已接管插件 hook，raw 发送持续 |
| 假人 | ✅ stand 340 RUN / store 83 / decomp 41（部分还在重连）|
| 假人收帧 | ✅ 105,959+ 帧，NOTI 22/9 正常 |
| 真人路径 | ✅ 完全透传到插件原逻辑，零影响 |

### 6.1 已知遗留

- 重启后部分假人 `WRONG`（94 个 stand），需再跑一次 autoload 补齐
- 补丁依赖 frida 轮询，若插件之后再改入口形态需重新适配
- **尚未做真人邀请实测**（这是验证原始目标的最后一步）

---

## 七、下一步

1. **【最高】真人邀请假人实测** —— 假人现在能收 NOTI 7，Rust 客户端已实现自动回 CMD 11
2. 补齐 WRONG 假人
3. 验证组队成功后进副本（`CParty::dungeon_start`）

## 八、关联

- [[113-2026-12-02-定位到发送链在AntibotSend后丢失]]
- [[112-2026-12-02-GCC4.4.7工具链就绪与frida-hook修正]]
- [[111-2026-12-02-rednf源码重建工程编译实录]]