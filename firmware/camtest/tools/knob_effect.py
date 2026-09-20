"""Prove the console knobs actually change the pixels - over UART only.

A knob that reports "ok" but does not move the image is worse than no knob:
it makes a broken sensor look tunable. So set a knob, grab a frame, and
compare measured luma against the opposite setting.

  py -3.11 tools/knob_effect.py COM8
"""
import sys
import time

import cv2
import numpy as np

from grab_uart import grab, open_retry, send, wait_for_prompt

port = sys.argv[1] if len(sys.argv) > 1 else "COM8"

ser = open_retry(port)
time.sleep(0.5)
ser.setDTR(False)
ser.setRTS(False)
if not wait_for_prompt(ser):
    print("no console prompt")
    sys.exit(1)

# QVGA keeps each base64 transfer near 4 KB, so a full sweep finishes in
# about a minute instead of ten.
send(ser, "cam res qvga", settle=2.0)


def luma(tag):
    data = grab(ser)
    img = cv2.imdecode(np.frombuffer(data, np.uint8), cv2.IMREAD_COLOR)
    assert img is not None, f"{tag}: bytes are not a decodable image"
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    cv2.imwrite(rf"C:\tmp\knob_{tag}.png", img)
    m = gray.mean()
    print(f"  {tag}: {len(data)}B  mean luma {m:.2f}  std {gray.std():.2f}")
    return m


print("exposure sweep (gain fixed at 0 so only exposure varies):")
send(ser, "cam gain 0", settle=1.5)
send(ser, "cam exposure 40", settle=2.0)
dark = luma("exp_low")
send(ser, "cam exposure 1200", settle=2.0)
bright = luma("exp_high")

print("gain sweep (exposure fixed so only gain varies):")
send(ser, "cam exposure 300", settle=1.5)
send(ser, "cam gain 0", settle=2.0)
g_low = luma("gain_low")
send(ser, "cam gain 30", settle=2.0)
g_high = luma("gain_high")

print(send(ser, "cam show"))
ser.close()

ok = True
if bright - dark > 1.0:
    print(f"PASS exposure moves the image: {dark:.2f} -> {bright:.2f}")
else:
    print(f"FAIL exposure did not move the image: {dark:.2f} -> {bright:.2f}")
    ok = False

if g_high - g_low > 1.0:
    print(f"PASS gain moves the image: {g_low:.2f} -> {g_high:.2f}")
else:
    print(f"FAIL gain did not move the image: {g_low:.2f} -> {g_high:.2f}")
    ok = False

sys.exit(0 if ok else 1)
