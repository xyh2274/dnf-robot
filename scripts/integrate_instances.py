# -*- coding: utf-8 -*-
"""把「实例管理」区块集成进 /robots 页面（robots.html）

插入位置：最后一个 card（批量操作）之后、{% endblock %} 之前。
幂等：重复执行会先移除旧版再插新版（按标记注释定位）。
"""
import io, sys
sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

P = '/root/gmweb/templates/robots.html'
s = open(P, encoding='utf-8').read()

MARK = '<!-- ===== 实例管理（三服务拆分）集成区块 ===== -->'
ENDMARK = '<!-- ===== /实例管理集成区块 ===== -->'

# 幂等：先删旧区块
if MARK in s:
    i = s.find(MARK)
    j = s.find(ENDMARK) + len(ENDMARK)
    s = s[:i] + s[j:]
    print('  · 已移除旧版集成区块')

BLOCK = MARK + r'''
<div class="card" id="instCard">
  <div class="card-head">
    <div>
      <h2 class="card-title">实例管理（站街 / 摆摊 / 分解机 三服务）</h2>
      <div class="card-desc">三类假人分服务运行，互不影响 —— 调整/重启某一类，其它类不掉线。
        每项设置带说明；保存后仅重启对应实例并自动重新上线该实例名单。</div>
    </div>
    <div class="btn-row"><button class="btn ghost" onclick="instLoad()">刷新</button></div>
  </div>
  <div id="instCards" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:14px;margin-top:8px">加载中…</div>
  <div id="instSettings" style="margin-top:16px"></div>
</div>

<script>
var INST_DATA=null;
var INST_META={stand:{cn:'站街',color:'#4a9eff'},store:{cn:'摆摊',color:'#2ecc71'},decomp:{cn:'分解机',color:'#ff9f43'}};

function instLoad(){
  fetch('/api/robot/instances').then(function(r){return r.json();}).then(function(d){
    INST_DATA=d; instRenderCards(); instRenderSettings();
  });
}
function instRenderCards(){
  var h='';
  for(var name in INST_DATA.instances){
    var st=INST_DATA.instances[name];
    var on=st.active==='active';
    var m=INST_META[name]||{cn:name,color:'#888'};
    h+='<div style="background:var(--bg2,#24242b);border-left:4px solid '+m.color+';border-radius:8px;padding:14px 16px">'
      +'<div style="display:flex;align-items:center;gap:10px;margin-bottom:6px"><b style="font-size:15px">'+m.cn+'</b>'
      +'<span style="font-size:11px;padding:2px 10px;border-radius:10px;background:'+(on?'#2ecc71':'#e74c3c')+';color:#fff">'+(on?'运行中':'已停止')+'</span></div>'
      +'<div style="font-size:12px;opacity:.75;margin-bottom:8px;line-height:1.6">'+st.desc+'</div>'
      +'<div style="font-size:12px;margin-bottom:10px">在线 <b style="font-size:15px">'+st.n_run+'</b> / 注册 '+st.n_total
      +' · HTTP '+st.http_port+'</div>'
      +'<div class="btn-row">'
      +'<button class="btn" onclick="instOp(\''+name+'\',\'start\')">启动</button>'
      +'<button class="btn" onclick="instOp(\''+name+'\',\'stop\')">停止</button>'
      +'<button class="btn" onclick="instOp(\''+name+'\',\'restart\')">重启+自动上线</button>'
      +'</div></div>';
  }
  document.getElementById('instCards').innerHTML=h;
}
function instRenderSettings(){
  var h='';
  for(var name in INST_DATA.instances){
    var st=INST_DATA.instances[name];
    var m=INST_META[name]||{cn:name};
    h+='<table class="data-table" style="margin-bottom:14px"><tr><th style="width:170px">'+m.cn+' · 设置</th><th style="width:230px">值</th><th>说明</th><th style="width:150px"></th></tr>';
    for(var i=0;i<INST_DATA.settings.length;i++){
      var se=INST_DATA.settings[i];
      if(se.scope!=='all' && se.scope.indexOf(name)<0) continue;
      var cur=(st.env && st.env[se.key]) || se['default'];
      var ctl='';
      if(se.type==='select'){
        ctl='<select id="iset-'+name+'-'+se.key+'">';
        for(var j=0;j<se.options.length;j++){
          var o=se.options[j];
          ctl+='<option value="'+o[0]+'"'+(String(o[0])===String(cur)?' selected':'')+'>'+o[1]+'</option>';
        }
        ctl+='</select>';
      }else{
        ctl='<input id="iset-'+name+'-'+se.key+'" type="'+(se.type==='number'?'number':'text')+'" value="'+cur+'" style="width:200px">';
      }
      h+='<tr><td><b>'+se.name+'</b></td><td>'+ctl+(se.unit?' <span style="opacity:.6">'+se.unit+'</span>':'')+'</td>'
        +'<td style="font-size:12px;opacity:.8;line-height:1.7">'+se.desc+'</td>'
        +'<td><button class="btn primary" onclick="instSave(\''+name+'\',\''+se.key+'\')">保存并重启该实例</button></td></tr>';
    }
    h+='</table>';
  }
  document.getElementById('instSettings').innerHTML=h;
}
function instOp(name,op){
  post('/api/robot/instance_op',{instance:name,op:op}).then(function(d){
    toast(d.ok?(name+' '+op+' 成功（重启会自动上线名单）'):('失败: '+(d.err||d.out||'')), !!d.ok);
    setTimeout(instLoad, 6000);
  });
}
function instSave(name,key){
  var el=document.getElementById('iset-'+name+'-'+key);
  post('/api/robot/instance_settings',{instance:name,key:key,value:el.value}).then(function(d){
    toast(d.ok?d.msg:('失败: '+(d.err||'')), !!d.ok);
    setTimeout(instLoad, 8000);
  });
}
instLoad();
setInterval(instLoad, 20000);
</script>
''' + ENDMARK

# 插入点：最后一个 {% endblock %} 之前
idx = s.rfind('{% endblock %}')
assert idx > 0, "endblock 未找到"
s = s[:idx] + BLOCK + "\n\n" + s[idx:]
open(P, 'w', encoding='utf-8').write(s)
print('  ✓ 实例管理区块已集成进 robots.html（%d 字节）' % len(BLOCK))
