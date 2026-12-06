#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""按 web 地图页的新分配重建 roster（三个实例各一份）+ 重启受影响实例

输入（stdin JSON）：{"v2_0": {"stand": 10, "store": 5, "decomp": 0}, ...}
输出：重建结果摘要
"""
import json, io, math, os, random, subprocess, sys
from collections import defaultdict

sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

ALLOC = json.load(sys.stdin)
REC = json.load(open('/root/area_params.json'))       # 区域参数（含 npcs / rects）
MIN_D, STAND_D = 190, 45
NPC_NAMES = json.load(open('/root/npc_name_override.json')) \
    if os.path.exists('/root/npc_name_override.json') else {}

# ---------- 资源池 ----------
def q(sql, db):
    r = subprocess.run(["/usr/local/mysql/bin/mysql", "-ugame", "-p<DB_PASSWORD>", "-N", "--raw",
                        "-D", db, "-e", sql], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return r.stdout.decode("latin-1").strip()


def dedup(items):
    seen, out = set(), []
    for c, m in items:
        if m in seen:
            continue
        seen.add(m)
        out.append((c, m))
    return out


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
        c, m = ln.split("\t")[:2]
        expert.add((int(c), int(m)))
prem = set(int(x) for x in q("SELECT DISTINCT m_id FROM member_premium WHERE pre_type=8;",
                             "taiwan_login").split("\n") if x.strip().isdigit())
allc = []
for ln in q("SELECT charac_no, m_id FROM charac_info WHERE delete_flag=0;", "taiwan_cain").split("\n"):
    if "\t" in ln:
        p = ln.split("\t")
        allc.append((int(p[0]), int(p[1])))

store_pool = [(c, m) for (c, m) in dedup(sorted(goods)) if m in prem]
_used = set(m for c, m in store_pool)
decomp_pool = [(c, m) for (c, m) in dedup(sorted(expert)) if m not in _used]
_used |= set(m for c, m in decomp_pool)
stand_pool = [(c, m) for (c, m) in dedup(sorted(allc)) if m not in _used]


def rects_of(r):
    vs = r.get("virt_rects") or []
    ts = r.get("town_rects") or []
    if any(x[1] <= 345 and x[3] >= 150 for x in vs):
        return vs
    return ts or vs


def sample(r, n, min_d, margin, npc_ratio, rng):
    """在区域矩形内采样 n 个点：均匀铺 + NPC 附近高斯聚集"""
    rs = [x for x in rects_of(r) if x[2] - x[0] >= 40 and x[3] - x[1] >= 10]
    if not rs or n <= 0:
        return []
    npcs = r.get("npcs") or []
    pts = []
    for rect in rs:
        x0, y0, x1, y1 = rect
        m = margin
        xs0, xs1 = x0 + m, x1 - m
        while xs1 - xs0 < 40 and m > 4:
            m -= 4
            xs0, xs1 = x0 + m, x1 - m
        if xs1 - xs0 < 40:
            continue
        ys0, ys1 = max(y0, 150), min(y1, 340)
        if ys1 - ys0 < 8:
            ys0, ys1 = y0, y1
        if ys1 - ys0 < 8:
            continue
        # 均匀层
        NX, NY = 6, 4
        sx, sy = (xs1 - xs0) / NX, (ys1 - ys0) / NY
        for ix in range(NX):
            for iy in range(NY):
                lx0 = int(xs0 + ix * sx); lx1 = max(lx0, int(xs0 + (ix + 1) * sx) - 1)
                ly0 = int(ys0 + iy * sy); ly1 = max(ly0, int(ys0 + (iy + 1) * sy) - 1)
                pts.append((rng.randint(lx0, lx1), rng.randint(ly0, ly1)))
        # NPC 高斯聚集
        if npcs:
            want = int(24 * npc_ratio / max(1e-6, 1 - npc_ratio))
            for n in npcs:
                for _ in range(max(1, want)):
                    gx = int(rng.gauss(n["x"], 80)); gy = int(rng.gauss(n["y"], 28))
                    pts.append((min(max(gx, xs0), xs1), min(max(gy, ys0), ys1)))
    # 贪心取间距达标的前 n 个
    rng.shuffle(pts)
    out = []
    for p in pts:
        if all(math.hypot(p[0] - q[0], p[1] - q[1]) >= min_d for q in out):
            out.append(p)
            if len(out) >= n:
                break
    return out


# ---------- 逐区域分配 ----------
recs = {(r["vill"], r["area"]): r for r in REC}
users = []
uid = 5000
for key, want in sorted(ALLOC.items()):
    if not want:
        continue
    v, a = (int(x) for x in key[1:].split("_"))
    r = recs.get((v, a))
    if not r:
        continue
    rng = random.Random(hash(key) & 0xffff)
    for kind, pool, min_d, ratio, marg in (("store", store_pool, MIN_D, 0.55, 40),
                                         ("decomp", decomp_pool, MIN_D, 0.25, 30),
                                         ("stand", stand_pool, STAND_D, 0.62, 30)):
        n = want.get(kind, 0)
        if n <= 0 or not pool:
            continue
        pos = sample(r, n, min_d, marg, ratio, rng)
        for p in pos:
            if not pool:
                break
            cno, m_id = pool.pop(0)
            users.append({"id": uid, "cno": cno, "uid": m_id, "kind": kind,
                          "vill": v, "area": a, "x": p[0], "y": p[1]})
            uid += 1

# ---------- 分实例落盘 + 环境变量 ----------
import sys as _s
_s.path.insert(0, '/root/gmweb')
import robot
SVC = {"stand": ("dnf-robot-stand", 3110), "store": ("dnf-robot-store", 3120),
       "decomp": ("dnf-robot-decomp", 3130)}
for t in ("stand", "store", "decomp"):
    sub = [u for u in users if u["kind"] == t]
    for u in sub:
        u["token"] = robot.make_token(u["cno"])
    with open('<ROBOT_DIR>-%s/roster.json' % t, 'w', encoding='utf-8') as f:
        json.dump({"users": sub}, f, ensure_ascii=False)
    svc, _ = SVC[t]
    st = [u["uid"] for u in sub if t == "store"]
    dc = [u["uid"] for u in sub if t == "decomp"]
    env = "[Service]\nEnvironment=ROBOT_PLOT_MODE=1\nEnvironment=ROBOT_STORE=list\n"
    env += "Environment=ROBOT_STORE_STAGGER_MS=2500\n"
    if st:
        env += "Environment=ROBOT_STORE_IDS=%s\n" % ",".join(map(str, st))
    if dc:
        env += "Environment=ROBOT_EXPERT_IDS=%s\n" % ",".join(map(str, dc))
    d = '/etc/systemd/system/%s.service.d' % svc
    os.makedirs(d, exist_ok=True)
    with open(d + '/roster.conf', 'w', encoding='utf-8') as f:
        f.write(env)
    json.dump({"users": sub}, open('/root/roster_%s.json' % t, 'w'), ensure_ascii=False)

# 合并版（给 web 显示用）
json.dump({"users": users}, open('/root/roster_v5.json', 'w'), ensure_ascii=False)

subprocess.run(['systemctl', 'daemon-reload'])
for t in ("stand", "store", "decomp"):
    svc, _ = SVC[t]
    subprocess.run(['systemctl', 'restart', svc], stdout=subprocess.DEVNULL)

kc = defaultdict(int)
for u in users:
    kc[u["kind"]] += 1
print("已重建 %d 人（摊%d 分解%d 站%d），3 个实例已重启（自动上线约 60~90 秒）" %
      (len(users), kc["store"], kc["decomp"], kc["stand"]))
