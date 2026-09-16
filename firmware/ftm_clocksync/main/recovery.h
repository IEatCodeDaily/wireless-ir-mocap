#pragma once
#include <stdbool.h>
#include <stdint.h>
enum { REC_COMMAND=1, REC_MODE=2, REC_CAMERA_STREAM=3, REC_TEST=4, REC_LIVE_STALL=5, REC_CONTROL_PROBE=6 };
void recovery_init(void);
uint32_t recovery_begin(uint32_t kind, uint32_t timeout_ms);
void recovery_progress(uint32_t token);
void recovery_end(uint32_t token);
uint32_t recovery_count(void);
uint32_t recovery_last_fault(void);
bool recovery_safe_boot(void);
int recovery_command(int argc, char **argv);
