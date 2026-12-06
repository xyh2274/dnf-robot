# -*- coding: utf-8 -*-
"""用 Pillow 把拓扑图画成 PNG（用于自查渲染效果，与 SVG 同布局）"""
import json
import sys

from PIL import Image, ImageDraw, ImageFont

TOPO = r'<PROJECT_DIR>tools\dnf-robot\docs\topo.json'
OUT = r'<PROJECT_DIR>tools\dnf-robot\docs\topo_preview.png'

TYPE_COLOR = {"normal": (61, 126, 199), "gate": (217, 139, 43),
              "dungeon gate": (179, 58, 58), "use private store": (47, 143, 91)}
TOWN_CN = {1: "艾尔文防线", 2: "赫顿玛尔", 3: "西海岸", 4: "阿法利亚营地",
           5: "斯顿雪域", 6: "根特"}


def F(size):
    for p in (r'C:\Windows\Fonts\msyh.ttc', r'C:\Windows\Fonts\simhei.ttf',
              r'C:\Windows\Fonts\simsun.ttc'):
        try:
            return ImageFont.truetype(p, size)
        except Exception:
            continue
    return ImageFont.load_default()


def main():
    d = json.load(open(TOPO, encoding='utf-8'))
    areas, links = d["areas"], d["links"]
    ms = [a for a in areas if a["rect"]]
    xs = [a["rect"][0] for a in ms] + [a["rect"][2] for a in ms]
    ys = [a["rect"][1] for a in ms] + [a["rect"][3] for a in ms]
    x0, x1 = min(xs) - 14, max(xs) + 14
    y0, y1 = min(ys) - 16, max(ys) + 30
    gent_w = 96
    W, H = (x1 - x0) + gent_w + 10, (y1 - y0)
    SC = 2.0
    IW, IH = int(W * SC), int(H * SC)

    img = Image.new('RGB', (IW, IH), (22, 22, 26))
    dr = ImageDraw.Draw(img, 'RGBA')

    def sx(x):
        return int((x - x0) * SC)

    def sy(y):
        return int((y - y0) * SC)

    by_key = {a["key"]: a for a in areas}
    # 连接线
    for l in links:
        A, B = by_key.get(l["a"]), by_key.get(l["b"])
        if not A or not B or not A["rect"] or not B["rect"]:
            continue
        ax = sx((A["rect"][0] + A["rect"][2]) / 2)
        ay = sy((A["rect"][1] + A["rect"][3]) / 2)
        bx = sx((B["rect"][0] + B["rect"][2]) / 2)
        by = sy((B["rect"][1] + B["rect"][3]) / 2)
        if l["kind"] == "near":
            dr.line([ax, ay, bx, by], fill=(90, 90, 102), width=3)
        else:
            # 虚线：手工分段
            n = 12
            for i in range(0, n, 2):
                t1, t2 = i / n, (i + 1) / n
                dr.line([ax + (bx - ax) * t1, ay + (by - ay) * t1,
                         ax + (bx - ax) * t2, ay + (by - ay) * t2],
                        fill=(217, 139, 43, 110), width=1)

    # 门标记
    for l in links:
        if l["kind"] != "near":
            continue
        cx, cy = sx(l["x"]), sy(l["y"])
        dr.rectangle([cx - 3, cy - 3, cx + 3, cy + 3], fill=(232, 232, 236))

    f_name_l = F(13)
    f_name_m = F(11)
    f_name_s = F(9)
    f_town = F(20)
    f_cnt = F(8)
    f_leg = F(10)

    for a in ms:
        x1_, y1_, x2_, y2_ = a["rect"]
        col = TYPE_COLOR.get(a["type"], (136, 136, 136))
        box = [sx(x1_), sy(y1_), sx(x2_), sy(y2_)]
        alpha = 90 if a["type"] == "normal" else 140
        dr.rounded_rectangle(box, radius=3, fill=col + (alpha,),
                             outline=col + (255,), width=2)
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        if n:
            dr.rounded_rectangle(box, radius=3,
                                 fill=(111, 168, 255, min(105, int(11 * n))))
        w, h = x2_ - x1_, y2_ - y1_
        label = a["name"].split("·")[-1] if "·" in a["name"] else a["name"]
        f = f_name_l if w >= 55 else (f_name_m if w >= 34 else f_name_s)
        cx, cy = (box[0] + box[2]) // 2, (box[1] + box[3]) // 2
        bb = dr.textbbox((0, 0), label, font=f)
        dr.text((cx - (bb[2] - bb[0]) / 2, cy - (bb[3] - bb[1]) / 2 - 1),
                label, font=f, fill=(255, 255, 255))
        if n >= 4:
            dr.text((box[2] - 16, box[3] - 12), str(n), font=f_cnt,
                    fill=(159, 208, 255))
        # NPC 点
        bx = a.get("box")
        if bx and bx["x1"] > bx["x0"]:
            for npc in a["npcs"]:
                px = box[0] + (npc["x"] - bx["x0"]) / (bx["x1"] - bx["x0"]) * (box[2] - box[0])
                py = box[1] + (npc["y"] - bx["y0"]) / (bx["y1"] - bx["y0"]) * (box[3] - box[1])
                py = max(box[1] + 2, min(box[3] - 2, py))
                dr.ellipse([px - 2, py - 2, px + 2, py + 2], fill=(255, 212, 0))

    # 城镇名
    tp = {}
    for a in ms:
        t, r = a["vill"], a["rect"]
        p = tp.setdefault(t, [r[0], r[1], r[2], r[3]])
        p[0] = min(p[0], r[0]); p[1] = min(p[1], r[1])
        p[2] = max(p[2], r[2]); p[3] = max(p[3], r[3])
    for t, (ax, ay, bx2, by2) in tp.items():
        lbl = TOWN_CN.get(t, str(t))
        bb = dr.textbbox((0, 0), lbl, font=f_town)
        dr.text(((sx(ax) + sx(bx2)) / 2 - (bb[2] - bb[0]) / 2, sy(by2) + 8),
                lbl, font=f_town, fill=(255, 217, 102))

    # 根特
    gx = sx(x1 + 4)
    g = sorted([a for a in areas if a["vill"] == 6], key=lambda x: x["a"])
    gh = max(60, len(g) * 18 + 28)
    dr.rounded_rectangle([gx, sy(y0 + 6), gx + (gent_w - 12) * SC, sy(y0 + 6) + gh],
                         radius=4, outline=(90, 90, 102), width=2)
    dr.text((gx + 6, sy(y0 + 6) + 4), "根特（天界）", font=f_name_m, fill=(255, 217, 102))
    dr.text((gx + 6, sy(y0 + 6) + 20), "无 minimap 数据", font=f_leg, fill=(154, 154, 166))
    dr.text((gx + 6, sy(y0 + 6) + 34), "需经西海岸码头传送", font=f_leg, fill=(154, 154, 166))
    for i, a in enumerate(g):
        col = TYPE_COLOR.get(a["type"], (136, 136, 136))
        yy = sy(y0 + 6) + 50 + i * 18
        dr.rectangle([gx + 6, yy, gx + 18, yy + 10], fill=col + (160,),
                     outline=col + (255,))
        c = a["counts"]
        n = c["stand"] + c["store"] + c["decomp"]
        lbl = a["name"].split("·")[-1] + ((" (%d)" % n) if n else "")
        dr.text((gx + 22, yy - 1), lbl, font=f_leg, fill=(216, 216, 224))

    # 图例
    ly = sy(y1 - 4)
    items = [("normal", "街道"), ("gate", "赛丽亚房间"),
             ("dungeon gate", "副本门"), ("use private store", "可摆摊")]
    lx = sx(x0 + 3)
    for i, (t, cn) in enumerate(items):
        col = TYPE_COLOR[t]
        dr.rectangle([lx + i * 88, ly - 10, lx + i * 88 + 14, ly], fill=col + (160,),
                     outline=col + (255,))
        dr.text((lx + i * 88 + 18, ly - 11), cn, font=f_leg, fill=(200, 200, 208))
    dr.line([lx + 370, ly - 5, lx + 398, ly - 5], fill=(90, 90, 102), width=3)
    dr.text((lx + 402, ly - 11), "道路", font=f_leg, fill=(200, 200, 208))
    dr.rectangle([lx + 448, ly - 9, lx + 454, ly - 3], fill=(232, 232, 236))
    dr.text((lx + 458, ly - 11), "门", font=f_leg, fill=(200, 200, 208))
    dr.ellipse([lx + 486, ly - 8, lx + 492, ly - 2], fill=(255, 212, 0))
    dr.text((lx + 496, ly - 11), "NPC", font=f_leg, fill=(200, 200, 208))

    img.save(OUT)
    print("  ✓ %s  %d×%d" % (OUT, IW, IH))


if __name__ == '__main__':
    main()
