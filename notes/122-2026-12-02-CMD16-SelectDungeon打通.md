# 122 · 2026-12-02 ★★★★★ CMD16 SelectDungeon 打通，副本可在服务端启动

> 承接 [[121-2026-12-02-组队全链路打通假人自动成队成功]]
> **本轮打通「选图进副本」的服务端侧，dungeon_start 返回 0（成功）**

---

## 一、★★★★ 副本启动的完整调用链

### 1.1 CMD 16 = DisPatcher_SelectDungeon

`DisPatcherCore/process_16.inc`：

```cpp
const int started = party->dungeon_start(
    (int)req.m_dungeonIdx,      // 副本 ID
    (char)req.m_dungeonType,    // 难度
    (ENUM_DUNGEON_TYPE)(char)req.m_field10);
if (started > 0) { out.m_c = started; out.m_8 = started; }
```

### 1.2 关键函数地址

| 函数 | 地址 |
|---|---|
| `G_CDataManager()` | `0x080cc19b` |
| `CDataManager::find_dungeon(int) const` | `0x0835f9f8` |
| `CParty::dungeon_start(int, char, ENUM_DUNGEON_TYPE)` | `0x085a0954` |

> ⚠️ mangled 名是 `_ZN6CParty13dungeon_startEic**17**ENUM_DUNGEON_TYPE`（17 不是 14）

### 1.3 `dungeon_start` 返回值含义（源码注释）

```
0    = 成功
1    = SelectDungeon/封印门/血宫置态失败
0xe  = 等级不足
0x13 = 未通关该难度或难度倒退
0x15 = dungeon 查表失败
8    = EPLP 状态异常
```

---

## 二、★★★★★ 实测结果

### 2.1 有效副本 ID（find_dungeon 非空）

```
1000 ✅  11000 ✅  11001 ✅  11008 ✅  11100 ✅  11107 ✅
100  ✅  1 ✅  2 ✅  3 ✅  20000 ✅  20001 ✅
共 12 个
```

### 2.2 建队 + 启动副本

```
[DG] 队伍 p=0xe1366c2c idx=4
[DG] dungeon_start(1000) → 0
[DG] ★★★ 副本启动成功！dungeonIdx=1000
```

**`dungeon_start` 返回 0，服务端确认副本已启动。**

---

## 三、★★★ 但假人客户端还没「进副本」

### 3.1 假人收到的帧类型

```
stand:  sub=22 615,919 / sub=12 18,991 / sub=0 2,336 / sub=561 1,360 / sub=9 678 / sub=6 340
store:  sub=22 122,988 / sub=12 3,851 / sub=0 577 / ...
decomp: sub=22 2,304 / sub=0 287 / ...
```

**没有任何副本相关帧。**

### 3.2 原因

`dungeon_start` 成功只是服务端把副本状态建好了。
**真正的「进入副本」需要客户端响应服务端的传送通知**，然后：
1. 客户端加载副本资源
2. 客户端连接 `df_relay_r`（TCP/UDP **7200**）建立 P2P 同步
3. 客户端发送「副本加载完成」

我们的 Rust 假人**还没有实现这套流程**。

---

## 四、★★★★ 下一步：假人进副本的实现要点

### 4.1 需要实现的协议

1. **接收副本进入通知**（服务端在 dungeon_start 后发给队员的包）
   - 需要确认具体的 NOTI sub（待抓包）
2. **连接 relay 7200**
   - 协议：`[u16 a][u16 len][u32][u32][u8 type][body]`（已完全破解）
3. **发送「副本加载完成」**
4. **副本内位置同步**（relay 协议）
5. **攻击/技能包**（打怪）

### 4.2 参考实现

| 来源 | 内容 |
|---|---|
| `<PROJECT_DIR>tools\S4A12-github\` | 86JP 服务端，含 `Dungeon-Flow-FG.cs` 完整副本流程 |
| `<PROJECT_DIR>tools\dnf60-companion-src\` | PartyService 83KB |
| rednf `CDungeon/*.inc` | C++ 副本实现 |
| 笔记 16 | ACT12 假人副本机制（虚拟 peer + UDP endpoint + fake combat frames） |

### 4.3 建议实现顺序

1. 先抓包看「真人进副本」时服务端发什么（需要真人配合）
2. 或者从 rednf 源码逆推 `CDungeon::start` 后的发包序列
3. 实现假人的 relay 连接（这是关键，副本内所有同步都走 7200）

---

## 五、当前生产状态

| 项 | 状态 |
|---|---|
| 服务端 | ✅ 运行中，CPU ~10% |
| Users | ✅ 465/600 |
| 假人 | ✅ 340+83+41 RUN |
| 组队 | ✅ 已验证可成队（members=2）|
| 副本启动 | ✅ **服务端侧成功（dungeon_start → 0）** |
| 假人进副本 | ❌ 未实现 |

---

## 六、证据边界

- **已验证**：12 个有效副本 ID、`dungeon_start` 返回 0
- **已验证**：建队后可以启动副本
- **未验证**：假人收到副本进入包（没有）
- **未验证**：relay 7200 连接与副本内同步

## 七、关联

- [[121-2026-12-02-组队全链路打通假人自动成队成功]]
- [[120-2026-12-02-假人收包解密与自动接受全部打通]]
- [[16-2026-11-10-ACT12假人组队陪玩实现机制]]