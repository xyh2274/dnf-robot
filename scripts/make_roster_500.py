# -*- coding: utf-8 -*-
"""500 人投放名单生成器 v4（2026-11-02 晚，累积全部用户反馈修正）

用户规则（按时间顺序累积）：
  1. 交易摊 : 分解机 : 站街 = 20 : 20 : 60（500 人）
  2. 交易摊不能在赛丽亚房间/地下城入口；分解机大多在地下城入口
  3. **不要一条直线**（要有随机性，像真人）
  4. **不要一个街道左侧都是人、右侧一个人都没有**（要散布充盈）
  5. **每个地图入口 1~4 个分解机就够**，不用都放 4 个
  6. 一个城镇不止一条街道 —— 每条街都要有人

坐标权威来源：
  - area 清单：PVF `town/*.twn` 全量解析 → /root/area_table.json
  - 可走矩形：PVF `map/*.map` 的 [virtual movable area]（地面带）优先，
              [town movable area] 回退 → /root/area_rects3.json
  - Windows 假人实测 y∈189..341 全在 virtual 带，故街道用 virtual

坐标约束：
  - 摊位/分解机间距 ≥190px（服务端 register_object 碰撞判据 180px）
  - 站街间距 ≥45px（真人密度）
  - y 落在地面带 [150,345]（防「上天」）；坐标系不同的城镇回退原范围
  - uid 去重（member_join_info.m_id 是主键）
"""
import subprocess, sys, json, io, math, random
from collections import defaultdict

sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

MYSQL = ["/usr/local/mysql/bin/mysql", "-ugame", "-p<DB_PASSWORD>", "-N", "--raw"]
MIN_D = 190          # 摊位/分解机最小间距（服务端 180 判据 + 余量）
STAND_D = 45         # 站街间距（真人密度）
NPC_COLS = [(365, 525), (1255, 1415)]   # 艾尔文街道 NPC 禁摆列（|dx|<80 于 445/1335）


def q(sql, db):
    r = subprocess.run(MYSQL + ["-D", db, "-e", sql],
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    err = r.stderr.decode("latin-1")
    if err.strip():
        sys.stderr.write("SQLERR: " + err[:200] + "\n")
    return r.stdout.decode("latin-1").strip()


def dedup_uid(items):
    """按 uid 去重：member_join_info.m_id 是主键，同账号同时只能上线 1 个角色。
    实测 m_id=1 有 14 个角色，被当 13 个用 ⇒ 12 个必然登录失败。"""
    seen, out = set(), []
    for c, m in items:
        if m in seen:
            continue
        seen.add(m)
        out.append((c, m))
    return out


# ---------- 1) 资源池 ----------
goods = set()
for ln in q("SELECT c.charac_no, c.m_id, HEX(SUBSTRING(i.inventory,1,4)) FROM charac_info c "
            "JOIN taiwan_cain_2nd.inventory i ON i.charac_no=c.charac_no WHERE c.delete_flag=0;",
            "taiwan_cain").split("\n"):
    if "\t" in ln:
        p = ln.split("\t")
        if len(p) >= 3:
            try:
                if int.from_bytes(bytes.fromhex(p[2]), "little") > 4:
                    goods.add((int(p[0]), int(p[1])))
            except Exception:
                pass

expert = set()
for ln in q("SELECT charac_no, m_id FROM charac_info WHERE expert_job=3 AND delete_flag=0;",
            "taiwan_cain").split("\n"):
    if "\t" in ln:
        cno, m_id = ln.split("\t")[:2]
        expert.add((int(cno), int(m_id)))

prem = set(int(x) for x in q("SELECT DISTINCT m_id FROM member_premium WHERE pre_type=8;",
                             "taiwan_login").split("\n") if x.strip().isdigit())

all_chars = []
for ln in q("SELECT charac_no, m_id FROM charac_info WHERE delete_flag=0;", "taiwan_cain").split("\n"):
    if "\t" in ln:
        p = ln.split("\t")
        all_chars.append((int(p[0]), int(p[1])))

store = [(c, m) for (c, m) in dedup_uid(sorted(goods)) if m in prem][:100]
_used_c = set(c for c, m in store)
_used_m = set(m for c, m in store)
decomp = [(c, m) for (c, m) in dedup_uid(sorted(expert))
          if (c, m) not in _used_c and m not in _used_m][:100]
_used_c |= set(c for c, m in decomp)
_used_m |= set(m for c, m in decomp)
stand = [(c, m) for (c, m) in dedup_uid(sorted(all_chars))
         if c not in _used_c and m not in _used_m][:300]
print("资源: 摊候选=%d 分解候选=%d 站候选=%d" % (len(store), len(decomp), len(stand)))

# ---------- 2) 区域表（PVF 全量解析）----------
_area_tbl = json.load(open("/root/area_table.json"))
_area_rects = json.load(open("/root/area_rects3.json"))

STREETS, GATES = {}, {}
for vs, lst in _area_tbl.items():
    v = int(vs)
    st = [i for i, k, m in lst if k == "street"]
    dg = [i for i, k, m in lst if k == "dgate"]
    if st:
        STREETS[v] = st
    if dg:
        GATES[v] = dg


def rect_for(v, a, use_virt=True):
    """取该 area 的可走矩形列表（virt 优先，回退 town）。
    virt 与地面带 [150,345] 完全不相交时回退 town（stormpass 坐标系偏下）。"""
    info = _area_rects.get("v%d_%d" % (v, a))
    if not info:
        return []
    vs = info.get("virt") or []
    ts = info.get("town") or []
    if use_virt and any(r[1] <= 345 and r[3] >= 150 for r in vs):
        return vs
    return ts or vs


# ---------- 3) 分层采样（x/y 双方向铺开，不排成一条线）----------
def _sample_one(vill, a, x0, y0, x1, y1, margin, avoid_npc, rng):
    """x 6 层 × y 4 层 分层采样。

    ★ y 不吃 margin（用户「不要一个水平线上」）：
      窄矩形如 sky_westcoast y[266,336] 高 70px，减 margin×2 后只剩 10px，
      4 个点必然挤成一条线。故 y 用矩形原范围，仅超地面带时才夹。
    """
    if x1 - x0 < 40 or y1 - y0 < 10:
        return []
    m = margin
    xs0, xs1 = x0 + m, x1 - m
    while xs1 - xs0 < 40 and m > 4:
        m -= 4
        xs0, xs1 = x0 + m, x1 - m
    if xs1 - xs0 < 40:
        return []
    ys0, ys1 = y0, y1
    if y0 < 150 or y1 > 345:
        cy0, cy1 = max(y0, 150), min(y1, 345)
        if cy1 - cy0 >= 20:
            ys0, ys1 = cy0, cy1
    if ys1 - ys0 < 10:
        return []
    pts = []
    NX, NY = 6, 4
    sx = (xs1 - xs0) / NX
    sy = (ys1 - ys0) / NY
    for ix in range(NX):
        for iy in range(NY):
            lx0 = int(xs0 + ix * sx); lx1 = max(lx0, int(xs0 + (ix + 1) * sx) - 1)
            ly0 = int(ys0 + iy * sy); ly1 = max(ly0, int(ys0 + (iy + 1) * sy) - 1)
            x = rng.randint(lx0, lx1)
            y = rng.randint(ly0, ly1)
            if avoid_npc and vill == 1 and any(lo <= x <= hi for lo, hi in NPC_COLS):
                continue
            pts.append((vill, a, x, y))
    for _ in range(200):
        x = rng.randint(xs0, xs1); y = rng.randint(ys0, ys1)
        if avoid_npc and vill == 1 and any(lo <= x <= hi for lo, hi in NPC_COLS):
            continue
        pts.append((vill, a, x, y))
    return pts


def _sample_npc_cluster(vill, a, x0, y0, x1, y1, npcs, rng, n=120):
    """★ NPC 附近的正态聚集（2026-11-02 用户要求「npc 和路口附近呈正态分布」）

    真人行为：街道整体铺满，但**NPC 周围人最多**（摆摊、聊天、等组队）。
    做法：对每个 NPC 生成一批点，x/y 用高斯分布（σ_x≈110、σ_y≈35），
    裁到该 area 的可走矩形内。路口同理 —— PVF 的 `[animation]` 布景
    （路灯/树/招牌）大多摆在路口，这里只用 NPC，路口由街道均匀铺覆盖。
    """
    out = []
    for (nx, ny) in npcs:
        if not (x0 <= nx <= x1 and y0 <= ny <= y1):
            # NPC 不在可走区（画面上方装饰）→ 把它的 x 投影到地面带
            ny = (y0 + y1) // 2
            if not (x0 <= nx <= x1):
                continue
        for _ in range(n):
            gx = int(rng.gauss(nx, 110))
            gy = int(rng.gauss(ny, 35))
            gx = min(max(gx, x0), x1)
            gy = min(max(gy, y0), y1)
            out.append((vill, a, gx, gy))
    return out


def grid_points(vill, area_list, rect_func, margin=40, avoid_npc=True, rnd=None,
                npcs_for=None, npc_ratio=0.45):
    """采样：街道均匀铺 + NPC 附近正态聚集。

    npc_ratio: NPC 聚集点占该区域总候选点的比例（0.45 ≈ 一半人聚在 NPC 边）
    """
    rng = rnd or random.Random(42)
    pts = []
    for a in area_list:
        for rect in (rect_func(a) or []):
            x0, y0, x1, y1 = rect
            base = _sample_one(vill, a, x0, y0, x1, y1, margin, avoid_npc, rng)
            pts.extend(base)
            # NPC 正态聚集
            if npcs_for:
                np = npcs_for(vill, a)
                if np:
                    cluster = _sample_npc_cluster(vill, a, x0, y0, x1, y1, np, rng)
                    # 按比例抽取，避免 NPC 点淹没均匀点
                    want = int(len(base) * npc_ratio / max(1e-6, 1 - npc_ratio))
                    if want > 0:
                        rng.shuffle(cluster)
                        pts.extend(cluster[:want])
    return pts


# ---------- 4) 取样：x/y 双维分段轮转 + 间距约束 ----------
def pick(pool, count, min_d=None, xs=3, ys=3):
    """同区域互距 ≥ min_d，且按 **x/y 双维分桶轮转** 保证两方向都铺开。

    用**实际点的 x/y 范围**分桶（不用矩形 —— v5a0 那种矩形与点不匹配会导致
    全部归入左段）。
    """
    md = min_d or MIN_D
    rng_xy = {}
    for p in pool:
        k = (p[0], p[1])
        x0, y0, x1, y1 = rng_xy.get(k, (p[2], p[3], p[2], p[3]))
        rng_xy[k] = (min(x0, p[2]), min(y0, p[3]), max(x1, p[2]), max(y1, p[3]))
    seg = defaultdict(list)
    for p in pool:
        x0, y0, x1, y1 = rng_xy[(p[0], p[1])]
        w = max(1, x1 - x0); h = max(1, y1 - y0)
        xi = min(xs - 1, max(0, int((p[2] - x0) * xs / w)))
        yi = min(ys - 1, max(0, int((p[3] - y0) * ys / h)))
        seg[(p[0], p[1], xi, yi)].append(p)
    _rng = random.Random(11)
    for k in seg:
        _rng.shuffle(seg[k])
    picked, taken = [], defaultdict(list)
    keys = sorted(seg)
    guard = 0
    while len(picked) < count and any(seg.values()) and guard < 300000:
        for k in keys:
            if len(picked) >= count:
                break
            qq = seg[k]
            while qq:
                c = qq.pop(0)
                tk = (c[0], c[1])
                if all(math.hypot(c[2]-t[2], c[3]-t[3]) >= md for t in taken[tk]):
                    taken[tk].append(c)
                    picked.append(c)
                    break
        guard += 1
    return picked


def balance_by_area(picked):
    """按区域轮转重排：保证每个城镇/街道都分到人。"""
    groups = defaultdict(list)
    for p in picked:
        groups[(p[0], p[1])].append(p)
    out, keys, guard = [], sorted(groups), 0
    while any(groups.values()) and guard < 100000:
        for k in keys:
            if groups[k]:
                out.append(groups[k].pop(0))
        guard += 1
    return out


# ---------- 5) 构建三个池 ----------
store_pool, decomp_pool, stand_pool = [], [], []
for v, areas in STREETS.items():
    store_pool += grid_points(v, areas, lambda a, _v=v: rect_for(_v, a, True), margin=40)
for v, areas in GATES.items():
    decomp_pool += grid_points(v, areas, lambda a, _v=v: rect_for(_v, a, True), margin=30)
for v, areas in STREETS.items():
    stand_pool += grid_points(v, areas, lambda a, _v=v: rect_for(_v, a, True), margin=30)

store_plan = balance_by_area(pick(store_pool, len(store)))
stand_plan = balance_by_area(pick(stand_pool, len(stand), min_d=STAND_D))

# ★ 分解机：每入口限 1~4 个（用户「1~4个就行」）
_dp_all = pick(decomp_pool, len(decomp))
_g = defaultdict(list)
for _p in _dp_all:
    _g[(_p[0], _p[1])].append(_p)
decomp_plan = []
for _k in sorted(_g):
    _lim = random.Random(hash(_k) & 0xffff).randint(1, 4)
    decomp_plan.extend(_g[_k][:_lim])
decomp_plan = balance_by_area(decomp_plan)

print("可用位: 摊=%d/%d 分解=%d/%d 站=%d/%d" % (
    len(store_plan), len(store), len(decomp_plan), len(decomp),
    len(stand_plan), len(stand)))

# ---------- 6) 组装 ----------
def area_pick(i, plan):
    pass


users, uid_decomp = [], []
for i, ((cno, m_id), p) in enumerate(zip(store, store_plan)):
    users.append({"id": 5000 + i, "cno": cno, "uid": m_id, "kind": "store",
                  "vill": p[0], "area": p[1], "x": p[2], "y": p[3]})
for i, ((cno, m_id), p) in enumerate(zip(decomp, decomp_plan)):
    users.append({"id": 6000 + i, "cno": cno, "uid": m_id, "kind": "decomp",
                  "vill": p[0], "area": p[1], "x": p[2], "y": p[3]})
    uid_decomp.append(m_id)
for i, ((cno, m_id), p) in enumerate(zip(stand, stand_plan)):
    users.append({"id": 7000 + i, "cno": cno, "uid": m_id, "kind": "stand",
                  "vill": p[0], "area": p[1], "x": p[2], "y": p[3]})

json.dump({"users": users, "expert_uids": uid_decomp},
          open("/root/roster_500.json", "w"), ensure_ascii=False, indent=1)
_kc = defaultdict(int)
for u in users:
    _kc[u["kind"]] += 1
print("已写 roster_500.json: %d 人（摊%d 分解%d 站%d）" % (
    len(users), _kc["store"], _kc["decomp"], _kc["stand"]))

# ---------- 7) 自检 ----------
for kind, th in (("store", 180), ("decomp", 180), ("stand", 40)):
    g = defaultdict(list)
    for u in users:
        if u["kind"] == kind:
            g[(u["vill"], u["area"])].append((u["x"], u["y"]))
    worst, viol = 9999, 0
    for k, pts in g.items():
        for i2 in range(len(pts)):
            for j2 in range(i2+1, len(pts)):
                d = math.hypot(pts[i2][0]-pts[j2][0], pts[i2][1]-pts[j2][1])
                worst = min(worst, d)
                if d < th:
                    viol += 1
    print("  [自检] %-7s %2d 组 最小间距 %6.1f (阈值%d) 违规 %d %s" % (
        kind, len(g), worst if worst < 9999 else 0, th, viol,
        "OK" if viol == 0 else "FAIL"))
