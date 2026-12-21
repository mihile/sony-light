"""Exercise only the registered service callbacks in the built ARM archive."""
from pathlib import Path
from tempfile import TemporaryDirectory
import os, struct, subprocess, sys
from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB, UC_HOOK_CODE
from unicorn.arm_const import (UC_ARM_REG_LR, UC_ARM_REG_SP, UC_ARM_REG_PC,
                               UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2)

tools=Path(sys.argv[1]).resolve()
lib=Path(sys.argv[2]).resolve(strict=True)
with TemporaryDirectory() as folder:
    def run(name,*args):
        exe='arm-none-eabi-'+name+('.exe' if os.name=='nt' else '')
        return subprocess.check_output([tools/exe,*args],cwd=folder,text=True)
    run('ld','-Ttext=0x10000','-Tbss=0x14000','--no-undefined','-e','xm4_service_start',lib,'-o','app.elf')
    run('objcopy','-j','.text','-j','.rodata','-O','binary','app.elf','app.code')
    code=(Path(folder)/'app.code').read_bytes()
    start=int(next(s.split()[0] for s in run('nm','app.elf').splitlines() if s.endswith(' T xm4_service_start')),16)
    print(run('size','app.elf').strip())

HOST,STUB,END=0x15000,0x16000,0x1e000
R0,R1,R2=UC_ARM_REG_R0,UC_ARM_REG_R1,UC_ARM_REG_R2
A,B=0x11223344,0x55667788
ids=[bytes.fromhex('00 01 02 03 04 05 06'),bytes.fromhex('01 11 22 33 44 55 c6')]

class Earbud:
    def __init__(self, first=A):
        self.u=u=Uc(UC_ARCH_ARM,UC_MODE_THUMB|UC_MODE_MCLASS)
        u.mem_map(0x10000,0x10000)
        u.mem_write(0x10000,code)
        u.mem_write(HOST,struct.pack('<4I',*(STUB+1+4*i for i in range(4))))
        u.hook_add(UC_HOOK_CODE,self.platform,begin=STUB,end=STUB+12)
        self.commands=[]
        self.events=None
        self.epoch=1
        self.links=[first]
        self.ready=self.accept=self.send=self.sync=True
        self.bind=True
        self.commits=[]
    def platform(self,u,pc,size,unused):
        a,b,c=map(u.reg_read,(R0,R1,R2))
        if pc==STUB:
            if self.bind:self.events=struct.unpack('<5I',u.mem_read(a,20))
            rc=self.bind
        elif pc==STUB+4:
            local=(self.links+[0,0])[:2]
            record=struct.pack('<7I6B2x3B',self.epoch,A,B,*local,local[0],0,
                               1,len(self.links),1,self.sync,1,1,3,2,2)
            u.mem_write(a,record+b''.join(ids)+bytes([1,0,0]))
            rc=self.ready
        elif pc==STUB+8:
            assert b in (9,28)
            self.commands.append((bytes(u.mem_read(a,b)),c))
            rc=self.send
        else:
            assert pc==STUB+12
            self.commits.append((a,b,c))
            rc=self.accept and c==self.epoch and len(self.links)==1 and b not in self.links
            if rc:
                self.links.append(b)
                self.epoch+=1
        u.reg_write(R0,int(rc))
        u.reg_write(UC_ARM_REG_PC,u.reg_read(UC_ARM_REG_LR))
    def call(self,fn,*args):
        u=self.u
        u.reg_write(UC_ARM_REG_SP,0x1f000)
        u.reg_write(UC_ARM_REG_LR,END|1)
        for reg,val in zip((R0,R1,R2),args):u.reg_write(reg,val)
        u.emu_start(fn|1,END,count=16000)
        assert u.reg_read(UC_ARM_REG_PC)==END and u.reg_read(UC_ARM_REG_SP)==0x1f000
        return u.reg_read(R0)
    def event(self,i,*args):
        return self.call(self.events[i],*args)
    def done(self,status=0):
        cmd,t=self.commands[-1]
        self.event(1,t,int.from_bytes(cmd[:2],'little'),status)
    def begin(self):
        assert self.call(start,HOST)==1 and self.call(start,HOST)==0
        assert self.events and all(self.events)
        assert len(self.commands)==1
        p,t=self.commands[0]
        assert p[:3]==bytes.fromhex('362019') and p[14:21]==ids[int(self.links[0]==A)]
        self.event(1,t+1,0x2036,0)
        self.event(1,t,0x2039,0)
        assert len(self.commands)==1
        self.done()
        assert self.commands[-1][0]==bytes.fromhex('392006010103e80300')
        self.done()
        assert len(self.commands)==2

for first,target in ((A,B),(B,A)):
    pair=[Earbud(first),Earbud(first)]
    for i,x in enumerate(pair):
        x.begin()
        x.event(2,3,0,7+i)
        assert x.event(3,7+i,target)==1
        assert x.event(3,7+i,target)==2
        assert x.commits==[(7+i,target,1)] and x.links==[first,target]
        x.event(0)
        assert len(x.commands)==2
        x.links.remove(first)
        x.epoch+=1
        x.event(0)
        assert x.commands[-1][0][14:21]==ids[int(first==B)]
        x.done();x.done();x.event(2,3,0,42+i)
        assert x.event(3,42+i,first)==1 and x.links==[target,first]
print('PASS both orders, automatic invitation, admission, duplicate rejection, reconnect')
x=Earbud();x.bind=False
assert not x.call(start,HOST) and not x.commands
x=Earbud();x.send=False
assert x.call(start,HOST)==1 and len(x.commands)==1
x.send=True;x.event(0);assert len(x.commands)==2
x=Earbud();x.begin();x.ready=False;x.event(0)
assert x.commands[-1][0]==bytes.fromhex('392006000103000000')
x.done();x.ready=True;x.event(0);assert len(x.commands)==4
x=Earbud();x.begin();x.event(2,3,0,7);x.accept=False
assert x.event(3,7,B)==2 and x.links==[A]
for failure in ('changed','timeout','foreign','reset'):
    x=Earbud();x.begin()
    x.event(2,3,0x3c if failure=='timeout' else 0,7)
    if failure=='changed':x.epoch+=1
    if failure=='reset':x.event(4)
    assert x.event(3,7,999 if failure=='foreign' else B)==2
    assert not x.commits and x.links==[A]
print('PASS registration/transport/commit failures, stale state, timeout, foreign peer, reset')


# Startup before the first connection and delayed confirmation from the other bud.
x=Earbud()
x.links.clear()
assert x.call(start,HOST)==1 and not x.commands
x.links.append(A);x.epoch+=1;x.sync=False
x.event(0);assert not x.commands
x.sync=True;x.epoch+=1;x.event(0)
assert len(x.commands)==1
# Revoke while enable is in flight. Stop only the reserved set, then invite
# the newly eligible bond after disable completion, without polling by hand.
x.done()
x.epoch+=1;x.links=[B];x.event(0)
assert len(x.commands)==2
x.done()
assert x.commands[-1][0]==bytes.fromhex('392006000103000000')
x.done()
assert len(x.commands)==4 and x.commands[-1][0][14:21]==ids[0]
_,stale=x.commands[-1];x.event(4);x.epoch+=1;x.event(0)
x.event(1,stale,0x2036,0)
assert len(x.commands)==5
x.done()
assert len(x.commands)==6 and x.commands[-1][0]==bytes.fromhex('392006010103e80300')
print('PASS cold start, delayed sync, in-flight revocation, rearm and stale completion')

