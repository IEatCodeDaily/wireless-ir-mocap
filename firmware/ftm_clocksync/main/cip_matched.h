#ifndef CIP_MATCHED_H
#define CIP_MATCHED_H
#include <stdbool.h>
#include <stdint.h>
/* No sensor pointer is retained in transaction state. */
typedef struct {uint64_t generation;uint16_t pid;bool squares,exclusive_setters;} cip_guard;
typedef struct {
 void *context;
 bool (*enter)(void *,cip_guard *); /* mode -> lifetime; no new camera init */
 void (*leave)(void *);
 int (*read)(void *,uint16_t);
 int (*write)(void *,uint16_t,uint8_t);
} cip_io;
typedef enum {CIP_IDLE,CIP_PENDING,CIP_MATCHED} cip_phase;
typedef enum {CIP_OK,CIP_INVALID,CIP_OWNER,CIP_STATE,CIP_GUARD,CIP_GENERATION,
 CIP_READ,CIP_UNSTABLE,CIP_WRITE,CIP_VERIFY,CIP_RESTORE_FAILED,CIP_RANGE} cip_status;
typedef struct {
 cip_phase phase;uint64_t generation;uint8_t original[4],sampled[3];
 cip_status primary_error;uint16_t primary_address;int primary_value;
 uint8_t restore_write_errors,restore_read_errors,restore_mismatches;
 bool restored,abandoned;
 /* One bounded excursion per match. sampled[] is immutable. */
 bool edge_used,edge_active;uint8_t temporary_edge;
 /* Sticky history survives later successful matches and teardown notification. */
 uint64_t failure_count;cip_status last_failure;uint16_t last_failure_address;
 int last_failure_value;bool ever_abandoned;
} cip_state;
void cip_init(cip_state *);
/* Required by every ordinary sensor setter/config/pattern path between calls. */
bool cip_setter_allowed(const cip_state *);
cip_status cip_match(cip_state *,const cip_io *);
cip_status cip_edge_plus_one(cip_state *,const cip_io *);
cip_status cip_edge_return(cip_state *,const cip_io *);
cip_status cip_restore(cip_state *,const cip_io *);
/* Notify only AFTER actual SDK teardown of the matching generation. Records
 * unverified restoration; never writes saved values into a later sensor. */
bool cip_destroyed(cip_state *,uint64_t generation,bool teardown_confirmed);
#endif
