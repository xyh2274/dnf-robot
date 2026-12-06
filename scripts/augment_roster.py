# -*- coding: utf-8 -*-
"""加权补点器 v5（2026-11-02 晚，用户新要求）

在 v4 基础上做两处加权（其余逻辑与 v4 一致）：
  1. **赫顿玛尔（v2）人员更多 + 分布更散** —— v2 的 5 条街在轮转中占更高权重，
     并且 v2 的采样密度提高（更多候选点、更多层）。
  2. **每个副本门入口人更多** —— 除 1~4 个分解机外，
     入口另加 3~8 个**站街**假人（真人本来就爱在副本门口扎堆）。

用法：读 v4 产出的 roster_500.json，按上述规则**在原名单基础上补点**，
      输出 roster_v5.json（避免重跑整个大脚本）。
"""
import json, math, random, sys, io
from collections import defaultdict

sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

MIN_D = 190
STAND_D = 45
NPC_COLS = [(365, 525), (1255, 1415)]

d = json.load(open("/root/roster_500.json"))
users = d["users"]
tbl = json.load(open("/root/area_table.json"))
rects = json.load(open("/root/area_rects3.json"))

# 已占用的角色（cno）与位置
used_cno = set(u["cno"] for u in users)
used_uid = set(u["uid"] for u in users)

# 候选角色池（未使用的）
_all_chars = []
for ln in open("/root/all_chars.txt", encoding="utf-8").read().strip().split("\n"):
    if "\t" in ln:
        c, m = ln.split("\t")[:2]
        _all_chars.append((int(c), int(m)))
pool_chars = [(c, m) for (c, m) in _all_chars if c not in used_cno and m not in used_uid]
random.Random(23).shuffle(pool_chars)


def rect_for(v, a):
    info = rects.get("v%d_%d" % (v, a), {})
    vs = info.get("virt") or []
    ts = info.get("town") or []
    if any(r[1] <= 345 and r[3] >= 150 for r in vs):
        return vs
    return ts or vs


def occupied(v, a):
    return [(u["x"], u["y"]) for u in users if u["vill"] == v and u["area"] == a]


def sample_points(v, a, n, min_d, margin=25, layer=6):
    """在 (v,a) 内采 n 个互相 ≥min_d 且与已占点 ≥min_d 的位置"""
    rs = [r for r in rect_for(v, a) if r[2] - r[0] >= 40 and r[3] - r[1] >= 10]
    if not rs:
        return []
    occ = occupied(v, a)
    out = []
    rng = random.Random(hash((v, a, n)) & 0xffff)
    attempts = 0
    while len(out) < n and attempts < 20000:
        attempts += 1
        r = rng.choice(rs)
        x0, y0, x1, y1 = r
        # margin 自适应
        m = margin
        xs0, xs1 = x0 + m, x1 - m
        while xs1 - xs0 < 40 and m > 4:
            m -= 4
            xs0, xs1 = x0 + m, x1 - m
        if xs1 - xs0 < 40:
            continue
        ys0, ys1 = y0, y1
        if y0 < 150 or y1 > 345:
            cy0, cy1 = max(y0, 150), min(y1, 345)
            if cy1 - cy0 >= 20:
                ys0, ys1 = cy0, cy1
        if ys1 - ys0 < 10:
            continue
        x = rng.randint(xs0, xs1)
        y = rng.randint(ys0, ys1)
        if v == 1 and any(lo <= x <= hi for lo, hi in NPC_COLS):
            continue
        if all(math.hypot(x - ox, y - oy) >= min_d for ox, oy in occ):
            if all(math.hypot(x - ox, y - oy) >= min_d for ox, oy in out):
                out.append((x, y))
                # 分层强制：把新点也加入占位，保证散布
                occ = occ + [(x, y)]
    return out


added = []
idx = 5000

# ---------- ① 副本门口加站街假人（每个入口 3~8 个）----------
for vs in sorted(tbl, key=int):
    v = int(vs)
    for a, kind, mp in tbl[vs]:
        if kind != "dgate":
            continue
        want = random.Random((v * 31 + a) & 0xffff).randint(3, 8)
        pts = sample_points(v, a, want, STAND_D, margin=20)
        for (x, y) in pts:
            if not pool_chars:
                break
            cno, m_id = pool_chars.pop()
            added.append({"id": idx, "cno": cno, "uid": m_id, "kind": "stand",
                          "vill": v, "area": a, "x": x, "y": y})
            idx += 1
        if pts:
            print("  副本门 v%da%d +%d 站街" % (v, a, len(pts)))

# ---------- ② 赫顿玛尔（v2）加人 + 更散 ----------
V2_EXTRA = 70          # 目标：v2 再加 70 个站街（分散在所有 v2 街道）
v2_streets = [a for a, k, m in tbl.get("2", []) if k == "street"]
if v2_streets:
    per = max(1, V2_EXTRA // len(v2_streets))
    for a in v2_streets:
        pts = sample_points(2, a, per + 4, STAND_D, margin=20)
        for (x, y) in pts:
            if not pool_chars:
                break
            cno, m_id = pool_chars.pop()
            added.append({"id": idx, "cno": cno, "uid": m_id, "kind": "stand",
                          "vill": 2, "area": a, "x": x, "y": y})
            idx += 1
        print("  赫顿玛尔 v2a%d +%d 站街" % (a, len(pts)))

users_all = users + added
json.dump({"users": users_all, "expert_uids": d.get("expert_uids", [])},
          open("/root/roster_v5.json", "w"), ensure_ascii=False, indent=1)

kc = defaultdict(int)
for u in users_all:
    kc[u["kind"]] += 1
print()
print("  原名单 %d + 新增 %d = %d 人" % (len(users), len(added), len(users_all)))
print("  构成：摊 %d / 分解 %d / 站 %d" % (kc["store"], kc["decomp"], kc["stand"]))

# v2 与副本门统计
v2n = [u for u in users_all if u["vill"] == 2]
dgn = [u for u in users_all if any(x[0] == u["vill"] and x[1] == u["area"] and x[2] == "dgate"
                                   for x in [(int(vs), a, k) for vs, lst in tbl.items() for a, k, m in lst])]
print("  赫顿玛尔合计 %d 人" % len(v2n))
print("  副本门合计 %d 人" % len(dgn))

# 自检间距
for kind, th in (("store", 180), ("decomp", 180), ("stand", 40)):
    g = defaultdict(list)
    for u in users_all:
        if u["kind"] == kind:
            g[(u["vill"], u["area"])].append((u["x"], u["y"]))
    worst, viol = 9999, 0
    for k, pts in g.items():
        for i in range(len(pts)):
            for j in range(i + 1, len(pts)):
                dd = math.hypot(pts[i][0] - pts[j][0], pts[i][1] - pts[j][1])
                worst = min(worst, dd)
                if dd < th:
                    viol += 1
    print("  [自检] %-7s 最小间距 %6.1f (阈值%d) 违规 %d %s" % (
        kind, worst if worst < 9999 else 0, th, viol, "OK" if viol == 0 else "FAIL"))
