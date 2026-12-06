#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
解析从 RobotOnLineServer1.exe 里抠出来的 FileDescriptorProto，
拿到 MsgOnLine* 各字段的【权威 field number】。

为什么必须解析而不是猜：
  dnf-robot 要扮演原版 RobotOnLineServer，向游戏服的 UserOnLine 插件
  下发 MsgOnLineRequest。插件用 protobuf 反序列化，**field number 错一个
  就整包解不出来**。exe 里嵌着序列化的 FileDescriptorProto，是唯一权威来源。

用法：
    python3 parse_descriptor.py descriptor.bin
"""
import sys


def read_varint(buf, i):
    shift = 0
    val = 0
    while True:
        b = buf[i]
        i += 1
        val |= (b & 0x7F) << shift
        if not (b & 0x80):
            break
        shift += 7
    return val, i


def walk(buf, end):
    """生成 (field_no, wire_type, value_or_bytes, new_index)"""
    i = 0
    while i < end:
        key, i = read_varint(buf, i)
        fn = key >> 3
        wt = key & 7
        if wt == 0:                      # varint
            v, i = read_varint(buf, i)
            yield fn, wt, v, i
        elif wt == 2:                    # length-delimited
            ln, i = read_varint(buf, i)
            yield fn, wt, buf[i:i + ln], i + ln
        elif wt == 5:                    # 32-bit
            yield fn, wt, buf[i:i + 4], i + 4
        elif wt == 1:                    # 64-bit
            yield fn, wt, buf[i:i + 8], i + 8
        else:
            return                       # 未知 wire type，停


TYPE_NAMES = {1: "double", 2: "float", 3: "int64", 4: "uint64", 5: "int32",
              6: "fixed64", 7: "fixed32", 8: "bool", 9: "string", 12: "bytes",
              13: "uint32", 15: "sfixed32", 16: "sfixed64", 18: "enum"}
LABEL = {1: "optional", 2: "required", 3: "repeated"}


def parse_field(msg):
    """DescriptorProto.FieldDescriptorProto"""
    name = num = label = typ = None
    type_name = None
    for fn, wt, v, _ in walk(msg, len(msg)):
        if fn == 1:
            name = v.decode("utf-8", "replace")
        elif fn == 3:
            num = v
        elif fn == 4:
            label = LABEL.get(v, v)
        elif fn == 5:
            typ = TYPE_NAMES.get(v, v)
        elif fn == 6 and wt == 2:
            type_name = v.decode("utf-8", "replace")
    t = type_name or typ or "?"
    return "%s %s = %s (%s)" % (label or "?", name, num, t)


def parse_message(msg):
    name = None
    fields = []
    for fn, wt, v, _ in walk(msg, len(msg)):
        if fn == 1 and wt == 2:
            name = v.decode("utf-8", "replace")
        elif fn == 2 and wt == 2:
            fields.append(parse_field(v))
    print("  message %s {" % name)
    for f in fields:
        print("      %s;" % f)
    print("  }")
    return name


def parse_enum(msg):
    name = None
    vals = []
    for fn, wt, v, _ in walk(msg, len(msg)):
        if fn == 1 and wt == 2:
            name = v.decode("utf-8", "replace")
        elif fn == 2 and wt == 2:
            vname = None
            vnum = None
            for a, b, c, _ in walk(v, len(v)):
                if a == 1:
                    vname = c.decode("utf-8", "replace")
                elif a == 2:
                    vnum = c
            vals.append("%s = %s" % (vname, vnum))
    print("  enum %s { %s }" % (name, "; ".join(vals)))


def main(path):
    buf = open(path, "rb").read()
    # 我们的 buf 从 FileDescriptorProto 的 field#1（filename）开始，
    # 即首字节是 0A 0F —— 直接按 FileDescriptorProto 的内容解析
    print("=== FileDescriptorProto（从 filename 字段起）===")
    msgs = []
    enums = []
    for fn, wt, v, _ in walk(buf, len(buf)):
        if fn == 4 and wt == 2:          # DescriptorProto message_type
            msgs.append(v)
        elif fn == 5 and wt == 2:        # EnumDescriptorProto enum_type
            enums.append(v)
        elif fn == 1 and wt == 2:
            print("  filename = %s" % v.decode("utf-8", "replace"))
        elif fn == 2 and wt == 2:
            print("  package  = %s" % v.decode("utf-8", "replace"))
    for m in msgs:
        parse_message(m)
    for e in enums:
        parse_enum(e)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "descriptor.bin")
