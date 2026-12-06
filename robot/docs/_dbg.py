import sys
sys.path.insert(0, r'<PROJECT_DIR>tools\dnf-robot\docs')
buf = open(r'<PROJECT_DIR>tools\dnf-robot\docs\descriptor.bin','rb').read()

def read_varint(buf, i):
    shift=0; val=0
    while True:
        b=buf[i]; i+=1
        val |= (b & 0x7F) << shift
        if not (b & 0x80): break
        shift += 7
    return val, i

i=0; n=0
print("=== 顶层字段流（前 40 个）===")
while i < len(buf) and n < 40:
    try:
        key, j = read_varint(buf, i)
    except Exception as e:
        print("  varint 失败 @%d: %s" % (i,e)); break
    fn = key >> 3; wt = key & 7
    if wt == 0:
        v, k = read_varint(buf, j); desc = "varint=%s" % v
    elif wt == 2:
        ln, k = read_varint(buf, j)
        if k+ln > len(buf):
            print("  @%d fn=%d wt=2 len=%d 越界（缓冲只剩 %d）⇒ 截断" % (i, fn, ln, len(buf)-k)); break
        raw = buf[k:k+ln]
        try: s = raw.decode('utf-8')
        except Exception: s = repr(raw[:24])
        desc = "len=%d %r" % (ln, s[:60]); k = k+ln
    else:
        print("  @%d fn=%d 未知 wire=%d ⇒ 停" % (i, fn, wt)); break
    print("  @%-5d fn=%-3d wt=%d  %s" % (i, fn, wt, desc))
    i = k; n += 1
print("缓冲总长", len(buf), "走到", i)
