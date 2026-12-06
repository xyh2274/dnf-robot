# 贴吧发帖文案（已归档项目）

> 用于发布到贴吧/社区分享，强调「不再开发 + 仅用于学习 Rust」。

---

# 【开源归档】DNF 台服假人系统 - Rust 实现（学习用，已停止开发）

## 说明

这个项目**仅用于学习 Rust**（网络协议 / 加密算法 / 异步并发 / 逆向方法论），
已**停止开发**，代码和笔记保持现状，不再维护。

**GitHub**：https://github.com/xyh2274/dnf-robot

## 为什么开源

作者已经不再开发了，把 **156 篇逆向笔记 + Rust 源码**放出来，
希望能给同样在折腾 DNF 私服 / 学习 Rust 的朋友一点参考。

## 技术内容（学习导向）

- ✅ LLS 协议 + 14 种加密算法（纯 Rust 从零实现）
- ✅ 假人客户端：1000+ 并发（Tokio）
- ✅ 假人组队（服务端 DP2 Lua 插件）
- ✅ relay 7200 副本同步协议破解
- ✅ Ghidra 逆向 + rednf 源码对照

## 已知问题（未解决，供参考）

- ⚠️ 跨机真人组队：P2P 打洞受 NAT 类型影响（nat_type=4 失败）
- 🚧 假人进副本打怪：relay 已通，AI 行为未完成

## 参考资源（本项目的参考资料）

### 服务端源码与实现
- **86 端 S4A12（组队完整实现）**：https://codeberg.org/rewio/ServerS4A12
  - 含 `PartyHandler.cs`、`PartyInfoNotiBuilder.cs`、`Dungeon-Flow-FG.cs`
  - 注释直接引用 `df_game_r` 函数地址，与 70 端二进制一致
- **1995chen/dnf 一键端（Docker）**：https://hub.docker.com/r/1995chen/dnf
- **台服 DNF 假人管理系统（Windows 原版）**：https://pv.paijishu.net/archiver/tid-8046.html

### 部署教程
- **绿联 NAS 搭建 DNF 私服**：https://club.ugnas.com/forum.php?mod=viewthread&tid=2523
- **飞牛 OS 部署**：https://club.fnnas.com/forum.php?mod=viewthread&tid=44850
- **B 站假人配置教程**：https://www.bilibili.com/video/BV1vk2DBSEmB/
- **图文教程（jijianblog）**：https://jijianblog.com/archives/536/

### 社区情报
- **台服 DNF 吧（精品贴）**：https://tieba.baidu.com/f/good?kw=%CC%A8%B7%FEdnf
- **贴吧：搭建假人系统**：https://tieba.baidu.com/p/8631814952

### 关键协议资料（仓库内）
- **LLS 协议**：`robot/src/lls.rs` + `notes/09-lls加密逆向.md`
- **组队协议**：`notes/16-2026-11-10-ACT12假人组队实现机制.md`
- **P2P/STUN**：`notes/155-2026-12-03-假人UDP端口与组队描述.md`
- **relay 协议**：`notes/100-2026-11-30-relay转发实测成功.md`
- **DP2 插件**：`notes/38-dp2插件实战笔记.md`

### 免责声明参考
- **Neople / Nexon**：DNF 游戏内容、协议、美术素材版权所有者
- 本项目仅引用公开资料与技术文档，未复制第三方源码

## 仓库结构

```
robot/     Rust 假人客户端（src 25 个模块 + docs 27 篇）
notes/     逆向笔记 156 篇 + 索引
scripts/   辅助脚本（地图生成 / 名单生成）
docs/      参考材料索引（本文件）
```

## 免责

- 仅限私服 / 单机学习研究
- DNF 版权归 Neople / Nexon
- 禁止商业用途
- 笔记已脱敏（无真实账号 / IP / 密钥）

## 求反馈（如果还有人在做）

1. 跨机组队 P2P 你们怎么解决的？（STUN / 打洞 / relay 策略）
2. 假人进副本的怪物同步方案？（ACT12 的虚拟对端思路是否可行）
3. 有没有更优雅的假人 AI 方案？

---

## 发帖检查清单

- [ ] 仓库已确认 PUBLIC
- [ ] README 归档声明可见
- [ ] 敏感信息已脱敏（账号/IP/密钥）
- [ ] 贴吧帖子已附 GitHub 链接
- [ ] 参考资源链接已附（本文件「参考资源」章节）
- [ ] 评论区可回复技术问题（但作者不承诺维护）