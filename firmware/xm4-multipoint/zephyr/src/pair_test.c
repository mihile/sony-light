#include <assert.h>
#include <stdio.h>
#include "pair.h"
static const MpId a = {{1,1}}, b = {{1,2}};
static void cycle(MpPair *l, MpPair *r, uint32_t t)
{
    mp_select(l, t, &r->local);
    mp_select(r, t, &l->local);
    mp_select(l, t, &r->local);
}
int main(void)
{
    for (unsigned i = 0; i < 2; ++i) {
        for (unsigned j = 0; j < 2; ++j) {
            MpPair l = {.local.rank=1}, r = {.local.rank=2};
            uint32_t t = UINT32_MAX - 50;
            mp_frame(&l,i,a,t);
            mp_frame(&r,1-j,b,t);
            cycle(&l,&r,t);
            assert(mp_select(&l,t,NULL)==-1 && mp_select(&r,t,NULL)==-1);
            mp_frame(&r,j,a,t);
            cycle(&l,&r,t);
            assert(mp_output(&l,t)==-1 && mp_output(&r,t)==-1);
            mp_frame(&l,i,a,t+1);
            assert(mp_select(&l,t,NULL)==(int)i);
            mp_frame(&l,1-i,b,t);
            cycle(&l,&r,t);
            assert(mp_select(&l,t,NULL)==(int)i && mp_select(&r,t,NULL)==(int)j);
            mp_end(&l,i);
            assert(mp_select(&l,t,NULL)==-1);
            cycle(&l,&r,t+10);
            assert(mp_select(&l,t+10,NULL)==(int)(1-i));
            assert(mp_select(&r,t+10,NULL)==(int)(1-j));
            mp_frame(&l,i,a,t+80);
            mp_frame(&r,j,a,t+80);
            cycle(&l,&r,t+101);
            assert(mp_select(&l,t+101,NULL)==(int)i && mp_select(&r,t+101,NULL)==(int)j);
            mp_frame(&l,i,a,t+230);
            assert(mp_select(&l,t+251,NULL)==-1);
            assert(mp_select(&l,t+252,&l.local)==-1);
            mp_frame(&l,1-i,a,t+253);
            mp_frame(&r,j,a,t+253);
            cycle(&l,&r,t+253);
            assert(mp_select(&l,t+253,NULL)==-1 && mp_select(&r,t+253,NULL)==-1);
        }
    }
    MpPair l = {.local.rank=1}, r = {.local.rank=2};
    for (unsigned k = 0; k <= 10; ++k) {
        uint32_t now = UINT32_MAX - 50 + k*10;
        mp_frame(&l,0,a,now);
        mp_frame(&r,1,a,now);
        cycle(&l,&r,now);
        assert(mp_output(&l,now)==(k==10 ? 0 : -1));
        assert(mp_output(&r,now)==(k==10 ? 1 : -1));
    }
    puts("PASS all slot orders, opposite starts, handoff, loss, duplicate identity, wrong rank, clock wrap");
}
