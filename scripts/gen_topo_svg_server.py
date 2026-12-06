#!/opt/python3.11/bin/python3.11
# -*- coding: utf-8 -*-
"""服务器端拓扑 SVG 生成（gen_topo_v2.py 的 render_svg 部分，无 PIL 依赖）"""
import json
import re
import sys

sys.path.insert(0, '/root')

# 从本地同步来的 gen_topo_v2.py 里只取 render_svg 所需定义
src = open('/root/gen_topo_v2.py', encoding='utf-8').read()

ns = {'json': json, 're': re}
exec(compile(src.split("if __name__")[0], 'gen_topo_v2_svg_only', 'exec'), ns)
ns['render_svg'](json.load(open('/root/topo.json', encoding='utf-8')))
