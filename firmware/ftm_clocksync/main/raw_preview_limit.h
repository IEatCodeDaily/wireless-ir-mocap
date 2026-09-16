#pragma once
#include <stdbool.h>
#include <stdint.h>
/* Zero means submit each acquired complete frame; no catch-up burst. */
static inline uint32_t raw_preview_effective_fps(uint32_t fps,bool gray,bool maximum)
{
    if(gray && maximum)return 0;
    if(!fps)fps=30;
    if(fps>120)fps=120;
    if(gray && fps>5)fps=5;
    return fps;
}
