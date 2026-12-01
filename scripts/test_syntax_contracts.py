#!/usr/bin/env python3
"""MP4 helpers used by the fixture generators and a compatibility entry point."""
from pathlib import Path
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]

def boxes(data):
    at=0
    while at<len(data):
        size,kind=struct.unpack_from('>I4s',data,at);header=8
        if size==1:size=struct.unpack_from('>Q',data,at+8)[0];header=16
        if size==0:size=len(data)-at
        assert size>=header and at+size<=len(data)
        yield at,at+size,kind,data[at+header:at+size]
        at+=size
    assert at==len(data)
def box(kind,payload):return struct.pack('>I4s',len(payload)+8,kind)+payload
def stz2(data):
    out=bytearray();tables=0
    for start,end,kind,payload in boxes(data):
        if kind==b'stsz':
            flags,constant,count=struct.unpack_from('>III',payload);assert flags==0
            assert count<=100000
            sizes=[constant]*count if constant else list(struct.unpack_from('>'+str(count)+'I',payload,12))
            assert all(v<=65535 for v in sizes)
            out.extend(box(b'stz2',bytes(7)+bytes([16])+struct.pack('>I',count)+b''.join(struct.pack('>H',v) for v in sizes)));tables+=1
        elif kind in [b'moov',b'trak',b'mdia',b'minf',b'stbl']:
            changed,n=stz2(payload);out.extend(box(kind,changed));tables+=n
        else:out.extend(data[start:end])
    return bytes(out),tables

if __name__ == "__main__":
    raise SystemExit(subprocess.call([
        "cargo", "run", "--locked", "--manifest-path", str(ROOT / "tools/xtask/Cargo.toml"),
        "--", "test-syntax-contracts", *sys.argv[1:],
    ]))
