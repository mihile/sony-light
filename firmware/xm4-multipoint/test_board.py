"""Run the built board object directly. Only Bluetooth events are simulated."""
from pathlib import Path
from tempfile import TemporaryDirectory
import sys, os, struct, subprocess
from unicorn import Uc,UC_ARCH_ARM,UC_MODE_MCLASS,UC_MODE_THUMB
from unicorn.arm_const import (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2,
                               UC_ARM_REG_PC, UC_ARM_REG_SP, UC_ARM_REG_LR)
from build import build, SRC

tools=Path(sys.argv[1]).resolve()
with TemporaryDirectory() as folder:
    tmp=Path(folder)
    data,needed=build(tools,tmp,SRC/'xm4_board.c')
    if needed: raise RuntimeError(needed)
    if len(sys.argv)>2 and data!=Path(sys.argv[2]).read_bytes():
        raise RuntimeError('Installed build artifact differs')
    def run(name,*args):
        return subprocess.check_output([tools/('arm-none-eabi-'+name+('.exe' if os.name=='nt' else '')),*args],cwd=tmp,text=True)
    run('ld','-Ttext=0x10000','-Tbss=0x14000','--no-undefined','-e','xm4_board_reset','libxm4_mp.a','-o','board.elf')
    run('objcopy','-j','.text','-j','.rodata','-O','binary','board.elf','board.code')
    code=(tmp/'board.code').read_bytes()
    entries={t[2]:int(t[0],16) for t in map(str.split,run('nm','board.elf').splitlines()) if len(t)==3 and t[1]=='T'}
    print(run('size','board.elf').strip())
S,BUF,END=0x15000,0x15100,0x1e000
A,B=0x11223344,0x55667788
ids=[bytes.fromhex('00 01 02 03 04 05 06'),bytes.fromhex('01 11 22 33 44 55 c6')]
class Bud:
    def __init__(self):
        u=self.u=Uc(UC_ARCH_ARM,UC_MODE_MCLASS|UC_MODE_THUMB)
        u.mem_map(0x10000,0x10000)
        u.mem_write(0x10000,code)
        self.call('board_reset')
    def call(self,fn,*args):
        u=self.u
        u.reg_write(UC_ARM_REG_LR,END|1)
        u.reg_write(UC_ARM_REG_SP,0x1f000)
        for reg,val in zip((UC_ARM_REG_R0,UC_ARM_REG_R1,UC_ARM_REG_R2),args):
            u.reg_write(reg,val)
        u.emu_start(entries['xm4_'+fn]|1,END,count=8000)
        assert u.reg_read(UC_ARM_REG_PC)==END and u.reg_read(UC_ARM_REG_SP)==0x1f000
        return u.reg_read(UC_ARM_REG_R0)
    def update(self,first=A,epoch=8,sync=1,auth=1,enabled=1,ready=1,addr=ids,both=False):
        # Xm4Links is 36 bytes with two padding bytes.
        record=struct.pack('<7I6B2x3B',epoch,A,B,first,(B if both else 0),first,0,
                           enabled,2 if both else 1,1,sync,1,auth,3,2,2)
        self.u.mem_write(S,record+b''.join(addr)+bytes([ready,0,0]))
        self.call('board_update',S)
    def next(self):
        n=self.call('board_next',BUF)
        assert n in (0,9,28)
        return bytes(self.u.mem_read(BUF,n))
    def complete(self,op,status=0):
        assert self.call('board_complete',op,status)==1
    def prepare(self,first=A):
        self.update(first)
        assert self.call('mp_refresh')==1
        out=self.next()
        assert out==bytes.fromhex('362019030500a00000c000000702')+ids[int(first==A)]+bytes.fromhex('007f0100010200')
        assert not self.next()
        assert not self.call('board_complete',0x2039,0)
        return out
    def start(self,first=A):
        self.prepare(first)
        self.complete(0x2036)
        assert self.next()==bytes.fromhex('392006010103e80300')
        self.complete(0x2039)
    def ended(self,h=7):
        self.call('board_ended',3,0,h)

for first,target in ((A,B),(B,A)):
    left,right=Bud(),Bud()
    for bud in (left,right):
        bud.start(first)
        assert bud.call('mp_arrival',target)==2
        bud.ended()
        assert bud.call('board_authorized',8,target)==2
        assert bud.call('board_authorized',7,target)==1
        assert bud.call('board_authorized',7,target)==2
        bud.update(epoch=9,both=True)
        assert bud.call('mp_refresh')==2 and not bud.next()
print('PASS both peer orders and two independent buds, directed addresses, one-shot admission')
for bad in (0,A,42):
    b=Bud(); b.start(); b.ended()
    assert b.call('board_authorized',7,bad)==2
    assert b.call('board_authorized',7,B)==2
for bad in (dict(sync=0),dict(auth=0),dict(ready=0),dict(addr=ids[:1]*2),dict(addr=[ids[0],bytes(7)]),dict(addr=[ids[0],bytes.fromhex("010000000000c0")])):
    b=Bud();b.update(**bad)
    assert b.call('mp_refresh')==2 and not b.next()
b=Bud();b.update(enabled=0)
assert b.call('mp_refresh')==0 and not b.next()
print('PASS wrong peer, duplicate and missing identities, disabled, unsynchronized, unauthorized')
for change in (dict(epoch=9),dict(addr=ids[::-1]),dict(sync=0)):
    b=Bud();b.prepare();b.update(**change);b.complete(0x2036)
    assert not b.next()
    b=Bud();b.prepare();b.complete(0x2036);b.next();b.update(**change);b.complete(0x2039)
    assert b.next()==bytes.fromhex('392006000103000000')
    b.complete(0x2039,12)
    b.update();assert b.call('mp_refresh')==2
    b=Bud();b.start();b.ended();b.update(**change)
    assert b.call('board_authorized',7,B)==2
for op in (0x2036,0x2039):
    b=Bud();b.prepare()
    if op==0x2039: b.complete(0x2036);b.next()
    b.complete(op,12)
    assert not b.next() and b.call('mp_refresh')==1
b=Bud(); b.start();b.call('board_ended',3,0x3c,0xffff)
assert b.call('board_authorized',7,B)==2 and b.call('mp_refresh')==1
print('PASS cancellation, failures, timeout. No physical radio or device image tested.')
