#!/bin/bash
# ============================================================
# DNF 假人服务（Rust 版）安装脚本
#
# 用途：在虚拟机里用 Rust 版替换 Wine + RobotOnLineServer1.exe
# 环境：CentOS 7.8 / glibc 2.17 / x86_64（已验证）
#
# 用法：
#   bash install.sh              # 安装到 <ROBOT_DIR>
#   bash install.sh --prefix /opt/dnf-robot
# ============================================================
set -euo pipefail

PREFIX="${2:-<ROBOT_DIR>}"
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# 私钥来源优先级：目标目录已有 > 已有运行目录 > Wine 目录（历史位置）
KEY_SRC_CANDIDATES=(
  "$PREFIX/privatekey.pem"
  "<PRIVATE_KEY>"
  "/root/robot-wine/privatekey.pem"
)

if [ "${1:-}" = "--prefix" ]; then
  PREFIX="${2:?--prefix 需要目录参数}"
fi

echo "=== DNF 假人服务（Rust）安装 ==="
echo "源目录:   $SRC_DIR"
echo "安装目录: $PREFIX"

# ---------- 1. 检查二进制 ----------
# 优先 release；没有则用 debug（开发机上 debug 更常存在）
BIN=""
for cand in "$SRC_DIR/target/release/dnf-robot" "$SRC_DIR/target/debug/dnf-robot" "$PREFIX/dnf-robot"; do
  if [ -f "$cand" ]; then BIN="$cand"; break; fi
done
if [ -z "$BIN" ]; then
  echo "未找到编译产物。请先执行: cd $SRC_DIR && cargo build --release"
  exit 1
fi
echo "✓ 二进制: $BIN ($(du -h "$BIN" | cut -f1))"

# ---------- 2. 建目录、拷贝 ----------
mkdir -p "$PREFIX"
if [ "$BIN" != "$PREFIX/dnf-robot" ]; then
  # 目录不存在时，cp 会因 DEST 是目录名而失败，这里显式给目标文件名
  cp -f "$BIN" "$PREFIX/dnf-robot"
fi
echo "✓ 已部署二进制到 $PREFIX/dnf-robot"

# ---------- 3. 私钥 ----------
KEY_FOUND=0
if [ -f "$PREFIX/privatekey.pem" ]; then
  echo "✓ 私钥已存在，保留"
  KEY_FOUND=1
else
  for cand in "${KEY_SRC_CANDIDATES[@]:1}"; do
    if [ -f "$cand" ]; then
      install -m 600 "$cand" "$PREFIX/privatekey.pem"
      echo "✓ 已从 $cand 复制私钥"
      KEY_FOUND=1
      break
    fi
  done
fi
if [ "$KEY_FOUND" -eq 0 ]; then
  echo "⚠ 未找到私钥！请把与游戏服 publickey.pem 配对的那把私钥放到："
  echo "   $PREFIX/privatekey.pem"
  echo "  （笔记 02 §四 记录了从登录器源码提炼私钥的方法）"
fi

# ---------- 4. 配置文件 ----------
if [ ! -f "$PREFIX/config.json" ]; then
  cat > "$PREFIX/config.json" <<'EOF'
{
  "http_port": 3100,
  "tcp_port": 3101,
  "proxy_port": 3102,
  "key": "<ROBOT_LICENSE_KEY>",
  "max_robots": 1000,
  "key_file": "privatekey.pem",
  "channel_port": 10011,
  "channel_host": "127.0.0.1",
  "channel_bind_ip": "<ROBOT_BIND_IP>",
  "allow_early_http": true,
  "max_conns": 4096,
  "lls_mode": "FORCE",
  "lls_handshake_timeout_secs": 5,
  "log_level": "info",
  "db": {
    "host": "127.0.0.1",
    "port": 3306,
    "user": "game",
    "password": "<DB_PASSWORD>",
    "database": "game"
  },
  "behavior": {
    "stand_ratio": 40,
    "walk_ratio": 25,
    "speak_ratio": 15,
    "store_ratio": 10,
    "walk_interval": 10,
    "speak_interval": 60,
    "birth_points": [
      { "vill": 2, "area": 1, "xmin": 380, "xmax": 900, "ymin": 150, "ymax": 320 },
      { "vill": 3, "area": 1, "xmin": 400, "xmax": 1100, "ymin": 150, "ymax": 350 }
    ],
    "speak_lines": ["收+12以上装备 价格好说", "出深渊票 私聊", "组队刷图 来人"],
    "store_titles": ["高价收装备", "便宜出售材料", "史诗代做"]
  }
}
EOF
  echo "✓ 已生成默认 config.json（lls_mode=FORCE，真实 df_game_r 必需）"
else
  echo "✓ 配置已存在，保留"
  # 检查 lls_mode 配置项（老配置可能缺）
  if ! grep -q '"lls_mode"' "$PREFIX/config.json" 2>/dev/null; then
    echo "  ⚠ 现有配置缺少 lls_mode —— 真实 df_game_r 联调会失败"
    echo "    请手动加上：\"lls_mode\": \"FORCE\""
  fi
fi

# ---------- 5. 提高 fd 上限（本方案的关键） ----------
echo "✓ 当前 ulimit -n = $(ulimit -n)"
if [ "$(ulimit -n)" -lt 8192 ]; then
  echo "  ⚠ 建议提高：ulimit -n 65535"
  echo "  已写入 /etc/security/limits.d/dnf-robot.conf（下次登录生效）"
  cat > /etc/security/limits.d/dnf-robot.conf <<'EOF'
*  soft  nofile  65535
*  hard  nofile  65535
EOF
fi

# ---------- 6. systemd 单元 ----------
#
# ⚠️ CentOS 7 的 systemd 是 219，**不支持 `StandardOutput=append:`**
#    （那是 240+ 的语法）。用它会让服务起不来。
#    这里改用 bash 包装器重定向到日志文件（gmweb 踩过同一个坑，同样处理）。
cat > "$PREFIX/run.sh" <<EOF
#!/bin/bash
# systemd 包装器：CentOS 7 systemd 219 不支持 StandardOutput=append，
# 故由本脚本负责日志重定向与 exec 替换。
cd "$PREFIX" || exit 1
exec "$PREFIX/dnf-robot" >> "$PREFIX/run.log" 2>&1
EOF
chmod +x "$PREFIX/run.sh"
echo "✓ 已生成包装器 $PREFIX/run.sh（日志 → $PREFIX/run.log）"

cat > /etc/systemd/system/dnf-robot.service <<EOF
[Unit]
Description=DNF 假人服务 (Rust 重写版)
After=network.target
# 与原 Wine 服务互斥：二者抢同一组端口（那两个服务已 disable，此处仅作保险）
Conflicts=robot-wine.service
# 依赖源 IP 别名 <ROBOT_BIND_IP>（程序内有 netalias 自动补，这里不强制）

[Service]
Type=simple
User=root
WorkingDirectory=$PREFIX
ExecStart=$PREFIX/run.sh
Restart=on-failure
RestartSec=5
# 1000 假人约需 2000+ fd
LimitNOFILE=65535
# 假人连接是长连接，不设 CPU/内存硬限

[Install]
WantedBy=multi-user.target
EOF
echo "✓ 已写入 /etc/systemd/system/dnf-robot.service"

systemctl daemon-reload
echo ""
echo "=== 安装完成 ==="
echo "服务互斥说明：dnf-robot.service 与 robot-wine.service 会争抢 3100/3101/3102，"
echo "systemd 已配置 Conflicts，启动其一会自动停掉另一个。"
echo ""
echo "启动:   systemctl start dnf-robot && systemctl enable dnf-robot"
echo "状态:   systemctl status dnf-robot"
echo "日志:   tail -f $PREFIX/run.log  或  journalctl -u dnf-robot -f"
echo "停止:   systemctl stop dnf-robot"
echo ""
echo "回滚到 Wine 方案（需先 systemctl enable 那三个）："
echo "  systemctl stop dnf-robot && systemctl enable --now robot-wine robot-proxy robot-import"
