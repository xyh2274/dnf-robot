# -*- coding: utf-8 -*-
"""生成千人假人部署示意图（纯 Pillow，无第三方图表库）"""
from PIL import Image, ImageDraw, ImageFont

W, H = 1280, 760
BG = (247, 248, 250)
INK = (28, 33, 41)
SUB = (108, 116, 128)
GRID = (222, 226, 232)
C_STAND = (58, 130, 246)
C_STORE = (245, 158, 11)
C_DECOMP = (16, 185, 129)

FONT = "C:/Windows/Fonts/msyh.ttc"
def f(sz, bold=False):
    return ImageFont.truetype(FONT, sz, index=1 if bold else 0)

img = Image.new("RGB", (W, H), BG)
d = ImageDraw.Draw(img)

# 标题
d.text((48, 34), "DNF 假人系统 · 千人规模部署", font=f(30, True), fill=INK)
d.text((48, 78), "2026-11-08 22:10 · 注册 1000 / 在线 967 · 服务端池上限已从 600 提到 1400", font=f(15), fill=SUB)

# ---------- 左图：各村庄假人数（堆叠） ----------
LX, LY, LW, LH = 48, 140, 600, 330
villages = [(1, "艾尔文防线", 40, 15, 4), (2, "赫顿玛尔", 276, 68, 16), (3, "西海岸", 177, 46, 28),
            (4, "暗黑城", 102, 23, 12), (5, "斯顿雪域", 40, 13, 8), (6, "诺斯玛尔", 89, 35, 8)]
d.text((LX, LY - 30), "各村庄投放人数（站街 / 摆摊 / 分解机）", font=f(17, True), fill=INK)
maxv = 360
base = LY + LH
# 网格
for gy in range(0, 5):
    y = base - int(LH * gy / 4)
    d.line((LX, y, LX + LW, y), fill=GRID, width=1)
    d.text((LX - 34, y - 9), str(int(maxv * gy / 4)), font=f(12), fill=SUB)

bw = 62
gap = (LW - bw * len(villages)) / (len(villages) + 1)
for i, (vid, name, s1, s2, s3) in enumerate(villages):
    x = LX + gap + i * (bw + gap)
    total = s1 + s2 + s3
    hs = [int(LH * v / maxv) for v in (s1, s2, s3)]
    y = base
    for h, col in zip(hs, (C_STAND, C_STORE, C_DECOMP)):
        if h > 0:
            d.rectangle((x, y - h, x + bw, y), fill=col)
        y -= h
    d.text((x + bw / 2 - 13, y - 22), str(total), font=f(14, True), fill=INK)
    d.text((x + bw / 2 - 32, base + 10), name, font=f(12), fill=SUB)

# 图例
lgx, lgy = LX, base + 42
for i, (lab, col) in enumerate((("站街 724", C_STAND), ("摆摊 200", C_STORE), ("分解机 76", C_DECOMP))):
    x = lgx + i * 150
    d.rectangle((x, lgy, x + 14, lgy + 14), fill=col)
    d.text((x + 22, lgy - 2), lab, font=f(13), fill=INK)

# ---------- 右图：容量演进 ----------
RX = 700
RY = 140
d.text((RX, RY - 30), "服务端硬上限的突破过程", font=f(17, True), fill=INK)
bars = [("CUser 用户池", 600, 1000, 1400, "600 → 1400"),
        ("CMailBox 邮箱池", 600, 1200, 1500, "600 → 1500"),
        ("在线假人", 0, 600, 967, "600 → 967")]
by = RY + 16
for name, a, b, c, lab in bars:
    d.text((RX, by), name, font=f(14, True), fill=INK)
    # 底槽
    d.rectangle((RX, by + 26, RX + 420, by + 46), fill=(232, 235, 240))
    # 旧值
    if a:
        w_a = int(420 * a / 1500)
        d.rectangle((RX, by + 26, RX + w_a, by + 46), fill=(203, 213, 225))
    w_b = int(420 * b / 1500)
    d.rectangle((RX, by + 26, RX + w_b, by + 46), fill=(147, 178, 220))
    w_c = int(420 * c / 1500)
    d.rectangle((RX, by + 26, RX + w_c, by + 46), fill=(37, 99, 180))
    d.text((RX + 428, by + 27), lab, font=f(13, True), fill=(37, 99, 180))
    by += 92

# 指标卡
cards = [("注册假人", "1000"), ("在线", "967"), ("在线率", "96.7%"),
         ("服务端 RSS", "1.26 GB"), ("可用内存", "1.9 GB"), ("崩溃", "0")]
cx, cy = RX, RY + 300
for i, (k, v) in enumerate(cards):
    x = cx + (i % 3) * 145
    y = cy + (i // 3) * 84
    d.rounded_rectangle((x, y, x + 132, y + 70), 10, fill=(255, 255, 255), outline=GRID)
    d.text((x + 14, y + 12), k, font=f(12), fill=SUB)
    d.text((x + 14, y + 32), v, font=f(22, True), fill=INK)

# 底部结论
d.line((48, 640, W - 48, 640), fill=GRID, width=1)
d.text((48, 656), "关键修复：StaticPool 模板的 4 处编译期常量（分配字节数 / 容量 / 预构造循环 / Size()）", font=f(13), fill=SUB)
d.text((48, 680), "崩溃根因：CMailBox 池仍是 600，第 601 个连接 CMailBoxHelper::AssignMailBox() 返回 NULL → Init() 空指针 SIGSEGV", font=f(13), fill=SUB)
d.text((48, 704), "部署规则校验：分解机 76 台全部分布在 19 个地下城入口（dgate），交易摊 200 个全在街道，站街 724 人分布在 15 条街", font=f(13), fill=SUB)

img.save("D:/MyBlog/DNF/tools/dnf-robot/docs/千人部署-2026-11-08.png")
print("saved")
