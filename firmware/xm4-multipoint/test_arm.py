"""Execute the Cortex-M4 component with test-only callbacks in an emulator."""
from pathlib import Path
from tempfile import TemporaryDirectory
import sys
import subprocess
from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB
from unicorn.arm_const import UC_ARM_REG_LR,UC_ARM_REG_R0,UC_ARM_REG_SP,UC_ARM_REG_PC
from build import build

port = """
void *memset(void *p,int x,unsigned n){unsigned char *b=p;while(n--)*b++=(unsigned char)x;return p;}
static unsigned reads,changed,allow,ready,kind,chosen;
int board_mp_snapshot(Xm4Links *s) {
    if (!ready) return 0;
    *s=(Xm4Links){.generation=8+(reads++ && changed),.selected={7,19},
        .connected={7},.other_bud={7},.enabled=1,.count=1,.other_count=1,
        .sync_ready=1,.controller_can_filter=1,.normal_policy_allows=1};
    return 1;
}
int board_mp_invite_bond(uint32_t id,uint32_t gen) {
    chosen=id; kind=1; return gen==8 && allow;
}
int board_mp_admit_second(uint32_t id,uint32_t gen) {
    chosen=id; kind=2; return gen==8 && allow;
}
unsigned check(unsigned mode) {
    reads=chosen=kind=0; allow=(mode!=5); ready=(mode!=4); changed=(mode==3);
    unsigned r=mode==0?xm4_mp_refresh():xm4_mp_arrival(mode==2?7:mode==6?28:mode==7?0:19);
    return r | (kind<<8) | (chosen<<16);
}
"""
tools=Path(sys.argv[1]).resolve()
with TemporaryDirectory() as folder:
    tmp=Path(folder)
    file=tmp/'mock.c'
    file.write_text(port)
    data,needed=build(tools,tmp,file)
    if needed:raise RuntimeError(needed)
    def run(name,*args):
        return subprocess.check_output([tools/('arm-none-eabi-'+name+('.exe' if sys.platform=='win32' else '')),*args],cwd=tmp,text=True)
    run('ld','-Ttext=0x10000','-e','check','libxm4_mp.a','-o','test.elf')
    run('objcopy','-j','.text','-O','binary','test.elf','test.code')
    entry=int(next(s.split()[0] for s in run('nm','test.elf').splitlines() if s.endswith(' T check')),16)
    u=Uc(UC_ARCH_ARM,UC_MODE_MCLASS|UC_MODE_THUMB)
    u.mem_map(0x10000,0x10000)
    u.mem_write(0x10000,(tmp/'test.code').read_bytes())
    for i,expected in enumerate([0x130101,0x130201,2,2,2,0x130202,2,2]):
        u.reg_write(UC_ARM_REG_LR,0x1e001)
        u.reg_write(UC_ARM_REG_SP,0x1f000)
        u.reg_write(UC_ARM_REG_R0,i)
        u.emu_start(entry|1,0x1e000,count=5000)
        if u.reg_read(UC_ARM_REG_PC)!=0x1e000 or u.reg_read(UC_ARM_REG_R0)!=expected:
            raise AssertionError((i,hex(u.reg_read(UC_ARM_REG_R0)),hex(expected)))
print('PASS: 8 emulated callback tests. No radio, firmware image or flash.')

