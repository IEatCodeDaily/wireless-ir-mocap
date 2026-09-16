"""Read-only CH343 UART logger. Does not flash, send commands or stop Studio."""
import argparse,json,time
from pathlib import Path
import serial
from serial.tools import list_ports
p=argparse.ArgumentParser();p.add_argument('--seconds',type=float,default=300);a=p.parse_args()
root=Path('test-output/uart-recovery').resolve();root.mkdir(parents=True,exist_ok=True)
opened={};deadline=time.monotonic()+a.seconds
try:
    while time.monotonic()<deadline and not (root/'STOP').exists():
        ports={p.device:p for p in list_ports.comports() if p.vid==0x1a86}
        for name,p in ports.items():
            if name in opened:continue
            try:
                uart=serial.Serial(port=None,baudrate=115200,timeout=.05);uart.dtr=False;uart.rts=False;uart.port=name;uart.open()
                stem=f'{time.time_ns()}-{name}'
                log=(root/f'{stem}.log').open('ab');opened[name]=(uart,log)
                (root/f'{stem}.json').write_text(json.dumps(dict(port=name,serial=p.serial_number,description=p.description),indent=2))
                print('LOGGING',name,root/f'{stem}.log',flush=True)
            except Exception as e:print('OPEN ERROR',name,str(e),flush=True)
        for name,(uart,log) in list(opened.items()):
            try:
                data=uart.read(max(1,uart.in_waiting))
                if data:log.write(data);log.flush()
                if name not in ports:raise RuntimeError('Disconnected')
            except Exception:
                uart.close();log.close();del opened[name]
        time.sleep(.3)
finally:
    for uart,log in opened.values():uart.close();log.close()
    print('UART logger stopped',flush=True)
