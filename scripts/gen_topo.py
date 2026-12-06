#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""解析所有城镇 .twn，生成全局拓扑图数据

## 核心发现
`.twn` 的 `[area]` 段带 **`[minimap rect]`**，且**所有城镇共用同一套全局坐标系**
（实测总范围 x[45,594] y[76,378]）—— 这正是游戏内 Town Map 的布局坐标系。
据此可以精确复刻游戏地图。

格式：
```
[area]
    0 HendonMyre/Hendon.map [minimap rect] 175 201 325 230 [/minimap rect] [normal]
[area]-5
    5 HendonMyre/Gate_Hendon.map [minimap rect] 258 149 271 157 [/minimap rect] [gate] 474 234
```

- `[normal]` 街道
- `[gate] <x> <y>` 赛丽亚房间（x,y 是房间内落点）
- `[dungeon gate] <n>` 副本门（n 是副本组编号）
- `[use private store] <n> [normal]` 可摆摊的街道

## 门（连接点）的推断
twn 不直接给门坐标，按以下规则推断：
1. **minimap rect 相邻**（两矩形边距 ≤ 3px）⇒ 两个区域内连通，连线取相邻边中点
2. **gate 房间**：所有街道都通过 gate 房间互相传送（布局上集中在中心）
"""
import json
import re
import sys

sys.path.insert(0, '/root/pvfx')
import pvfReader

PVF = '/home/dxf/game/Script.pvf'
OUT = '/root/topo.json'

# town 编号 → twn 文件（跳过 hendonmyre.jpn 日版、fair_pvp/twin_raid/warfare 无关）
TOWN_TWN = {
    1: ('town/elvengard.twn', '艾尔文防线'),
    2: ('town/hendonmyre.twn', '赫顿玛尔'),
    3: ('town/westcoast.twn', '西海岸'),
    4: ('town/alfhlyra.twn', '阿法利亚临时营地'),
    5: ('town/stormpass.twn', '斯顿雪域'),
    6: ('town/gent.twn', '根特'),
}

RE_AREA = re.compile(
    r'^\[area\](?:-\d+)?\s*\n\s*(\d+)\s+(\S+)\s*'
    r'(?:\[minimap rect\]\s*(-?\d+)\s*(-?\d+)\s*(-?\d+)\s*(-?\d+)\s*\[/minimap rect\]\s*)?'
    r'\[([^\]]+)\]([^\n]*)$', re.M)


def main():
    h = pvfReader.PVFHeader(PVF)
    t = pvfReader.TinyPVF(h, encode='big5')

    topo = {"towns": {}, "areas": [], "links": []}
    for vid, (twn, name_cn) in TOWN_TWN.items():
        try:
            txt = t.read_File_In_Text(twn, pvfheader=h)
        except Exception as e:
            print("  ✗ %s: %s" % (twn, e))
            continue
        if not txt:
            print("  ✗ %s 为空" % twn)
            continue
        areas = []
        for m in RE_AREA.finditer(txt):
            a = int(m.group(1))
            mp = m.group(2)
            rect = None
            if m.group(3):
                rect = [int(m.group(3)), int(m.group(4)),
                        int(m.group(5)), int(m.group(6))]
            typ = m.group(7).strip()
            tail = (m.group(8) or '').strip()
            extra = None
            if typ in ('gate', 'dungeon gate', 'use private store') and tail:
                extra = tail
            areas.append({"a": a, "map": mp, "rect": rect, "type": typ,
                          "extra": extra})
        topo["towns"][str(vid)] = {"name": name_cn, "twn": twn,
                                   "areas": areas, "has_minimap": bool(
                                       any(x["rect"] for x in areas))}
        print("  v%d %-10s %2d 区  minimap=%s" % (
            vid, name_cn, len(areas), sum(1 for x in areas if x["rect"])))

    # ---- 合并我们的区域数据（NPC/可走区/假人数）----
    recs = {("v%d_%d" % (r['vill'], r['area'])):
            r for r in json.load(open('/root/area_params.json', encoding='utf-8'))}
    page = {("v%d_%d" % (a['vill'], a['area'])): a
            for a in json.load(open('/root/map_page_data.json', encoding='utf-8'))}
    counts = {}
    try:
        for u in json.load(open('/root/roster_v5.json', encoding='utf-8'))["users"]:
            k = "v%d_%d" % (u["vill"], u["area"])
            c = counts.setdefault(k, {"stand": 0, "store": 0, "decomp": 0})
            c[u["kind"]] = c.get(u["kind"], 0) + 1
    except Exception:
        pass

    for vid, td in topo["towns"].items():
        for a in td["areas"]:
            k = "v%s_%d" % (vid, a["a"])
            r = recs.get(k)
            p = page.get(k)
            a["key"] = k
            a["vill"] = int(vid)
            a["name"] = (p or {}).get("name") or (r or {}).get("name") or a["map"]
            a["box"] = (p or {}).get("box")
            a["npcs"] = (p or {}).get("npcs") or []
            a["type_cn"] = (p or {}).get("type_cn") or a["type"]
            a["color"] = (p or {}).get("color") or "#95a5a6"
            a["counts"] = counts.get(k, {"stand": 0, "store": 0, "decomp": 0})
            a["exists"] = bool(r)
            topo["areas"].append(a)

    # ---- 推断连接（minimap rect 相邻 ≤3px）----
    ms = [a for a in topo["areas"] if a["rect"]]
    links = []
    for i in range(len(ms)):
        for j in range(i + 1, len(ms)):
            A, B = ms[i], ms[j]
            ax1, ay1, ax2, ay2 = A["rect"]
            bx1, by1, bx2, by2 = B["rect"]
            # 水平相邻
            if not (ax2 < bx1 - 3 or bx2 < ax1 - 3):
                vgap = max(by1 - ay2, ay1 - by2)
                if -3 <= vgap <= 3:
                    ox = max(ax1, bx1)
                    ex = min(ax2, bx2)
                    if ex - ox > 0:
                        links.append({"a": A["key"], "b": B["key"], "dir": "v",
                                      "x": (ox + ex) // 2,
                                      "y": (max(ay2, by2) + min(ay1, by1)) // 2})
                        continue
            # 垂直相邻
            if not (ay2 < by1 - 3 or by2 < ay1 - 3):
                hgap = max(bx1 - ax2, ax1 - bx2)
                if -3 <= hgap <= 3:
                    oy = max(ay1, by1)
                    ey = min(ay2, by2)
                    if ey - oy > 0:
                        links.append({"a": A["key"], "b": B["key"], "dir": "h",
                                      "x": (max(ax2, bx2) + min(ax1, bx1)) // 2,
                                      "y": (oy + ey) // 2})
    topo["links"] = links

    json.dump(topo, open(OUT, 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
    print()
    print("  区域总数: %d（有 minimap 的 %d 个）" % (
        len(topo["areas"]), sum(1 for a in topo["areas"] if a["rect"])))
    print("  推断出的连接: %d 条" % len(links))
    print("  缺失 minimap 的: %s" % [a["key"] for a in topo["areas"] if not a["rect"]])


if __name__ == '__main__':
    main()
