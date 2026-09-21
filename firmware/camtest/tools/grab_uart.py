"""Pull a JPEG off the camtest console over UART and report what is in it.

Works with only the UART cable attached - no OTG host needed. Use this to
validate a sensor, then compare runs after changing a knob.

  py -3.11 tools/grab_uart.py COM8 out.jpg
  py -3.11 tools/grab_uart.py COM8 out.jpg "cam gain 30" "cam exposure 1200"
"""
import base64
import sys
import time

import serial


def open_retry(port, baud=115200, attempts=10, delay=3.0):
    """Windows holds a CH343 handle briefly after the previous process exits,
    so a fresh open hits PermissionError even when nothing owns the port.

    write_timeout matters on the OTG CDC port: if the firmware is not draining
    the endpoint, an untimed write blocks forever and the caller hangs instead
    of reporting a dead console.
    """
    last = None
    for _ in range(attempts):
        try:
            return serial.Serial(port, baud, timeout=1, write_timeout=3)
        except serial.SerialException as exc:
            last = exc
            time.sleep(delay)
    raise last


def wait_for_prompt(ser, timeout=12.0):
    """Wait for the console prompt before issuing commands.

    On the UART, opening the port toggles DTR/RTS, which the CH343 auto-reset
    circuit turns into a board reset; anything sent during the ~1.6 s boot is
    eaten by the bootloader. On the OTG CDC port there is no reset and no boot
    banner, so nothing arrives until we poke it - hence the newline per poll
    rather than a passive read.
    """
    deadline = time.time() + timeout
    text = ""
    while time.time() < deadline:
        text += ser.read(4096).decode("utf-8", "replace")
        if "camtest>" in text:
            time.sleep(0.3)
            ser.reset_input_buffer()
            return True
        ser.write(b"\r\n")
        time.sleep(0.4)
    return False


def send(ser, cmd, settle=1.0):
    ser.reset_input_buffer()
    try:
        ser.write((cmd + "\r\n").encode())
    except serial.SerialTimeoutException:
        # Nothing is draining the CDC endpoint - report it instead of raising
        # into a caller that only wanted command output.
        return "(console write timed out - firmware not reading the port)"
    time.sleep(settle)
    return ser.read(20000).decode("utf-8", "replace")


def grab(ser, timeout=90.0):
    """Pull one frame. The timeout is generous because base64 over 115200 baud
    moves ~11 KB/s, so a VGA frame legitimately takes most of a minute."""
    ser.reset_input_buffer()
    ser.write(b"cam grab\r\n")

    text, deadline = "", time.time() + timeout
    while time.time() < deadline:
        text += ser.read(8192).decode("utf-8", "replace")
        if "-----END JPEG-----" in text:
            break

    if "-----BEGIN JPEG" not in text or "-----END JPEG-----" not in text:
        raise RuntimeError(f"no complete frame in {len(text)} bytes of output")

    head = text.split("-----BEGIN JPEG", 1)[1]
    declared = int(head.split("-----", 1)[0].strip())
    body = head.split("-----", 1)[1].split("-----END JPEG-----", 1)[0]

    data = base64.b64decode("".join(body.split()))
    if len(data) != declared:
        raise RuntimeError(f"length mismatch: declared {declared}, decoded {len(data)}")
    # JPEG SOI/EOI. A truncated UART read decodes fine as base64 but is not a
    # valid image, so check the markers rather than trusting the length alone.
    if data[:2] != b"\xff\xd8" or data[-2:] != b"\xff\xd9":
        raise RuntimeError("decoded bytes are not a complete JPEG")
    return data


def main():
    port = sys.argv[1] if len(sys.argv) > 1 else "COM8"
    out = sys.argv[2] if len(sys.argv) > 2 else "frame.jpg"

    ser = open_retry(port)
    time.sleep(0.5)
    ser.setDTR(False)
    ser.setRTS(False)

    if not wait_for_prompt(ser):
        print("WARNING: never saw a console prompt; is the firmware running?")

    for cmd in sys.argv[3:]:
        print(send(ser, cmd).strip().splitlines()[-1:] or cmd)

    data = grab(ser)
    print(send(ser, "cam show"))
    ser.close()

    with open(out, "wb") as fh:
        fh.write(data)
    print(f"wrote {out} ({len(data)} bytes)")

    try:
        import cv2
        import numpy as np
        img = cv2.imdecode(np.frombuffer(data, np.uint8), cv2.IMREAD_COLOR)
        if img is None:
            print("DECODE FAILED - bytes are not a readable image")
            return
        gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
        h, w = img.shape[:2]
        print(f"{w}x{h}  luma min={gray.min()} max={gray.max()} "
              f"mean={gray.mean():.1f} std={gray.std():.1f}")
        print(f"detail (laplacian var): {cv2.Laplacian(gray, cv2.CV_64F).var():.1f}")
        cv2.imwrite(out.rsplit(".", 1)[0] + ".png", img)
    except ImportError:
        print("(opencv not available; wrote raw jpeg only)")


if __name__ == "__main__":
    main()
