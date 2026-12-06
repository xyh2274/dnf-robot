#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""对账：客户端发出的 sub=88（uid+坐标） vs 服务端收到的 CreatePrivateStore(uid)"""
import json, re, subprocess, sys, io
sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

# 1) 服务端收到的 uid 集合（今天的日志）
L = '/home/dxf/game/log/cain01/Log20261103.log'
srv = set()
try:
    out = subprocess.run(['grep', '-a', 'CreatePrivateStore()', L],
                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout.decode('latin-1')
    for m in re.finditer(r'uid:(\d+)', out):
        srv.add(int(m.group(1)))
except Exception as e:
    print('服务端日志读取失败:', e)

# 2) 客户端发出的（run.log：摆摊判定 uid=X + 名单式交易摊坐标）
run = open('<ROBOT_DIR>/run.log', encoding='utf-8', errors='ignore').read()
sent = {}   # uid -> (vill, area, x, y)
for m in re.finditer(r'假人 \d+ 摆摊判定: uid=(\d+) mode=list[^\n]*\n[^\n]*名单式交易摊：vill=(\d+) area=(\d+) @\((\d+),(\d+)\)', run):
    uid = int(m.group(1))
    sent[uid] = (int(m.group(2)), int(m.group(3)), int(m.group(4)), int(m.group(5)))
# 退化：分开匹配
if not sent:
    uid_order = []
    for m in re.finditer(r'摆摊判定: uid=(\d+) mode=(\w+)', run):
        uid_order.append((int(m.group(1)), m.group(2)))
    coords = {}
    for m in re.finditer(r'名单式交易摊：vill=(\d+) area=(\d+) @\((\d+),(\d+)\)', run):
        coords.setdefault(len(coords), None)
    # 按 uid 顺序配坐标
    ci = 0
    for uid, mode in uid_order:
        if mode == 'list':
            pass
print('服务端收到: %d 个 uid' % len(srv))
print('客户端发出: %d 个 uid' % len(sent))

roster = {u['uid']: u for u in json.load(open('/root/roster_v5.json'))['users'] if u['kind'] == 'store'}

arrived = [u for u in sent if u in srv]
missing = [u for u in sent if u not in srv]
print('  到达: %d   未达: %d' % (len(arrived), len(missing)))

def stat(us, label):
    from collections import Counter
    if not us:
        return
    c = Counter(roster[u]['area'] if u in roster else -1 for u in us)
    print('  %s 的 area 分布: %s' % (label, dict(sorted(c.items()))))
    # NPC 距离
    npcs = json.load(open('/root/area_npcs.json'))
    near = 0; far = 0
    for u in us:
        r = roster.get(u)
        if not r: continue
        key = 'v%d_%d' % (r['vill'], r['area'])
        d = npcs.get(key, {}).get('npcs', [])
        if d and min(abs(r['x']-n['x']) for n in d) < 250:
            near += 1
        else:
            far += 1
    print('  %s 与 NPC 距离<250px: %d  ≥250px: %d' % (label, near, far))

stat(arrived, '到达组')
stat(missing, '未达组')
print()
print('  未达组样例（前 12）:')
for u in missing[:12]:
    r = roster.get(u)
    if r:
        print('    uid=%-4d v%da%-2d @(%4d,%3d) %s' % (u, r['vill'], r['area'], r['x'], r['y'], r['map'].split('/')[-1]))
