#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""生成全局城镇拓扑图 SVG（按游戏 Town Map 的 minimap 坐标系精确复刻）

输出：/root/topo.svg
- 区域矩形 = twn 的 [minimap rect]（与游戏内 Town Map 完全同一坐标系）
- 颜色 = 区域类型（街道/赛丽亚房间/副本门/可摆摊）
- 黄点 = NPC，标注名字
- 门 = 区域连接点（实线=物理相邻道路，虚线=赛丽亚房间传送）
- 根特无 minimap 数据，单独放在右下角虚线框内
"""
import json
import sys

sys.stdout.reconfigure(encoding='utf-8')

TOPO = '/root/topo.json'
OUT = '/root/topo.svg'

TYPE_COLOR = {
    "normal": "#3d7ec7",
    "gate": "#d98b2b",
    "dungeon gate": "#b33a3a",
    "use private store": "#2f8f5b",
}
TYPE_CN = {"normal": "街道", "gate": "赛丽亚房间",
           "dungeon gate": "副本门", "use private store": "可摆摊街道"}


def esc(s):
    return (s or '').replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')


def main():
    d = json.load(open(TOPO, encoding='utf-8'))
    areas = d["areas"]
    links = d["links"]

    ms = [a for a in areas if a["rect"]]
    xs = [a["rect"][0] for a in ms] + [a["rect"][2] for a in ms]
    ys = [a["rect"][1] for a in ms] + [a["rect"][3] for a in ms]
    x0, x1 = min(xs) - 14, max(xs) + 14
    y0, y1 = min(ys) - 16, max(ys) + 30
    # 右侧预留根特虚线框
    gent_w = 96
    W = (x1 - x0) + gent_w + 10
    H = (y1 - y0)
    SC = 2.0

    o = []
    o.append('<svg xmlns="http://www.w3.org/2000/svg" '
             'viewBox="%d %d %.1f %.1f" width="%.0f" height="%.0f" '
             'font-family="Microsoft YaHei, PingFang SC, sans-serif">'
             % (x0, y0, W, H, W * SC, H * SC))
    o.append('<defs>'
             '<filter id="glow"><feGaussianBlur stdDeviation=".6" result="b"/>'
             '<feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>'
             '</defs>')
    # 背景
    o.append('<rect x="%d" y="%d" width="%.1f" height="%.1f" fill="#16161a"/>'
             % (x0, y0, W, H))

    # ── 连接线（先画，压在区域下面）──
    by_key = {a["key"]: a for a in areas}
    for l in links:
        A, B = by_key.get(l["a"]), by_key.get(l["b"])
        if not A or not B or not A["rect"] or not B["rect"]:
            continue
        ax = (A["rect"][0] + A["rect"][2]) / 2.0
        ay = (A["rect"][1] + A["rect"][3]) / 2.0
        bx = (B["rect"][0] + B["rect"][2]) / 2.0
        by = (B["rect"][1] + B["rect"][3]) / 2.0
        if l["kind"] == "near":
            o.append('<line x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" '
                     'stroke="#5a5a66" stroke-width="1.6" stroke-linecap="round"/>'
                     % (ax, ay, bx, by))
        else:
            o.append('<line x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" '
                     'stroke="#d98b2b" stroke-width=".7" stroke-dasharray="2 2" '
                     'stroke-opacity=".45"/>' % (ax, ay, bx, by))

    # ── 门的位置（连接点小标记）──
    for l in links:
        if l["kind"] != "near":
            continue
        o.append('<rect x="%.1f" y="%.1f" width="2.6" height="2.6" fill="#e8e8ec" '
                 'stroke="#16161a" stroke-width=".4" rx=".4"/>'
                 % (l["x"] - 1.3, l["y"] - 1.3))

    # ── 区域矩形 ──
    for a in ms:
        x1_, y1_, x2_, y2_ = a["rect"]
        w, h = x2_ - x1_, y2_ - y1_
        col = TYPE_COLOR.get(a["type"], "#888")
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        o.append('<g><title>%s\n类型: %s\n地图: %s\n可走: %s\n'
                 '假人: 站%s 摊%s 分解%s（共%d）\nNPC: %s</title>'
                 % (esc(a["name"]), TYPE_CN.get(a["type"], a["type"]), esc(a["map"]),
                    esc(str(a.get("box"))), c["stand"], c["store"], c["decomp"], n,
                    esc("、".join(x["name"] for x in a["npcs"]) or "无")))
        o.append('<rect x="%d" y="%d" width="%d" height="%d" rx="2" '
                 'fill="%s" fill-opacity="%.2f" stroke="%s" stroke-width="1"/>'
                 % (x1_, y1_, w, h, col,
                    0.35 if a["type"] == "normal" else 0.55, col))
        # 假人热力（按人数加深）
        if n:
            o.append('<rect x="%d" y="%d" width="%d" height="%d" rx="2" '
                     'fill="%s" fill-opacity="%.2f"/>'
                     % (x1_, y1_, w, h, "#6fa8ff", min(0.42, 0.045 * n)))
        o.append('</g>')
        # 区域名
        fs = 6.2 if w >= 55 else (5.4 if w >= 34 else 4.6)
        if h >= 14:
            o.append('<text x="%.1f" y="%.1f" font-size="%.1f" fill="#fff" '
                     'text-anchor="middle" style="paint-order:stroke" '
                     'stroke="#16161a" stroke-width=".9">%s</text>'
                     % ((x1_ + x2_) / 2.0, (y1_ + y2_) / 2.0 + fs * 0.35, fs,
                        esc(a["name"].split("·")[-1] if "·" in a["name"] else a["name"])))
        else:
            o.append('<text x="%.1f" y="%.1f" font-size="4.4" fill="#c8c8d0" '
                     'text-anchor="middle">%s</text>'
                     % ((x1_ + x2_) / 2.0, y1_ - 1.6,
                        esc(a["name"].split("·")[-1] if "·" in a["name"] else a["name"])))
        # 人数角标
        if n >= 4:
            o.append('<text x="%d" y="%d" font-size="4.2" fill="#9fd0ff" '
                     'text-anchor="end" style="paint-order:stroke" '
                     'stroke="#16161a" stroke-width=".7">%d</text>'
                     % (x2_ - 1, y2_ - 1, n))
        # NPC 点
        for npc in a["npcs"]:
            bx = a.get("box")
            if not bx or bx["x1"] <= bx["x0"]:
                continue
            px = x1_ + (npc["x"] - bx["x0"]) / max(1, bx["x1"] - bx["x0"]) * w
            py = y1_ + (npc["y"] - bx["y0"]) / max(1, bx["y1"] - bx["y0"]) * h
            py = max(y1_ + 1, min(y2_ - 1, py))
            o.append('<circle cx="%.1f" cy="%.1f" r="1.1" fill="#ffd400" '
                     'stroke="#16161a" stroke-width=".3"><title>%s (%d,%d)</title></circle>'
                     % (px, py, esc(npc["name"]), npc["x"], npc["y"]))

    # ── 城镇名大标签 ──
    town_pos = {}
    for a in ms:
        t = a["vill"]
        r = a["rect"]
        p = town_pos.setdefault(t, [r[0], r[1], r[2], r[3], 0])
        p[0] = min(p[0], r[0]); p[1] = min(p[1], r[1])
        p[2] = max(p[2], r[2]); p[3] = max(p[3], r[3])
        p[4] += 1
    TOWN_CN = {1: "艾尔文防线", 2: "赫顿玛尔", 3: "西海岸", 4: "阿法利亚营地",
               5: "斯顿雪域", 6: "根特"}
    for t, (ax, ay, bx, by, cnt) in town_pos.items():
        o.append('<text x="%.1f" y="%.1f" font-size="9.5" fill="#ffd966" '
                 'font-weight="bold" text-anchor="middle" style="paint-order:stroke" '
                 'stroke="#16161a" stroke-width="1.4">%s</text>'
                 % ((ax + bx) / 2.0, by + 11, TOWN_CN.get(t, str(t))))

    # ── 根特（无 minimap 数据）放右侧虚线框 ──
    gx = x1 + 4
    g = [a for a in areas if a["vill"] == 6]
    gh = max(30, len(g) * 9 + 14)
    o.append('<rect x="%.0f" y="%.0f" width="%d" height="%d" rx="3" fill="none" '
             'stroke="#5a5a66" stroke-dasharray="3 2"/>' % (gx, y0 + 6, gent_w - 12, gh))
    o.append('<text x="%.0f" y="%.0f" font-size="7.5" fill="#ffd966" '
             'font-weight="bold">根特（天界）</text>' % (gx + 4, y0 + 15))
    o.append('<text x="%.0f" y="%.0f" font-size="4.6" fill="#9a9aa6">'
             '此城镇无 minimap 数据</text>' % (gx + 4, y0 + 21))
    o.append('<text x="%.0f" y="%.0f" font-size="4.6" fill="#9a9aa6">'
             '需经西海岸码头传送</text>' % (gx + 4, y0 + 26))
    for i, a in enumerate(sorted(g, key=lambda x: x["a"])):
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        col = TYPE_COLOR.get(a["type"], "#888")
        yy = y0 + 32 + i * 9
        o.append('<rect x="%.0f" y="%.0f" width="7" height="6" rx="1" fill="%s" '
                 'fill-opacity=".55" stroke="%s" stroke-width=".6"/>'
                 % (gx + 4, yy - 5, col, col))
        o.append('<text x="%.0f" y="%.0f" font-size="5" fill="#d8d8e0">%s %s</text>'
                 % (gx + 14, yy, esc(a["name"].split("·")[-1]), ("(%d)" % n) if n else ""))

    # ── 图例 ──
    lx, ly = x0 + 3, y1 - 4
    o.append('<g font-size="5">')
    items = [("normal", "街道"), ("gate", "赛丽亚房间"),
             ("dungeon gate", "副本门"), ("use private store", "可摆摊")]
    for i, (t, cn) in enumerate(items):
        o.append('<rect x="%.0f" y="%.0f" width="7" height="5" rx="1" fill="%s" '
                 'fill-opacity=".55" stroke="%s" stroke-width=".6"/>'
                 % (lx + i * 44, ly - 5, TYPE_COLOR[t], TYPE_COLOR[t]))
        o.append('<text x="%.0f" y="%.0f" fill="#c8c8d0">%s</text>'
                 % (lx + i * 44 + 9, ly, cn))
    o.append('<line x1="%.0f" y1="%.0f" x2="%.0f" y2="%.0f" stroke="#5a5a66" '
             'stroke-width="1.6"/>' % (lx + 186, ly - 2, lx + 200, ly - 2))
    o.append('<text x="%.0f" y="%.0f" fill="#c8c8d0">道路</text>' % (lx + 202, ly))
    o.append('<line x1="%.0f" y1="%.0f" x2="%.0f" y2="%.0f" stroke="#d98b2b" '
             'stroke-width=".7" stroke-dasharray="2 2"/>' % (lx + 222, ly - 2, lx + 236, ly - 2))
    o.append('<text x="%.0f" y="%.0f" fill="#c8c8d0">赛丽亚房间传送</text>' % (lx + 238, ly))
    o.append('<rect x="%.0f" y="%.0f" width="2.6" height="2.6" fill="#e8e8ec"/>'
             % (lx + 292, ly - 3.3))
    o.append('<text x="%.0f" y="%.0f" fill="#c8c8d0">门</text>' % (lx + 296, ly))
    o.append('<circle cx="%.0f" cy="%.0f" r="1.1" fill="#ffd400"/>' % (lx + 316, ly - 1.8))
    o.append('<text x="%.0f" y="%.0f" fill="#c8c8d0">NPC</text>' % (lx + 320, ly))
    o.append('</g>')

    o.append('</svg>')
    svg = "\n".join(o)
    open(OUT, 'w', encoding='utf-8').write(svg)
    print("  ✓ %s  (%.0f×%.0f, %d 区域, %d 连接, %.1f KB)"
          % (OUT, W * SC, H * SC, len(ms), len(links), len(svg) / 1024))


if __name__ == '__main__':
    main()
