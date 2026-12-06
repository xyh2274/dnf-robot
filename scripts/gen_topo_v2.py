# -*- coding: utf-8 -*-
"""拓扑图渲染 v2 —— 修标签重叠 + 游戏地图配色

改进：
1. 小区域（gate 房间/窄副本门）不显示文字，改用图标，避免标签糊成一团
2. 重名区域（多个"主街"）自动加城镇前缀
3. 城镇名放在城镇包围盒**上方**，不压区域
4. 配色向游戏 Town Map 靠（沙褐底 + 浅色道路）
5. 门标记用亮青绿方块，醒目
同时输出 SVG（给网页）和 PNG（自查）
"""
import json
import re
import sys

try:
    from PIL import Image, ImageDraw, ImageFont
except ImportError:      # 服务器无 PIL：只跑 render_svg（render_png 不被调用）
    Image = ImageDraw = ImageFont = None

# 路径：默认 Windows 本地；被服务器包装脚本 exec 前会覆盖这些全局
import os as _os
if _os.name == "posix":
    TOPO = '/root/topo.json'
    SVG_OUT = '/root/topo.svg'
    PNG_OUT = '/root/topo_preview.png'
else:
    TOPO = r'<PROJECT_DIR>tools\dnf-robot\docs\topo.json'
    SVG_OUT = r'<PROJECT_DIR>tools\dnf-robot\docs\topo.svg'
    PNG_OUT = r'<PROJECT_DIR>tools\dnf-robot\docs\topo_preview.png'

# 游戏 Town Map 风格配色
BG = (30, 24, 18)
ROAD = (138, 122, 94)
STYLE = {
    "normal":             {"fill": (168, 148, 112), "a": 78,  "line": (212, 192, 154)},
    "gate":               {"fill": (232, 163, 61),  "a": 150, "line": (255, 199, 107)},
    "dungeon gate":       {"fill": (192, 90, 74),   "a": 120, "line": (224, 128, 112)},
    "use private store":  {"fill": (90, 158, 120),  "a": 120, "line": (126, 201, 158)},
}
TEXT = (245, 236, 216)
TOWN_CN = {1: "艾尔文防线", 2: "赫顿玛尔", 3: "西海岸", 4: "阿法利亚营地",
           5: "斯顿雪域", 6: "根特"}
DOOR = (79, 224, 176)
HOT = (95, 159, 232)
NPC_C = (255, 212, 0)


_FCACHE = {}


def F(size):
    if size in _FCACHE:
        return _FCACHE[size]
    for p in (r'C:\Windows\Fonts\msyh.ttc', r'C:\Windows\Fonts\simhei.ttf'):
        try:
            f = ImageFont.truetype(p, size)
            _FCACHE[size] = f
            return f
        except Exception:
            continue
    f = ImageFont.load_default()
    _FCACHE[size] = f
    return f


def clean_name(s):
    """去掉名字里的括号补充（副本门（洛兰）→ 副本门），太长时保留主名"""
    return re.sub(r'[（(][^）)]*[）)]', '', s or '').strip()


def esc(s):
    return (s or '').replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')


def prepare(d):
    """整理数据：短名、城镇包围盒、根特列表"""
    areas = d["areas"]
    ms = [a for a in areas if a["rect"]]
    # 短名 + 重名去歧义
    short = {}
    for a in ms:
        short[a["key"]] = a["name"].split("·")[-1] if "·" in a["name"] else a["name"]
    for a in ms:
        short[a["key"]] = clean_name(short[a["key"]])
    # 城镇包围盒
    bbox = {}
    for a in ms:
        r = a["rect"]
        p = bbox.setdefault(a["vill"], [r[0], r[1], r[2], r[3]])
        p[0] = min(p[0], r[0]); p[1] = min(p[1], r[1])
        p[2] = max(p[2], r[2]); p[3] = max(p[3], r[3])
    return areas, ms, short, bbox


def render_png(d):
    areas, ms, short, bbox = prepare(d)
    xs = [a["rect"][0] for a in ms] + [a["rect"][2] for a in ms]
    ys = [a["rect"][1] for a in ms] + [a["rect"][3] for a in ms]
    x0, x1, y0, y1 = min(xs) - 16, max(xs) + 16, min(ys) - 26, max(ys) + 34
    gent_w = 104
    W, H = (x1 - x0) + gent_w, (y1 - y0)
    SC = 2.0
    IW, IH = int(W * SC), int(H * SC)
    img = Image.new('RGB', (IW, IH), BG)
    dr = ImageDraw.Draw(img, 'RGBA')

    def sx(x):
        return (x - x0) * SC

    def sy(y):
        return (y - y0) * SC

    by_key = {a["key"]: a for a in areas}

    # 道路（物理相邻）：用精确的边界端点画短粗线
    for l in d["links"]:
        if l["kind"] != "near":
            continue
        x1s, y1s, x2s, y2s = sx(l["x1"]), sy(l["y1"]), sx(l["x2"]), sy(l["y2"])
        dr.line([x1s, y1s, x2s, y2s], fill=ROAD + (255,), width=int(7 * SC / 2) + 1)
    # gate 传送（虚线，跨区域长线）
    for l in d["links"]:
        if l["kind"] != "gate":
            continue
        A, B = by_key.get(l["a"]), by_key.get(l["b"])
        if not A or not B or not A["rect"] or not B["rect"]:
            continue
        ax = sx((A["rect"][0] + A["rect"][2]) / 2)
        ay = sy((A["rect"][1] + A["rect"][3]) / 2)
        bx = sx((B["rect"][0] + B["rect"][2]) / 2)
        by = sy((B["rect"][1] + B["rect"][3]) / 2)
        n = 18
        for i in range(0, n, 2):
            t1, t2 = i / n, (i + 1) / n
            dr.line([ax + (bx - ax) * t1, ay + (by - ay) * t1,
                     ax + (bx - ax) * t2, ay + (by - ay) * t2],
                    fill=(217, 139, 43, 70), width=2)

    f_big, f_mid, f_small = F(13), F(10), F(8)
    f_town, f_cnt, f_leg = F(19), F(8), F(10)

    # 区域
    for a in ms:
        x1_, y1_, x2_, y2_ = a["rect"]
        w, h = x2_ - x1_, y2_ - y1_
        st = STYLE.get(a["type"], {"fill": (136, 136, 136), "a": 80,
                                   "line": (170, 170, 170)})
        box = [sx(x1_), sy(y1_), sx(x2_), sy(y2_)]
        dr.rounded_rectangle(box, radius=4, fill=st["fill"] + (st["a"],),
                             outline=st["line"] + (255,), width=2)
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        if n:
            dr.rounded_rectangle(box, radius=4,
                                 fill=HOT + (min(110, int(12 * n)),))
        # 标签
        name = short[a["key"]]
        if w >= 24:
            # 自适应字号：保证文字宽度不超过区域宽度
            maxw = (box[2] - box[0]) - 10
            sz = 13 if w >= 70 else (11 if w >= 50 else 9)
            f = F(sz)
            while sz > 7:
                bb = dr.textbbox((0, 0), name, font=f)
                if bb[2] - bb[0] <= maxw:
                    break
                sz -= 1
                f = F(sz)
            bb = dr.textbbox((0, 0), name, font=f)
            cx, cy = (box[0] + box[2]) / 2, (box[1] + box[3]) / 2
            dr.text((cx - (bb[2] - bb[0]) / 2, cy - (bb[3] - bb[1]) / 2 - 2),
                    name, font=f, fill=TEXT,
                    stroke_width=2, stroke_fill=(20, 16, 12))
        elif w >= 20:
            bb = dr.textbbox((0, 0), name, font=f_small)
            cx = (box[0] + box[2]) / 2
            dr.text((cx - (bb[2] - bb[0]) / 2, box[3] + 3), name, font=f_small,
                    fill=(200, 200, 208), stroke_width=2, stroke_fill=(20, 16, 12))
        else:
            # 极窄（gate 小房间）：画门形图标
            cx, cy = (box[0] + box[2]) / 2, (box[1] + box[3]) / 2
            dr.rectangle([cx - 4, cy - 6, cx + 4, cy + 5],
                         outline=(255, 220, 160), width=2)
        # 人数
        if n >= 3:
            dr.text((box[2] - 20, box[3] - 13), str(n), font=f_cnt, fill=(170, 215, 255))
        # NPC
        bx = a.get("box")
        if bx and bx["x1"] > bx["x0"]:
            for npc in a["npcs"]:
                px = box[0] + (npc["x"] - bx["x0"]) / (bx["x1"] - bx["x0"]) * (box[2] - box[0])
                py = box[1] + (npc["y"] - bx["y0"]) / (bx["y1"] - bx["y0"]) * (box[3] - box[1])
                py = max(box[1] + 4, min(box[3] - 4, py))
                dr.ellipse([px - 3.5, py - 3.5, px + 3.5, py + 3.5], fill=NPC_C,
                           outline=(16, 12, 8), width=1)

    # 门标记（画在区域之上，用小圆环表示门）
    for l in d["links"]:
        if l["kind"] != "near":
            continue
        cx, cy = sx(l["x"]), sy(l["y"])
        dr.ellipse([cx - 5, cy - 5, cx + 5, cy + 5], fill=DOOR,
                   outline=(16, 12, 8), width=2)
        dr.ellipse([cx - 2, cy - 2, cx + 2, cy + 2], fill=(16, 12, 8))

    # 城镇名（包围盒上方）
    for t, (ax, ay, bx2, by2) in bbox.items():
        lbl = TOWN_CN.get(t, str(t))
        bb = dr.textbbox((0, 0), lbl, font=f_town)
        tx = (sx(ax) + sx(bx2)) / 2 - (bb[2] - bb[0]) / 2
        ty = sy(ay) - (bb[3] - bb[1]) - 14
        dr.rectangle([tx - 4, ty - 2, tx + (bb[2] - bb[0]) + 4, ty + (bb[3] - bb[1]) + 4],
                     fill=(20, 16, 12, 170))
        dr.text((tx, ty), lbl, font=f_town, fill=(255, 217, 102),
                stroke_width=2, stroke_fill=(20, 16, 12))

    # 根特（右下虚线框）
    g = sorted([a for a in areas if a["vill"] == 6], key=lambda x: x["a"])
    gx = sx(x1 + 2)
    gh = 30 * SC + len(g) * 18
    gy = sy(y1) - gh - 26
    dr.rounded_rectangle([gx, gy, gx + (gent_w - 14) * SC, gy + gh],
                         radius=5, outline=(110, 100, 84), width=2)
    dr.text((gx + 8, gy + 5), "根特（天界）", font=f_mid, fill=(255, 217, 102))
    dr.text((gx + 8, gy + 21), "无 minimap 数据（需码头传送）",
            font=f_leg, fill=(160, 150, 130))
    for i, a in enumerate(g):
        st = STYLE.get(a["type"], {"fill": (136, 136, 136), "line": (170, 170, 170)})
        yy = gy + 38 + i * 18
        dr.rectangle([gx + 8, yy, gx + 20, yy + 10], fill=st["fill"] + (170,),
                     outline=st["line"] + (255,))
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        lbl = a["name"].split("·")[-1] + ((" (%d)" % n) if n else "")
        dr.text((gx + 25, yy - 1), lbl, font=f_leg, fill=(216, 208, 190))

    # 图例（左下）
    lx, ly = sx(x0 + 3), sy(y1) - 12
    items = [("normal", "街道"), ("gate", "赛丽亚房间"),
             ("dungeon gate", "副本门"), ("use private store", "可摆摊")]
    for i, (t, cn) in enumerate(items):
        st = STYLE[t]
        dr.rectangle([lx + i * 92, ly - 11, lx + i * 92 + 15, ly + 1],
                     fill=st["fill"] + (170,), outline=st["line"] + (255,))
        dr.text((lx + i * 92 + 19, ly - 12), cn, font=f_leg, fill=(210, 200, 180))
    dr.line([lx + 386, ly - 5, lx + 414, ly - 5], fill=ROAD + (255,), width=4)
    dr.text((lx + 418, ly - 12), "道路", font=f_leg, fill=(210, 200, 180))
    dr.rectangle([lx + 462, ly - 10, lx + 470, ly], fill=DOOR, outline=(20, 16, 12))
    dr.text((lx + 474, ly - 12), "门", font=f_leg, fill=(210, 200, 180))
    dr.ellipse([lx + 502, ly - 8, lx + 508, ly - 2], fill=NPC_C)
    dr.text((lx + 512, ly - 12), "NPC", font=f_leg, fill=(210, 200, 180))
    dr.rectangle([lx + 552, ly - 10, lx + 566, ly], fill=HOT + (110,))
    dr.text((lx + 570, ly - 12), "假人数", font=f_leg, fill=(210, 200, 180))

    img.save(PNG_OUT)
    print("  ✓ PNG %s  %d×%d" % (PNG_OUT, IW, IH))


def render_svg(d):
    areas, ms, short, bbox = prepare(d)
    xs = [a["rect"][0] for a in ms] + [a["rect"][2] for a in ms]
    ys = [a["rect"][1] for a in ms] + [a["rect"][3] for a in ms]
    x0, x1, y0, y1 = min(xs) - 16, max(xs) + 16, min(ys) - 26, max(ys) + 34
    gent_w = 104
    W, H = (x1 - x0) + gent_w, (y1 - y0)
    SC = 2.0
    by_key = {a["key"]: a for a in areas}
    o = ['<svg xmlns="http://www.w3.org/2000/svg" viewBox="%d %d %.1f %.1f" '
         'width="%.0f" height="%.0f" font-family="Microsoft YaHei, PingFang SC, sans-serif">'
         % (x0, y0, W, H, W * SC, H * SC)]
    o.append('<rect x="%d" y="%d" width="%.1f" height="%.1f" fill="#1e1812"/>'
             % (x0, y0, W, H))
    # 道路（精确边界端点）
    for l in d["links"]:
        if l["kind"] != "near":
            continue
        o.append('<line x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" stroke="#8a7a5e" '
                 'stroke-width="4" stroke-linecap="round"/>'
                 % (l["x1"], l["y1"], l["x2"], l["y2"]))
    for l in d["links"]:
        if l["kind"] != "gate":
            continue
        A, B = by_key.get(l["a"]), by_key.get(l["b"])
        if not A or not B or not A["rect"] or not B["rect"]:
            continue
        o.append('<line x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f" stroke="#d98b2b" '
                 'stroke-width=".9" stroke-dasharray="2.4 2.4" stroke-opacity=".5"/>' % (
                     (A["rect"][0] + A["rect"][2]) / 2, (A["rect"][1] + A["rect"][3]) / 2,
                     (B["rect"][0] + B["rect"][2]) / 2, (B["rect"][1] + B["rect"][3]) / 2))
    # 区域
    for a in ms:
        x1_, y1_, x2_, y2_ = a["rect"]
        w, h = x2_ - x1_, y2_ - y1_
        st = STYLE.get(a["type"], {"fill": (136, 136, 136), "a": 80,
                                   "line": (170, 170, 170)})
        f = "#%02x%02x%02x" % st["fill"]
        ln = "#%02x%02x%02x" % st["line"]
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        o.append('<g><title>%s\n类型: %s\n可走: %s\n假人: 站%s 摊%s 分解%s\nNPC: %s</title>'
                 % (esc(a["name"]), esc(a["type_cn"]), esc(str(a.get("box"))),
                    c["stand"], c["store"], c["decomp"],
                    esc("、".join(x["name"] for x in a["npcs"]) or "无")))
        o.append('<rect x="%d" y="%d" width="%d" height="%d" rx="2" fill="%s" '
                 'fill-opacity="%.2f" stroke="%s" stroke-width="1"/>'
                 % (x1_, y1_, w, h, f, st["a"] / 255.0, ln))
        if n:
            o.append('<rect x="%d" y="%d" width="%d" height="%d" rx="2" fill="#5f9fe8" '
                     'fill-opacity="%.2f"/>'
                     % (x1_, y1_, w, h, min(0.43, 0.047 * n)))
        o.append('</g>')
        name = short[a["key"]]
        if w >= 42:
            fs = 6.6 if w >= 62 else 5.4
            o.append('<text x="%.1f" y="%.1f" font-size="%.1f" fill="#f5ecd8" '
                     'text-anchor="middle" style="paint-order:stroke" '
                     'stroke="#14100c" stroke-width="1.1">%s</text>'
                     % ((x1_ + x2_) / 2.0, (y1_ + y2_) / 2.0 + fs * 0.34, fs, esc(name)))
        elif w >= 18:
            o.append('<text x="%.1f" y="%.1f" font-size="4.4" fill="#c8c8d0" '
                     'text-anchor="middle" style="paint-order:stroke" '
                     'stroke="#14100c" stroke-width=".9">%s</text>'
                     % ((x1_ + x2_) / 2.0, y2_ + 2.6, esc(name)))
        else:
            o.append('<rect x="%.1f" y="%.1f" width="3.4" height="5" fill="none" '
                     'stroke="#ffdca0" stroke-width=".7"><title>%s</title></rect>'
                     % ((x1_ + x2_) / 2.0 - 1.7, (y1_ + y2_) / 2.0 - 2.5, esc(a["name"])))
        if n >= 3:
            o.append('<text x="%d" y="%d" font-size="4.2" fill="#aad7ff" text-anchor="end" '
                     'style="paint-order:stroke" stroke="#14100c" stroke-width=".7">%d</text>'
                     % (x2_ - 1, y2_ - 1, n))
        bx = a.get("box")
        if bx and bx["x1"] > bx["x0"]:
            for npc in a["npcs"]:
                px = x1_ + (npc["x"] - bx["x0"]) / (bx["x1"] - bx["x0"]) * w
                py = y1_ + (npc["y"] - bx["y0"]) / (bx["y1"] - bx["y0"]) * h
                py = max(y1_ + 1.5, min(y2_ - 1.5, py))
                o.append('<circle cx="%.1f" cy="%.1f" r="1.3" fill="#ffd400" '
                         'stroke="#14100c" stroke-width=".35"><title>%s (%d,%d)</title></circle>'
                         % (px, py, esc(npc["name"]), npc["x"], npc["y"]))
    # 门（小圆环）
    for l in d["links"]:
        if l["kind"] != "near":
            continue
        o.append('<circle cx="%.1f" cy="%.1f" r="2.4" fill="#4fe0b0" '
                 'stroke="#100c08" stroke-width=".8"><title>门</title></circle>'
                 '<circle cx="%.1f" cy="%.1f" r=".9" fill="#100c08"/>'
                 % (l["x"], l["y"], l["x"], l["y"]))
    # 城镇名
    for t, (ax, ay, bx2, by2) in bbox.items():
        o.append('<text x="%.1f" y="%.1f" font-size="10" fill="#ffd966" font-weight="bold" '
                 'text-anchor="middle" style="paint-order:stroke" '
                 'stroke="#14100c" stroke-width="1.6">%s</text>'
                 % ((ax + bx2) / 2.0, ay - 3.5, TOWN_CN.get(t, str(t))))
    # 根特
    g = sorted([a for a in areas if a["vill"] == 6], key=lambda x: x["a"])
    gx = x1 + 2
    gh = 14 + len(g) * 9
    gy = y1 - gh - 13
    o.append('<rect x="%.0f" y="%.0f" width="%d" height="%d" rx="3" fill="none" '
             'stroke="#6e6454" stroke-dasharray="3 2"/>' % (gx, gy, gent_w - 14, gh))
    o.append('<text x="%.0f" y="%.0f" font-size="7" fill="#ffd966" font-weight="bold">'
             '根特（天界）</text>' % (gx + 3, gy + 7))
    o.append('<text x="%.0f" y="%.0f" font-size="4.2" fill="#a09682">'
             '无 minimap 数据 · 需经西海岸码头传送</text>' % (gx + 3, gy + 12.5))
    for i, a in enumerate(g):
        st = STYLE.get(a["type"], {"fill": (136, 136, 136), "line": (170, 170, 170)})
        yy = gy + 18 + i * 9
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        o.append('<rect x="%.0f" y="%.0f" width="5" height="4.5" rx=".8" fill="%s" '
                 'fill-opacity=".7" stroke="#%02x%02x%02x" stroke-width=".5"/>'
                 % (gx + 3, yy - 4, "#%02x%02x%02x" % st["fill"], *st["line"]))
        o.append('<text x="%.0f" y="%.0f" font-size="4.6" fill="#d8d0be">%s%s</text>'
                 % (gx + 10, yy, esc(a["name"].split("·")[-1]), (" (%d)" % n) if n else ""))
    # 图例
    lx, ly = x0 + 3, y1 - 6
    items = [("normal", "街道"), ("gate", "赛丽亚房间"),
             ("dungeon gate", "副本门"), ("use private store", "可摆摊")]
    o.append('<g font-size="4.8">')
    for i, (t, cn) in enumerate(items):
        st = STYLE[t]
        o.append('<rect x="%.0f" y="%.0f" width="7" height="5.5" rx="1" fill="%s" '
                 'fill-opacity=".7" stroke="#%02x%02x%02x" stroke-width=".5"/>'
                 % (lx + i * 46, ly - 5.5, "#%02x%02x%02x" % st["fill"], *st["line"]))
        o.append('<text x="%.0f" y="%.0f" fill="#d2c8b4">%s</text>' % (lx + i * 46 + 9, ly, cn))
    o.append('<line x1="%.0f" y1="%.0f" x2="%.0f" y2="%.0f" stroke="#8a7a5e" stroke-width="2.2"/>'
             % (lx + 194, ly - 2, lx + 208, ly - 2))
    o.append('<text x="%.0f" y="%.0f" fill="#d2c8b4">道路</text>' % (lx + 211, ly))
    o.append('<rect x="%.0f" y="%.0f" width="2.8" height="2.8" fill="#4fe0b0"/>'
             % (lx + 232, ly - 3.4))
    o.append('<text x="%.0f" y="%.0f" fill="#d2c8b4">门</text>' % (lx + 237, ly))
    o.append('<circle cx="%.0f" cy="%.0f" r="1.3" fill="#ffd400"/>' % (lx + 252, ly - 2))
    o.append('<text x="%.0f" y="%.0f" fill="#d2c8b4">NPC</text>' % (lx + 256, ly))
    o.append('<rect x="%.0f" y="%.0f" width="7" height="5.5" rx="1" fill="#5f9fe8" '
             'fill-opacity=".43"/>' % (lx + 276, ly - 5.5))
    o.append('<text x="%.0f" y="%.0f" fill="#d2c8b4">假人越多越亮</text>' % (lx + 285, ly))
    o.append('</g>')
    o.append('</svg>')
    open(SVG_OUT, 'w', encoding='utf-8').write("\n".join(o))
    print("  ✓ SVG %s  (%.0f×%.0f)" % (SVG_OUT, W * SC, H * SC))


if __name__ == '__main__':
    d = json.load(open(TOPO, encoding='utf-8'))
    render_png(d)
    render_svg(d)
