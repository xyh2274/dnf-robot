# -*- coding: utf-8 -*-
"""Map 页：城镇地图参数 + NPC 位置 + 按图分配假人

页面特性：
  1. 左侧：按城镇/区域的可视化街道图（SVG，等比缩放）
     - 街道矩形 = 真实可走范围
     - 黄点 = NPC（悬停显示名字+坐标）
     - 蓝点 = 已分配的假人（悬停显示类型+uid+坐标）
  2. 右侧：区域参数表（地图文件/宽高/可走X/Y/小地图坐标/NPC清单）
  3. 分配：按地图设置各区域的目标假人数（站街/摆摊/分解机），
     点「应用到实例」后按新分配重新生成 roster 并重启对应实例
"""
import io
import json
import os
import subprocess
import sys

from flask import request

sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

DATA_PATH = '/root/map_page_data.json'
ROSTER_V5 = '/root/roster_v5.json'
TOPO_PATH = '/root/topo.json'


def _load():
    with open(DATA_PATH, encoding='utf-8') as f:
        return json.load(f)


def _attach_links(areas_data):
    """把 topo.json 的门/传送连接换算成每个区域自己的游戏坐标，挂到 gates/tps 字段。

    near 连接的 (x,y) 是 minimap 坐标系里两矩形的交界点 ⇒ 先夹回本区域 rect 边缘，
    再线性映射到本区域 box（游戏坐标），就能画在该区域街道图的边缘上。
    """
    try:
        with open(TOPO_PATH, encoding='utf-8') as f:
            topo = json.load(f)
    except Exception:
        return
    tmap = {a["key"]: a for a in topo.get("areas", [])}
    byk = {}
    for a in areas_data:
        k = "v%d_%d" % (a["vill"], a["area"])
        a["gates"] = []
        a["tps"] = []
        byk[k] = a
    for l in topo.get("links", []):
        A, B = tmap.get(l["a"]), tmap.get(l["b"])
        if not A or not B:
            continue
        for src, dst in ((A, B), (B, A)):
            tgt = byk.get(src["key"])
            if not tgt or not tgt.get("box") or not src.get("rect"):
                continue
            if l["kind"] == "near":
                r, b = src["rect"], tgt["box"]
                cx = min(max(l["x"], r[0]), r[2])
                cy = min(max(l["y"], r[1]), r[3])
                gx = b["x0"] + (cx - r[0]) / max(1, r[2] - r[0]) * (b["x1"] - b["x0"])
                gy = b["y0"] + (cy - r[1]) / max(1, r[3] - r[1]) * (b["y1"] - b["y0"])
                side = ("top" if cy <= r[1] + 1 else
                        "bottom" if cy >= r[3] - 1 else
                        "left" if cx <= r[0] + 1 else "right")
                tgt["gates"].append({"x": int(gx), "y": int(gy), "side": side,
                                     "to": dst["key"], "to_name": dst["name"],
                                     "to_type": dst.get("type_cn") or dst.get("type", "")})
            else:  # gate 枢纽传送
                tgt["tps"].append({"to": dst["key"], "to_name": dst["name"]})


def register(app):
    @app.route("/robot/maps")
    def robot_maps_page():
        from flask import render_template_string
        return render_template_string(_PAGE)

    @app.route("/api/robot/maps", methods=["GET"])
    def api_robot_maps():
        data = _load()
        _attach_links(data)
        # 附上当前各区域的假人分配数 + 坐标点（给地图上画点用）
        counts = {}
        pts = {}
        try:
            with open(ROSTER_V5, encoding='utf-8') as f:
                for u in json.load(f)["users"]:
                    k = "v%d_%d" % (u["vill"], u["area"])
                    c = counts.setdefault(k, {"stand": 0, "store": 0, "decomp": 0})
                    c[u["kind"]] = c.get(u["kind"], 0) + 1
                    p = pts.setdefault(k, {"stand": [], "store": [], "decomp": []})
                    p.setdefault(u["kind"], []).append([u["x"], u["y"]])
        except Exception:
            pass
        # 附上各实例当前在线
        import robot
        st = robot.instance_status()
        live = {"stand": st["stand"]["n_run"], "store": st["store"]["n_run"],
                "decomp": st["decomp"]["n_run"]}
        return _json({"areas": data, "counts": counts, "pts": pts, "live": live})

    @app.route("/api/robot/maps/topo")
    def api_robot_maps_topo():
        """返回全局城镇拓扑图 SVG（按游戏 Town Map 的 minimap 坐标系复刻）"""
        from flask import Response
        try:
            with open('/root/topo.svg', encoding='utf-8') as f:
                svg = f.read()
        except Exception as e:
            return Response("拓扑图未生成: %s" % e, status=500,
                            mimetype='text/plain')
        return Response(svg, mimetype='image/svg+xml',
                        headers={"Cache-Control": "no-cache"})

    @app.route("/api/robot/maps/apply", methods=["POST"])
    def api_robot_maps_apply():
        """按新的分配重建 roster 并重启对应实例"""
        p = request.get_json(force=True, silent=True) or {}
        alloc = p.get("alloc") or {}
        if not alloc:
            return _json({"ok": False, "err": "没有分配数据"})
        try:
            r = subprocess.run(['/opt/python3.11/bin/python3.11',
                                '/root/apply_map_alloc.py'],
                               input=json.dumps(alloc, ensure_ascii=False),
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               timeout=600, text=True)
            out = (r.stdout or '')[-800:]
            if r.returncode != 0:
                return _json({"ok": False, "err": out})
            return _json({"ok": True, "msg": "已重建 roster 并重启相关实例\n" + out})
        except Exception as e:
            return _json({"ok": False, "err": str(e)})

    @app.route("/api/robot/maps/npc_rename", methods=["POST"])
    def api_robot_maps_npc_rename():
        """保存 NPC 名称修正（人工对照表覆盖）"""
        p = request.get_json(force=True, silent=True) or {}
        ov = p.get("override") or {}
        path = '/root/npc_name_override.json'
        try:
            with open(path, encoding='utf-8') as f:
                cur = json.load(f)
        except Exception:
            cur = {}
        cur.update(ov)
        with open(path, 'w', encoding='utf-8') as f:
            json.dump(cur, f, ensure_ascii=False, indent=1)
        _regen()
        return _json({"ok": True, "msg": "已保存 %d 条 NPC 名称修正" % len(ov)})

    @app.route("/api/robot/maps/area_rename", methods=["POST"])
    def api_robot_maps_area_rename():
        """区域改名 / 标记走廊（持久化，重生成数据不丢）"""
        p = request.get_json(force=True, silent=True) or {}
        key = p.get("key") or ""
        name = (p.get("name") or "").strip()
        corridor = p.get("corridor")
        if not key.startswith("v") or "_" not in key:
            return _json({"ok": False, "err": "非法区域键: %s" % key})
        path = '/root/area_name_override.json'
        try:
            with open(path, encoding='utf-8') as f:
                cur = json.load(f)
        except Exception:
            cur = {}
        ent = cur.get(key, {})
        if name:
            ent["name"] = name
        if corridor is not None:
            ent["corridor"] = bool(corridor)
        cur[key] = ent
        with open(path, 'w', encoding='utf-8') as f:
            json.dump(cur, f, ensure_ascii=False, indent=1)
        # 同步 area_params.json 的 corridor 标记（apply_map_alloc 读它做限流）
        if corridor is not None:
            try:
                _v, _a = int(key[1:].split("_")[0]), int(key.split("_")[1])
                ap = '/root/area_params.json'
                recs = json.load(open(ap, encoding='utf-8'))
                for r in recs:
                    if r["vill"] == _v and r["area"] == _a:
                        r["corridor"] = bool(corridor)
                with open(ap, 'w', encoding='utf-8') as f:
                    json.dump(recs, f, ensure_ascii=False, indent=1)
            except Exception:
                pass
        _regen()
        return _json({"ok": True, "msg": "%s 已更新（%s）" % (
            key, name or ("走廊=" + str(ent.get("corridor"))))})


def _regen():
    """重跑数据生成链（区域数据 → NPC 命名 → 拓扑 → 拓扑 SVG）"""
    for script in ('/root/gen_map_page_data.py', '/root/npc_names_v4.py',
                   '/root/gen_topo.py', '/root/gen_topo_svg_server.py'):
        subprocess.run(['/opt/python3.11/bin/python3.11', script],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def _json(obj):
    from flask import jsonify
    return jsonify(obj)


_PAGE = r"""<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<title>假人地图管理</title>
<style>
*{box-sizing:border-box}
:root{
  --bg:#1a1a1e; --bg2:#24242b; --bg3:#2c2c35; --line:#3a3a45;
  --fg:#e8e8ec; --dim:#8b8b96; --acc:#4a9eff; --ok:#2ecc71; --warn:#ff9f43;
  --gold:#ffd966; --sp1:4px; --sp2:8px; --sp3:12px; --sp4:18px;
}
body{font-family:"Microsoft YaHei","PingFang SC",sans-serif;background:var(--bg);color:var(--fg);margin:0;padding:var(--sp4)}
h1{font-size:21px;margin:0 0 4px}
.sub{color:var(--dim);font-size:12px;margin-bottom:var(--sp4);line-height:1.8}
.hint{background:#2a231a;border-left:3px solid var(--gold);padding:10px 14px;border-radius:5px;
      font-size:12px;color:#d8c99b;line-height:1.8;margin-bottom:var(--sp4)}
.layout{display:flex;gap:var(--sp4);align-items:flex-start;flex-wrap:wrap}
.col-l{flex:0 0 500px;min-width:500px}
.col-r{flex:1;min-width:520px}
select,input{background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:5px;padding:6px 10px;font-size:12px}
button{padding:7px 14px;border:0;border-radius:6px;cursor:pointer;font-size:12px}
.bg{background:var(--acc);color:#fff}.bs{background:#e74c3c;color:#fff}.bp{background:var(--ok);color:#fff}
.bw{background:var(--warn);color:#fff}
.btn-mini{padding:3px 9px;font-size:11px;border-radius:4px;background:var(--bg3);color:var(--fg);border:1px solid var(--line)}
.btn-mini:hover{border-color:var(--acc);color:var(--acc)}

/* ── 右侧：城镇分组卡片 ── */
.town-card{background:var(--bg2);border-radius:10px;margin-bottom:var(--sp4);overflow:hidden;
           border:1px solid var(--line)}
.town-head{display:flex;align-items:center;gap:10px;padding:11px var(--sp3);cursor:pointer;
           background:linear-gradient(90deg,#2a2a33,#24242b);user-select:none}
.town-head:hover{background:#2a2a33}
.town-name{font-size:15px;font-weight:600}
.town-stat{margin-left:auto;display:flex;gap:10px;font-size:11px;color:var(--dim)}
.town-stat b{color:var(--fg);font-size:13px}
.chev{transition:transform .18s;font-size:10px;color:var(--dim)}
.town-card.open .chev{transform:rotate(90deg)}
.town-body{display:none;padding:var(--sp2) var(--sp3) var(--sp3)}
.town-card.open .town-body{display:block}

/* 区域内小卡 */
.area-unit{background:var(--bg3);border-radius:8px;padding:10px 12px;margin-bottom:var(--sp2);
           border-left:3px solid var(--line)}
.area-unit:last-child{margin-bottom:0}
.area-unit.corridor{border-left-color:var(--gold);background:#241f14}
.area-unit.is-gate{border-left-color:#e8a33d}
.area-unit.is-dgate{border-left-color:#b33a3a}
.au-head{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:6px}
.au-name{font-size:13px;font-weight:600}
.au-meta{font-size:11px;color:var(--dim);margin-left:auto;text-align:right;line-height:1.6}
.au-body{display:flex;gap:14px;align-items:flex-start;flex-wrap:wrap}
.au-map{flex:0 0 auto}
.au-side{flex:1 1 300px;min-width:250px;display:flex;flex-direction:column;gap:8px}
.tag{font-size:10px;padding:1px 7px;border-radius:9px;background:#3a3a45;color:#c8c8d0;white-space:nowrap}
.tag-corridor{background:#4a3a1a;color:var(--gold)}
.tag-gate{background:#3d2e12;color:#e8a33d}
.tag-dgate{background:#3a1f1f;color:#e07a6a}
.au-nums{display:flex;gap:8px;margin-top:2px;padding-top:9px;border-top:1px solid var(--line)}
.au-nums label{flex:1;font-size:10px;color:var(--dim);display:block;margin-bottom:2px}
.au-nums input{width:100%;padding:5px 7px;font-size:12px;text-align:center}
.npc-line{font-size:12px;line-height:2}
.npc-line b{font-weight:600}
.npc-line .co{color:var(--dim);font-size:10px}
.gate-line{font-size:12px;color:#b8b8c2;line-height:1.9;padding-top:6px;border-top:1px dashed #33333d}
.gate-line .g{color:#4fe0b0;font-weight:600}
.gate-line .tp{color:#e8a33d}
.mapbox{background:var(--bg3);border-radius:9px;padding:14px;margin-bottom:14px}
.maptitle{font-size:14px;font-weight:600;margin-bottom:4px}
.mapsub{font-size:11px;color:var(--dim);margin-bottom:8px}
svg{display:block;max-width:100%}
.bdot{cursor:pointer}
.bdot:hover{stroke:#fff;stroke-width:2}
.legend{display:flex;gap:12px;font-size:10px;color:var(--dim);margin-top:8px;flex-wrap:wrap}
.legend i{display:inline-block;width:9px;height:9px;border-radius:50%;margin-right:3px;vertical-align:-1px}
.legend .sq{border-radius:2px}
.empty-npc{color:#55555f;font-size:11px}
</style></head><body>
<h1>假人地图管理</h1>
<div class="sub">按地图分配假人 · 每张图的可走范围、NPC 名称与位置 · 分配调整后可一键应用到对应实例</div>

<div class="hint">
💡 <b>操作说明</b>：右侧按<b>城镇分组</b>（点城镇名展开/收起），每个区域是一张含小地图的卡片 →
填「站街/摆摊/分解机」人数 → 点「应用到实例」重建名单并重启对应服务（仅受影响实例掉线）。<br>
<b>区域小地图</b>：<span style="color:#4fe0b0">⛾ 绿色拱门</span>=通往相邻区域的门（悬停看通向哪）·
黄点=NPC · 蓝/绿/橙点=已分配假人 · 点卡片地图可在左侧放大。<br>
<b>卡片左侧色条</b>：<span style="color:#ffd966">黄=走廊</span>（自动限 2 人）·
<span style="color:#e8a33d">橙=赛丽亚房间</span> · <span style="color:#e07a6a">红=副本门</span>。<br>
<b>NPC 置信度</b>：<span style="color:#2ecc71">绿 已证实</span>　<span style="color:#ffd966">黄 较可信</span>　<span style="color:#ff9f43">橙 待核对</span>，点 ✎ 修正（弹出该城镇权威 NPC 清单）。
</div>

<div class="layout">
  <div class="col-l">
    <div class="mapbox" style="margin-bottom:14px">
      <div class="maptitle">全局城镇拓扑图
        <span style="font-size:11px;font-weight:400;opacity:.6">
          （按游戏 Town Map 的 minimap 坐标系复刻）</span>
        <a href="/api/robot/maps/topo" target="_blank"
           style="float:right;font-size:11px;color:#4a9eff;text-decoration:none">单独打开 ↗</a></div>
      <div class="mapsub">🟩 青色圆环 = 门（区域连接处）· 🟡 黄点 = NPC ·
        区域越亮 = 假人越多 · 虚线 = 赛丽亚房间传送 · 悬停看详情</div>
      <img src="/api/robot/maps/topo" alt="全局拓扑图"
           style="width:100%;border-radius:6px;display:block">
    </div>
    <div id="focus" class="mapbox" style="display:none">
      <div class="maptitle" id="focusTitle"></div>
      <div class="mapsub" id="focusSub"></div>
      <div id="focusMap"></div>
    </div>
  </div>
  <div class="col-r">
    <div style="display:flex;gap:8px;align-items:center;margin-bottom:10px;flex-wrap:wrap">
      <button class="bg" onclick="applyAll()">应用到实例（重建名单）</button>
      <button class="bw" onclick="autoFill()">按面积自动分配</button>
      <button class="btn-mini" onclick="toggleAll(true)">全部展开</button>
      <button class="btn-mini" onclick="toggleAll(false)">全部收起</button>
      <span id="msg" style="font-size:12px;color:#8b8b96"></span>
    </div>
    <div id="towns"></div>
  </div>
</div>

<script>
let D=null;
function keyOf(a){return `v${a.vill}_${a.area}`}

async function load(){
  D=await (await fetch('/api/robot/maps')).json();
  renderTowns();
}

function typeTag(a){
  if(a.corridor) return '<span class="tag tag-corridor">走廊·≤2人</span>';
  if(a.type==='gate') return '<span class="tag tag-gate">赛丽亚房间</span>';
  if(a.type==='dungeon gate') return '<span class="tag tag-dgate">副本门</span>';
  return `<span class="tag">${a.type_cn}</span>`;
}

/* 右侧：城镇分组（每个城镇一个单位，区域是其中小单位） */
function renderTowns(){
  const towns={};
  for(const a of D.areas){ (towns[a.town]=towns[a.town]||[]).push(a); }
  let h='';
  for(const t of Object.keys(towns).sort()){
    const list=towns[t].sort((x,y)=>x.area-y.area);
    const ts={stand:0,store:0,decomp:0};
    for(const a of list){const c=D.counts[keyOf(a)]||{}; ts.stand+=c.stand||0; ts.store+=c.store||0; ts.decomp+=c.decomp||0;}
    h+=`<div class="town-card">
      <div class="town-head" onclick="this.parentNode.classList.toggle('open')">
        <span class="chev">▶</span><span class="town-name">${t}</span>
        <span class="tag">${list.length} 个区域</span>
        <span class="town-stat"><span>站街 <b>${ts.stand}</b></span><span>摊 <b>${ts.store}</b></span><span>分解 <b>${ts.decomp}</b></span></span>
      </div>
      <div class="town-body">${list.map(a=>areaUnit(a)).join('')}</div>
    </div>`;
  }
  document.getElementById('towns').innerHTML=h;
  const first=document.querySelector('.town-card'); if(first) first.classList.add('open');
}

function areaUnit(a){
  const k=keyOf(a), c=D.counts[k]||{};
  const cls=a.corridor?' corridor':(a.type==='gate'?' is-gate':(a.type==='dungeon gate'?' is-dgate':''));
  const dis=a.corridor?' disabled':'';
  return `<div class="area-unit${cls}" id="au-${k}">
    <div class="au-head">
      <span class="au-name">${a.name}</span>
      <button class="btn-mini" title="区域改名 / 标记走廊" onclick="event.stopPropagation();renameArea('${k}',${JSON.stringify(a.name)},${!!a.corridor})">✎ 名称</button>${typeTag(a)}
      <span class="au-meta">${a.map.replace('map/','')} · ${a.w}×${a.h}</span>
    </div>
    <div class="au-body">
      <div class="au-map" style="cursor:pointer" title="点击在左侧放大查看" onclick="focusArea('${k}')">${areaSVG(a,300)}</div>
      <div class="au-side">
        <div class="npc-line">${npcLines(a,k)}</div>
        ${gateLines(a)}
        <div class="au-nums">
          <div><label>站街</label><input type="number" id="a-${k}-stand" value="${c.stand||0}" min="0"${a.corridor?' max="2"':''}></div>
          <div><label>摆摊</label><input type="number" id="a-${k}-store" value="${c.store||0}" min="0"${dis}></div>
          <div><label>分解机</label><input type="number" id="a-${k}-decomp" value="${c.decomp||0}" min="0"${dis}></div>
        </div>
      </div>
    </div></div>`;
}

function npcLines(a,k){
  if(!a.npcs.length) return '<span class="empty-npc">无 NPC'+(a.corridor?'（走廊）':'')+'</span>';
  return a.npcs.map(n=>{
    const col=n.conf==='solid'?'#2ecc71':(n.conf==='likely'?'#ffd966':'#ff9f43');
    return `<div title="${n.conf_cn||''} · id=${n.id} · ${(n.basis||'').replace(/"/g,'')}"><span style="color:${col}">●</span> <b>${n.name}</b> <span class="co">(${n.x},${n.y})</span> <button class="btn-mini" onclick="event.stopPropagation();renameNpc('${k}',${n.id},${JSON.stringify(n.name)},${JSON.stringify(a.pool||[])})">✎</button></div>`;
  }).join('');
}

const SIDE_CN={top:'上',bottom:'下',left:'左',right:'右'};
function gateLines(a){
  let h='';
  if(a.gates&&a.gates.length){
    h+='<div class="gate-line">'+a.gates.map(g=>
      `<span class="g">⛾ 门·${SIDE_CN[g.side]||''}</span> → ${g.to_name}`).join('<br>')+'</div>';
  }
  if(a.tps&&a.tps.length){
    h+=`<div class="gate-line"><span class="tp">✦ 赛丽亚传送</span> → ${a.tps.map(x=>x.to_name).join('、')}</div>`;
  }
  return h;
}

/* 区域小地图（含门图案）—— viewBox 自适应宽度，不再被压扁 */
function areaSVG(a,W){
  const PAD=14;
  const bx0=a.box.x0,bx1=a.box.x1,by0=a.box.y0,by1=a.box.y1;
  const LIMIT=350;
  let vy0=by0,vy1=by1; const offTop=[];
  for(const n of a.npcs){
    if(n.y<by0){ if(by0-n.y<=LIMIT) vy0=Math.min(vy0,n.y); else offTop.push(n); }
    else if(n.y>by1){ if(n.y-by1<=LIMIT) vy1=Math.max(vy1,n.y); }
  }
  for(const g of (a.gates||[])){
    if(g.y<by0&&by0-g.y<=LIMIT) vy0=Math.min(vy0,g.y);
    else if(g.y>by1&&g.y-by1<=LIMIT) vy1=Math.max(vy1,g.y);
  }
  // 上下留白按内容高度比例（固定值会让小区域出现大片空白）
  const rawH=vy1-vy0;
  vy0-=Math.max(6, rawH*0.06); vy1+=Math.max(6, rawH*0.06);
  const bw=Math.max(1,bx1-bx0), bh=Math.max(1,vy1-vy0);
  // ★ 固定像素绘制（小卡 250px / 放大 460px），容器不再被 flex 拉伸出空洞
  const sx=(W-2*PAD)/bw;
  let sy=Math.min(150/bh, sx*3.5);
  sy=Math.max(sy, Math.min(42/bh, sx*3.5));
  const ox=PAD+((W-2*PAD)-bw*sx)/2, oy=10;
  const hgt=bh*sy;
  const X=x=>ox+(x-bx0)*sx, Y=y=>oy+(y-vy0)*sy;
  const streetTop=Y(by0), streetH=(by1-by0)*sy;
  let s=`<svg width="${W}" height="${(hgt+18).toFixed(1)}" viewBox="0 0 ${W} ${(hgt+18).toFixed(1)}" style="background:#141418;border-radius:6px;display:block">
    <rect x="${ox}" y="${oy}" width="${bw*sx}" height="${Math.max(0,streetTop-oy)}" fill="#ffcc00" fill-opacity="0.05"/>`;
  s+=(a.virt_rects&&a.virt_rects.length?a.virt_rects:[[bx0,by0,bx1,by1]]).map(r=>
    `<rect x="${X(r[0])}" y="${Y(r[1])}" width="${Math.max(1,(r[2]-r[0])*sx)}" height="${Math.max(1,(r[3]-r[1])*sy)}" fill="${a.color}" fill-opacity="0.18" stroke="${a.color}" stroke-width="1.2" rx="2"/>`).join('');
  for(const n of a.npcs){
    if(n.x<bx0||n.x>bx1) continue;
    const cx=X(n.x), cy=Y(n.y);
    const col=n.conf==='solid'?'#2ecc71':(n.conf==='likely'?'#ffcc00':'#ff9f43');
    const ty=cy<24?cy+14:cy-9;
    const short=n.name.length>6?n.name.slice(0,6):n.name;
    s+=`<circle class="bdot" cx="${cx}" cy="${cy}" r="5.5" fill="${col}" stroke="#141418" stroke-width="1.5"><title>${n.name} (${n.x},${n.y})</title></circle><text x="${cx}" y="${ty}" font-size="9" fill="${col}" text-anchor="middle" style="pointer-events:none">${short}</text>`;
  }
  const myPts=(D.pts&&D.pts[keyOf(a)])||{};
  for(const [kd,col2,lb,r] of [['stand','#4a9eff','站街',2.4],['store','#2ecc71','摊',3.2],['decomp','#ff9f43','分解',3.6]]){
    for(const p of (myPts[kd]||[])){
      if(p[0]<bx0||p[0]>bx1) continue;
      s+=`<circle cx="${X(p[0])}" cy="${Y(p[1])}" r="${r}" fill="${col2}" fill-opacity="0.85" stroke="#141418" stroke-width="0.6"><title>${lb} (${p[0]},${p[1]})</title></circle>`;
    }
  }
  for(const g of (a.gates||[])){
    const gx=X(g.x), gy=Y(g.y);
    s+=`<g class="bdot"><title>门 → ${g.to_name}</title>
      <path d="M ${gx-5} ${gy+5} L ${gx-5} ${gy-2} A 5 5 0 0 1 ${gx+5} ${gy-2} L ${gx+5} ${gy+5} Z" fill="#4fe0b0" stroke="#0f2a22" stroke-width="1"/>
      <circle cx="${gx+2.2}" cy="${gy+1.5}" r="0.9" fill="#0f2a22"/></g>`;
  }
  offTop.forEach((n,i)=>{ s+=`<text x="${ox+bw*sx-6}" y="${oy+11+i*11}" font-size="9" fill="#ff9f43" text-anchor="end">↑ ${n.name}（图上不可见）</text>`; });
  s+='</svg>';
  return s;
}

function focusArea(k){
  const a=D.areas.find(x=>keyOf(x)===k); if(!a) return;
  const box=document.getElementById('focus');
  box.style.display='block';
  document.getElementById('focusTitle').innerHTML=`${a.name} ${typeTag(a)}
    <span style="float:right"><button class="btn-mini" onclick="document.getElementById('focus').style.display='none'">收起</button></span>`;
  document.getElementById('focusSub').textContent=`${a.map} · 可走 X[${a.box.x0},${a.box.x1}] Y[${a.box.y0},${a.box.y1}] · ${a.w}×${a.h}`;
  document.getElementById('focusMap').innerHTML=areaSVG(a,460)+`<div class="legend">
    <span><i style="background:#2ecc71"></i>NPC已证实</span><span><i style="background:#ffcc00"></i>较可信</span>
    <span><i style="background:#ff9f43"></i>待核对</span><span><i class="sq" style="background:#4fe0b0"></i>门</span>
    <span><i style="background:#4a9eff"></i>站街</span><span><i style="background:#2ecc71"></i>摊</span><span><i style="background:#ff9f43"></i>分解</span></div>`;
  box.scrollIntoView({behavior:'smooth',block:'nearest'});
}

function toggleAll(open){
  document.querySelectorAll('.town-card').forEach(c=>c.classList.toggle('open',open));
}

function collectAlloc(){
  const alloc={};
  document.querySelectorAll('.area-unit').forEach(u=>{
    const k=u.id.slice(3);
    alloc[k]={stand:+document.getElementById('a-'+k+'-stand').value||0,
              store:+document.getElementById('a-'+k+'-store').value||0,
              decomp:+document.getElementById('a-'+k+'-decomp').value||0};
  });
  return alloc;
}

async function applyAll(){
  const alloc=collectAlloc();
  document.getElementById('msg').textContent='正在重建名单…';
  const r=await (await fetch('/api/robot/maps/apply',{method:'POST',
    headers:{'Content-Type':'application/json'},body:JSON.stringify({alloc:alloc})})).json();
  document.getElementById('msg').textContent = r.ok ? '✓ 已应用' : ('✗ '+(r.err||''));
  if(r.ok){ setTimeout(load, 5000); }
}

async function renameArea(k,old,cor){
  const act=prompt('区域设置（'+k+'）\n\n1=改名　2=切换走廊标记（当前:'+(cor?'是走廊':'普通区域')+'）\n输入序号：','1');
  if(act===null) return;
  let body={key:k};
  if(act.trim()==='2'){
    body.corridor=!cor;
  }else{
    const n=prompt('区域名称：', old);
    if(n===null||!n.trim()) return;
    body.name=n.trim();
  }
  const r=await (await fetch('/api/robot/maps/area_rename',{method:'POST',
    headers:{'Content-Type':'application/json'},body:JSON.stringify(body)})).json();
  if(r.ok) load(); else alert('失败: '+(r.err||''));
}

async function renameNpc(key,nid,old,pool){  let v=null;
  if(pool && pool.length){
    const opts=pool.map((x,i)=>`${i+1}. ${x}`).join('\\n');
    const ans=prompt('修正 NPC 名称（'+key+' id='+nid+'）\\n\\n当前：'+old+
      '\\n\\n该城镇权威 NPC 清单（输入序号或直接输入名称）：\\n'+opts+'\\n\\n输入 0 取消', old);
    if(ans===null) return;
    const n=parseInt(ans,10);
    v=(!isNaN(n) && n>0 && n<=pool.length) ? pool[n-1] : ans;
  }else{
    v=prompt('NPC 名称修正（'+key+' id='+nid+'）：', old);
    if(v===null) return;
  }
  const r=await (await fetch('/api/robot/maps/npc_rename',{method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify({override:{[key+':'+nid]: v}})})).json();
  if(r.ok) load(); else alert('保存失败: '+(r.err||''));
}

function autoFill(){
  const streets=D.areas.filter(a=>(a.type==='normal'||a.type==='use private store')&&!a.corridor);
  const tot=streets.reduce((s,a)=>s+a.w*a.h,0)||1;
  for(const a of D.areas){
    const k=keyOf(a);
    const el=document.getElementById('a-'+k+'-stand');
    if(!el) continue;
    if(a.corridor){ el.value=Math.min(2,el.value||0);
      document.getElementById('a-'+k+'-store').value=0;
      document.getElementById('a-'+k+'-decomp').value=0; continue; }
    const isSt=a.type==='normal'||a.type==='use private store';
    const share=isSt?(a.w*a.h)/tot:0;
    const n=Math.round(share*500);
    el.value=Math.round(n*0.6);
    document.getElementById('a-'+k+'-store').value=Math.round(n*0.2);
    document.getElementById('a-'+k+'-decomp').value=a.type==='dungeon gate'?Math.max(1,Math.round(n*0.2)):0;
  }
  document.getElementById('msg').textContent='已按面积预填（走廊自动限 2 人），点「应用到实例」生效';
}
load();
</script></body></html>"""