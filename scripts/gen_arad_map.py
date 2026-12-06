#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""生成阿拉德大陆城镇区域映射图（HTML 可视化 + Markdown 表格）

数据来源（全部 PVF 权威）：
  town/*.twn          → 城镇名、area 清单、小地图坐标、通往关系、gate 落点
  map/*.map           → [virtual movable area] 可走矩形、[NPC] 坐标、[animation] 布景
  npcname.lst         → NPC 名称（编码有问题，改用人工对应表）

输出：
  /root/arad_map.html    → 可视化映射图（浏览器打开）
  docs/城镇区域映射表.md  → Markdown 数据表
"""
import json, re, sys, os

# ---------- NPC 中文名（按 npcname.lst 的 id + 游戏内实际名称人工对应）----------
# 说明：PVF 的 npcname.lst 中文部分是双重编码损坏（Big5 误解码后再转 CJK），
# 只能人工对应。id 来自 map 文件 [NPC] 段的第一个数字。
NPC_NAMES = {
    1: "赛丽亚",        2: "铁匠·林纳斯",   3: "蕾雅",          4: "夏洛克",
    5: "公会管理员",    6: "卡妮娜",        7: "G.S.D",         8: "卡坤",
    9: "博肯",          10: "罗莉安",       11: "迪莱",         12: "桑德尔",
    13: "洛巴赫",       14: "月光酒馆老板", 15: "米内特",       16: "土罐",
    17: "凯丽",         18: "诺顿",         19: "拍卖行管理员", 20: "艾丽丝",
    21: "赛丽亚(西海岸)", 22: "仓库",       23: "分解机管理员", 24: "奥尔加",
    25: "风振",         26: "辛达",         27: "加尔",         28: "布万加",
    29: "雅妮丝",       30: "暗精灵",       34: "吟游诗人",     36: "商人",
    38: "占卜师",       45: "炼金术士",     57: "铁匠",
}

TYPE_CN = {"normal": "街道", "gate": "赛丽亚房间", "dungeon gate": "副本门",
           "use private store": "街道(可摆摊)"}
TOWN_CN = {1: "艾尔文防线", 2: "赫顿玛尔", 3: "西海岸",
           4: "阿法利亚临时营地", 5: "斯顿雪域", 6: "根特"}

# area 中文名（按地图文件名 + 游戏内实际位置对应）
AREA_CN = {
    (1, 0): "艾尔文防线·主街", (1, 1): "艾尔文·赛丽亚房间（格兰之森入口旁）",
    (1, 2): "艾尔文·副本门（格兰之森）",
    (2, 0): "赫顿玛尔·主街（凯丽·风振）", (2, 1): "赫顿玛尔·市政街",
    (2, 2): "赫顿玛尔·拍卖行街", (2, 3): "赫顿玛尔·北街",
    (2, 4): "赫顿玛尔·月光酒馆（副本门）", (2, 5): "赫顿玛尔·赛丽亚房间",
    (2, 6): "赫顿玛尔·副本门（洛兰）", (2, 7): "赫顿玛尔·副本门2",
    (2, 8): "赫顿玛尔·通往斯顿雪域", (2, 9): "赫顿玛尔·通往北方",
    (3, 0): "西海岸·主街", (3, 1): "西海岸·魔法师公会街",
    (3, 2): "西海岸·赛丽亚房间", (3, 3): "西海岸·副本门（格兰之森）",
    (3, 4): "西海岸·天空之城入口", (3, 5): "西海岸·副本门2",
    (3, 6): "西海岸·天空之城2", (3, 7): "西海岸·通往死亡峡谷",
    (3, 8): "西海岸·韦斯特街", (3, 9): "西海岸·堕落之都入口",
    (3, 10): "西海岸·陌路者要塞入口",
    (4, 0): "阿法利亚·主街", (4, 1): "阿法利亚·赛丽亚房间",
    (4, 2): "阿法利亚·副本门", (4, 3): "阿法利亚·副本门2",
    (4, 4): "阿法利亚·副本门3", (4, 5): "阿法利亚·通往艾尔文",
    (5, 0): "斯顿雪域·主街", (5, 1): "斯顿雪域·赛丽亚房间",
    (5, 2): "斯顿雪域·副本门", (5, 3): "斯顿雪域·副本门2",
    (6, 0): "根特·市场街", (6, 1): "根特·工坊街",
    (6, 2): "根特·副本门1", (6, 3): "根特·副本门2",
    (6, 4): "根特·赛丽亚房间", (6, 5): "根特·皇宫",
}


def load():
    areas = json.load(open('/root/area_table_full.json'))
    minimap = json.load(open('/root/town_minimap.json'))
    npcs = json.load(open('/root/area_npcs.json'))
    return areas, minimap, npcs


def build_rows():
    areas, minimap, npcs = load()
    rows = []
    for r in sorted(areas, key=lambda x: (x["v"], x["a"])):
        v, a = r["v"], r["a"]
        key = "v%d_%d" % (v, a)
        b = r["big_virt"] or r["big_town"] or (0, 0, 0, 0)
        np_ = npcs.get(key, {}).get("npcs", [])
        # minimap 坐标
        mm = None
        for x in minimap.get(str(v), {}).get("areas", []):
            if x["a"] == a:
                mm = x
                break
        rows.append({
            "v": v, "a": a, "town": TOWN_CN.get(v, "?"),
            "name": AREA_CN.get((v, a), "?"),
            "map": r["map"], "type": r["type"], "type_cn": TYPE_CN.get(r["type"], r["type"]),
            "box": [b[0], b[1], b[2], b[3]],
            "w": b[2] - b[0], "h": b[3] - b[1],
            "npcs": [{"x": n["x"], "y": n["y"],
                      "id": n.get("id", 0),
                      "name": NPC_NAMES.get(n.get("id", 0), "NPC#%d" % n.get("id", 0))}
                     for n in np_],
            "minimap": mm["minimap"] if mm else None,
            "extra": mm["extra"] if mm else "",
        })
    return rows


def write_markdown(rows, path):
    lines = ["# 阿拉德大陆 · 城镇区域完整映射表", "",
             "> 数据来源：`Script.pvf` 的 `town/*.twn` + `map/*.map`",
             "> - 可走矩形：`[virtual movable area]`（地面带）",
             "> - NPC 坐标：`[NPC]` 段",
             "> - 小地图坐标：`.twn` 的 `[minimap rect]`",
             "> - 已用真人实测校验：v2a1 实测 X 26~3765 / Y 223~330",
             ""]

    cur_v = None
    for r in rows:
        if r["v"] != cur_v:
            cur_v = r["v"]
            lines.append("")
            lines.append("## %s（vill=%d）" % (r["town"], r["v"]))
            lines.append("")
            lines.append("| area | 区域名称 | 地图文件 | 类型 | 宽×高 | 可走X | 可走Y | 小地图坐标 |")
            lines.append("|---|---|---|---|---|---|---|---|")
        lines.append("| **a%d** | %s | `%s` | %s | %d×%d | %d~%d | %d~%d | %s |" % (
            r["a"], r["name"], r["map"].replace("map/", ""), r["type_cn"],
            r["w"], r["h"], r["box"][0], r["box"][2], r["box"][1], r["box"][3],
            "%d,%d~%d,%d" % tuple(r["minimap"]) if r["minimap"] else "-"))

        if r["npcs"]:
            lines.append("")
            lines.append("  **NPC 位置**：")
            lines.append("")
            lines.append("  | NPC | 坐标 | 说明 |")
            lines.append("  |---|---|---|")
            for n in r["npcs"]:
                lines.append("  | %s | (%d, %d) | %s |" % (
                    n["name"], n["x"], n["y"],
                    "街道左段" if n["x"] < r["w"] * 0.35 else
                    ("街道中段" if n["x"] < r["w"] * 0.7 else "街道右段")))
        if r["extra"]:
            lines.append("")
            lines.append("  > 额外参数：`%s`" % r["extra"])
    open(path, 'w', encoding='utf-8').write("\n".join(lines))
    print("  ✓ Markdown → %s（%d 行）" % (path, len(lines)))


def write_html(rows, path):
    """生成可视化 HTML：每个城镇一块，横向条形图表示街道长度，标出 NPC 位置"""
    max_w = max(r["w"] for r in rows if r["w"] > 0) or 1

    def seg_color(t):
        return {"normal": "#4a9eff", "gate": "#ff9f43",
                "dungeon gate": "#e74c3c",
                "use private store": "#2ecc71"}.get(t, "#95a5a6")

    parts = ["""<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<title>阿拉德大陆 · 城镇区域映射图</title>
<style>
*{box-sizing:border-box}
body{font-family:"Microsoft YaHei","PingFang SC",sans-serif;background:#1a1a1e;color:#e8e8ec;margin:0;padding:24px}
h1{font-size:22px;margin:0 0 4px;color:#fff}
.sub{color:#8b8b96;font-size:13px;margin-bottom:24px}
.town{background:#24242b;border-radius:10px;padding:18px 20px;margin-bottom:18px;border-left:4px solid #4a9eff}
.town h2{font-size:17px;margin:0 0 14px;color:#fff}
.town h2 .vid{color:#6b6b78;font-size:13px;font-weight:400;margin-left:8px}
.area{margin-bottom:14px}
.area .hd{display:flex;align-items:baseline;gap:10px;margin-bottom:4px;font-size:13px}
.area .an{font-weight:600;color:#fff;min-width:190px}
.area .mp{color:#6b6b78;font-family:monospace;font-size:11px}
.area .dim{color:#8b8b96;font-size:11px;margin-left:auto}
.bar{position:relative;height:26px;background:#1a1a1e;border-radius:5px;overflow:visible}
.fill{position:absolute;top:0;height:100%;border-radius:5px;opacity:.28}
.road{position:absolute;top:11px;height:4px;border-radius:2px}
.npc{position:absolute;top:50%;transform:translate(-50%,-50%);width:9px;height:9px;
     background:#ffcc00;border:2px solid #1a1a1e;border-radius:50%;cursor:pointer;z-index:5}
.npc:hover{transform:translate(-50%,-50%) scale(1.6)}
.npc .tip{display:none;position:absolute;bottom:16px;left:50%;transform:translateX(-50%);
          background:#000;color:#ffcc00;padding:3px 8px;border-radius:4px;font-size:11px;
          white-space:nowrap;z-index:10;border:1px solid #ffcc00}
.npc:hover .tip{display:block}
.lg{display:flex;gap:18px;font-size:12px;color:#8b8b96;margin-bottom:16px;flex-wrap:wrap}
.lg i{display:inline-block;width:11px;height:11px;border-radius:3px;margin-right:5px;vertical-align:-1px}
</style></head><body>
<h1>阿拉德大陆 · 城镇区域映射图</h1>
<div class="sub">数据来源：Script.pvf 的 town/*.twn + map/*.map（[virtual movable area] / [NPC] 段）· 条形长度按真实可走宽度等比缩放</div>
<div class="lg">
  <span><i style="background:#4a9eff"></i>街道</span>
  <span><i style="background:#ff9f43"></i>赛丽亚房间</span>
  <span><i style="background:#e74c3c"></i>副本门</span>
  <span><i style="background:#2ecc71"></i>可摆摊街道</span>
  <span><i style="background:#ffcc00;border-radius:50%"></i>NPC（悬停看名字）</span>
</div>
"""]

    cur_v = None
    for r in rows:
        if r["v"] != cur_v:
            if cur_v is not None:
                parts.append("</div>")
            cur_v = r["v"]
            parts.append('<div class="town"><h2>%s<span class="vid">vill=%d · %d 个区域</span></h2>'
                         % (r["town"], r["v"], sum(1 for x in rows if x["v"] == r["v"])))
        w_pct = 100.0 * r["w"] / max_w
        col = seg_color(r["type"])
        parts.append('<div class="area">')
        parts.append('<div class="hd"><span class="an">a%d · %s</span>'
                     '<span class="mp">%s</span>'
                     '<span class="dim">%d×%d · X[%d,%d] Y[%d,%d]</span></div>'
                     % (r["a"], r["name"], r["map"].replace("map/", ""),
                        r["w"], r["h"], r["box"][0], r["box"][2], r["box"][1], r["box"][3]))
        parts.append('<div class="bar" style="width:%.1f%%">' % max(2.0, w_pct))
        parts.append('<div class="fill" style="width:100%%;background:%s"></div>' % col)
        parts.append('<div class="road" style="width:100%%;background:%s"></div>' % col)
        for n in r["npcs"]:
            if r["w"] <= 0:
                continue
            pct = 100.0 * (n["x"] - r["box"][0]) / max(1, r["w"])
            pct = max(0, min(100, pct))
            parts.append('<div class="npc" style="left:%.1f%%"><span class="tip">%s (%d,%d)</span></div>'
                         % (pct, n["name"], n["x"], n["y"]))
        parts.append('</div></div>')
    parts.append("</div></body></html>")
    open(path, 'w', encoding='utf-8').write("\n".join(parts))
    print("  ✓ HTML → %s（%d 行）" % (path, len(parts)))


if __name__ == "__main__":
    rows = build_rows()
    print("  共 %d 个区域" % len(rows))
    write_markdown(rows, '/root/城镇区域映射表.md')
    write_html(rows, '/root/arad_map.html')
    # 统计
    from collections import Counter
    c = Counter(r["type"] for r in rows)
    print("  类型分布：", dict(c))
    print("  NPC 总数：", sum(len(r["npcs"]) for r in rows))
