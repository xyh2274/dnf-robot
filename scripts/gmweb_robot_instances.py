# -*- coding: utf-8 -*-
"""2026-11-03 多实例管理页面（站街/摆摊/分解机 分服务）

功能：
  1. 三实例总览卡片（状态、假人数、端口、启停）
  2. 自定义设置面板（每项带说明提醒）
  3. 实例级操作（启动/停止/重启/重载 roster）
"""
import json
import os
import subprocess
import time

import robot
from flask import request

# 自定义设置项定义（每项带说明，web 端展示提醒）
SETTINGS = [
    {
        "key": "ROBOT_PLOT_MODE",
        "name": "名单模式",
        "type": "select",
        "options": [("1", "启用（按 roster 坐标精确落位）"), ("0", "关闭（用默认安全点）")],
        "default": "1",
        "desc": "启用后假人按 roster_v5.json 的坐标精确落位（铺满整条街 + NPC 聚集）；"
                "关闭则用内置安全点（5 个固定位置，人会堆在一起）。",
        "scope": "all",
    },
    {
        "key": "ROBOT_STORE_STAGGER_MS",
        "name": "摊位错峰间隔",
        "type": "number",
        "unit": "毫秒",
        "default": "2500",
        "desc": "相邻两个假人摆摊的时间间隔。太小会瞬间 100 人同时建店被服务端限流；"
                "太大会很久才摆完。2500ms × (id%12) ⇒ 最多 27.5 秒全部摆完。建议 1500~4000。",
        "scope": "store,decomp",
    },
    {
        "key": "ROBOT_SELECT_WAIT_MS",
        "name": "选角等待",
        "type": "number",
        "unit": "毫秒",
        "default": "2500",
        "desc": "登录成功后等多久再发选角。服务端要异步从 DB 加载角色列表，"
                "发太快会撞 -2（角色列表为空）。2500 是实测安全值，游戏服刚重启时可调到 5000。",
        "scope": "all",
    },
    {
        "key": "SELECT_SLOT",
        "name": "选角槽位",
        "type": "number",
        "unit": "槽",
        "default": "0",
        "desc": "发 sub=4 选角时用的槽位号。0=账号里的第一个角色。"
                "如果账号有多个角色且第 0 个不对，改成 1~8 试。",
        "scope": "all",
    },
    {
        "key": "ROBOT_MAX_RECONN",
        "name": "最大重连次数",
        "type": "number",
        "unit": "次",
        "default": "3",
        "desc": "假人掉线后自动重连几次。0=不重连（下线就放弃），3=常规，"
                "大值会一直重连占连接。注意：重连风暴会触发服务端登录被拒（member_join_info 残留）。",
        "scope": "all",
    },
    {
        "key": "ROBOT_STORE_IDS",
        "name": "摊位账号 UID 列表",
        "type": "text",
        "default": "(自动生成)",
        "desc": "逗号分隔的 UID 列表，这些假人会摆交易摊（发 sub=88）。"
                "由 roster 按 kind=store 自动生成，手动改需配合 roster 文件。",
        "scope": "store",
    },
    {
        "key": "ROBOT_EXPERT_IDS",
        "name": "分解师账号 UID 列表",
        "type": "text",
        "default": "(自动生成)",
        "desc": "逗号分隔的 UID 列表，这些假人会建分解机（发 sub=238）。"
                "要求账号的 expert_job=3（分解师副职业）。",
        "scope": "decomp",
    },
    {
        "key": "ROBOT_TALK_INTERVAL",
        "name": "喊话间隔",
        "type": "number",
        "unit": "秒",
        "default": "60",
        "desc": "站街假人每隔多久喊一句话（让城里有聊天氛围）。0=不喊话。",
        "scope": "stand",
    },
]


def _read_env(svc):
    """读某实例 systemd drop-in 的环境变量"""
    path = "/etc/systemd/system/%s.service.d/roster.conf" % svc
    env = {}
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if line.startswith("Environment="):
                    k, _, v = line[len("Environment="):].partition("=")
                    env[k] = v
    except OSError:
        pass
    return env


def _write_env(svc, env):
    path = "/etc/systemd/system/%s.service.d/roster.conf" % svc
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write("[Service]\n")
        for k, v in env.items():
            f.write("Environment=%s=%s\n" % (k, v))


def register(app):
    # ★ 实例管理 UI 已集成进 /robots 页面（templates/robots.html 的「实例管理」区块），
    #   此处不再单开页面，只保留 API 给页面 JS 调用。

    @app.route("/api/robot/instances", methods=["GET"])
    def api_robot_instances():
        st = robot.instance_status()
        # 附加各实例当前环境变量
        for name in st:
            st[name]["env"] = _read_env(st[name]["svc"])
        return _json({"instances": st, "settings": SETTINGS})

    @app.route("/api/robot/instance_op", methods=["POST"])
    def api_robot_instance_op():
        p = request.get_json(force=True, silent=True) or {}
        name = p.get("instance")
        op = p.get("op")
        if name not in robot.INSTANCES:
            return _json({"ok": False, "err": "未知实例"})
        svc = robot.INSTANCES[name]["svc"]
        cmd = {"start": ["start"], "stop": ["stop"], "restart": ["restart"],
               "enable": ["enable"], "disable": ["disable"]}.get(op)
        if not cmd:
            return _json({"ok": False, "err": "未知操作: %s" % op})
        try:
            r = subprocess.run(["systemctl"] + cmd + [svc],
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30)
            out = r.stdout.decode()[-300:]
            return _json({"ok": r.returncode == 0, "out": out})
        except Exception as e:
            return _json({"ok": False, "err": str(e)})

    @app.route("/api/robot/instance_settings", methods=["POST"])
    def api_robot_instance_settings():
        p = request.get_json(force=True, silent=True) or {}
        name = p.get("instance")
        key = p.get("key")
        val = p.get("value")
        if name not in robot.INSTANCES:
            return _json({"ok": False, "err": "未知实例"})
        svc = robot.INSTANCES[name]["svc"]
        env = _read_env(svc)
        env[key] = str(val)
        _write_env(svc, env)
        # reload + restart 让环境变量生效
        subprocess.run(["systemctl", "daemon-reload"], stdout=subprocess.DEVNULL)
        subprocess.run(["systemctl", "restart", svc], stdout=subprocess.DEVNULL)
        return _json({"ok": True, "msg": "%s.%s = %s 已生效（已重启实例）" % (name, key, val)})

    @app.route("/api/robot/instance_roster", methods=["POST"])
    def api_robot_instance_roster():
        """重载某实例的 roster（从 /root/roster_<kind>.json）"""
        p = request.get_json(force=True, silent=True) or {}
        name = p.get("instance")
        if name not in robot.INSTANCES:
            return _json({"ok": False, "err": "未知实例"})
        svc = robot.INSTANCES[name]["svc"]
        subprocess.run(["systemctl", "daemon-reload"], stdout=subprocess.DEVNULL)
        subprocess.run(["systemctl", "restart", svc], stdout=subprocess.DEVNULL)
        return _json({"ok": True, "msg": "已重启 %s 并重载 roster" % name})


def _json(obj):
    from flask import jsonify
    return jsonify(obj)


def _render():
    from flask import render_template_string
    return render_template_string(_PAGE)


_PAGE = r"""<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<title>假人实例管理</title>
<style>
*{box-sizing:border-box}
body{font-family:"Microsoft YaHei","PingFang SC",sans-serif;background:#1a1a1e;color:#e8e8ec;margin:0;padding:24px}
h1{font-size:22px;margin:0 0 4px}
.sub{color:#8b8b96;font-size:13px;margin-bottom:20px}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(340px,1fr));gap:18px;margin-bottom:28px}
.card{background:#24242b;border-radius:10px;padding:18px 20px;border-left:4px solid #4a9eff}
.card.st-store{border-color:#2ecc71}.card.st-decomp{border-color:#ff9f43}
.card h2{font-size:17px;margin:0 0 6px;display:flex;align-items:center;gap:10px}
.badge{font-size:11px;padding:3px 10px;border-radius:12px;font-weight:400}
.badge.on{background:#2ecc71;color:#fff}.badge.off{background:#e74c3c;color:#fff}
.desc{color:#8b8b96;font-size:12px;line-height:1.7;margin-bottom:12px}
.kv{display:flex;gap:16px;flex-wrap:wrap;font-size:12px;margin-bottom:12px}
.kv b{color:#fff;font-size:15px}
.btns{display:flex;gap:8px;flex-wrap:wrap}
button{padding:7px 16px;border:0;border-radius:6px;cursor:pointer;font-size:13px}
.btn-go{background:#4a9eff;color:#fff}.btn-stop{background:#e74c3c;color:#fff}
.btn-warn{background:#ff9f43;color:#fff}.btn-info{background:#2ecc71;color:#fff}
button:hover{opacity:.85}
table{border-collapse:collapse;width:100%;font-size:12px;margin-top:10px}
th{background:#2a231a;color:#ffd966;padding:8px 10px;text-align:left}
td{padding:7px 10px;border-bottom:1px solid #2a231a}
input,select{background:#1a1a1e;color:#e8e8ec;border:1px solid #4a4a55;border-radius:5px;padding:6px 10px;font-size:12px;min-width:180px}
.tip{color:#8ab4f8;font-size:11px;line-height:1.7;margin-top:5px;cursor:help}
.scope-tag{font-size:10px;padding:2px 7px;border-radius:9px;background:#3a3a45;color:#9c9cab;margin-left:8px}
.hint{background:#2a231a;border-left:3px solid #ffd966;padding:10px 14px;border-radius:5px;font-size:12px;color:#d8c99b;line-height:1.8;margin-bottom:18px}
</style></head><body>
<h1>假人实例管理</h1>
<div class="sub">三类假人分服务运行：调整/重启某一类不影响其它类。每项设置带说明提醒。</div>
<div class="hint">💡 <b>使用提示</b>：改完设置点「保存并重启该实例」后，该类假人会全部掉线重连（约 30 秒恢复）。<br>
站街/摆摊/分解机三类互相独立 —— 重启摆摊不会影响站街的人。设置项下方的 <span style="color:#8ab4f8">说明</span> 悬停可见完整解释。</div>

<div class="cards" id="cards">加载中...</div>

<h1 style="font-size:17px;margin-top:6px">自定义设置</h1>
<div class="sub">点实例卡片的「调整设置」展开对应实例的可调项</div>
<div id="settings">加载中...</div>

<script>
let DATA=null;
async function load(){
  const r=await fetch('/api/robot/instances');
  DATA=await r.json();
  renderCards(); renderSettings();
}
function renderCards(){
  const inst=DATA.instances;
  let h='';
  for(const [name,st] of Object.entries(inst)){
    const on=st.active==='active';
    h+=`<div class="card st-${name}">
      <h2>${st.cn} <span class="badge ${on?'on':'off'}">${on?'运行中':'已停止'}</span></h2>
      <div class="desc">${st.desc}</div>
      <div class="kv">
        <div>假人 <b>${st.n_run}</b>/${st.n_total} 在线</div>
        <div>HTTP <b>${st.http_port}</b></div>
        <div>TCP <b>${st.tcp_port}</b></div>
      </div>
      <div class="btns">
        <button class="btn-go" onclick="op('${name}','start')">启动</button>
        <button class="btn-stop" onclick="op('${name}','stop')">停止</button>
        <button class="btn-warn" onclick="op('${name}','restart')">重启</button>
        <button class="btn-info" onclick="scrollS('${name}')">调整设置</button>
      </div>
    </div>`;
  }
  document.getElementById('cards').innerHTML=h;
}
function renderSettings(){
  const inst=DATA.instances, sets=DATA.settings;
  let h='';
  for(const [name,st] of Object.entries(inst)){
    h+=`<div class="card st-${name}" id="set-${name}" style="margin-bottom:18px">
      <h2>${st.cn} · 设置</h2>
      <table><tr><th>设置项</th><th>值</th><th>说明</th><th></th></tr>`;
    for(const s of sets){
      if(s.scope!=='all' && !s.scope.includes(name)) continue;
      const cur=(st.env&&st.env[s.key])||s.default;
      let ctl='';
      if(s.type==='select'){
        ctl=`<select id="${name}-${s.key}">`+s.options.map(o=>
          `<option value="${o[0]}" ${o[0]==cur?'selected':''}>${o[1]}</option>`).join('')+`</select>`;
      }else{
        ctl=`<input id="${name}-${s.key}" value="${cur}" type="${s.type==='number'?'number':'text'}" placeholder="${s.default}">`;
      }
      h+=`<tr>
        <td><b>${s.name}</b>${s.scope!=='all'?`<span class="scope-tag">${s.scope}</span>`:''}</td>
        <td>${ctl}${s.unit?` <span style="color:#8b8b96">${s.unit}</span>`:''}</td>
        <td><div class="tip" title="${s.desc}">❓ ${s.desc.substring(0,60)}${s.desc.length>60?'...':''}</div></td>
        <td><button class="btn-go" onclick="save('${name}','${s.key}')">保存并重启该实例</button></td>
      </tr>`;
    }
    h+='</table></div>';
  }
  document.getElementById('settings').innerHTML=h;
}
async function op(name,o){
  const r=await fetch('/api/robot/instance_op',{method:'POST',
    headers:{'Content-Type':'application/json'},body:JSON.stringify({instance:name,op:o})});
  const j=await r.json();
  alert(j.ok?('操作成功: '+name+' '+o):(j.err||'失败'));
  setTimeout(load,1500);
}
async function save(name,key){
  const el=document.getElementById(name+'-'+key);
  const r=await fetch('/api/robot/instance_settings',{method:'POST',
    headers:{'Content-Type':'application/json'},body:JSON.stringify({instance:name,key,value:el.value})});
  const j=await r.json();
  alert(j.ok?j.msg:(j.err||'保存失败'));
  setTimeout(load,2500);
}
function scrollS(name){document.getElementById('set-'+name).scrollIntoView({behavior:'smooth'});}
load();
setInterval(load, 15000);
</script></body></html>"""
