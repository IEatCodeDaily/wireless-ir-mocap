#include <windows.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include "ftm_clock_diag.h"
#include "wifi_setup.h"

#define CHECK(x) do { if(!(x)) { fprintf(stderr,"FAIL line %d: %s\n",__LINE__,#x); ExitProcess(1); } } while(0)
static volatile LONG finished;
static int mac_calls;
static bool wifi_ready;
static int64_t timer_tick=100;
bool wifi_startup_ready(void) { return wifi_ready; }
bool wifi_is_master(void) { return false; }
int64_t esp_timer_get_time(void) { return timer_tick++; }
uint32_t esp_wifi_internal_get_mac_clock_time(void) { ++mac_calls; return 100; }
clock_model_t clock_model_get(void) { clock_model_t m={0}; return m; }

static DWORD WINAPI writer(LPVOID unused)
{
    (void)unused;
    for(uint32_t i=1;i<=100000;++i) {
        ftm_clock_diag_t d={0};
        d.session=i; d.count=i; d.peer_boot=i; d.reason=FTM_DIAG_ACCEPTED;
        d.tuple_present=true; d.extensions_present=true;
        for(int j=0;j<4;++j) { d.raw[j]=((uint64_t)i<<32)|i; d.extended[j]=~d.raw[j]; }
        d.model.ref_local_ps=d.raw[0]; d.model.ref_remote_ps=d.extended[0];
        ftm_clock_diag_publish(&d);
        if(i%100==0) SwitchToThread();
    }
    InterlockedExchange(&finished,1);
    return 0;
}

int main(void)
{
    ftm_clock_diag_t d;
    CHECK(!ftm_clock_diag_copy(&d)); CHECK(d.generation==0);
    CHECK(ftm_clock_diag_command(1,NULL)==0); CHECK(mac_calls==0);
    CHECK(ftm_clock_diag_command(2,NULL)==1); CHECK(mac_calls==0);
    HANDLE w=CreateThread(NULL,0,writer,NULL,0,NULL); CHECK(w!=NULL);
    unsigned reads=0;
    do {
        if(ftm_clock_diag_copy(&d)) {
            uint64_t expected=((uint64_t)d.session<<32)|d.session;
            CHECK(d.count==d.session && d.peer_boot==d.session);
            CHECK(d.tuple_present && d.extensions_present && d.reason==FTM_DIAG_ACCEPTED);
            for(int j=0;j<4;++j) CHECK(d.raw[j]==expected && d.extended[j]==~expected);
            CHECK(d.model.ref_local_ps==expected && d.model.ref_remote_ps==~expected);
            ++reads;
        }
    } while(!InterlockedCompareExchange(&finished,0,0));
    CHECK(WaitForSingleObject(w,10000)==WAIT_OBJECT_0); CloseHandle(w); CHECK(reads>0);
    ftm_clock_diag_t empty={0}; empty.reason=FTM_DIAG_EMPTY;
    uint32_t gen=d.generation; ftm_clock_diag_publish(&empty); CHECK(ftm_clock_diag_copy(&d));
    CHECK(d.generation>gen && !d.tuple_present && !d.extensions_present && d.raw[0]==0);
    empty.tuple_present=true;empty.raw[1]=UINT64_C(0x123456789abcdef0);empty.reason=FTM_DIAG_RTT_NEGATIVE;
    ftm_clock_diag_publish(&empty);empty.raw[1]=0;
    CHECK(ftm_clock_diag_copy(&d));CHECK(d.raw[1]==UINT64_C(0x123456789abcdef0));
    CHECK(!strcmp(ftm_clock_diag_reason(d.reason),"negative_rtt"));
    CHECK(!d.extensions_present);
    clock_model_t m={0};int64_t extended,age;
#define CLASS(ready,reference,raw,timer,span,expected) CHECK(!strcmp(ftm_clock_diag_classify(ready,reference,&m,raw,timer,span,&extended,&age),expected))
    CLASS(false,false,0,0,0,"wifi_not_ready");
    CLASS(true,false,100,100,1,"invalid_model");
    m.valid=true;m.ref_local_ps=UINT64_C(1000000000);
    CLASS(true,false,990,1000,1,"reference_future"); CHECK(age==-10);
    CLASS(true,false,30001000,30001000,1,"ready"); CHECK(age==30000000);
    CLASS(true,false,30001001,30001001,1,"reference_stale");
    CLASS(true,false,1000,1000,11,"wide_read_span");
    CLASS(true,false,1000,1000,-1,"wide_read_span");
    m.ref_local_ps=0;CLASS(true,false,UINT32_MAX,1,1,"negative_epoch");
    CLASS(true,true,42,INT64_C(0x100000000)+42,1,"ready");CHECK(extended==INT64_C(0x100000000)+42);
    /* Concrete post-wrap stale-reference discriminator; no FTM representation assertion. */
    m.ref_local_ps=UINT64_C(4223124650659840);
    CLASS(true,false,1000000,INT64_C(4295967296),1,"reference_stale");CHECK(age==72842646);
    wifi_ready=true;CHECK(ftm_clock_diag_command(1,NULL)==0);CHECK(mac_calls==8);
    printf("PASS: 100000 concurrent publications, %u coherent reads; empty/rejected preservation, startup guard and readiness boundaries\n",reads);
    return 0;
}
