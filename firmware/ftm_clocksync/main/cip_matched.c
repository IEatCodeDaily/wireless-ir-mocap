#include "cip_matched.h"
#include <string.h>
static const uint16_t fields[4]={0x5302,0x5306,0x530b,0x5308};
static const uint16_t automatic[3]={0x530d,0x530e,0x530f};
void cip_init(cip_state *s){memset(s,0,sizeof(*s));}
bool cip_setter_allowed(const cip_state *s){return s&&s->phase==CIP_IDLE;}
static bool valid_io(const cip_io *io){return io&&io->enter&&io->leave&&io->read&&io->write;}
static bool valid_guard(cip_guard g){return g.generation&&g.pid==0x5640&&g.squares&&g.exclusive_setters;}
static void history(cip_state *s,cip_status status,uint16_t address,int value)
{if(s->failure_count<UINT64_MAX)++s->failure_count;s->last_failure=status;s->last_failure_address=address;s->last_failure_value=value;}
static cip_status record(cip_state *s,cip_status status,uint16_t address,int value)
{s->primary_error=status;s->primary_address=address;s->primary_value=value;history(s,status,address,value);return status;}
/* Restore mode first, then original manual thresholds; finish every attempted
 * field even after failure. Read every field afterward. Exactly one pass. */
static bool restore_owned(cip_state *s,const cip_io *io)
{
 const unsigned order[4]={3,0,1,2};
 s->restore_write_errors=s->restore_read_errors=s->restore_mismatches=0;
 for(unsigned i=0;i<4;++i){unsigned j=order[i];if(io->write(io->context,fields[j],s->original[j])!=0)s->restore_write_errors|=(uint8_t)(1u<<j);}
 for(unsigned j=0;j<4;++j){int v=io->read(io->context,fields[j]);if(v<0||v>255)s->restore_read_errors|=(uint8_t)(1u<<j);else if(v!=s->original[j])s->restore_mismatches|=(uint8_t)(1u<<j);}
 /* Even a failed write followed by matching readback remains a reported
  * transaction failure; do not hide its ambiguous transport/error semantics. */
 bool ok=!(s->restore_write_errors|s->restore_read_errors|s->restore_mismatches);
 s->restored=ok;s->phase=ok?CIP_IDLE:CIP_PENDING;if(ok)s->edge_active=false;return ok;
}
cip_status cip_match(cip_state *s,const cip_io *io)
{
 if(!s||!valid_io(io))return CIP_INVALID;
 cip_guard guard={0};if(!io->enter(io->context,&guard))return CIP_OWNER;
 cip_status result=CIP_OK;
 if(s->phase!=CIP_IDLE){result=CIP_STATE;goto done;}
 if(!valid_guard(guard)){result=CIP_GUARD;goto done;}
 cip_state next=*s;next.generation=guard.generation;
 next.primary_error=CIP_OK;next.primary_address=0;next.primary_value=0;
 next.restore_write_errors=next.restore_read_errors=next.restore_mismatches=0;
 next.restored=false;next.abandoned=false;
 next.edge_used=false;next.edge_active=false;next.temporary_edge=0;
 for(unsigned j=0;j<4;++j){int v=io->read(io->context,fields[j]);if(v<0||v>255){result=record(s,CIP_READ,fields[j],v);goto done;}next.original[j]=(uint8_t)v;}
 if(next.original[3]&0x50){result=record(s,CIP_STATE,fields[3],next.original[3]);goto done;}
 for(unsigned pass=0;pass<2;++pass)for(unsigned j=0;j<3;++j){int v=io->read(io->context,automatic[j]);if(v<0||v>255){result=record(s,CIP_READ,automatic[j],v);goto done;}if(pass&&v!=next.sampled[j]){result=record(s,CIP_UNSTABLE,automatic[j],v);goto done;}next.sampled[j]=(uint8_t)v;}
 next.phase=CIP_PENDING;*s=next; /* durable original before the first write */
 for(unsigned j=0;j<4;++j){uint8_t value=j==3?(uint8_t)(s->original[3]|0x50):s->sampled[j];
  int wr=io->write(io->context,fields[j],value);
  if(wr!=0){result=record(s,CIP_WRITE,fields[j],wr);goto rollback;}
  int v=io->read(io->context,fields[j]);
  if(v<0||v>255){result=record(s,CIP_READ,fields[j],v);goto rollback;}
  if(v!=value){result=record(s,CIP_VERIFY,fields[j],v);goto rollback;}
 }
 s->temporary_edge=s->sampled[0];s->phase=CIP_MATCHED;goto done;
rollback:
 (void)restore_owned(s,io); /* retain original cause and all rollback errors */
done:
 io->leave(io->context);return result;
}
cip_status cip_restore(cip_state *s,const cip_io *io)
{
 if(!s||!valid_io(io))return CIP_INVALID;
 cip_guard guard={0};if(!io->enter(io->context,&guard))return CIP_OWNER;
 cip_status result=CIP_OK;
 if(s->phase==CIP_IDLE)goto done;
 /* Restoration remains allowed if pattern was unexpectedly turned off;
  * ownership, identity and generation are still mandatory. */
 if(!guard.generation||guard.pid!=0x5640||!guard.exclusive_setters){result=CIP_GUARD;goto done;}
 if(guard.generation!=s->generation){result=CIP_GENERATION;goto done;}
 if(!restore_owned(s,io)){result=CIP_RESTORE_FAILED;history(s,result,0,0);}
done:
 io->leave(io->context);return result;
}
bool cip_destroyed(cip_state *s,uint64_t generation,bool teardown_confirmed)
{
 if(!s||!teardown_confirmed||!generation||s->generation!=generation)return false;
 if(s->phase!=CIP_IDLE){s->abandoned=true;s->ever_abandoned=true;s->restored=false;s->phase=CIP_IDLE;history(s,CIP_RESTORE_FAILED,0,0);}
 return true;
}

/* No general value/address input: one +1 and one return per matched session.
 * Guard rejection cannot safely restore an unowned/different sensor. Once the
 * guard is valid, any read/write uncertainty performs one full-original rollback. */
static cip_status edge_change(cip_state *s,const cip_io *io,bool returning)
{
 if(!s||!valid_io(io))return CIP_INVALID;
 cip_guard guard={0};if(!io->enter(io->context,&guard))return CIP_OWNER;
 cip_status result=CIP_OK;
 if(s->phase!=CIP_MATCHED){result=CIP_STATE;goto done;}
 if(!valid_guard(guard)){result=CIP_GUARD;goto done;}
 if(guard.generation!=s->generation){result=CIP_GENERATION;goto done;}
 if(returning?(!s->edge_used||!s->edge_active):s->edge_used){result=CIP_STATE;goto done;}
 if(!returning&&s->sampled[0]==255){result=CIP_RANGE;goto done;}
 uint8_t target=returning?s->sampled[0]:(uint8_t)(s->sampled[0]+1u);
 /* Verify ALL four fields before and after the only candidate write. */
 for(unsigned pass=0;pass<2;++pass){
  for(unsigned j=0;j<4;++j){
   uint8_t expected=j==3?(uint8_t)(s->original[3]|0x50):(j==0?(pass?target:s->temporary_edge):s->sampled[j]);
   int v=io->read(io->context,fields[j]);
   if(v<0||v>255){result=record(s,CIP_READ,fields[j],v);goto rollback;}
   if(v!=expected){result=record(s,CIP_VERIFY,fields[j],v);goto rollback;}
  }
  if(!pass){
   /* Pending is durable before an ambiguously successful write. */
   s->phase=CIP_PENDING;s->edge_used=true;
   int wr=io->write(io->context,fields[0],target);
   if(wr!=0){result=record(s,CIP_WRITE,fields[0],wr);goto rollback;}
  }
 }
 s->temporary_edge=target;s->edge_active=!returning;s->phase=CIP_MATCHED;goto done;
rollback:
 (void)restore_owned(s,io);
done:
 io->leave(io->context);return result;
}
cip_status cip_edge_plus_one(cip_state *s,const cip_io *io){return edge_change(s,io,false);}
cip_status cip_edge_return(cip_state *s,const cip_io *io){return edge_change(s,io,true);}
