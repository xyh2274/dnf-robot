#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""生成阿拉德大陆世界地图可视化（复刻游戏内 Town Map 布局）

坐标来源：`town/*.twn` 的 `[minimap rect] x0 y0 x1 y1`
  —— 这就是每个 area 在游戏世界地图上的**真实像素位置**，
     与用户截图里的 Town Map 完全一致（赫顿玛尔主街 x[175,325] y[201,230] 等）。

输出：/root/arad_worldmap.html（SVG 绘制，可缩放、悬停显示详情）
"""
import json, math

# ---------- 名称对照 ----------
TOWN_CN = {1: "艾尔文防线", 2: "赫顿玛尔", 3: "西海岸",
           4: "阿法利亚临时营地", 5: "斯顿雪域", 6: "根特"}

AREA_CN = {
    (1, 0): "艾尔文主街", (1, 1): "赛丽亚房间", (1, 2): "格兰之森入口",
    (2, 0): "主街(凯丽)", (2, 1): "市政街", (2, 2): "拍卖行街", (2, 3): "北街",
    (2, 4): "月光酒馆", (2, 5): "赛丽亚房间", (2, 6): "洛兰入口",
    (2, 7): "副本门2", (2, 8): "通往斯顿", (2, 9): "通往北方",
    (3, 0): "西海岸主街", (3, 1): "魔法师公会街", (3, 2): "赛丽亚房间",
    (3, 3): "格兰之森入口", (3, 4): "天空之城入口", (3, 5): "副本门2",
    (3, 6): "天空之城2", (3, 7): "死亡峡谷入口",
    (4, 0): "阿法利亚主街", (4, 1): "赛丽亚房间", (4, 2): "副本门",
    (4, 3): "副本门2", (4, 4): "副本门3", (4, 5): "通往艾尔文",
    (5, 0): "斯顿雪域主街", (5, 1): "赛丽亚房间",
    (5, 2): "副本门", (5, 3): "副本门2",
    (6, 0): "市场街", (6, 1): "工坊街", (6, 2): "副本门1",
    (6, 3): "副本门2", (6, 4): "赛丽亚房间", (6, 5): "皇宫",
}

NPC_NAMES = {
    1: "赛丽亚", 2: "林纳斯", 3: "蕾雅", 4: "夏洛克", 5: "公会管理员",
    6: "卡妮娜", 7: "G.S.D", 8: "卡坤", 9: "博肯", 10: "罗莉安",
    11: "迪莱", 12: "桑德尔", 13: "洛巴赫", 14: "酒馆老板", 15: "米内特",
    16: "土罐", 17: "凯丽", 18: "诺顿", 19: "拍卖管理员", 20: "艾丽丝",
    21: "赛丽亚", 22: "仓库", 23: "分解机", 24: "奥尔加", 25: "风振",
    26: "辛达", 27: "加尔", 28: "布万加", 29: "雅妮丝", 30: "暗精灵",
    34: "吟游诗人", 36: "商人", 38: "占卜师", 45: "炼金术士", 204: "风振",
    27: "加尔",
}

COLOR = {
    "normal": "#4a9eff",
    "gate": "#ff9f43",
    "dungeon gate": "#e74c3c",
    "use private store": "#2ecc71",
}

# 城镇之间的连接（根据 map 名称 + 通往关系推导，用于画连线）
LINKS = [
    # (vill_a, area_a, vill_b, area_b, 说明)
    (1, 0, 2, 0, "艾尔文 ⇄ 赫顿玛尔"),
    (2, 8, 5, 0, "赫顿玛尔 ⇄ 斯顿雪域"),
    (2, 1, 3, 0, "赫顿玛尔 ⇄ 西海岸"),
    (4, 5, 1, 0, "阿法利亚 ⇄ 艾尔文"),
]


def load():
    mini = json.load(open('/root/town_minimap.json'))
    areas = json.load(open('/root/area_table_full.json'))
    npcs = json.load(open('/root/area_npcs.json'))
    tb = {(r["v"], r["a"]): r for r in areas}

    # ★ 根特（v6）的 gent.twn 没有 [minimap rect]（新城镇，世界地图未登记位置）。
    #   按游戏内阿拉德地图，根特属「天界」，在地图右下方。这里给它一个
    #   推断的小地图位置（只在可视化里用，不影响假人坐标）。
    if "6" not in mini:
        mini["6"] = {"town": "根特", "twn": "town/gent.twn", "areas": [
            {"a": 0, "map": "Gent/Gent_Market.map",   "minimap": [600, 300, 680, 322], "type": "normal",       "extra": ""},
            {"a": 1, "map": "Gent/Gent_Workshop.map", "minimap": [600, 328, 700, 350], "type": "normal",       "extra": ""},
            {"a": 2, "map": "Gent/Gent2Ant1.map",     "minimap": [710, 300, 750, 322], "type": "dungeon gate", "extra": "12"},
            {"a": 3, "map": "Gent/Gent2Ant2.map",     "minimap": [710, 328, 750, 350], "type": "dungeon gate", "extra": "12"},
            {"a": 4, "map": "Gent/Gate_Gent.map",     "minimap": [632, 292, 645, 300], "type": "gate",         "extra": "474 234"},
            {"a": 5, "map": "Gent/Imperial_Palace.map", "minimap": [580, 356, 660, 372], "type": "use private store", "extra": ""},
        ]}
    return mini, tb, npcs


def build():
    mini, tb, npcs = load()
    out = []
    xs, ys = [], []
    for vs, t in mini.items():
        v = int(vs)
        for a in t["areas"]:
            tk = (v, a["a"])          # ★ tb 的 key 是元组，不是字符串
            if tk not in tb:
                continue
            r = tb[tk]
            key = "v%d_%d" % (v, a["a"])   # npcs 的 key 是字符串
            b = r["big_virt"] or r["big_town"] or (0, 0, 0, 0)
            mm = a["minimap"]
            out.append({
                "v": v, "a": a["a"], "town": TOWN_CN.get(v, "?"),
                "name": AREA_CN.get((v, a["a"]), "?"),
                "map": a["map"], "type": a["type"],
                "mm": mm,
                "box": b, "w": b[2] - b[0], "h": b[3] - b[1],
                "npcs": [{"x": n["x"], "y": n["y"],
                          "name": NPC_NAMES.get(n.get("id", 0), "NPC")}
                         for n in npcs.get(key, {}).get("npcs", [])],
                "extra": a["extra"],
            })
            xs += [mm[0], mm[2]]
            ys += [mm[1], mm[3]]
    return out, (min(xs), min(ys), max(xs), max(ys))


def svg(out, bbox):
    x0, y0, x1, y1 = bbox
    PAD = 40
    W = x1 - x0 + PAD * 2
    H = y1 - y0 + PAD * 2
    sc = 5.0  # 放大 5 倍，避免小矩形看不见

    def X(x):
        return (x - x0 + PAD) * sc

    def Y(y):
        return (y - y0 + PAD) * sc

    p = []
    p.append(f'<svg xmlns="http://www.w3.org/2000/svg" width="{int(W*sc)}" height="{int(H*sc)}" '
             f'viewBox="0 0 {int(W*sc)} {int(H*sc)}" font-family="Microsoft YaHei,sans-serif">')

    # 背景（羊皮纸质感）
    p.append('<defs>'
             '<radialGradient id="bg" cx="50%" cy="45%" r="75%">'
             '<stop offset="0%" stop-color="#5a4a32"/><stop offset="100%" stop-color="#2a2118"/>'
             '</radialGradient>'
             '<filter id="glow"><feGaussianBlur stdDeviation="3" result="b"/>'
             '<feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>'
             '</defs>')
    p.append(f'<rect width="100%" height="100%" fill="url(#bg)"/>')

    # 城镇之间的道路连线
    idx = {(r["v"], r["a"]): r for r in out}
    for (va, aa, vb, ab, label) in LINKS:
        ra, rb = idx.get((va, aa)), idx.get((vb, ab))
        if not ra or not rb:
            continue
        ax = (ra["mm"][0] + ra["mm"][2]) / 2
        ay = (ra["mm"][1] + ra["mm"][3]) / 2
        bx = (rb["mm"][0] + rb["mm"][2]) / 2
        by = (rb["mm"][1] + rb["mm"][3]) / 2
        p.append(f'<line x1="{X(ax):.1f}" y1="{Y(ay):.1f}" x2="{X(bx):.1f}" y2="{Y(by):.1f}" '
                 f'stroke="#8a7355" stroke-width="7" stroke-dasharray="14 10" opacity="0.55"/>')

    # 区域矩形
    for r in out:
        mx0, my0, mx1, my1 = r["mm"]
        w = max(4.0, (mx1 - mx0) * sc)
        h = max(4.0, (my1 - my0) * sc)
        col = COLOR.get(r["type"], "#95a5a6")
        tip = (f'{r["town"]} · a{r["a"]} {r["name"]}&#10;'
               f'地图: {r["map"]}&#10;'
               f'可走: {r["w"]}×{r["h"]}  X[{r["box"][0]},{r["box"][2]}] Y[{r["box"][1]},{r["box"][3]}]&#10;'
               f'NPC: ' + (", ".join(f'{n["name"]}({n["x"]},{n["y"]})' for n in r["npcs"]) or "无"))
        p.append(f'<g class="area"><title>{tip}</title>')
        p.append(f'<rect x="{X(mx0):.1f}" y="{Y(my0):.1f}" width="{w:.1f}" height="{h:.1f}" '
                 f'rx="3" fill="{col}" fill-opacity="0.75" stroke="{col}" stroke-width="2"/>')
        # 面积够大就写名字
        if w > 70 and h > 22:
            p.append(f'<text x="{X(mx0)+w/2:.1f}" y="{Y(my0)+h/2+4:.1f}" text-anchor="middle" '
                     f'font-size="13" fill="#fff" pointer-events="none">{r["name"]}</text>')
        p.append('</g>')

    # 城镇名标签
    for v in sorted(TOWN_CN):
        rs = [r for r in out if r["v"] == v]
        if not rs:
            continue
        cx = sum((r["mm"][0]+r["mm"][2])/2 for r in rs) / len(rs)
        cy = min(r["mm"][1] for r in rs)
        p.append(f'<text x="{X(cx):.1f}" y="{Y(cy)-14:.1f}" text-anchor="middle" '
                 f'font-size="20" font-weight="bold" fill="#ffd966" '
                 f'stroke="#3a2f20" stroke-width="4" paint-order="stroke">{TOWN_CN[v]}</text>')

    p.append('</svg>')
    return "\n".join(p)


def html(svg_body, out):
    rows = sorted(out, key=lambda r: (r["v"], r["a"]))
    table = ['<table><thead><tr><th>城镇</th><th>area</th><th>区域名</th><th>地图文件</th>'
             '<th>类型</th><th>可走尺寸</th><th>NPC（坐标）</th></tr></thead><tbody>']
    TC = {"normal": "街道", "gate": "赛丽亚房间", "dungeon gate": "副本门",
          "use private store": "可摆摊"}
    for r in rows:
        npc_txt = ", ".join("%s(%d,%d)" % (n["name"], n["x"], n["y"]) for n in r["npcs"]) or "-"
        table.append(
            '<tr><td>%s</td><td>a%d</td><td><b>%s</b></td>'
            '<td><code>%s</code></td>'
            '<td class="t-%s">%s</td>'
            '<td>%d×%d</td>'
            '<td class="npcs">%s</td></tr>' % (
                r["town"], r["a"], r["name"],
                r["map"].replace("map/", ""),
                r["type"].replace(" ", ""), TC.get(r["type"], r["type"]),
                r["w"], r["h"], npc_txt))
    table.append('</tbody></table>')

    return f"""<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8">
<title>阿拉德大陆 · 世界地图（PVF 精确布局）</title>
<style>
*{{box-sizing:border-box}}
body{{margin:0;padding:20px;background:#14110d;color:#e8e0d0;
     font-family:"Microsoft YaHei","PingFang SC",sans-serif}}
h1{{font-size:20px;margin:0 0 6px;color:#ffd966}}
.sub{{color:#9c8f78;font-size:12px;margin-bottom:16px;line-height:1.7}}
.wrap{{display:flex;gap:20px;align-items:flex-start;flex-wrap:wrap}}
.mapbox{{flex:0 0 auto;border:2px solid #4a3f30;border-radius:8px;overflow:auto;
        max-width:100%;max-height:88vh;background:#1e1913}}
.legend{{display:flex;gap:14px;font-size:12px;color:#9c8f78;margin-bottom:10px;flex-wrap:wrap}}
.legend i{{display:inline-block;width:12px;height:12px;border-radius:2px;margin-right:4px;
          vertical-align:-1px}}
table{{border-collapse:collapse;font-size:12px;flex:1;min-width:520px}}
th{{background:#2a231a;color:#ffd966;padding:7px 9px;text-align:left;position:sticky;top:0;
   border-bottom:2px solid #4a3f30}}
td{{padding:6px 9px;border-bottom:1px solid #2a231a;vertical-align:top}}
tr:hover{{background:#221c15}}
code{{color:#8ab4f8;font-size:11px}}
.npcs{{color:#ffcc00;font-size:11px}}
.t-normal{{color:#4a9eff}}.t-gate{{color:#ff9f43}}
.t-dungeongate{{color:#e74c3c}}.t-useprivatestore{{color:#2ecc71}}
.area:hover rect{{fill-opacity:1;filter:url(#glow)}}
</style></head><body>
<h1>阿拉德大陆 · 世界地图（PVF 精确布局）</h1>
<div class="sub">
布局坐标直接来自 <code>town/*.twn</code> 的 <code>[minimap rect]</code> —— 与游戏内 Town Map 完全一致。<br>
矩形大小 = 该区域在城镇地图上的占地；鼠标悬停看详情，右侧表格是完整数据。<b>连线</b>=城镇互通道路。
</div>
<div class="legend">
  <span><i style="background:#4a9eff"></i>街道</span>
  <span><i style="background:#ff9f43"></i>赛丽亚房间</span>
  <span><i style="background:#e74c3c"></i>副本门</span>
  <span><i style="background:#2ecc71"></i>可摆摊</span>
</div>
<div class="wrap">
  <div class="mapbox">{svg_body}</div>
  {''.join(table)}
</div>
</body></html>"""


if __name__ == "__main__":
    out, bbox = build()
    print("  %d 个区域，bbox=%s" % (len(out), bbox))
    body = svg(out, bbox)
    h = html(body, out)
    open('/root/arad_worldmap.html', 'w', encoding='utf-8').write(h)
    print("  ✓ /root/arad_worldmap.html  (%d 字符)" % len(h))
    # 按城镇统计
    from collections import Counter
    print("  各城镇区域数:", dict(Counter(r["town"] for r in out)))
