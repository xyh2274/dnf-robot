#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""解析 exe 里抠出的 FileDescriptorProto，输出权威 field number。

用法: python3 pd.py descriptor.bin
"""
import sys


def rv(buf, i):
    shift = 0
    val = 0
    while True:
        b = buf[i]
        i += 1
        val |= (b & 0x7F) << shift
        if not (b & 0x80):
            return val, i
        shift += 7


def walk(buf):
    i = 0
    n = len(buf)
    while i < n:
        try:
            key, j = rv(buf, i)
        except IndexError:
            return
        fn = key >> 3
        wt = key & 7
        if fn == 0:
            return
        if wt == 0:
            try:
                v, k = rv(buf, j)
            except IndexError:
                return
            yield fn, wt, v
            i = k
        elif wt == 2:
            try:
                ln, k = rv(buf, j)
            except IndexError:
                return
            if k + ln > n:
                return
            yield fn, wt, buf[k:k + ln]
            i = k + ln
        elif wt == 5:
            yield fn, wt, buf[j:j + 4]
            i = j + 4
        elif wt == 1:
            yield fn, wt, buf[j:j + 8]
            i = j + 8
        else:
            return


TYPES = {1: "double", 2: "float", 3: "int64", 4: "uint64", 5: "int32",
         6: "fixed64", 7: "fixed32", 8: "bool", 9: "string", 12: "bytes",
         13: "uint32", 15: "sfixed32", 16: "sfixed64", 18: "enum"}
LABEL = {1: "optional", 2: "required", 3: "repeated"}


def field(m):
    name = num = label = typ = tname = None
    for fn, wt, v in walk(m):
        if fn == 1:
            name = v.decode("utf-8", "replace")
        elif fn == 3:
            num = v
        elif fn == 4:
            label = LABEL.get(v, str(v))
        elif fn == 5:
            typ = TYPES.get(v, str(v))
        elif fn == 6:
            tname = v.decode("utf-8", "replace")
    return "%s %s = %s [%s]" % (label, name, num, tname or typ)


def message(m):
    name = None
    fs = []
    for fn, wt, v in walk(m):
        if fn == 1:
            name = v.decode("utf-8", "replace")
        elif fn == 2:
            fs.append(field(v))
    print("message %s {" % name)
    for f in fs:
        print("    %s;" % f)
    print("}")


def enum(m):
    name = None
    vs = []
    for fn, wt, v in walk(m):
        if fn == 1:
            name = v.decode("utf-8", "replace")
        elif fn == 2:
            vn = num = None
            for a, b, c in walk(v):
                if a == 1:
                    vn = c.decode("utf-8", "replace")
                elif a == 2:
                    num = c
            vs.append("%s = %s" % (vn, num))
    print("enum %s { %s }" % (name, "; ".join(vs)))


def main(path):
    buf = open(path, "rb").read()
    for fn, wt, v in walk(buf):
        if fn == 1:
            print("filename = %s" % v.decode("utf-8", "replace"))
        elif fn == 4:
            message(v)
        elif fn == 5:
            enum(v)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "descriptor.bin")
