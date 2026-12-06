#!/bin/bash
# 卸载 Wine 与 Xvfb（RPM 已归档到 Windows，可离线重装）
# 前置：wine-archive.tgz + wine-rpm.tgz 已归档；dnf-robot 已 systemd 化并验证通过
set -u

echo "########## 卸载前基线 ##########"
df -h / | tail -1 | sed 's/^/  /'
echo "  已装 wine/xvfb 包数: $(rpm -qa 2>/dev/null | grep -icE '^wine|xvfb')"

echo
echo "########## 执行卸载 ##########"
yum remove -y "wine*" xorg-x11-server-Xvfb 2>&1 | tail -8 | sed 's/^/  /'

echo
echo "########## 卸载后复核 ##########"
LEFT=$(rpm -qa 2>/dev/null | grep -icE '^wine|xvfb')
echo "  剩余 wine/xvfb 包数: $LEFT"
if [ "$LEFT" -eq 0 ]; then echo "  ✓ 已全部卸载"; else echo "  ⚠ 仍有残留"; fi

for c in wine wine64 wineserver xvfb-run; do
  P=$(command -v "$c" 2>/dev/null || true)
  if [ -n "$P" ]; then echo "  残留命令: $c -> $P"; fi
done

echo
echo "########## 清理 Wine 前缀与废弃单元 ##########"
rm -rf /root/.wine-robot
rm -rf /root/robot-wine
rm -f /etc/systemd/system/robot-wine.service
rm -f /etc/systemd/system/robot-proxy.service
rm -f /etc/systemd/system/robot-import.service
rm -rf /etc/systemd/system/robot-wine.service.d
systemctl daemon-reload
echo "  已删 Wine 前缀、robot-wine 目录与三个废弃单元"

echo
echo "########## 残留单元复核 ##########"
ls /etc/systemd/system/ | grep -i robot || echo "  ✓ 无 robot-* 单元残留"

echo
echo "########## 最终磁盘 ##########"
df -h / | tail -1 | sed 's/^/  /'
