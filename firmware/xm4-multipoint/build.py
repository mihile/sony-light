"""Build the WF-1000XM4 LE multipoint component for a source firmware build."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile

SRC = Path(__file__).resolve().parent
PORT = {'board_mp_snapshot', 'board_mp_invite_bond', 'board_mp_admit_second'}
API = {'xm4_mp_refresh', 'xm4_mp_arrival'}
FLAGS = ['-std=c11','-mcpu=cortex-m4','-mthumb','-Os','-Wall','-Wextra',
         '-Werror','-ffreestanding','-fno-builtin']

def build(tools, tmp, board):
    def run(name,*args):
        exe = 'arm-none-eabi-' + name + ('.exe' if os.name == 'nt' else '')
        return subprocess.check_output([tools/exe,*args], cwd=tmp, text=True)
    inputs=[]
    for item in ['xm4_le_mp', 'xm4_profile']:
        run('gcc',*FLAGS,'-c',SRC/(item+'.c'),'-o',item+'.o')
        inputs.append(item+'.o')
    if board and board.resolve() == SRC/'xm4_board.c':
        run('gcc',*FLAGS,'-c',SRC/'xm4_service.c','-o','service.o')
        inputs.append('service.o')
    if board:
        run('gcc',*FLAGS,'-I',SRC,'-include','xm4_profile.h','-c',board,'-o','board.o')
        inputs.append('board.o')
    run('ld','-r',*inputs,'-o','xm4_mp.o')
    symbols=run('nm','-g','xm4_mp.o').splitlines()
    defined={s.split()[-1] for s in symbols if ' T ' in s}
    needed={s.split()[-1] for s in symbols if ' U ' in s}
    if board and board.resolve()==SRC/'xm4_board.c' and 'xm4_service_start' not in defined:
        raise SystemExit('Missing service entry point')
    if not API <= defined:
        raise SystemExit('Missing component entry points')
    if board and not PORT <= defined:
        raise SystemExit('Missing board functions: '+', '.join(sorted(PORT-defined)))
    if not board and needed != PORT:
        raise SystemExit('Unexpected dependencies: '+str(needed))
    run('ar','rcsD','libxm4_mp.a','xm4_mp.o')
    return (tmp/'libxm4_mp.a').read_bytes(), sorted(needed)

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--tools',required=True,type=Path)
    parser.add_argument('--out',required=True,type=Path)
    parser.add_argument('--board',type=Path,default=SRC/'xm4_board.c',help='board implementation')
    args=parser.parse_args()
    board=args.board.resolve(strict=True) if args.board else None
    if board and board.suffix.lower()!='.c':
        parser.error('A board implementation must be supplied as C source')
    with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
        data,deps=build(args.tools.resolve(),Path(a),board)
        if (data,deps)!=build(args.tools.resolve(),Path(b),board):
            raise SystemExit('Build did not reproduce')
    if deps and board==SRC/'xm4_board.c':
        raise SystemExit('Unexpected unresolved board symbols: '+str(deps))
    args.out.mkdir(exist_ok=True,parents=True)
    target=args.out/('libxm4_mp_board.a' if board else 'libxm4_mp.a')
    target.write_bytes(data)
    print('Component:',target.name,hashlib.sha256(data).hexdigest())
    print('Link dependencies:',', '.join(deps) or 'none')
    print('No FOTA image emitted.')
    return 0

if __name__=='__main__':
    raise SystemExit(main())
