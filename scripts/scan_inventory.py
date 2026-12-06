import io, sys, subprocess, zlib
sys.stdout = io.TextIOWrapper(sys.stdout.buffer, encoding='utf-8', errors='replace')

def q(sql, db="taiwan_cain_2nd"):
    r = subprocess.run(["/usr/local/mysql/bin/mysql", "-ugame", "-p<DB_PASSWORD>", "-N", "--raw",
                        "-D", db, "-e", sql], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    out = r.stdout.decode("latin-1")
    err = r.stderr.decode("latin-1")
    if err.strip():
        sys.stderr.write("SQLERR: " + err[:300] + "\n")
    return out

# 一次性取全部（Tab 分隔 cno + hex）
raw = q("SELECT charac_no, HEX(inventory) FROM inventory;")
have = []      # (charac_no, 货物数)
total = 0
for ln in raw.strip().split("\n"):
    if not ln or "\t" not in ln:
        continue
    cno, hxs = ln.split("\t", 1)
    total += 1
    try:
        blob = zlib.decompress(bytes.fromhex(hxs)[4:])
        goods = 0
        nslot = len(blob) // 61
        for i in range(105, min(165, nslot)):
            s = blob[i * 61:(i + 1) * 61]
            code = int.from_bytes(s[2:6], "little")
            if code:
                goods += 1
        if goods:
            have.append((int(cno), goods))
    except Exception as e:
        pass

print("inventory 总角色: %d" % total)
print("有摆摊货(slot105+): %d" % len(have))
have.sort(key=lambda x: -x[1])
print("前 15:", have[:15])
