# 09 · lls 加密逆向日志（★ 已完全破解 + Rust 落地 + 源码印证）

> 更新：2026-10-28 下午（第 4 轮）——**rednf 源码印证 + 修正错误的映射表**
> 承接 [[07-Rust重写版开发日志]] §7.2。
> **结论：lls 加密已完全破解，Rust 实现已对真实 df_game_r 登录成功，且获 rednf 源码双重印证。**

---

## ⭐ 完整算法（最终结论，源码 + 实测双印证）

```
① 连上 game:10011（源 IP 必须 = <ROBOT_BIND_IP>，否则立刻 FIN）
② 收 CHANNELINFO 帧（S2C 450B）：
     明文 = ror8(密文[i], 2) ^ 0xB5        （加密区从帧 offset 7 开始）
     明文[8:342] = 334 字节【会话密钥】
                        ↑ 每进程随机（game 启动时 rand() 生成）
   验证：明文含 "ch.11"、<OLD_SERVER_IP>

③ 后续会话帧（以 C2S 413B 登录包为例）：
     [0:13]   13 字节头部（明文）
                 [0]cmd + [1:3]sub(LE) + [3:7]总长(LE) + [7:11]checksum + [11:13]seq
     [13:413] AES-128-ECB 密文（400B = 25 块），key = 会话密钥[8:24]
     ↓ 解密（整个 400 字节都是密文，无"明文尾部"）
     u32le(0) + u32le(344) + base64(token) + 48 字节元数据
                           ↑ base64 长度 = 344

   checksum = crc32N( seq(2字节) ‖ 解密后明文 )
               ↑ 源码 doDispatch.inc:105 权威公式

④ token = base64 解码 → 256 字节 RSA 块
   服务端用【公钥】运算验证：RSA_public_decrypt（PKCS#1 v1.5）
   还原出：P1 ‖ %010X(uid) ‖ P2      ← uid 用于识别角色

⑤ 读回复判定结果（无需解密 body）：
     sub=53  (0x35) → 登录被接受   （算法 type=11 = Skipjack）
     sub=199 (0xc7) → 登录被拒绝   （算法 type=3  = RC6）
```

**验证记录**：
```
✅ 纯 Python 端到端复现 → 与期望明文 100% 匹配
✅ Rust 实现重建帧    → 与抓包帧【逐字节完全相同】
✅ Rust 对真实 game    → game 日志 "[Taiwan, Auth] Success!! Uid:21"
✅ rednf 源码印证      → 切片表 / CRC / 帧结构 / 算法顺序 四项全对上
```

**关键参数**：
| 项 | 值 |
|---|---|
| CHANNELINFO 变换 | `ror8(b,2) ^ 0xB5`，加密区从 offset 7 |
| 会话密钥位置 | CHANNELINFO 明文 `[8:342]`（334 字节） |
| 会话密钥性质 | **每进程随机**（`rand()`），随 CHANNELINFO 下发 |
| 会话帧加密 | **AES-128-ECB** |
| Rijndael key | 会话密钥 `[8:24]`（16 字节） |
| C2S 帧结构 | `13B 头 + N×16 密文`（例：13 + 400 = 413） |
| S2C 帧结构 | `15B 头 + body`（`crc32N(body@15)` 校验） |
| 明文结构 | `u32le(0) + u32le(b64len) + base64(token) + 48B元数据` |
| C2S checksum | `crc32N(seq ‖ 明文)`，poly `0x4DB89129`，末尾取反 |
| token 验证 | `RSA_public_decrypt`（公钥）+ PKCS#1 v1.5 |
| token 明文 | `P1 ‖ %010X(uid) ‖ P2` |

---

## 〇、结论速查

| 项 | 状态 | 证据 |
|---|---|---|
| CHANNELINFO 解码算法 | ✅ **已破** `ror8(b,2) ^ 0xB5` | 解出明文含 `ch.11`、`<OLD_SERVER_IP>` |
| **会话密钥性质** | ⚠️ **每进程随机**，随 CHANNELINFO 下发 | 两次进程 dump 差 332/334 字节（§7.6） |
| 会话密钥位置 | ✅ CHANNELINFO 明文 `[8:342]` | 与 `Cipher` 单例逐字节相同（§7.11） |
| **14 算法顺序** | ✅ **源码权威**（0=Shift…13=Anubis） | rednf `Cipher.h` enum（§3.2）**推翻旧表** |
| **密钥切片表** | ✅ **源码权威**，合计=334 | rednf `Initialize.inc` + `GetKeySize`（§3.3） |
| Rijndael key 切片 | ✅ 会话密钥 `[8:24]` | 源码推算 + 暴力反推**双印证** |
| **会话帧加密算法** | ✅ **AES-128-ECB** | openssl 验证 + 端到端 100% 匹配 |
| C2S 帧结构 | ✅ `13B 头 + N×16 密文`（非"352+48"） | 源码 `DispatchPacketHead`（§3.4） |
| **C2S checksum** | ✅ `crc32N(seq ‖ 明文)` | 源码 `doDispatch.inc:105` |
| **S2C 帧结构** | ✅ `15B 头`，`crc32N(body@15)` | 源码 `PacketBuf.h` + 实测命中（§3.4） |
| 登录结果判据 | ✅ `sub=53` 接受 / `sub=199` 拒绝 | 实测 + 源码 |
| **token 验证机制** | ✅ `base64 → RSA_public_decrypt`（公钥） | 直调 game 函数 + 纯 Python 双验证 |
| token 明文格式 | ✅ `P1 ‖ %010X(uid) ‖ P2` | 还原出 uid=21，P2 完全匹配 |
| **Rust 落地** | ✅ **真实联调成功** | game 日志 `Success!! Uid:21`（§九） |
| S2C body 对称解密 | ⏳ **未实现**（不影响登录） | 用 `sub=53` 即可判定（§3.4 缺口） |

**一句话**：**lls 全链路已破解并经源码印证；Rust 版已能对真实 df_game_r 登录成功。**

---

## 一、关键资源：game.c 是带符号反汇编

`/home/dxf/game/game.c`（208MB，362 万行）**不是 C 源码，是 `objdump -d` 带符号反汇编**，
**只含代码段（不含 `.rodata` 字符串）**。函数名全在（C++ mangled），这是本次逆向的最大依仗。

⚠️ **重要澄清**：因为不含字符串段，"在 game.c 里 grep 字符串搜不到"是**正常现象**，
不代表二进制里没有。要搜字符串必须用 `strings` 读二进制本身。
（我一度因此误判"日志字符串不存在"，走了弯路。）


加密相关符号（全部已定位）：

```
08097306  Cipher::Initialize(u8* key, int)
08097436  Cipher::Encrypt(int, u8* key, int, u8* in, int, u32* seed)
0809751e  Cipher::Decrypt(...)
08097160  GetCryptoType(int)          ← 算法选择器
0809df90  CreateCryptoGraph(type)     ← 算法工厂（14 个）
0848d51a  Encryption::SeedRand(u32&)
0848d5b0  EncryptTool::createEncKey()
0848da70  Encryption::Encrypt(void*, int, u32* seed)
0848db5e  Encryption::Decrypt(...)
0848dd0c  Encryption::DecryptBody(u16, void*, int, u32*)
```

⚠️ **重要纠错**：早期我曾判断"`Encryption::Encrypt/Decrypt` 与 `Cipher::Encrypt/Decrypt`
在 game.c 里调用者为 0（死代码），所以 wire 加密由 `libantisvrinline.so` 插件做，
不在 game 主程序里" —— **这个判断是错的**。

真相（§7.13 源码 + 实测共同确认）：
- 加/解密**确实在 game 主程序内**，走 `PacketBuf::finalize/encFinalize` +
  `Cipher::Encrypt/Decrypt`（源码 `Game/PacketBuf/*.inc`、`Game/Cipher/*.inc` 可证）。
- 「调用者为 0」是因为 `game.c` 是**只含代码段的反汇编**，而我搜的是直接 `call`
  —— 实际调用是通过**虚函数表 + 函数指针**（如 `m_graphs[type]->Decrypt(...)`），
  `objdump` 里表现为 `call *%edx` 之类，按符号名 grep 自然搜不到。
- `libantisvrinline.so` 与 `libtss_sdk.so.1.0.394` **md5 相同**（31MB 腾讯 TSS 防外挂 SDK），
  **与 wire 加密无关**。

> 💡 教训：**"grep 不到调用点" ≠ "没有调用"**。C++ 虚函数/回调/PIMPL 都会让它表现为
> 间接调用。要确认调用关系，得看 `call *%reg` 或直接验证运行时行为（如 strace 抓收发）。

---

## 二、CHANNELINFO 已破（决定性成果）

### 2.1 解码算法

```
明文[i] = ror8(密文[i], 2) ^ 0xB5
```

- 加密区从帧的 **offset 7** 开始（`[0:7]` 是头部）
- 与美服参考项目 `channelinfo.py` 的公式**完全一致**（`ror8(b,2) ^ 0xb5`），
  说明这个外层变换跨版本稳定

### 2.2 解出的明文结构（450 字节帧 → 443 字节明文）

```
[0:8]      8 字节前缀（每次连接变化，疑似 nonce/时间）
[8:342]    ★ 会话密钥，334 字节  ← 后续会话帧的解密密钥（每进程随机）
[342:346]  u32le = 5（"ch.11" 的长度）
[346:351]  "ch.11"                ← 频道名，验证解码正确的铁证
[351:...]  0xd0b4 0000 / 0x4588262c（unix 时间戳）/ "<OLD_SERVER_IP>" ×3 / 端口等
```

明文里出现 `ch.11` 和三个 `<OLD_SERVER_IP>`，**证明解码 100% 正确**。

> ⚠️ **偏移修正**：早期记录写 `[15:349]`，实为 `[8:342]`。
> 判据：把 `Cipher` 单例的运行态密钥在明文中搜索，命中位置 = **offset 8**（§7.11）。

### 2.3 会话密钥特性

```
每进程随机（game 启动时 rand() 生成），随 CHANNELINFO 下发给每个新连接
同进程内多次连接 → 密钥【相同】
跨进程重启       → 密钥【完全不同】（实测差 332/334 字节）
```

**对 Rust 实现的意义**：假人连上后**先收 CHANNELINFO 解析出密钥**即可，
**无需逆向密钥生成算法**——这与美服参考项目 `channelinfo.py` 的设计一致。

---

## 三、算法选择与 14 个算法

### 3.1 选择规则

`GetCryptoType(sub)` 反汇编（魔数 `0x92492493`），**frida 实测** `GetCryptoType(0..15)`：

```
0→0 1→1 2→2 3→3 4→4 5→5 6→6 7→7 8→8 9→9 10→10 11→11 12→12 13→13 14→0 15→1
```

即 **`type = sub % 14`**。
（早期误记为 %15，实为 %14；实测数据为上表。）

### 3.2 ⭐ type → 算法映射（**源码权威**，2026-10-28 修正）

> ⚠️ **本节推翻了此前记录的映射表**（旧表 10/14 项错位）。
> 权威来源：rednf 服务端重建源码
> `remake/source/DNFServer/GameServer/Game/Cipher.h` 的
> `enum CRYPTO_GRAPH_TYPE`（顺序即注册顺序）。

```c
enum CRYPTO_GRAPH_TYPE {
    CRYPTO_GRAPH_SHIFT = 0, CRYPTO_GRAPH_RIJNDAEL, CRYPTO_GRAPH_BLOWFISH,
    CRYPTO_GRAPH_RC6, CRYPTO_GRAPH_TWOFISH, CRYPTO_GRAPH_TEA,
    CRYPTO_GRAPH_KASUMI, CRYPTO_GRAPH_XTEA, CRYPTO_GRAPH_NOEKEON,
    CRYPTO_GRAPH_KHAZAD, CRYPTO_GRAPH_CAST5, CRYPTO_GRAPH_SKIPJACK,
    CRYPTO_GRAPH_MULTI2, CRYPTO_GRAPH_ANUBIS, CRYPTO_GRAPH_MAX
};
```

| type | 算法 | 类名 | type | 算法 | 类名 |
|---|---|---|---|---|---|
| **0** | **Shift** | CNCryptoShift | 7 | XTea | CNCryptoXTea |
| **1** | **Rijndael** ★ | CNCryptoRijndael | 8 | Noekeon | CNCryptoNoekeon |
| 2 | BlowFish | CNCryptoBlowFish | 9 | Khazad | CNCryptoKhazad |
| 3 | RC6 | CNCryptoRc6 | 10 | Cast5 | CNCryptoCast5 |
| **4** | **TwoFish** | CNCryptoTwoFish | 11 | **Skipjack** | CNCryptoSkipjack |
| **5** | **Tea** | CNCryptoTea | 12 | Multi2 | CNCryptoMulti2 |
| **6** | **Kasumi** | CNCryptoKasumi | 13 | Anubis | CNCryptoAnubis |

**与旧表的差异（错误定位）**：旧表（据 frida 运行时 vtable 推断）把 0 号记成
Kasumi、4 号记成 Shift、6 号记成 Skipjack、11 号记成 Noekeon，
由此**整表后移错位**。实际 **0 号是 Shift**。

> 💡 这套算法集合与美服不同（美服是 MISTY1/DFO 变体），
> **美服的 tiles.py 切片表不能直接用**。

### 3.3 ⭐ 密钥切片表（**源码权威**，2026-10-28 修正）

**分发规则**（源码 `Game/Cipher/Initialize.inc`）——按注册顺序依次累加：

```c
int Cipher::Initialize(const unsigned char* key, int keyLen) {
    std::memcpy(m_keyBuf, key, keyLen);
    for (int i = 0; i < CRYPTO_GRAPH_MAX; ++i) {
        int ks = m_graphs[i]->GetKeySize();
        if (keyLen >= ks) {
            m_graphs[i]->Initialize(key, ks);
            key += ks;              // ★ 顺序累加切片
            keyLen -= ks;
        } else return 0;
    }
    return 1;
}
```

**长度来源**：`Game/CNCrypto.cpp` 的 `LTC_WRAPPER_DEF` 宏参数
（`(Name, TypeId, BlockSize, KeySize, ...)`）

| type | 算法 | 切片 | 密钥 | 块 | type | 算法 | 切片 | 密钥 | 块 |
|---|---|---|---|---|---|---|---|---|---|
| 0 | Shift | `[0:8]` | 8 | 4 | 7 | XTea | `[204:220]` | 16 | 8 |
| **1** | **Rijndael** | **`[8:24]`** | **16** | **16** | 8 | Noekeon | `[220:236]` | 16 | 16 |
| 2 | BlowFish | `[24:80]` | 56 | 8 | 9 | Khazad | `[236:252]` | 16 | 8 |
| 3 | RC6 | `[80:140]` | 60 | 16 | 10 | Cast5 | `[252:268]` | 16 | 8 |
| 4 | TwoFish | `[140:172]` | 32 | 16 | 11 | Skipjack | `[268:278]` | 10 | 8 |
| 5 | Tea | `[172:188]` | 16 | 16 | 12 | Multi2 | `[278:318]` | 40 | 8 |
| 6 | Kasumi | `[188:204]` | 16 | 8 | 13 | Anubis | `[318:334]` | 16 | 16 |

**合计 = 334 字节**，与 CHANNELINFO 下发的 blob 长度**精确吻合** ✓

#### ★ 双重印证（两条独立路径互证）

| 路径 | Rijndael 切片结果 |
|---|---|
| **源码推算**（本节） | `[8:24]` |
| **暴力反推**（§7.12：全窗口 AES 唯一命中） | `[8:24]` = `9b3669859fc39cf9974472dbc04f9ca7` |

两条路径**完全一致**，互为铁证。
早期推算错位的原因已查明：**把 0 号当成 Kasumi(16 字节)，实际是 Shift(8 字节)**。

另有旁证：`skipjack_setup()` 源码内含 `if (keylen != 10) return CRYPT_INVALID_KEYSIZE;`，
与表中 Skipjack = 10 字节**完全对应**。

> 📌 之前的 `artifacts/tw70_tiles.json` 是基于错误顺序的推算表，**已废弃**。
> 现行实现（Rust `src/lls.rs` 的 `KEY_SLICES`）已按本表重写并加了自检测试
> （合计=334、连续无缝隙、Rijndael=[8:24]、Skipjack=10）。

### 3.4 ✅ 通信帧结构（**源码权威**，2026-10-28 修正）

#### C2S 帧（客户端→服务端，源码 `PacketDispatcher/doDispatch.inc`）

```c
struct __attribute__((packed)) DispatchPacketHead   // 共 13 字节
{
    char m_prefix[7];          // +0  = [0]cmd + [1:3]sub(LE u16) + [3:7]总长(LE u32)
    unsigned int m_checksum;   // +7  = 校验和 dword（非对齐）
    char m_tail[2];            // +11 = 序号 seq(LE u16)
};
// 服务端校验（doDispatch.inc:105）
unsigned int serverCrc = Encryption::crc32N(data + 0xb, len - 0xb);   // 从 offset 11 起
```

**校验和公式**（源码权威）：
```
checksum = crc32N( seq(2字节) ‖ 解密后的明文载荷 )
```
> 这与我在 §7.12 用「全窗口搜索」反推出的公式**完全一致**
> （当时误打误撞成功，现在有源码依据）。

**帧布局**：
```
[0:13]     13 字节头部（明文）
[13:13+N]  AES-128-ECB 密文，N = 16 的倍数（**含元数据**）
```
413 字节实例：`13 + 400 = 413`，其中 `400 = 25 × 16`。

⚠️ **修正**：早期把这 400 字节写成 `352 密文 + 48 尾部`，是**错的**——
那 48 字节**也是密文的一部分**，解密后是元数据（`LOGIN_METADATA` 常量）。
识别方法：整段 `[13:]` 解密后，前 352 字节是 token 载荷、后 48 字节正好等于该常量。

**解密后明文结构（400 字节）**：
```
u32le(0) + u32le(344) + base64(token)        ← 前 352 字节
+ 48 字节元数据（实测与内容无关，两次抓包逐字节相同）
```
其中 `4 + 4 + 344 = 352`（344 = token 的 base64 长度），`352 + 48 = 400`。

**加密算法**：**AES-128-ECB**（标准 AES，openssl 可复现）。
**密钥**：会话密钥 `[8:24]`（= Rijndael 切片）。

#### S2C 帧（服务端→客户端，源码 `PacketBuf.h`）

```c
PKT_ID_OFF   = 0,    // [0]      cmd
PKT_SIZE_OFF = 1,    // [1:3]    sub (LE u16)
PKT_LEN_OFF  = 3,    // [3:7]    总长 (LE u32)
PKT_CRC1_OFF = 7,    // [7:11]   校验和 1
PKT_CRC2_OFF = 11,   // [11:15]  校验和 2（压缩后重算）
PKT_BODY_OFF = 15,   // [15:]    body
// m_byte_encoding: 0 = 小端, 1 = 大端
```

**实测验证（39 字节登录成功帧）**：
```
crc32N(body@15) = 0xB6249F0C  ==  [7:11] 读作 LE u32  ★命中
```
→ S2C 帧的校验和字段位置与语义已确认（`crc32N(body@15)`）。

> ⚠️ **注意 S2C 与 C2S 头部长度不同**：S2C 是 15 字节（body@15），
> C2S 是 13 字节（body@11 处的 seq 参与校验）。
> 但 **CHANNELINFO 例外**——它是 7 字节头（`450 - 7 = 443` 正好等于其明文长度）。

> 🔧 **代码修正（2026-10-28 下午）**：核验时发现 `src/lls.rs` 曾把这两种头长度
> **混用一个常量**（`S2C_HEADER = 7` 既用于帧定界又用于取 body）。
> 已拆为三个常量并加测试防回归：
> ```rust
> FRAME_FIXED_PREFIX  = 7    // 定界用：cmd+sub+len（两种帧共有）
> S2C_HEADER          = 15   // 普通 S2C 的 body 偏移
> CHANNELINFO_HEADER  = 7    // CHANNELINFO 的 body 偏移
> ```
> 并新增 `RawFrame::verify_crc1()`（`crc1 == crc32N(body)`），
> 用一个**真实 39 字节抓包**做单元测试断言 `verify_crc1()` 为真。

#### S2C 回复的算法（`sub % 14`）

| 回复 | sub | `sub%14` | 算法 | 含义 |
|---|---|---|---|---|
| 登录**成功** | 53 (`0x35`) | 11 | **Skipjack** | 登录被接受 |
| 登录**拒绝** | 199 (`0xc7`) | 3 | RC6 | token/checksum 错误 |

> ⚠️ 早期笔记把 53 记成 Noekeon，是 §3.2 映射表错位的连带错误。

#### ⏳ 已知缺口（诚实标注）

S2C body 的**对称解密尚未实现**（我只实现了 CHANNELINFO 的解码与 C2S 的 AES）。
源码给出的是服务端 `Encrypt` 路径；要对真实 S2C body 解密，需要：
1. 用对应的 `ICryptoGraph::Decrypt` 与**该算法自己的切片密钥**；
2. 注意各算法的**块大小差异**（4/8/16）与可能的自定义 padding。

**目前不影响登录**：客户端可据 `sub=53` 判定成功（已实测），无需解密 body。
若要解 body，rednf 的 `Game/CNCryptoAlgo/*.inc`（LibTomCrypt 移植）是权威参考。

> 方法学：用「已知明文（我自己生成的 token 的 base64）+ 已知密文（抓包）」
> 反推——暴力 pcapKey 所有 16 字节窗口做 AES-128-ECB 解密，
> **唯一命中窗口 `[8:24]`**，且 openssl 独立验证一致。

---

## 四、方法学复盘：为什么能破（可复用的思路）

### 4.1 四个关键转折

| 阶段 | 错误做法 | 正确做法 | 收获 |
|---|---|---|---|
| 定位算法 | 猜"14 种算法之一" | **反汇编找真实调用链** | 发现 token 走 RSA，不是 14 算法 |
| 获取密钥 | 用旧进程的 key | **同进程 lifecycle 内取 key** | 发现密钥每进程随机 |
| 调用函数 | `*outlen` 置 0 | **预置为缓冲区容量** | `Cipher::Decrypt` 从失败变成功 |
| 反推 key | 按推算表切 | **全窗口暴力 + 已知明文** | 唯一命中 `[8:24]` |

### 4.2 最有价值的手法：**已知明文攻击**

我手上有 game 公钥 + 我自己的私钥 → 能**精确生成 token**，
而 token 明文必然出现在登录包里 → 它就成了一块"已知明文"。

有了 (密文, 明文) 对，**任何对称算法都能暴力反推密钥**：
- AES-128-ECB → 暴力 334 字节 key 的所有 16 字节窗口 → 唯一命中
- openssl 独立复算 → 确认不是魔改

### 4.3 已废弃的旧结论（保留作为教训）

- ❌ "会话密钥静态" → 实为**每进程随机**（§7.6）
- ❌ "算法顺序 = Kasumi(0)/Shift(4)/Skipjack(6)/Noekeon(11)" → **错位 10/14 项**，
  实为 **Shift(0)/TwoFish(4)/Kasumi(6)/Skipjack(11)**（§3.2，源码推翻）
- ❌ "切片表 = 按 `GetKeyLength` 累加（节点为 Kasumi16）" → 错在 **0 号是 Shift(8)**
  （§3.3，源码算出 = 暴力反推）
- ❌ "算法选择 `sub % 15`" → 实为 **`sub % 14`**（§3.1）
- ❌ "登录成功回复是 Noekeon" → 实为 **Skipjack**（§3.4，映射表错位的连带错误）
- ❌ "C2S 帧 = 13B 头 + 352 密文 + 48 **明文尾**" → 那 48 字节**也是密文**
  （§3.4，源码 `DispatchPacketHead` 只有 13 字节头）
- ❌ "S2C 帧头是 7 字节" → 实为 **15 字节**（`PacketBuf.h` 的 `PKT_BODY_OFF = 15`）；
  **CHANNELINFO 是例外**（7 字节头，`450-7=443`）
- ❌ "frida hook 全失败" → 实为 **attach 错进程**（§7.10）
- ❌ "裸 256B 喂 RSA 返回 0 = 变换复杂" → 实为 **切分长度不对**
  （正确是整段 `[13:]` 400B 解密，不是 `[157:413]` 256B）
- ❌ "chan 的 key blob 在 `[15:349]`" → 实为 **`[8:342]`**（§2.2）
- ❌ "game.c 里搜不到字符串 = 二进制没有" → game.c **只含代码段**（§一）

---

## 四·附、旧版卡点记录（已解决，存档）

### 4A.1 已知明文攻击（早期失败原因）

413 字节的 C2S 登录包里**应该含我自己算的 RSA token**（256 字节，可精确生成）。
早期拿它当已知明文**直接找裸 256 字节**，暴力搜：

- Rijndael key 切片 × ECB/CBC × 全偏移 → **无命中**
- XOR + 循环位移（`Encryption::Encrypt` 的形态）全参数空间 → **无命中**
- ECB 结构检查（相同明文块→相同密文块）→ body 无重复块，排除纯 ECB

**失败根因**：token 在包里**不是裸 256 字节**，而是
`base64 编码 + 前缀(u32le 0 / u32le 344)`，且外层是 AES-ECB。
**改为搜索 base64 文本 + 正确切分后即命中。**

### 4A.2 美服参考项目也卡在这

`tiles.py` 文档原话：第 60 个帧是 `(0,1)` CHANNELINFO，**"still open"**。
即参考项目自己也没完全解出 CHANNELINFO 之后的链路。

**本篇已解出**：CHANNELINFO 明文结构 + 会话密钥位置 + 会话帧 AES-ECB 全链路。

---

## 五、⭐ 突破点：frida 动态调试已验证可行

**这是本篇最重要的修正。** 之前记录"frida hook 全部失败、插件用裸 syscall 绕过"——
**那个结论是错的**，原因是我 attach 到了错误的进程。

### 5.1 错误根因

```
pgrep -f df_game_r  →  返回多个 PID，第一个是 bash（26870），不是 game
真正的 df_game_r  =  26871（监听 10011 的那个）
```

`pgrep -f` 按完整命令行匹配，把"命令行里含 df_game_r 的 bash"也匹配进来了。
我一直往 bash 上挂 hook，当然全部 access violation。

### 5.2 正确做法（已验证成功）

```bash
# 用监听端口找真实 PID，不要用 pgrep -f
RPID=$(ss -tlnp | grep 10011 | grep -oP "pid=\K[0-9]+" | head -1)
```

在 **26871** 上挂 6 个加密函数探针：

```
成功挂上: Cipher_Encrypt, Cipher_Decrypt, Encryption_Encrypt,
          Encryption_Decrypt, DecryptBody, createEncKey
失败: 无
```

**全部挂上了。** 动态调试这条路是通的，之前的"死路"判断作废。

### 5.3 下一步（明确的打法）

1. 在 `Cipher::Encrypt/Decrypt` 挂 frida，**dump 入参的 key 指针内容 + 明文/密文**
2. 触发一次真实假人登录（Wine 原版能到 RUN，用它当" oracle"）
3. 抓到运行态 session key 后，验证 `type = sub % 15` 选算法 + blob 切片
4. 用抓到的 key 离线解密我抓的 pcap，对上即破

> 关键：`Cipher::Encrypt(int, u8* key, int, u8* in, int, u32* seed)` 的
> **第 2 个参数就是 key 指针**，frida `onEnter` 里 `args[1]` 直接读。

---

## 六、本轮踩的坑（补充 [[07-Rust重写版开发日志]] §六）

| # | 现象 | 根因 | 解法 |
|---|---|---|---|
| 8 | frida hook 全部 access violation | `pgrep -f df_game_r` 匹配到 bash，attach 错进程 | 用 `ss -tlnp | grep 10011` 找真实 PID |
| 9 | CHANNELINFO 解出乱码 | 加密区起点搞错（用了美服的 16/9） | 台服从 offset 7 开始，暴力扫描定位 |
| 10 | key blob 只切出 5 字节 | 把 "ch.11" 的长度前缀当成 blob 长度 | blob 是固定 334 字节，在 `[15:349]` |
| 11 | 美服 tiles 解密台服包全乱码 | 台服 % 15、算法集合不同、blob 内容不同 | 需重新提取台服切片表（未完成） |
| 12 | `/proc/PID/mem` 读密钥表 I/O error | 32 位进程 + 地址在第二 LOAD 段 | 改用 ELF 段映射 vaddr→file offset 直接从二进制读 |

---

## 七、⭐ 2026-10-28 上午：token 验证机制完全解开

本轮**不再猜算法，改为直接定位并调用 game 自己的函数**，拿到了确定结论。

### 7.1 前置纠错：`game.c` 的性质

`game.c`（362 万行）**是 objdump `-d` 输出，只含代码段**，不含 `.rodata` 字符串。
所以"在 game.c 里搜字符串搜不到"是正常的——**不代表二进制里没有**。

代码段地址与运行中 `df_game_r` **逐一对得上**（如 `DecryptBody @ 0848dd0c`），
所以 game.c 是**当前运行二进制的精确反汇编**，可放心作为地址权威。

### 7.2 找到真正的 token 验证函数

从二进制字符串 `[Taiwan, Auth] Decrypt token failed!`（file off `0xb3bf8c` → VA `0x08b83f8c`）
反查引用，定位到：

```
Taiwan::AuthGarenaToken::decrypt(const char* token, int len, GarenaAuthData&)
  @ 0x081731f2     ← 真正的 token 验证入口
```

它的执行链（反汇编逐条读出）：

```c
1. base64_decode(token_str)          // @807ebf4  ← token 在 wire 上是 base64 文本
2. COpensslRSA::Decrypt(...)         // @816c532
3. if (result.size() > 0x68) → "Invalid decrypted token length!"   // 104 字节上限
4. memcpy(authData, result, size-1)  // 注意 len-1
5. 打印 "[Taiwan, Auth] Success!! Uid:%u, ..."
```

### 7.3 决定性发现：用的是 `RSA_public_decrypt`，不是私钥

`COpensslRSA::Decrypt` @ `0x816c532` 实际调用 **`RSA_public_decrypt`**（`0x87eaf60`），
padding 参数 = 1（PKCS#1 v1.5）：

```
816c5cf: call 87eaf60 <RSA_public_decrypt>
816c5b5: movl $0x1, 0x10(%esp)        ← padding = RSA_PKCS1_PADDING
```

**这推翻了此前"token = RSA 私钥签名"的假设**：
服务端是用**公钥做运算**去验证 token，公钥对象在全局 `0x9404754`。

### 7.4 ⭐ 直接调用验证（最强证据）

不靠推理，直接用 frida 调用 game 自己的 `COpensslRSA::Decrypt`，喂入**我自己生成的
`token(21)`**（256 字节，`openssl rsautl -sign -raw` 产出）：

```
输入: token(21) = 8d85c5f4163af0c30dd4e29a7de040af...  (256B)
输出: ret=1, outLen=46
      hex = 00000015 01010101010101010101010101010101
            01010101010101010101010101010101 55914510010403030101
      ↑        ↑                              ↑
    uid=21   32 个 01                    P2 尾部常量
```

**结论：token 格式完全正确，服务端确实能验过。** 这条链路（`base64 → RSA_public_decrypt
→ 剥离填充 → uid + P2残留`）是通的。

### 7.5 ✅ 已解决：wire 里的 token 是 base64 文本，不是裸 RSA 块

早期把抓包 C2S 413B 帧的 `[157:413]`（256 字节）当作"裸 token"喂进 `RSA_Decrypt`：

```
seg[157:413]: ret=0, outLen=0   ← 失败
```

**失败根因**：切分位置错了，且 token 在 wire 上**是 base64 文本**（因为
`AuthGarenaToken::decrypt` 里第一步就是 `base64_decode`）。

**正确切分与结构**（最终确认）：
```
413 = [0:13] 头部 + [13:365] AES-ECB 密文(352B) + [365:413] 尾部(48B)

[13:365] 解密后(352B) = u32le(0) + u32le(344) + base64(token)
                                               ↑ 344 字符 base64
base64 解码 → 256 字节 RSA 块 → RSA_public_decrypt → P1‖uid‖P2
```

### 7.5b 早期对帧结构的三种错误猜测（存档）

```
❌ [0:13] + [13:157](144B) + [157:413](256B)      ← 按 256=token 长度凑的
❌ [0:13] + [13:157](144B=9×16) + ...             ← 按块对齐凑的
✅ [0:13] + [13:365](352B=22×16) + [365:413](48B) ← 实测正确
```
教训：**帧结构不要靠"长度看起来像"去凑，要用已知明文反推。**

### 7.6 ⭐ 决定性修正：会话密钥是**每进程随机**的（推翻昨日结论）

**这是截至目前的根本性发现，解释了此前所有解密失败。**

昨天（PID 26871 那个进程）我 dump 的 `Cipher` 密钥与从 pcap 提取的 blob
**逐字节相同**，据此记录为"密钥静态"。**那个结论是错的**——它只在"同一进程生命周期内"成立。

今天 game 重启后（PID 2120）重新 dump：

```
昨日 key: d7f56ac4aa09c9219b3669859fc39cf9...   (blob)
今日 key: 1c30b8f2bc4c8541af72721e6e530487...   (运行时)
差异字节数: 332 / 334      ← 几乎完全不同！
```

**真相**：
```
game 进程启动 → GlobalData::Init 用 rand() 生成 334 字节会话密钥
              → 存入 Cipher 单例
              → 通过 CHANNELINFO 帧的第 3 字段下发给每个新连接
              → 客户端用这个 key 解密后续所有会话包
```

**所以**：
- 用**旧进程**的 key 解**新进程**的包 = 必然全乱（我此前一直在犯这个错）
- **正确做法**：假人连上后**先收 CHANNELINFO，解析出 334 字节 key**，再用它解密

**对 Rust 实现是利好**：密钥就在协议帧里，**无需逆向密钥生成算法**，
只需正确解析 CHANNELINFO 即可。这与美服参考项目 `channelinfo.py` 的设计完全一致
（field 3 = `bytes[334]` the cipher key blob）。

### 7.7 两套密钥体系（此前混淆过，现澄清）

| 对象 | 位置 | 密钥形态 | 用途 |
|---|---|---|---|
| `Cipher` 单例 | `G_Cipher()` @0x82a713a | **334B，`rand()` 每进程随机** | 14 算法（`sub%14`） |
| `EncryptTool` | `G_EncryptTool()` @0x848e1c6 | 16 slot × 32B，**静态表+时间** | `DecryptBody` 的 Rijndael |

`EncryptTool` 的 16 个 slot 来自静态表 `0x93ab8e0`（内容确认过，是 ASCII 数字串），
`createEncKey` 用 `time(NULL) & 0xF` 选 slot 并逐字节改造。

### 7.8 Cipher::Decrypt 的正确调用方式（踩坑）

`Cipher::Decrypt(this, int type, u8* in, int inlen, u8* out, int* outlen)` 的
**`*outlen` 是入参（输出缓冲区容量），必须预先设置**：

```asm
8097592: mov (%edx),%edx        ← 读 *outlen
8097594: mov %edx,0x10(%esp)    ← 作为"容量"传给底层 ICryptoGraph::Decrypt
```

此前我把 `*outlen` 初始化为 0，底层认为容量为 0 直接拒绝 → 结果全空。
**预置 `*outlen = 8192` 后调用成功返回**（`ret=1`，输出长度 = 输入长度）。

即：**返回值 0 是"容量不够/参数错"，返回值 1 才是成功**，与源码里
`cmp $0x6fffffff` 的分支配合判断。

### 7.9 架构补充：secagent 独立进程 + 共享内存

[知乎那篇](https://zhuanlan.zhihu.com/p/630554511)提到的 TSS SDK 架构，在本机得到验证：

```
secagent (独立进程)
  /dev/shm/sec/tss_sdk_bus_1 ~ bus_12   每个 16781376 字节（16MB）
  /dev/shm/TSS_*_*.STAT
libantisvrimport.so = libtss_sdk.so.1.0.394（md5 相同，31MB 腾讯防外挂 SDK）
  导出 CallDecrypt / TenRijnDael / Cipher / tss_sdk_decrypt_pkg 等
```

**注意：`libantisvrimport.so` 与 `libtss_sdk.so` 是同一个文件（md5 一致）**，
不是两个组件。`libnxencryption.so`（9.9KB）只含 `Adler32`/`EncodeDressString`，
**与 wire 加密无关**（一度被我误认为候选）。

### 7.10 frida 通路已自检通过

之前怀疑"frida 挂不上"，做了自检：

```
ARMED → HOOK_FIRED → CALLED (ret=1036784229)   ← 钩子链路正常
```

所以"hook 0 命中"**不是 frida 的问题，是触发路径没走到那些函数**。
两个已知原因：
1. 重复登录会走 `White Account Success Token reuse login`（复用 token，跳过解密）
2. 快速重连不产生新的 token 校验；且 `robot-wine` 服务 stop 有 90 秒 SIGTERM 超时，
   捕获窗口容易被错过

### 7.11 ✅ 验证：CHANNELINFO 里的 334 字节 = `Cipher` 单例密钥

把 `Cipher` 单例的运行态密钥拿去 CHANNELINFO 明文里搜索：

```
"Cipher 单例密钥" 在 CHANNELINFO 明文中的位置 = offset 8
  [8:342] = 334 字节 = Cipher 单例密钥（逐字节相同）
  [342:346] = u32le(5)
  [346:351] = "ch.11"
```

**同时验证了"每进程随机但同进程稳定"**：
- 同一进程内连续两次新建连接 → CHANNELINFO 里的密钥 **相同**
- 前 8 字节（nonce 区）每次不同 → 这解释了为何"整帧看起来每次在变"

### 7.12 ⭐ 验证：Rijndael key = 会话密钥 `[8:24]`（暴力唯一命中）

用「已知明文 + 已知密文」反推密钥，不再靠推算表：

```
已知密文：raw[13:365]（352 字节，22 块）
已知明文：u32le(0) + u32le(344) + base64(token21)
```

暴力 `pcap_key` 的**所有 16 字节窗口**做 AES-128-ECB 解密：

```
★★ 命中! key 窗口 [8:24] = 9b3669859fc39cf9974472dbc04f9ca7
   （唯一的命中，其余 318 个窗口全部不匹配）
openssl 独立复算 → 结果一致（确认是标准 AES，非魔改）
AES-256 全窗口 → 无命中（确认是 128 位）
```

**端到端最终验证（纯 Python，不依赖 game 二进制）**：
```
AES-128-ECB 解密 raw[13:365] → 352 字节
  [0:4]   u32le = 0
  [4:8]   u32le = 344
  [8:352] base64 → base64 解码 → 256B → RSA 公钥运算
          → uid = 21，P2 完全匹配
与期望明文对比 → 100% 匹配 ✓
```

**至此 lls 加密全部破解。**

### 7.13 ⭐ rednf 源码印证（2026-10-28 下午，第 4 轮）

用户指出 `https://github.com/LoyieKing/rednf`（台服 1031 服务端源码重建）。
拉取到 `<PROJECT_DIR>tools\rednf`（浅克隆 + `--filter=blob:none`，218MB / 36834 文件）后，
**逐项对照，四项全部印证，并推翻我两处错误**：

| 我的结论 | rednf 源码 | 结果 |
|---|---|---|
| `type = sub % 14` | `Cipher/GetCryptoType.inc`：`return key % CRYPTO_GRAPH_MAX;` | ✅ 印证 |
| 14 算法顺序 | `Cipher.h` `enum CRYPTO_GRAPH_TYPE` | ⚠️ **推翻旧表**（0=Shift！） |
| 切片 = 顺序累加 | `Cipher/Initialize.inc`：`key += ks;` | ✅ 印证（我原来算错顺序） |
| Rijndael = `[8:24]` | 源码按 Shift(8)+Rijndael(16) 累加 → `[8:24]` | ✅ **双印证** |
| `crc32` = init/xorout 结构 | `Encryption/crc32.inc`：`seed=~seed; ... return ~seed;` | ✅ 逐行一致 |
| `crc32N` = 两轮 + 低字节折叠 | `Encryption/crc32N.inc` + `_NS_PI_2ND_MakeChecksumTo1Byte.inc` | ✅ 逐行一致 |
| C2S checksum = `crc32N(seq‖明文)` | `PacketDispatcher/doDispatch.inc:105`：`crc32N(data+0xb, len-0xb)` | ✅ 印证 |
| C2S 帧 13B 头 | `DispatchPacketHead`（7+4+2 = 13 字节，packed） | ✅ 印证 |
| S2C 帧 7B 头 | `PacketBuf.h`：`PKT_BODY_OFF = 15` | ❌ **实为 15B** |
| C2S = 13B 头 + 352 密文 + 48 明文尾 | 源码只有 13B 头 | ❌ **48B 也是密文** |

**关键源码摘录**：

```c
// Game/Cipher.h —— 权威算法顺序
enum CRYPTO_GRAPH_TYPE {
    CRYPTO_GRAPH_SHIFT = 0, CRYPTO_GRAPH_RIJNDAEL, CRYPTO_GRAPH_BLOWFISH,
    CRYPTO_GRAPH_RC6, CRYPTO_GRAPH_TWOFISH, CRYPTO_GRAPH_TEA,
    CRYPTO_GRAPH_KASUMI, CRYPTO_GRAPH_XTEA, CRYPTO_GRAPH_NOEKEON,
    CRYPTO_GRAPH_KHAZAD, CRYPTO_GRAPH_CAST5, CRYPTO_GRAPH_SKIPJACK,
    CRYPTO_GRAPH_MULTI2, CRYPTO_GRAPH_ANUBIS, CRYPTO_GRAPH_MAX
};

// Game/Cipher/Initialize.inc —— 切片分发规则
for (int i = 0; i < CRYPTO_GRAPH_MAX; ++i) {
    int ks = m_graphs[i]->GetKeySize();
    if (keyLen >= ks) { m_graphs[i]->Initialize(key, ks); key += ks; keyLen -= ks; }
    else return 0;
}

// Game/CNCrypto.cpp —— 各算法 KeySize/BlockSize（LTC_WRAPPER_DEF 参数）
LTC_WRAPPER_DEF(CNCryptoAnubis,  ..., 0x10, 0x10, ...)   // 块16 钥16
LTC_WRAPPER_DEF(CNCryptoSkipjack,..., 8,    0x0a, ...)   // 块8  钥10
```

**旁证**：`kasumi_setup` / `skipjack_setup` 等算法实现**完整在仓库内**
（`Game/CNCryptoAlgo/*.inc`，LibTomCrypt 移植），且 `skipjack_setup` 内含
`if (keylen != 10) return CRYPT_INVALID_KEYSIZE;` —— 与切片表中 Skipjack = 10 字节对应。

> 📌 这批源码对**以后所有服务端逆向**都是重大利好：14 服务的逻辑都在
> `remake/source/DNFServer/` 下以可读 C++ 形式存在，不必再逐条读反汇编。
> 详见 [[04-rednf服务端重建源码评估]]（角色系统目录）。

---

## 八、当前状态：已完全破解并落地

**全部 ✅**：
- CHANNELINFO 解码 `ror8(b,2)^0xB5`，明文 `[8:342]` = **334B 会话密钥**
- **密钥每进程随机**（`rand()`），随 CHANNELINFO 下发 → **解析帧即可得**
- **14 算法顺序 + 切片表**：源码权威（合计 334）
- 会话帧 = **AES-128-ECB**，key = 会话密钥 `[8:24]`
- C2S 帧 `13B 头 + N×16 密文`；checksum = `crc32N(seq‖明文)`
- S2C 帧 `15B 头`，校验和 = `crc32N(body@15)`
- 明文结构 `u32le(0) + u32le(b64len) + base64(token) + 48B元数据`
- token 验证 = `base64 → RSA_public_decrypt`（公钥，PKCS#1 v1.5）
- token 格式 `P1 ‖ %010X(uid) ‖ P2`
- **Rust 实现已对真实 game 登录成功**（§九）
- **rednf 源码四项印证**（§7.13）

**剩余（非阻塞）**：
- **S2C body 对称解密**：只实现了 CHANNELINFO 与 C2S。要用各算法自己的
  `Decrypt` + 切片密钥 + 注意块大小差异（4/8/16）。**不影响登录**（用 `sub=53` 判定）。
- 其余 13 种算法的 Rust 实现（需要时照 `CNCryptoAlgo/*.inc` 移植即可）

**下一步**：
1. （可选）实现 S2C body 解密，以便看到服务端下发的角色/地图数据
2. 真实 df_game_r 上跑**多假人**（当前已验证单假人，需验证并发与稳定性）

---

## 九、Rust 实现与真实联调（2026-10-28）

### 9.1 代码落地

| 文件 | 内容 |
|---|---|
| `src/lls.rs` | ★ lls 全链路：CHANNELINFO 解码 / 密钥提取 / AES-128-ECB / `KEY_SLICES` / S2C 帧解析 / `FrameReader` |
| `src/crc32.rs` | ★ DNF 专用 CRC32（`crc32` / `crc32N` / `MakeChecksumTo1Byte` / `c2s_checksum`） |
| `src/client.rs` | ★ 登录流程接入 lls（`handshake_or_fallback` → `lls_read_loop`），保留旧流程回退 |
| `src/config.rs` | 新增 `lls_mode`（Auto/Force/Off）+ `lls_handshake_timeout_secs` |
| `examples/live_login.rs` | ★ 真实 game 联调示例（自包含，可直接跑） |
| `examples/verify_lls.rs` | 用抓包数据做端到端验证（含**重建帧与抓包逐字节比对**） |

**配置项**：
```json
{ "lls_mode": "FORCE", "lls_handshake_timeout_secs": 5 }
```
- `Auto`（默认）：优先 lls，读不到 CHANNELINFO 则回退旧的明文流程（兼容模拟游戏服）
- `Force`：必须完成 lls 握手，否则报错（真实联调推荐，便于暴露问题）
- `Off`：完全走旧流程

### 9.2 测试结果

```
✅ 单元测试 113 个全部通过（含切片表自检 4 项）
✅ 示例 verify_lls：重建帧与抓包【逐字节完全相同】
   "✅ 与抓包帧【逐字节完全相同】
       说明：AES 加密 + checksum + 元数据 + 帧头 全部正确"
```

### 9.3 ★ 真实 df_game_r 联调（决定性验证）

```
[3] 等待 CHANNELINFO…
    收到帧 450 字节  sub=1  算法=Rijndael
    会话密钥 334 字节，前四字节 [1C, 30, B8, F2]
[4] 构造 lls 登录帧…
    帧 413 字节，头部 0101009D010000D8E49EEB0000
    checksum 字段: D8E49EEB
[5] 等待登录回复…
    收到回复 39 字节  sub=53  算法=Skipjack
✅ 登录被接受（sub=53）
[6] 连接保持正常（3 秒无新数据）
```

**game 侧日志确证**：
```
[11:36:12] decrypt(153): [Taiwan, Auth] Success!! Uid:21, ...
[11:53:17] decrypt(153): [Taiwan, Auth] Success!! Uid:21, ...   ← ★ Rust 服务产生
[13:04:54] decrypt(153): [Taiwan, Auth] Success!! Uid:22, ...   ← ★ uid=22 独立验证
```

> ★ **uid=22 那一条是关键的排除性验证**：此前只有 uid=21 成功过，
> 无法排除"某些常量恰好对上"的巧合。换成 uid=22 仍成功，
> 证明 **token 里的 uid 被服务端正确解析**，整条链路是真的通了。

**服务侧日志**：
```
DEBUG dnf_robot::lls    CHANNELINFO 结构校验通过：频道名 ch.11
DEBUG dnf_robot::client 假人 0 取得会话密钥（334 字节，头四字节 [1C, 30, B8, F2]）
DEBUG dnf_robot::client 假人 0 已发送 lls 登录帧（413 字节，uid=21）
INFO  dnf_robot::client 假人 0 lls 登录被接受（sub=53, 39 字节）
```
且 `msgType=1` 查询显示 `userState: "RUN"`。

> ⚠️ **踩坑记录**：`config.json` 必须放在**运行目录**（`Config::base_dir()` = exe 所在目录），
> 否则读的是内置默认值（`allow_early_http=false` → 3100/3101 不监听）。
> 生产运行目录：`<ROBOT_DIR>/`。

> ⚠️ **管理台调假人的坑**：`msgType=2` 注册后返回 `newid`，**后续 `msgType=4`/`5` 必须用那个 newid**。
> 我一度对新注册的 uid 发 `{"id":0}`，结果重复登录了旧假人，新假人停在 `STOP` 让人误以为是 lls 失败。

### 9.4 ★ 部署完成：systemd 化 + Wine 退役（2026-10-28 下午）

lls 打通后，把假人服务从"手动 nohup + Wine 并存"正式切换为"systemd 托管 + Wine 退役"。

**切换动作**：

| 步骤 | 内容 |
|---|---|
| 1 | `deploy/install.sh` 安装 `dnf-robot.service`（enabled），日志走 bash 包装器 `run.sh` |
| 2 | 停用 `robot-wine` / `robot-proxy` / `robot-import`（disable） |
| 3 | 卸载 **24 个 wine/xvfb 包**（217MB），删除 Wine 前缀 `/root/.wine-robot` 与 `robot-wine/` |
| 4 | 删除三个废弃单元文件 + daemon-reload |

**磁盘收益**：VM 可用空间 **2.7GB → 6.6GB**（+3.9GB）。

**卸载前做的三层归档**（`<PROJECT_DIR>backups\vm-archive-20261028\`）：

| 归档包 | 内容 |
|---|---|
| `vm-archive.tgz`（20.5MB） | `df_game_r.orig`（打补丁前原版）、配置原版、密钥三件套、旧管理台、proxyserver |
| `wine-archive.tgz`（1.25MB） | `RobotOnLineServer1.exe`、私钥、单元定义原文、包清单 |
| `wine-rpm.tgz`（33MB） | **28 个 RPM 安装包** —— 可**离线重装**，不依赖 EPEL 仓库是否在线 |

> 📌 之所以下载全部 RPM：CentOS 7 与 EPEL 7 均已 EOL（仓库转归档），
> 只留"包清单"将来可能装不回来。现在回退能力是完整的、离线的。

**验证**（卸载后全链路复测）：

```
✅ 服务端 16 个 df_* 进程全在，game 仍监听 10011，Script.pvf 哈希未变
✅ dnf-robot: is-active=active / is-enabled=enabled，3100/3101/3102 全监听
✅ gmweb: active，HTTP 200
✅ 假人真实登录：game 日志 Success!! Uid:21/22/23/24/25/26（多 uid）
✅ 2 个假人同时在线 RUN（id=0 uid=25 + id=1 uid=26）→ 并发初步可行
✅ wine 命令与包完全移除，开机自启的旧服务归零
```

> ⚠️ **CentOS 7 systemd 是 219，不支持 `StandardOutput=append:`**（那是 240+ 语法）。
> install.sh 已改为 bash 包装器 `run.sh` 做日志重定向（gmweb 当初踩过同一个坑）。

---

## 十、资产清单

### 10.1 Rust 代码（`<PROJECT_DIR>tools\dnf-robot`）

| 文件 | 内容 |
|---|---|
| `src/lls.rs` | ★ lls 全链路（CHANNELINFO / 密钥 / AES-ECB / `KEY_SLICES` / S2C 帧 / `FrameReader`） |
| `src/crc32.rs` | ★ DNF CRC32（`crc32`/`crc32N`/`MakeChecksumTo1Byte`/`c2s_checksum`） |
| `src/client.rs` | ★ 登录流程接入（`handshake_or_fallback` → `lls_read_loop` + 旧流程回退） |
| `src/config.rs` | `lls_mode`（Auto/Force/Off）、`lls_handshake_timeout_secs` |
| `examples/live_login.rs` | ★ 真实 game 联调（自包含可跑） |
| `examples/verify_lls.rs` | 抓包数据端到端验证（含重建帧逐字节比对） |
| `deploy/install.sh` | ★ 安装脚本（systemd 单元 + 包装器 + 私钥/配置就位） |
| `deploy/remove-wine.sh` | ★ Wine 退役脚本（卸载 + 清理，留档） |
| `deploy/smoke-test.sh` | 冒烟测试（11 项） |

### 10.2 逆向资产（VM `/root/rev/`）

| 文件 | 内容 |
|---|---|
| `plaintext_413.bin` | ★ 413B 帧的完整明文（400 字节验证产物） |
| `pcap_key.bin` | ★ 从 pcap CHANNELINFO 提取的会话密钥（334B） |
| `ci_keyS.bin` | 另一进程（PID 2120）的会话密钥 |
| `artifacts/frames2.json` | 抓包 9 帧的结构化数据 |
| `full.pcap` / `cap_uid22.pcap` | 原版假人成功登录抓包（含 CHANNELINFO，两个 uid） |
| `crc_vector.json` | CRC 测试向量（uid21/uid22） |
| `game_crc_table.json` | ★ 从 game 运行时 dump 的 CRC 表（256×4B） |
| `swap_key.py` | ★ 把 pcap 密钥灌进 game 单例 + 多切分暴力（**破局关键脚本**） |
| `call_crc.py` / `verify_checksum.py` | ★ 直调 game 的 CRC 函数反推 checksum |
| `find_checksum*.py` / `s2c_probe.py` / `meta_probe.py` | checksum 试探 / S2C 试探 / 元数据验证 |
| `final_verify.py` / `split_test.py` / `ask_key.py` | 端到端验证 / 切分定位 / 询问各算法 key |
| `AuthGarenaToken_decrypt.asm` | token 验证函数反汇编（257 行） |
| `h_cap.py` / `h_token.py` / `call_rsa.py` / `call_dec3.py` / `dump_et.py` / `ck.py` | frida 脚本集 |

### 10.3 源码参照（`<PROJECT_DIR>tools\rednf`）

| 路径 | 内容 |
|---|---|
| `Game/Cipher.h` | ★ `enum CRYPTO_GRAPH_TYPE`（权威算法顺序） |
| `Game/Cipher/Initialize.inc` | ★ 密钥切片分发规则 |
| `Game/Cipher/GetCryptoType.inc` | `key % CRYPTO_GRAPH_MAX` |
| `Game/CNCrypto.cpp` | ★ `LTC_WRAPPER_DEF` 各算法 KeySize/BlockSize |
| `Game/CNCryptoAlgo/*.inc` | ★ 14 算法完整实现（LibTomCrypt 移植） |
| `Game/Encryption/crc32.inc` / `crc32N.inc` | ★ CRC 权威实现 |
| `Game/PacketDispatcher/doDispatch.inc` | ★ C2S 帧结构 + checksum 校验 |
| `Game/PacketBuf.h` / `encFinalize.inc` | ★ S2C 帧偏移常量 + 发包 |
| `Game/TaiwanQueries/decrypt.inc` | ★ `AuthGarenaToken::decrypt` 完整实现 |

**关键脚本用法**：
```bash
# 找真实 game PID（不要用 pgrep -f，会匹配到 bash 包装）
RPID=$(ss -tlnp | grep 10011 | grep -oP 'pid=\K[0-9]+' | head -1)
# 对比密钥是否随进程变化（验证"每进程随机"）
/opt/python3.11/bin/python3.11 /root/rev/ck.py $RPID
# 直接调用 game 的 Cipher::Decrypt（注意 *outlen 要预置容量）
/opt/python3.11/bin/python3.11 /root/rev/call_dec3.py $RPID
# 直调 game 的 CRC 函数反推 checksum
/opt/python3.11/bin/python3.11 /root/rev/verify_checksum.py $RPID
```

**Rust 侧运行**：
```bash
cd <ROBOT_DIR>
cargo test                                   # 113 个测试
cargo run --example verify_lls -- /root/rev  # 抓包端到端验证
cargo run --example live_login -- 21         # 真实 game 联调
```

外部参考：
- [52pojie DNF通讯协议逆向](https://www.52pojie.cn/thread-1563744-1-1.html) —— 帧头结构、14 算法取余
- [GitHub Calden-JJ/110](https://github.com/Calden-JJ/110) —— 美服 110 Python 重写
- [GitHub LoyieKing/rednf](https://github.com/LoyieKing/rednf) —— ★ **台服 1031 服务端源码重建**（本篇 §7.13 印证来源）
- [知乎：记一次折腾DNF本地服务器](https://zhuanlan.zhihu.com/p/630554511) —— TSS SDK / secagent 架构
- [GitHub arx-oioi/AntiCheat-Anogs-Tencent](https://github.com/arx-oioi/-AntiCheat-Anogs-Tencent-) —— 腾讯防护体系

---

## 十一、相关笔记

- [[07-Rust重写版开发日志]] —— 主线（本篇是其 §7.2 的展开）
- [[04-rednf服务端重建源码评估]]（`角色系统/`）—— rednf 源码的价值、构建门槛与版本兼容性
- [[06-服务端机制速查]] —— §十 假人服务对接
- [[../05-任务规划总表]] —— lls 逆向是"真实联调"的前置
- [[02-假人系统接入实战日志]] —— §四 私钥提取、§10.1 BAD_UID 根因

---

## §29 · ★★ 破解「假人进入游戏世界」的完整协议（2026-10-28 深夜）

> 这是让假人**在游戏内真正可见**（计入 `Users`）的关键突破。
> 起因：用户真人上线后反馈「**登录了游戏，但没看到任何假人**」。

### 29.1 现象与定位

**用户在线实测对照**（同一时刻）：

| | Sessions | Users |
|---|---|---|
| 真人 1 个 | `1/600` | **`1/600`** ✅ |
| 假人 185 个 | `185/600` | **`0/600`** ❌ |

**根因**：假人只完成「账号级登录」就停住，**没有走「选角进世界」流程**。

game 日志对照（同一次登录）：

```
真人在 MonitorLoginOK 之后：
  DisPatcher_SetIP::dispatch_sig      ← ★ 上报 mac/ip/mtu（假人缺）
  DB_LoadCharac::_sendResult          ← 加载角色
  CUser::setCharacInfoDetail          ← charac_name(<CHARACTER_A>)
  Inter_LoadCharac / Inter_LoadEtc
  → Users +1                          ★ 进入游戏世界

假人在 MonitorLoginOK 之后：什么都没有
  Inter_MonitorLoginOK() mid(189), charac_no(0), channel_no(0)   ← 到此为止
```

### 29.2 ★ 完整客户端包编号表（rednf `PacketDispatcher.inc`，权威）

```c
m_dispatchers[0]  = DisPatcher_CheckConn
m_dispatchers[1]  = DisPatcher_Login                    // 登录（已实现）
m_dispatchers[2]  = DisPatcher_SetIP                    // ★ 登录后必须立刻发
m_dispatchers[3]  = DisPatcher_Exit
m_dispatchers[4]  = DisPatcher_SelectCharac             // ★★ 选角=进世界
m_dispatchers[5]  = DisPatcher_CreateCharac
m_dispatchers[6]  = DisPatcher_DeleteCharac
m_dispatchers[7]  = DisPatcher_ReturnToSelectCharacter  // 返回选角界面
m_dispatchers[8]  = DisPatcher_GetUserInfo              // 取用户信息
m_dispatchers[9]  = DisPatcher_RecoverStamina
m_dispatchers[10] = DisPatcher_ReqPeer
m_dispatchers[37] = DisPatcher_SetPos
m_dispatchers[38] = DisPatcher_SetArea
m_dispatchers[40] = DisPatcher_FinishLoad               // 完成加载
```

⚠️ **注意**：这**不同于** DB 任务编号表（`W8LT_DBTask/RegistDispatcher.inc` 的
`[3]=DB_Login [7]=DB_LoadCharac [8]=DB_LoadInventory`）——**两套编号，别混用**。

### 29.3 ★ C2S 帧头结构（逐字节实测确认）

```
[0]     cmd = 0x01（客户端 → 服务端）
[1:3]   sub（u16 LE）
[3:7]   total（u32 LE，= 13 + 密文长度）
[7:11]  checksum（u32 LE）= crc32N(u16le(seq) ‖ 明文)
[11:13] seq（u16 LE）
```

**与真人抓包逐字节吻合**：

```
真人 sub=07:  01 07 00 | 0d000000 | be4d8345 | 9401   seq=404
真人 sub=08:  01 08 00 | 1d000000 | 1f140c4f | 9501   seq=405
真人 sub=04:  01 04 00 | 1d000000 | 772d091f | 9601   seq=406
我构造 sub=07: 01 07 00 | 0D000000 | AE1D73E0 | 0100   seq=1   ← 结构一致 ✅
```

### 29.4 ★ SetIP(sub=2) 的字段格式（来自 `dispatch_sig_43.inc`）

```c
packet.get_byte (msg.m_natType)              // 1B
packet.get_int  (msg.m_innerIp)              // 4B
packet.get_int  (msg.m_natIp)                // 4B
packet.get_short(msg.m_natPort)              // 2B
packet.get_int  (msg.m_mtu)                  // 4B
packet.get_int  (msg.m_macLen)               // 4B
packet.get_str  (msg.m_macBuf, 0x41, macLen) // macLen 字节
```

**真人实测值**（game 日志）：
```
nat type=1  inner_ip=29927616(0x01C8A8C0 → <HOST_NAT_IP>)
nat_ip=同   nat_port=50963   mtu=1472
mac_addr=07E2FD440F5BF95B0DF8B7ED91502E29907855EFF419EA8AF0FFD3DE2A705633（64 hex = 32B）
```
⇒ body = 19 + 32 = **51 字节** → 补齐 64 → **总帧 77 字节**
⇒ **正是真人在抓包里发的那个 77 字节包** ✅

之后服务端会 `getSha256UsingSalt(mac)` 算摘要并 `set_nat(...)`。

### 29.5 ⚠️ 当前障碍：需要实现 BlowFish / TwoFish / Noekeon

`crypto_type(sub) = sub % 14`（rednf `Cipher.h` 的 `CRYPTO_GRAPH_TYPE` 顺序）：

| 目标包 | sub | sub%14 | 所需算法 | Rust 现状 |
|---|---|---|---|---|
| Login | 1 | 1 | Rijndael(AES) | ✅ 已实现 |
| **SetIP** | **2** | **2** | **BlowFish** | ❌ **未实现** |
| **SelectCharac** | **4** | **4** | **TwoFish** | ❌ **未实现** |
| GetUserInfo | 8 | 8 | Noekeon | ❌ 未实现 |
| ReturnToSelectCharacter | 7 | 7 | XTea | ❌ 未实现（但 body 为空，无需加密） |

**密钥切片已在 `KEY_SLICES` 里就绪**：
```
(24, 80)   // 2  BlowFish (key 56B, block 8)
(140, 172) // 4  TwoFish  (key 32B, block 16)
(204, 220) // 7  XTea     (key 16B, block 8)
(220, 236) // 8  Noekeon  (key 16B, block 16)
```
加密实现参照 rednf `CNCryptoAlgo/*.inc`（**LibTomCrypt 封装**，`CNCrypto.cpp` 的 `LTC_WRAPPER_DEF`），
即**标准算法**，可直接用 Rust crate（`blowfish` / `twofish`）。

### 29.6 已验证的中间结论

- ✅ **C2S 帧构造完全正确**：`sub=7` 空包发出后，game 日志显示 `DisConnSig ... recv(7)`，连接保持 8 秒不断
- ✅ 服务端**确实收到了**我们发的包（`recv(N)` 计数增加）
- ❌ 但**未触发** `DB_LoadCharac` —— 因为缺 SetIP 前置
- ✅ 登录链路（sub=1 → sub=53）稳定可靠

### 29.7 下一步（实施顺序）

1. 加 `blowfish` + `twofish` crate 依赖
2. `lls.rs` 扩展 `encrypt/decrypt` 支持多算法（按 `sub % 14` 选密钥切片）
3. 发 `SetIP(2)` → 验证 game 日志出现 `DisPatcher_SetIP::dispatch_sig`
4. 发 `SelectCharac(4)` → 验证 `DB_LoadCharac` + **`Users +1`** + 游戏内可见
5. 落地到 dnf-robot 主流程（登录后自动 SetIP → SelectCharac）

### 29.8 抓包与实验资产

- 真人抓包：`/root/rev/real_login.pcap`（162 包，完整"重新选角进世界"过程）
- 实验程序：`tools/dnf-robot/examples/probe_world.rs`（可发任意 sub）
  用法：`cargo run --example probe_world -- <uid> <sub1,sub2,...>`
- 旧假人抓包：`/root/rev/full.pcap`（<ROBOT_BIND_IP>，登录后也发了 4 个包）

---

## §30 · ★★ 原版「Windows 版能行」的真相 + 服务端插件机制（2026-10-28 深夜）

> 起因：用户问「**windows版时怎么就可以？**」
> 结论：**补丁只改了 5 个字节**，而且**它不负责让假人进世界**。

### 30.1 ★ 补丁的全部内容 = 5 个字节

对比 `df_game_r.orig`（36,360,954 B）与 `work/df_game_r`（已 patch）：

```
全文件差异：仅 1 处，5 字节
偏移 0x00BCE194:
  orig : 6d 70 6f 72 74   = "mport"
  patch: 6e 6c 69 6e 65   = "nline"
```

即把 `df_game_r` 里唯一一处字符串：

```c
// 原版
dlopen("libantisvrimport.so")  →  dlsym("GetAntiBotInterfaceAll")
// 打补丁后
dlopen("libantisvrinline.so")  →  dlsym("GetAntiBotInterfaceAll")
```

**周边字符串证实**（两版都有）：
```
"Open Dll %s failed, %s" / "GetAntiBotInterfaceAll" / "dlsym failed, %s" / "127.0.0.1"
```
全文件计数：`libantisvrimport.so` ×1 → 打补丁后 ×0；`libantisvrinline.so` ×0 → ×1。

### 30.2 这两个 .so 的分工（关键澄清）

| 文件 | 大小 | 角色 |
|---|---|---|
| `libantisvrimport.so` | 31,904,293 B | **原版 TSS SDK 反作弊**（= `libtss_sdk.so.1.0.394` 同尺寸）→ **会踢假人** |
| `libantisvrinline.so` | 114,052 B | **「假人友好」替代实现**，导出同一个 `GetAntiBotInterfaceAll` |

**⇒ 补丁的作用 = 「把反作弊换成不踢假人的版本」，`AllowStand=1` 就是「允许站街不判挂机」。**

**⇒ 它【不】负责让假人进入游戏世界。假人进世界仍必须自己跑完客户端协议。**

### 30.3 插件为什么不连 3101（实测结论）

```bash
# 1) 插件已加载进 game
/proc/<game>/maps: libantisvrinline.so + libantisvrimport.so ✅
# 2) 插件日志（重启前后完全一样，只有 2 行）
INFO: 1, 1, <ROBOT_BIND_IP>, 127.0.0.1, 3101, 5A9B...
INFO: Init success!
# 3) game → 3100/3101/3102 连接：无（strace 抓 5 秒也为空）
# 4) 重启 game 后依旧无连接；抓包只有 gmweb 调 3100 的 API 流量
```

**反汇编 `libantisvrinline.so`**（`GetAntiBotInterfaceAll` @0x41b4，引用 `socket/connect/send/dlopen/dlsym`）：
它有一个「**连 3101 并把大 buffer 以 0x400 字节分片 send 出去**」的函数（`connect` @0x34c0）。

**⇒ 插件是「主动上报」模式（push），只在需要时（可疑行为）才连 3101，不是周期性拉取。**
**⇒ 所以它静默是正常的；它不是假人注入通道。**

### 30.4 rednf 里的 TSS SDK 逆向（可直接参考）

`tools/rednf/remake/secsvr/tss_sdk/recon/` 有 **TSS SDK 的完整逆向重建**：

| 文件 | 内容 |
|---|---|
| `src/formmog/tss_sdk/adapter/iantibotinterface.h` | ★ `IAntibotInterface` 18 个纯虚槽声明 |
| `adapter/antibot_client_agent.cpp` | `Initialize` / `AddClient` / `DeleteClient` |
| `adapter/antibot_packets_agent.cpp` | 4 个包处理槽 |
| `adapter/antibot_policy_agent.cpp` | 5 个策略槽 |
| `layout/tss_sdk_pkgs.h` | 插件包结构（`TssSdkPluginUserControl*`）|
| `plugins/proto_proc/tss_sdk_exports_timer_agent.cpp` | 工厂 + `g_antibot_if` |

**接口签名**（权威）：
```cpp
class IAntibotInterface {
    virtual int Initialize(IBusiness* business, char* log_path);
    virtual int AddClient(int game_id, int room_id, unsigned int uin,
                          unsigned int client_ip, TUserInfo* user_info);
    virtual int DeleteClient(int game_id, int room_id, unsigned int uin);
    virtual int OnRecvBufferFromClient(int game_id, int room_id, unsigned int uin,
                                       unsigned char* buf, unsigned short buf_len);
    virtual int ProcessAntiBotInput();
    virtual int CheckTimer(int game_id, int room_id, unsigned int uin);
    virtual void SetLogPath(char* log_path);
    virtual void ShowInfo();
    virtual int P2PAddClient(unsigned int uin, int game_id, unsigned int room_id);
    virtual int P2PDeleteClient(unsigned int uin);
    virtual int RecvBufferForEncrypt(...);
    virtual int RecvBufferForDecrypt(...);
    virtual int IsCmdInUpList(unsigned int uin, int cmd_id);
    virtual int IsCmdInDownList(unsigned int uin, int cmd_id);
    virtual int OnNotifyServer(...);
    virtual int AntiCheatPacket(unsigned int uin, int cmd_id);
    virtual int QueryProtectPolicy(int game_id, int room_id, unsigned int uin, SSafeModePkg* pkg);
    virtual int ForwardData(int game_id, int room_id, unsigned int uin,
                            unsigned int cmd_id, unsigned int data_len, const unsigned char* data);
};
struct TUserInfo { char szPlayerName[64]; int iUserID; unsigned int uiSvrIp; unsigned int uiCltIp; };  // sizeof 76
```
（该 header 声明来自 DWARF `iantibotinterface.h:82`，vtable 18 槽已逐条核对）

### 30.5 本轮验证：SetIP 在服务端重启后**依然有效**

重启 game（新 PID 75144）后重跑实验：

```
[22:29:52] DisPatcher_SetIP::dispatch_sig: (acc_id: 200) (nat type: 1)
  (inner_ip: 16777226) (nat_ip: 16777226) (nat_port: 50963)
  (mac_addr: 0BF392...DCDD) (mtu: 1472)
✅ 连接保持正常（10s 未断开）
```
**⇒ SetIP(2) + BlowFish 链路稳定可复现，不依赖重启前的会话。**

### 30.6 当前完整认知图

```
假人服务（Rust dnf-robot）
  ├─ ✅ 登录(sub=1) → 占用 Sessions          [已实现，185 压测通过]
  ├─ ✅ SetIP(sub=2, BlowFish) → 上报网络信息 [已实现，服务端日志确认]
  ├─ ❌ ReturnToSelectCharacter(sub=7)       [服务端无响应，待查]
  ├─ ❌ GetUserInfo(sub=8)                   [字段已知: short targetId + byte slot]
  └─ ❌ SelectCharac(sub=4, TwoFish)         [被拒; check_error 要求 state==2]

服务端 df_game_r（已打 5 字节补丁）
  ├─ 加载 libantisvrinline.so（豁免假人反作弊）
  └─ 反作弊插件静默待命（只在可疑时上报 3101）

⇒ 缺的那一环 = 「让 state 变成 2 并成功选角」
   · `insert_user` 登录后设 state=3/4
   · `ReturnToSelectCharacList` 才 set_state(2)
   · 而它的 dispatch_sig 无条件会回包 —— 但我们收不到 ⇒ 包未被路由
```

### 30.7 下一步（待定）

**最有价值**：**在 Windows 上跑原版 `RobotOnLineServer1.exe` 并抓包**，直接拿到「进世界」的完整包序列
（原版能行 ⇒ 它必然实现了选角；抓一次即可对照）
备选：反汇编原版 exe（2.6 MB，含完整协议实现）

---

## §31 · ★★★ 假人成功进入游戏世界（2026-10-28 深夜）—— USER 可见！

> **这是整个假人项目的最终突破**：假人不再只占 `Sessions`，而是真正进入游戏世界
> （`Users+1`），**在游戏内可见**。
> 实测：上线 21 个 → **17 个进入世界**（81%，其余为超时）。

### 31.1 ★ 根本原因：账号必须有角色（我卡了整晚的坑）

`DisPatcher_SelectCharac::check_error` 要求 **`m_characList.size() > slot`**：

```c
if (user->get_state() != 2)            return 0x7fffffff;   // ← 这条其实一直满足
if (user->isHumanCertified() != true)  return 0x7fffffff;   // ← 登录时已置 true
...
if (checkPvpEnterCharacter(user, sel) != true) ...
```
而 `checkSelectCharac(slot)`：
```c
if (slot >= 0 && (int)m_characList.size() > slot) { ... return true; }
return false;   // ★ 账号没角色 → 必失败
```

**我整晚一直用「没有角色的影子账号」测试**（uid 200/210/215/220/225 —— 那些是
批量建号时留下的空账号，`chars=0`），所以怎么试都失败：

| uid | 账号 | 角色数 | 选角结果 |
|---|---|---|---|
| 185（**原版用**）| A74427265 | **1** | ✅ 成功 |
| 21 | A9953304 | **1** | ✅ 成功 |
| 200 | A76037435 | **0** | ❌ 被拒 |
| 225 | auto225 | **0** | ❌ 被拒 |

**⚠️ 另一个易混点：`charac_no` ≠ `m_id`（账号 id）**
```
charac_no=21  属于账号 m_id=6
账号 m_id=21  的角色是 charac_no=36
```
服务端 `GetAccountInfo` 查的是 **`member_info.user_id`**（= 账号 m_id），
所以 token 里的 uid 语义是**账号 id**。只要该账号有角色、`slot=0` 就有效。

### 31.2 ★ 完整的「进世界」协议（全部逐字节验证）

```
① 连接 10011 → 收 CHANNELINFO(450B) → 取 334B 会话密钥
   ⚠️ 会话密钥是【每 game 进程共享】的，不是每连接随机
   （所以能用自己会话的密钥解密抓到的原版帧，逐字节比对）

② C2S 帧头 13B：cmd(1) sub(2 LE) total(4 LE) checksum(4 LE) seq(2 LE)

③ sub=1  登录帧 413B
   明文 = u32le(0) + u32le(344) + base64(token,344) + 48B metadata
   （metadata 与原版**逐字节相同**，见 LOGIN_METADATA）
   加密 = Rijndael/AES-128-ECB，key = 会话密钥 [8:24]

④ 收 sub=53（39B）= 登录接受

⑤ ★ sub=4  SelectCharac 29B   ← 关键一步！
   body = 1 字节 slot（补齐到 16）
   加密 = TwoFish（sub%14=4），key = 会话密钥 [140:172] 32B
   实测我们构造的帧与原版抓包**完全相同**：
     0104001d0000004b291db50c00d3e42d704ca00d7e0b5cd39f45e0571c

⑥ 收 sub=300（23B）→ 服务端：
   DB_LoadCharac → setCharacInfoDetail → Inter_LoadCharac → Inter_LoadEtc
   → Users+1 → ★ 游戏内可见
```

**明确【不需要】的东西**（我走过弯路）：
| 项 | 结论 |
|---|---|
| `SetIP`(sub=2) | **不需要**（原版也不发；只有真人客户端发） |
| `ReturnToSelectCharacter`(sub=7) | **不需要** |
| `GetUserInfo`(sub=8) | **不需要** |
| `seq` 具体值 | **不敏感**（原版=12，我们用 1/2/11/12 都一样） |
| `Antibot`(603/605) | **不需要** |

### 31.3 原版 Windows 版为什么能行（用户提问的答案）

1. **补丁只改 5 字节**：`libantisvrimport.so` → `libantisvrinline.so`
   （把原版 TSS 反作弊换成「假人友好」实现，`AllowStand=1` 即允许站街不判挂机）
2. **`libantisvrinline.so` 不负责注入假人** —— 实测它只在检测到可疑行为时才连 3101 上报
   （反汇编 `GetAntiBotInterfaceAll` @0x41b4，`connect` @0x34c0，主动 push 模式）
3. **假人进世界靠的还是客户端协议**（登录 + 选角），原版假人服务实现了完整协议
4. **原版用的账号是有角色的正式假人账号** —— 这才是它能成功的关键

### 31.4 Rust 落地（已实现并验证）

`src/lls.rs` 新增：
```rust
/// SelectCharac(sub=4) —— 让假人真正进入游戏世界
pub fn build_select_charac_frame(cipher: &LlsCipher, slot: u8, seq: u16) -> Result<Vec<u8>> {
    build_frame(cipher, 1, 4, seq, &[slot])
}
```
`src/client.rs` 登录接受后追发，并做 **slot 0→8 重试**（应对角色不在 0 号槽的账号），
成功判据 = 回复不是 `sub=199`。

**验证结果**：
```
上线 21 个假人 → Sessions (21/600)  Users (17/600)   ★★★
日志：假人 18 ★ 已进入游戏世界（slot=0，选角回复 sub=300，23 字节）
```

### 31.5 多算法支持（`src/lls.rs`）

`sub % 14` 选算法，已实现并**经原版密文交叉验证**：

| algo | 名称 | key 切片 | 块 | 用途 |
|---|---|---|---|---|
| 1 | Rijndael/AES-128-ECB | `[8:24]` 16B | 16 | **登录**（sub=1）|
| 2 | BlowFish（**必须 BigEndian**） | `[24:80]` 56B | 8 | SetIP（sub=2）|
| 4 | TwoFish | `[140:172]` 32B | 16 | ★ **选角**（sub=4）|
| 7 | XTea（32 轮，delta 0x9E3779B9） | `[204:220]` 16B | 8 | 空体包 |
| 11 | Skipjack | `[268:278]` | 8 | 登录回复 sub=53 |

**补齐规则**：密文按 **16 字节**对齐（不是按算法块大小）——
真人 SetIP 的 body 51B 被补到 64B（总帧 77B），而非 BlowFish 块 8 的倍数 56。

### 31.6 实验与抓包资产

- `examples/probe_world.rs`：可发任意 sub / 任意 slot / BURST 模式 /
  `KEY_HEX+DECRYPT_HEX+ALGO` 离线解密模式
- 原版抓包：`/root/rev/win_robot.pcap`（proxyserver↔Windows:3102 隧道，含完整登录+选角帧）
- proxyserver 已恢复到 `/root/proxyserver/`（`./proxyserver <ROBOT_BIND_IP> <HOST_NAT_IP> 3102`）
