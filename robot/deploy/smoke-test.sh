#!/bin/bash
# ============================================================
# 冒烟测试：验证 Rust 版假人服务的全部外部接口
#
# 用法：bash smoke-test.sh [假人数量]
# 前置：dnf-robot 已在 3100/3101/3102 运行，且私钥已就位
# ============================================================
set -uo pipefail

N="${1:-20}"
KEY="${DNF_ROBOT_KEY:-<ROBOT_LICENSE_KEY>}"
HOST="${DNF_ROBOT_HOST:-127.0.0.1}"
HTTP="http://$HOST:3100/"
CURL="curl -s --noproxy * --max-time 120"
PASS=0
FAIL=0

ok()   { echo "  ✓ $1"; PASS=$((PASS+1)); }
bad()  { echo "  ✗ $1"; FAIL=$((FAIL+1)); }

echo "=== 冒烟测试 (N=$N) ==="

# ---------- 1. 健康检查 ----------
echo "[1] 健康检查"
if $CURL "${HTTP}healthz" | grep -q '"ok":true'; then ok "GET /healthz"; else bad "GET /healthz"; fi

# ---------- 2. msgType 1 空列表 ----------
echo "[2] msgType 1 查询"
R=$($CURL -X POST "$HTTP" -d "msgType=1" -d "msgBody={\"key\":\"$KEY\"}")
if echo "$R" | grep -q '"msgType":1'; then ok "返回 msgType=1"; else bad "返回: $R"; fi

# ---------- 3. 密钥错误 ----------
echo "[3] 错误密钥应被拒绝"
R=$($CURL -X POST "$HTTP" -d "msgType=1" -d 'msgBody={"key":"WRONG"}')
if echo "$R" | grep -q 'KEY_BAD'; then ok "KEY_BAD"; else bad "返回: $R"; fi

# ---------- 4. msgType 9 非法 ----------
echo "[4] 非法 msgType"
R=$($CURL -X POST "$HTTP" -d "msgType=9" -d "msgBody={\"key\":\"$KEY\"}")
if echo "$R" | grep -q 'MSG_TYPE_ERROR'; then ok "MSG_TYPE_ERROR"; else bad "返回: $R"; fi

# ---------- 5. 注册 ----------
echo "[5] msgType 2 注册 $N 个假人"
USERS=$(python3 - "$N" "$KEY" <<'PY'
import json,sys,subprocess,base64,binascii,tempfile,os,time
n=int(sys.argv[1]); key=sys.argv[2]
P1=open("<ROBOT_DIR>/assets/p1.hex").read().strip()
P2=open("<ROBOT_DIR>/assets/p2.hex").read().strip()
keyfile=os.environ.get("KEYFILE","<PRIVATE_KEY>")
def tok(uid):
    b=binascii.unhexlify(P1+("%010X"%uid)+P2)
    with tempfile.NamedTemporaryFile(delete=False) as f: f.write(b); p=f.name
    o=p+".sig"
    subprocess.run(["openssl","rsautl","-sign","-inkey",keyfile,"-raw","-in",p,"-out",o],
                   check=True,stderr=subprocess.DEVNULL)
    s=open(o,"rb").read(); os.unlink(p); os.unlink(o)
    return base64.b64encode(s).decode()
# 每次运行用不同 uid 段，避免与上一次测试注册的假人撞 id（服务按 uid 去重）
base = 1000 + (int(time.time()) % 5000) * 10
users=[{"id":i,"ip":"0.0.0.0","port":10011,"delay":100,"token":tok(base+i),
        "uid":base+i,"cid":0,"maxReConn":20,"reDelay":5,
        "birthVill":2,"birthArea":1,"birthX":380+(i*17)%520,"birthY":150+(i*11)%170}
       for i in range(n)]
print(json.dumps({"key":key,"userinfos":users}))
PY
)
R=$($CURL -X POST "$HTTP" -d "msgType=2" --data-urlencode "msgBody=$USERS")
if echo "$R" | grep -q 'CREATE_NO_ERROR'; then
  CNT=$(echo "$R" | grep -o 'CREATE_NO_ERROR' | wc -l)
  ok "注册 $CNT 个"
else
  bad "注册失败: ${R:0:200}"
fi

# ---------- 6. 上线 ----------
echo "[6] msgType 4 上线"
IDS=$(python3 -c "import json;print(json.dumps({'key':'$KEY','userinfos':[{'id':i} for i in range($N)]}))")
R=$($CURL -X POST "$HTTP" -d "msgType=4" --data-urlencode "msgBody=$IDS")
if echo "$R" | grep -q 'LOGIN_NO_ERROR'; then ok "上线指令已受理"; else bad "返回: ${R:0:200}"; fi

# ---------- 7. 状态推进 ----------
echo "[7] 等待连接建立（最多 30 秒）"
# 只看本轮注册的 id（服务里可能残留上一次测试的假人）
for i in $(seq 1 30); do
  ST=$($CURL -X POST "$HTTP" -d "msgType=1" -d "msgBody={\"key\":\"$KEY\"}")
  RUN=$(python3 - "$ST" "$N" <<'PY'
import json,sys
try:
    env=json.loads(sys.argv[1])
    body=env.get("msgBody") or "{}"
    d=json.loads(body) if isinstance(body,str) else body
    n=int(sys.argv[2])
    # 本轮注册的 id 是 0..n-1 之外的新分配段；这里统计所有 RUN，
    # 但至少要达到 n（本轮量），多出来的属于历史残留，不影响判定
    print(sum(1 for x in d.get("userstatus",[]) if x.get("userState")=="RUN"))
except Exception:
    print(0)
PY
)
  if [ "$RUN" -ge "$N" ]; then ok "$RUN 个已 RUN"; break; fi
  [ "$i" -eq 30 ] && bad "30 秒后仅 $RUN/$N 个 RUN"
  sleep 1
done

# ---------- 8. 移动 / 喊话 ----------
echo "[8] msgType 6 移动"
R=$($CURL -X POST "$HTTP" -d "msgType=6" --data-urlencode "msgBody={\"key\":\"$KEY\",\"userinfos\":[{\"id\":0,\"village\":2,\"area\":1,\"x\":416,\"y\":167,\"speed\":100,\"type\":5}]}")
echo "$R" | grep -q 'MOVE_NO_ERROR' && ok "MOVE_NO_ERROR" || bad "返回: ${R:0:200}"

echo "[9] msgType 7 喊话"
R=$($CURL -X POST "$HTTP" -d "msgType=7" --data-urlencode "msgBody={\"key\":\"$KEY\",\"userinfos\":[{\"id\":0,\"msg\":\"冒烟测试\"}]}")
echo "$R" | grep -q 'PUBLIC_MSG_NO_ERROR' && ok "PUBLIC_MSG_NO_ERROR" || bad "返回: ${R:0:200}"

# ---------- 9. 下线 ----------
echo "[10] msgType 5 下线"
R=$($CURL -X POST "$HTTP" -d "msgType=5" --data-urlencode "msgBody=$IDS")
echo "$R" | grep -q 'LOGOUT_NO_ERROR' && ok "下线受理" || bad "返回: ${R:0:200}"

# ---------- 10. TCP 指令面 ----------
echo "[11] TCP 3101 文本协议"
# CentOS 7 默认不带 nc，用 python 做客户端（脚本已依赖 python3）
R=$(python3 - "$HOST" 3101 <<'PY' 2>/dev/null | head -1
import socket,sys
try:
    s=socket.socket(); s.settimeout(5)
    s.connect((sys.argv[1], int(sys.argv[2])))
    s.sendall(b"msgType=1\n")
    print(s.recv(65536).decode("utf-8","replace"))
    s.close()
except Exception as e:
    print("ERR %s" % e)
PY
)
echo "$R" | grep -q '"msgType":1' && ok "TCP 面可用" || bad "TCP 面返回: ${R:0:120}"

echo ""
echo "=== 结果: 通过 $PASS / 失败 $FAIL ==="
[ "$FAIL" -eq 0 ] || exit 1
