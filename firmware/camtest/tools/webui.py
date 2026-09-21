"""Web UI for camtest: live camera feed plus the sensor knobs.

Video comes from the UVC device (fast, no 115200-baud bottleneck); the knobs
go over the CDC console on the same OTG cable. MJPEG over multipart is used
rather than a video library because <img src> renders it natively.

  py -3.11 tools/webui.py               # auto-detect port and camera
  py -3.11 tools/webui.py COM17 0 8080

Then open http://127.0.0.1:8080
"""
import json
import re
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

import cv2
import serial

from grab_uart import open_retry, send, wait_for_prompt

PORT = sys.argv[1] if len(sys.argv) > 1 else None
CAM_INDEX = int(sys.argv[2]) if len(sys.argv) > 2 else None
HTTP_PORT = int(sys.argv[3]) if len(sys.argv) > 3 else 8080

# How long to wait between reconnect attempts after an unplug. Short enough to
# feel instant when the cable goes back in, long enough not to hammer the USB
# stack while the board is absent.
RETRY_SECS = 2.0

# The console is a single shared resource: two HTTP requests writing commands
# at once would interleave bytes and corrupt both. One lock, held per command.
# ponytail: global lock - fine for one operator; split per-command if the UI
# ever needs concurrent long-running operations.
console_lock = threading.RLock()
ser = None
status = "starting..."

# The camera can only be opened by one reader, so the capture lives in a
# background thread and HTTP handlers just copy the newest frame.
frame_lock = threading.Lock()
latest_jpeg = None

# Set when a resolution change needs the host capture reopened at the new
# geometry. DirectShow negotiates frame size when the device is OPENED, and on
# a UVC device the HOST's choice wins: start_cb in the firmware re-applies
# whatever the host asked for, so changing it over the console alone is
# immediately overwritten. The size has to be requested here.
reopen_requested = threading.Event()
wanted_index = None

# Geometry to request when (re)opening the capture. None = whatever the device
# offers by default.
wanted_size = None
size_lock = threading.Lock()

# Console name -> (width, height) for the resolutions the firmware accepts.
# Must match the sizes the UVC descriptors advertise (see sdkconfig.defaults);
# anything else silently falls back to the nearest advertised size.
RESOLUTIONS = {
    "qvga": (320, 240),
    "vga": (640, 480),
    "hd": (1280, 720),
    "fhd": (1920, 1080),
}


def find_console_port():
    """The camtest CDC port. PID 801E is the app; a CH343 is the UART cable."""
    import serial.tools.list_ports as lp
    for p in lp.comports():
        if "303A:801E" in p.hwid.upper():
            return p.device
    for p in lp.comports():
        if "1A86:55D3" in p.hwid.upper():
            return p.device
    return None


def device_present():
    """Is the camtest board on the USB bus?

    The authoritative disconnect signal. DirectShow keeps replaying a stale
    frame long after an unplug, but the serial port vanishes immediately, and
    both live on the same physical device.
    """
    import serial.tools.list_ports as lp
    for p in lp.comports():
        h = p.hwid.upper()
        if "303A:801E" in h or "1A86:55D3" in h:
            return True
    return False


def find_hwid(port):
    """USB hardware id for a COM port, or None. Used to tell the board's own
    CDC (VID 303A) from a UART bridge, which need different handling."""
    import serial.tools.list_ports as lp
    for p in lp.comports():
        if p.device == port:
            return p.hwid
    return None


def identify_camera(ser, max_index=4):
    """Find the ESP32's video index by making it change, then watching.

    PnP enumeration order is NOT DirectShow's order, so mapping names to
    indices by position silently puts the laptop webcam on screen while the
    knobs drive a camera nobody is watching. Verified on this rig: PnP listed
    'UVC CAM1' first, but DirectShow served it at index 2. Indices also shuffle
    across a replug, so this has to be redone on every reattach rather than
    remembered.

    The console is the only ground truth available - only the ESP32 obeys it.
    All candidates are opened at once and swept with a single pair of console
    commands, so a reattach costs ~6 s total rather than ~7 s per index.
    """
    def mean_luma(cap, discard=8):
        for _ in range(discard):
            cap.read()
        ok, frame = cap.read()
        if not ok or frame is None:
            return None
        return cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY).mean()

    # A webcam's own auto-exposure drifts a few counts between reads, which is
    # enough to look like a response. The ESP32 swinging gain 0->30 and
    # exposure 40->1200 moves luma by ~200, so demand a change far larger than
    # any plausible drift. Measured on this rig: webcam 5.6, ESP32 234.
    MIN_DELTA = 25.0

    caps = {}
    for index in range(max_index):
        cap = cv2.VideoCapture(index, cv2.CAP_DSHOW)
        if not cap.isOpened():
            cap.release()
            continue
        ok, frame = cap.read()
        if ok and frame is not None:
            caps[index] = cap
        else:
            cap.release()

    if not caps:
        return None

    try:
        send(ser, "cam gain 0", 1.0)
        send(ser, "cam exposure 40", 1.8)
        dark = {i: mean_luma(c) for i, c in caps.items()}

        send(ser, "cam gain 30", 1.0)
        send(ser, "cam exposure 1200", 1.8)
        bright = {i: mean_luma(c) for i, c in caps.items()}
    finally:
        for c in caps.values():
            c.release()
        send(ser, "cam gain auto", 1.0)
        send(ser, "cam exposure auto", 1.0)

    best = (None, 0.0)
    for i in caps:
        if dark.get(i) is None or bright.get(i) is None:
            continue
        delta = abs(bright[i] - dark[i])
        print(f"camera: index {i} delta {delta:.1f} "
              f"({dark[i]:.1f} -> {bright[i]:.1f})")
        if delta > best[1]:
            best = (i, delta)

    if best[0] is not None and best[1] >= MIN_DELTA:
        print(f"camera: index {best[0]} is the ESP32 (delta {best[1]:.1f})")
        return best[0]
    return None


def open_capture(index):
    """Open the capture at the requested geometry, or None.

    The frame size MUST be set before the first read: DirectShow negotiates it
    at open time and a UVC device's firmware follows the host, so asking later
    has no effect on either side. The firmware's start_cb then reconfigures the
    sensor to match, which takes a moment - so discard frames until the decoded
    geometry agrees with the request instead of handing back one stale frame.
    """
    cap = cv2.VideoCapture(index, cv2.CAP_DSHOW)
    if not cap.isOpened():
        cap.release()
        return None

    with size_lock:
        size = wanted_size
    if size:
        cap.set(cv2.CAP_PROP_FRAME_WIDTH, size[0])
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, size[1])

    ok, frame = cap.read()
    if not ok or frame is None:
        cap.release()
        return None
    if size:
        h, w = frame.shape[:2]
        deadline = time.time() + 6.0
        while (w, h) != tuple(size) and time.time() < deadline:
            ok, frame = cap.read()
            if not ok or frame is None:
                cap.release()
                return None
            h, w = frame.shape[:2]
        if (w, h) != tuple(size):
            print(f"camera: asked for {size[0]}x{size[1]}, "
                  f"device stayed at {w}x{h}")
        else:
            print(f"camera: streaming at {w}x{h}")
    return cap


def open_console(port=None):
    """Open the camtest console, returning (serial, port) or (None, None)."""
    port = port or find_console_port()
    if not port:
        return None, None
    try:
        s = open_retry(port, attempts=2, delay=1.0)
    except serial.SerialException:
        return None, None
    time.sleep(0.5)
    # DTR/RTS drive the UART cable's auto-reset circuit. On the OTG CDC port
    # they are meaningless, and some stacks treat a DTR drop as "host went
    # away" - so only touch them on a real UART adapter.
    if "303A" not in (find_hwid(port) or "").upper():
        try:
            s.setDTR(False)
            s.setRTS(False)
        except OSError:
            pass
    if not wait_for_prompt(s):
        s.close()
        return None, None
    return s, port


def supervisor():
    """Own the console and the camera, and rebuild both after a replug.

    A single thread holds both because they are one physical device: the video
    index can only be identified by driving the console, so reconnecting them
    independently would race. The whole cycle is torn down and redone on any
    failure, which is simpler than tracking which half died and cannot leave a
    half-open capture behind.
    """
    global ser, latest_jpeg, status, wanted_index
    cap = None
    while True:
        try:
            if not device_present():
                status = "waiting for camtest (not on the USB bus)"
                if cap is not None:
                    cap.release()
                    cap = None
                close_console()
                with frame_lock:
                    latest_jpeg = None
                time.sleep(RETRY_SECS)
                continue

            if ser is None:
                s, port = open_console(PORT)
                if s is None:
                    status = "waiting for camtest (no console port)"
                    time.sleep(RETRY_SECS)
                    continue
                with console_lock:
                    ser = s
                print(f"console: {port}")

            if cap is None:
                index = wanted_index if wanted_index is not None else CAM_INDEX
                if index is None:
                    status = "identifying camera..."
                    with console_lock:
                        index = identify_camera(ser)
                if index is None:
                    status = "no video stream responded to the knobs"
                    time.sleep(RETRY_SECS)
                    # The console may be stale too (board replugged mid-probe),
                    # so drop it and rebuild everything next pass.
                    close_console()
                    continue
                cap = open_capture(index)
                if cap is None:
                    time.sleep(RETRY_SECS)
                    continue
                print(f"camera: index {index}")
                wanted_index = index
                status = f"connected (camera index {index})"

            # Steady state: pump frames until the device stops delivering.
            #
            # DirectShow does NOT report an unplug: measured on this rig, after
            # the device left the bus read() kept returning ok=True for 40+
            # seconds (174 successes, 2 failures), handing back the same stale
            # frame. So an empty-read counter never fires. Two things DO change:
            # the COM port disappears, and each read starts taking ~1 s instead
            # of ~40 ms. Watch both.
            #
            # Slow reads alone are NOT sufficient evidence: a freshly opened
            # capture, and HD frames in particular, legitimately take a while.
            # So a stall only counts when the port has also gone, or when reads
            # stay slow for several seconds in a row.
            misses = 0
            last_port_check = 0.0
            slow_since = None
            while True:
                t_read = time.time()
                ok, frame = cap.read()
                slow = (time.time() - t_read) > 0.5

                if ok and frame is not None:
                    misses = 0
                    if slow:
                        if slow_since is None:
                            slow_since = time.time()
                    else:
                        slow_since = None
                    ok_enc, buf = cv2.imencode(".jpg", frame)
                    if ok_enc:
                        with frame_lock:
                            latest_jpeg = buf.tobytes()
                else:
                    misses += 1
                    time.sleep(0.05)
                    if misses >= 40:
                        print("camera: no frames")
                        break

                # A device that has left the bus reads slowly forever; a busy
                # one recovers. Ten seconds separates the two.
                if slow_since is not None and time.time() - slow_since > 10.0:
                    print("camera: stream stalled")
                    break

                # Cheap authoritative check: if the board's serial port is
                # gone, the video device is gone too, whatever read() claims.
                now = time.time()
                if now - last_port_check > 1.0:
                    last_port_check = now
                    if not device_present():
                        print("camera: device left the bus")
                        break

                if reopen_requested.is_set():
                    reopen_requested.clear()
                    print("camera: reopening for a new resolution")
                    break

            gone = not device_present()
            status = ("camera disconnected, rescanning..." if gone
                      else "applying new resolution...")
            cap.release()
            cap = None
            with frame_lock:
                latest_jpeg = None
            # Only drop the console on a real disconnect. A resolution change
            # must keep it: reopening costs seconds and would strand the knobs
            # for no reason.
            if gone:
                close_console()
                wanted_index = None
                # Windows needs a moment to tear the old device down before
                # the replugged one can be opened cleanly.
                time.sleep(RETRY_SECS)

        except OSError as exc:
            # Unplug surfaces as an OSError from either the capture or the
            # serial port; treat both the same and rebuild from scratch.
            print(f"supervisor: {exc}; reconnecting...")
            status = f"disconnected ({exc}), rescanning..."
            if cap is not None:
                cap.release()
                cap = None
            with frame_lock:
                latest_jpeg = None
            close_console()
            time.sleep(RETRY_SECS)


def _close_locked():
    """Close the console. Caller must hold console_lock (it is reentrant)."""
    global ser
    if ser is not None:
        try:
            ser.close()
        except OSError:
            pass
        ser = None


def close_console():
    with console_lock:
        _close_locked()


def console(cmd, settle=1.0):
    with console_lock:
        if ser is None:
            return "(camtest not connected)"
        try:
            return send(ser, cmd, settle)
        except OSError as exc:
            # The handle is dead (device unplugged). Close it here so the very
            # next command does not hit the same corpse: the supervisor will
            # reopen, but it can be mid-probe for tens of seconds and every
            # request until then would otherwise fail the same way.
            _close_locked()
            return f"(console error: {exc})"


PAGE = r"""<!doctype html>
<meta charset="utf-8">
<title>camtest</title>
<style>
 body{background:#111;color:#ddd;font:14px system-ui,sans-serif;margin:0;padding:16px}
 .wrap{display:flex;gap:16px;flex-wrap:wrap}
 img{background:#000;border:1px solid #333;max-width:100%}
 .panel{min-width:280px}
 fieldset{border:1px solid #333;margin:0 0 12px}
 label{display:block;margin:6px 0 2px;color:#9ab}
 input,select,button{background:#222;color:#ddd;border:1px solid #444;
   padding:6px;width:100%;box-sizing:border-box;font:inherit}
 button{cursor:pointer;margin-top:8px}
 button:hover{background:#2c2c2c}
 pre{background:#000;border:1px solid #333;padding:8px;white-space:pre-wrap;
   max-height:260px;overflow:auto;margin:0}
 .row{display:flex;gap:8px;align-items:center}
 .row input[type=range]{flex:1}
 .val{width:4em;text-align:right;color:#8c8}
</style>
<div class="wrap">
  <div>
    <div id="conn" style="padding:6px 8px;margin-bottom:8px;border:1px solid #333">
      connecting...
    </div>
    <img id="feed" src="/stream" width="640" height="480">
  </div>
  <div class="panel">
    <fieldset><legend>settings</legend><pre id="show">loading...</pre></fieldset>

    <fieldset><legend>knobs</legend>
      <label>resolution</label>
      <select id="res" onchange="cmd('cam res '+this.value)">
        <option value="qvga">QVGA 320x240</option>
        <option value="vga" selected>VGA 640x480</option>
        <option value="fhd">FHD 1920x1080</option>
        <option value="hd">HD 1280x720</option>
      </select>
      <div id="actual" style="color:#8c8;margin-top:4px"></div>

      <label>JPEG quality (lower = better)</label>
      <div class="row">
        <input type="range" id="qs" min="0" max="63" value="12"
               oninput="qv.textContent=this.value">
        <span class="val" id="qv">12</span>
      </div>
      <button onclick="cmd('cam quality '+qs.value)">set quality</button>

      <label>exposure (rows)</label>
      <div class="row">
        <input type="range" id="es" min="0" max="1600" value="300"
               oninput="ev.textContent=this.value">
        <span class="val" id="ev">300</span>
      </div>
      <button onclick="cmd('cam exposure '+es.value)">set exposure</button>
      <button onclick="cmd('cam exposure auto')">exposure auto</button>

      <label>gain</label>
      <div class="row">
        <input type="range" id="gs" min="0" max="30" value="10"
               oninput="gv.textContent=this.value">
        <span class="val" id="gv">10</span>
      </div>
      <button onclick="cmd('cam gain '+gs.value)">set gain</button>
      <button onclick="cmd('cam gain auto')">gain auto</button>

      <label>white balance</label>
      <select id="wb" onchange="cmd('cam wb '+this.value)">
        <option value="auto">auto (AWB)</option>
        <option value="0">0 sunny</option>
        <option value="1">1 cloudy</option>
        <option value="2">2 office</option>
        <option value="3">3 home</option>
        <option value="4">4 -</option>
      </select>
    </fieldset>

    <fieldset><legend>console</legend>
      <input id="raw" placeholder="cam stats" onkeydown="if(event.key=='Enter')cmd(raw.value)">
      <button onclick="cmd(raw.value)">send</button>
      <pre id="out"></pre>
    </fieldset>
  </div>
</div>
<script>
async function cmd(c){
  out.textContent = '> ' + c + '\\n';
  const r = await fetch('/cmd?c=' + encodeURIComponent(c));
  const j = await r.json();
  out.textContent += j.output;
  refresh();
}
async function refresh(){
  const r = await fetch('/cmd?c=' + encodeURIComponent('cam show'));
  const t = (await r.json()).output;
  show.textContent = t;
  // Only sync from a real readback: a disconnect reply has no sensor lines,
  // and parsing it would silently reset every control to its default.
  if (t.includes('sensor:')) syncControls(t);
}
// Drive the controls FROM the sensor readback. A slider parked at its default
// while the sensor sits elsewhere silently misreports the rig's state, which
// is the exact failure this tool exists to catch.
function syncControls(t){
  const m = (re) => { const x = t.match(re); return x ? x[1] : null; };

  const q = m(/quality:\s+(\d+)/);
  if (q !== null && document.activeElement !== qs) { qs.value = q; qv.textContent = q; }

  const ex = m(/exposure:\s+(\d+) rows/);
  if (ex !== null && document.activeElement !== es) { es.value = ex; ev.textContent = ex; }
  else if (/exposure: auto/.test(t)) ev.textContent = 'auto';

  const g = m(/gain:\s+(\d+)/);
  if (g !== null && document.activeElement !== gs) { gs.value = g; gv.textContent = g; }
  else if (/gain:\s+auto/.test(t)) gv.textContent = 'auto';

  const wbm = m(/wb:\s+mode (\d+)/);
  wb.value = wbm !== null ? wbm : 'auto';

  const fr = m(/frame:\s+(\d+)x/);
  if (fr !== null) {
    const map = {'320':'qvga','640':'vga','1280':'hd','1920':'fhd'};
    if (map[fr]) res.value = map[fr];
  }
}
refresh();
setInterval(refresh, 5000);

// Poll connection state separately and faster than the settings dump, so an
// unplug shows up in about a second instead of looking like a frozen frame.
let wasLive = null;
async function poll(){
  try {
    const j = await (await fetch('/status')).json();
    conn.textContent = j.status;
    conn.style.color = j.live ? '#8c8' : '#c88';
    // The <img> keeps the old multipart stream, which stays open across a
    // replug but carries no new frames, so force a fresh one once video
    // returns. Without this the feed stays frozen after reconnect.
    if (j.live && wasLive === false) {
      feed.src = '/stream?t=' + Date.now();
      refresh();
    }
    wasLive = j.live;
    // Report the geometry the host is ACTUALLY receiving, not what was asked
    // for: a resolution can be accepted by the sensor and still not reach the
    // host, which is exactly how the 720p failure presented.
    if (j.live && feed.naturalWidth) {
      const want = res.options[res.selectedIndex].text.match(/(\d+)x(\d+)/);
      const got = feed.naturalWidth + 'x' + feed.naturalHeight;
      const match = want && want[0] === got;
      actual.textContent = 'stream: ' + got + (match ? '' : '  (requested ' + (want ? want[0] : '?') + ')');
      actual.style.color = match ? '#8c8' : '#cc8';
    } else {
      actual.textContent = '';
    }
  } catch (e) {
    conn.textContent = 'web server unreachable';
    conn.style.color = '#c88';
  }
}
poll();
setInterval(poll, 1000);
</script>
"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass                                    # keep the console readable

    def handle_one_request(self):
        """Swallow client-side disconnects for EVERY route.

        A browser that closes a tab or navigates away aborts whatever request
        was in flight, and on Windows that surfaces as ConnectionAbortedError
        (WinError 10053) from the socket write. Handling it per-route means the
        next endpoint added forgets it, so catch it once here.
        """
        try:
            super().handle_one_request()
        except OSError:
            self.close_connection = True

    def do_GET(self):
        url = urlparse(self.path)

        if url.path == "/":
            body = PAGE.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        elif url.path == "/stream":
            self.send_response(200)
            self.send_header("Content-Type",
                             "multipart/x-mixed-replace; boundary=frame")
            self.end_headers()
            try:
                while True:
                    with frame_lock:
                        jpeg = latest_jpeg
                    if jpeg:
                        self.wfile.write(b"--frame\r\n")
                        self.wfile.write(b"Content-Type: image/jpeg\r\n")
                        self.wfile.write(
                            f"Content-Length: {len(jpeg)}\r\n\r\n".encode())
                        self.wfile.write(jpeg)
                        self.wfile.write(b"\r\n")
                        time.sleep(1 / 30)
                    else:
                        # Device unplugged. Hold the connection open rather
                        # than ending the response: the browser would show a
                        # broken image and never retry, so a replug would look
                        # like a dead UI until a manual reload.
                        time.sleep(0.25)
            except OSError:
                # Browser navigated away, reloaded, or closed the tab. Windows
                # raises ConnectionAbortedError (WinError 10053) where Linux
                # raises BrokenPipeError, so catch the shared base rather than
                # naming platform-specific subclasses - a missed one dumps a
                # traceback on every single page reload.
                pass

        elif url.path == "/status":
            with frame_lock:
                live = latest_jpeg is not None
            body = json.dumps({"status": status, "live": live}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        elif url.path == "/cmd":
            c = parse_qs(url.query).get("c", [""])[0].strip()

            # Resolution is a HOST-side change on a UVC device: the firmware's
            # start_cb adopts whatever the host negotiates, so sending
            # `cam res` to the console would only be overwritten on the next
            # open. Record the size and reopen instead.
            m = re.fullmatch(r"cam res (\w+)", c)
            if m:
                name = m.group(1)
                if name not in RESOLUTIONS:
                    output = (f"unknown resolution '{name}'; "
                              f"try {'|'.join(RESOLUTIONS)}")
                else:
                    global wanted_size
                    with size_lock:
                        wanted_size = RESOLUTIONS[name]
                    reopen_requested.set()
                    output = (f"requesting {RESOLUTIONS[name][0]}x"
                              f"{RESOLUTIONS[name][1]} from the device...")
            else:
                output = console(c) if c else "(empty command)"

            body = json.dumps({"output": output}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        else:
            self.send_error(404)


def main():
    # The server comes up immediately, before any hardware: the page should
    # load and report what it is waiting for rather than refusing to start
    # because the board happens to be unplugged.
    threading.Thread(target=supervisor, daemon=True).start()

    srv = ThreadingHTTPServer(("127.0.0.1", HTTP_PORT), Handler)
    print(f"\n  http://127.0.0.1:{HTTP_PORT}\n")
    srv.serve_forever()


if __name__ == "__main__":
    main()
