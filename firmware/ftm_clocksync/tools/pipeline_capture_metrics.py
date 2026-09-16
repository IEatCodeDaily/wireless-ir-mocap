"""Parse optional driver diagnostics; controller VSYNC is not physical VSYNC."""
import re

COUNTERS=('vsync_events','eof','event_overflow','started','no_buffer',
          'raw_size_reject','queue_replace','returned')

def parse_counters(text):
    lines=re.findall(r'^capture counters: ([^\r\n]+)',text,re.M)
    if len(lines)!=1: raise ValueError('Expected exactly one capture-counter readback')
    pairs=re.findall(r'(\w+)=(\d+)',lines[0])
    fields=dict(pairs)
    if len(fields)!=len(pairs) or set(fields)!=set(COUNTERS)|{'enabled','time_us'}:
        raise ValueError('Malformed capture-counter fields')
    fields={k:int(v) for k,v in fields.items()}
    if fields['enabled'] not in (0,1) or any(fields[k]>0xffffffff for k in COUNTERS):
        raise ValueError('Capture counter out of range')
    return fields

def counter_rates(before_text,after_text):
    before,after=parse_counters(before_text),parse_counters(after_text)
    if before['enabled']!=1 or after['enabled']!=1:
        raise ValueError('Driver diagnostics must be enabled for both snapshots')
    elapsed=(after['time_us']-before['time_us'])/1e6
    if elapsed<=0: raise ValueError('Capture-counter clock did not advance')
    counts={k:(after[k]-before[k])&0xffffffff for k in COUNTERS}
    return {'snapshot_seconds':elapsed,'counts':counts,
            'rates_per_second':{k:v/elapsed for k,v in counts.items()},
            'limitation':'Controller VSYNC can include driver-generated GPIO-matrix pulses. Counters use a short software lock, not a hardware-edge latch. Snapshot interval differs slightly from the FPS window. Requires unchanged MCU boot.'}
