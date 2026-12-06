# 参考材料索引

本项目在实现过程中参考的外部资料与内部笔记。

---

## 一、服务端源码与逆向参考

| 资料 | 来源 | 用途 |
|---|---|---|
| **70 端服务端源码（717 文件）** | 本地 `tools/s3a3_src/`（未公开） | 验证协议结构、函数偏移 |
| **86 端服务端（S4A12）** | https://codeberg.org/rewio/ServerS4A12 | 组队/副本完整实现，含 `PartyHandler.cs`、`PartyInfoNotiBuilder.cs` |
| **rednf 源码** | 本地 `tools/rednf/source/` | 精确还原 `send_party_ipinfo`、`ResPeer` 分支、STUN 协议 |
| **客户端逆向源码（40JP）** | **GitHub: https://github.com/aiwalkerstudio/rednf-client**（`knowledge/archive/40jp-reverse-source/`）| 逆向 DNF 日服客户端 ARAD.exe（2006-06-13），577K 行 C++ 还原源码；用于验证客户端 UI 行为、NOTI 处理 |

---

## 二、服务端部署参考

| 资料 | 链接 |
|---|---|
| **1995chen/dnf 一键端（Docker）** | https://hub.docker.com/r/1995chen/dnf |
| **绿联 NAS 部署教程** | https://club.ugnas.com/forum.php?mod=viewthread&tid=2523 |
| **飞牛 OS 部署教程** | https://club.fnnas.com/forum.php?mod=viewthread&tid=44850 |
| **台服 DNF 假人管理系统（Windows 原版）** | https://pv.paijishu.net/archiver/tid-8046.html |

**关键信息**（来自上述教程）：
> "联机使用的 UDP 端口，如不通则无法组队联机，PVP 等，各自游玩不影响"
> `2311-2313/udp` # df_stun_r 组队端口，此端口无法修改

---

## 三、社区情报

| 资料 | 链接 |
|---|---|
| **台服 DNF 吧（精品贴）** | https://tieba.baidu.com/f/good?kw=%CC%A8%B7%FEdnf |
| **贴吧：搭建假人系统** | https://tieba.baidu.com/p/8631814952 |
| **B 站：台服 DNF 假人配置教程** | https://www.bilibili.com/video/BV1vk2DBSEmB/ |
| **图文教程（jijianblog）** | https://jijianblog.com/archives/536/ |

---

## 四、技术资料

### LLS 协议
- **C2S header**：13 字节（cmd u8, sub u16, total u32, checksum u32, seq u16）
- **S2C header**：15 字节
- **14 种加密算法**：Cast5、Blowfish、RC6、Twofish、Kasumi、XTea、Khazad、Skipjack、Rijndael 等
- **详见**：`notes/09-lls协议解析.md`

### DP2 插件（服务端扩展）
- **文档**：`/dp2/lua/df/doc/dpx_game.lua`
- **关键 API**：
  ```
  dpx.register_custom_dispatcher(packId, handler, handleType)
  dpx.new_packet(packId, packType)
  dpx.get_packet_buffer(buf)
  sym.alienfunc(name)
  ```
- **详见**：`notes/38-dp2插件实战笔记.md`、`notes/39-dp2热重载.md`

### 组队协议
| 命令 | 名称 | 说明 |
|---|---|---|
| **CMD 10** | ReqPeer | 邀请（要求 `state ∈ {3,6,8}`）|
| **CMD 11** | ResPeer | 接受 |
| **NOTI 7** | REQUEST_PEER | `inviter_uid u16 + req_type u8 + cookie u32` |
| **NOTI 8** | RESPONSE_PEER | 接受成功 |
| **NOTI 9** | PARTY_INFO | 队伍信息（8 槽 × 5 字节）|
| **NOTI 11** | USER_UDP_IP_PORT | 队友 UDP 地址 |
| **NOTI 22** | USER_POSITION | 队友位置同步 |

- **详见**：`notes/16-2026-11-10-ACT12假人组队实现机制.md`、`notes/156-2026-12-04.md`

### P2P / STUN
- **STUN 端口**：2311（RealIP）/ 2312（NAT）/ 2313（PortRestrict）
- **协议**：请求 1 字节 type；响应 7 字节（type=2 + ip + port）
- **详见**：`tools/rednf/source/DNFServer/StunServer/`

### relay 协议（副本同步）
- **端口**：7200（TCP + UDP）
- **帧格式**：`[u16 a][u16 len][u32][u32][u8 type][body]`
- **详见**：`notes/100-2026-11-30-relay转发实测成功.md`

---

## 五、内部笔记索引

完整索引见 `notes/_INDEX.md`（156 篇）。

### 重点笔记

| 主题 | 笔记 |
|---|---|
| **项目总纲** | `00-总纲.md` |
| **架构** | `01-假人系统整体架构.md` |
| **LLS 协议** | `09-lls协议解析.md` |
| **ACT12 组队机制** | `16-2026-11-10-ACT12假人组队实现机制.md` |
| **DP2 插件实战** | `38-dp2插件实战笔记.md` |
| **全链路打通** | `43-2026-11-30-全链路打通PacketGuard建队成功.md` |
| **token 破解** | `49-2026-11-30-token算法完全破解.md` |
| **建队成功** | `121-2026-12-02-全链路打通与自动建队成功.md` |
| **P2P 问题** | `156-2026-12-04-建队后不修改P2P地址来源.md` |

---

## 六、本项目自研内容

以下为本项目原创（参考上述资料，实现原创）：

| 模块 | 说明 |
|---|---|
| **Rust 假人客户端** | 纯 Rust，单进程管理 1000+ 假人 |
| **14 种加密算法** | 全部独立 Rust 实现 |
| **DP2 插件脚本** | `Work_Reload.lua`（组队/保活/可见性）|
| **组队建队逻辑** | PB4 直接建队 + 原生 CMD 10/11 混合 |
| **假人保活** | 防 30 秒 NotResponseTimeout 踢线 |
| **地图拓扑生成** | `gen_topo*.py`（城镇地图可视化）|

---

## 七、免责声明

DNF（地下城与勇士）游戏内容、协议、美术素材版权归 **Neople / Nexon** 所有。
本项目的源码与笔记仅供**私服/单机环境的学习研究**，不得用于任何官方服务器或商业用途。