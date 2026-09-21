"""Web UI for camtest: live camera feed plus the sensor knobs.

Video comes from the UVC device (fast, no 115200-baud bottleneck); the knobs
go over the CDC console on the same OTG cable. MJPEG over multipart is used
rather than a video library because <img src> renders it natively.

  py -3.11 tools/webui.py               # auto-detect port and camera
  py -3.11 tools/webui.py COM17 0 8080

Then open http://127.0.0.1:8080
"""
import json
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

# The console is a single shared resource: two HTTP requests writing commands
# at once would interleave bytes and corrupt both. One lock, held per command.
# ponytail: global lock - fine for one operator; split per-command if the UI
# ever needs concurrent long-running operations.
console_lock = threading.Lock()
ser = None

# The camera can only be opened by one reader, so the capture lives in a
# background thread and HTTP handlers just copy the newest frame.
frame_lock = threading.Lock()
latest_jpeg = None
capture_error = None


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


def find_hwid(port):
    """USB hardware id for a COM port, or None. Used to tell the board's own
    CDC (VID 303A) from a UART bridge, which need different handling."""
    import serial.tools.list_ports as lp
    for p in lp.comports():
        if p.device == port:
            return p.hwid
    return None


def find_camera_index(max_index=4):
    """Indices that actually deliver a frame."""
    for index in range(max_index):
        cap = cv2.VideoCapture(index, cv2.CAP_DSHOW)
        if not cap.isOpened():
            continue
        ok, frame = cap.read()
        cap.release()
        if ok and frame is not None:
            yield index


def identify_camera(ser, max_index=4):
    """Find the ESP32's video index by making it change, then watching.

    PnP enumeration order is NOT DirectShow's order, so mapping names to
    indices by position silently puts the laptop webcam on screen while the
    knobs drive a camera nobody is watching. Verified on this rig: PnP listed
    'UVC CAM1' first, but DirectShow served it at index 2.

    The console is the only ground truth available - only the ESP32 obeys it.
    Slam gain and exposure between extremes and whichever stream moves is the
    board. Costs ~7 s per index at startup, once.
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
    # any plausible drift. Measured on this rig: webcam 2.8, ESP32 216.
    MIN_DELTA = 25.0

    best = (None, 0.0)
    for index in find_camera_index(max_index):
        cap = cv2.VideoCapture(index, cv2.CAP_DSHOW)
        if not cap.isOpened():
            continue
        send(ser, "cam gain 0", 1.0)
        send(ser, "cam exposure 40", 1.8)
        dark = mean_luma(cap)

        send(ser, "cam gain 30", 1.0)
        send(ser, "cam exposure 1200", 1.8)
        bright = mean_luma(cap)
        cap.release()

        if dark is None or bright is None:
            continue
        delta = abs(bright - dark)
        print(f"camera: index {index} delta {delta:.1f} "
              f"({dark:.1f} -> {bright:.1f})")
        if delta > best[1]:
            best = (index, delta)

    send(ser, "cam gain auto", 1.0)
    send(ser, "cam exposure auto", 1.0)

    if best[0] is not None and best[1] >= MIN_DELTA:
        print(f"camera: index {best[0]} is the ESP32 (delta {best[1]:.1f})")
        return best[0]
    return None


def capture_loop(index):
    global latest_jpeg, capture_error
    cap = cv2.VideoCapture(index, cv2.CAP_DSHOW)
    if not cap.isOpened():
        capture_error = f"could not open camera index {index}"
        return
    capture_error = None
    while True:
        ok, frame = cap.read()
        if not ok or frame is None:
            time.sleep(0.05)
            continue
        ok, buf = cv2.imencode(".jpg", frame)
        if ok:
            with frame_lock:
                latest_jpeg = buf.tobytes()


def console(cmd, settle=1.0):
    if ser is None:
        return "no console port"
    with console_lock:
        return send(ser, cmd, settle)


PAGE = """<!doctype html>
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
    <img id="feed" src="/stream" width="640" height="480"
         onerror="this.after('stream unavailable')">
  </div>
  <div class="panel">
    <fieldset><legend>settings</legend><pre id="show">loading...</pre></fieldset>

    <fieldset><legend>knobs</legend>
      <label>resolution</label>
      <select id="res" onchange="cmd('cam res '+this.value)">
        <option value="qvga">QVGA 320x240</option>
        <option value="vga" selected>VGA 640x480</option>
        <option value="svga">SVGA 800x600</option>
        <option value="hd">HD 1280x720</option>
      </select>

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
  syncControls(t);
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
    const map = {'320':'qvga','640':'vga','800':'svga','1280':'hd'};
    if (map[fr]) res.value = map[fr];
  }
}
refresh();
setInterval(refresh, 5000);
</script>
"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass                                    # keep the console readable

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
            except OSError:
                # Browser navigated away, reloaded, or closed the tab. Windows
                # raises ConnectionAbortedError (WinError 10053) where Linux
                # raises BrokenPipeError, so catch the shared base rather than
                # naming platform-specific subclasses - a missed one dumps a
                # traceback on every single page reload.
                pass

        elif url.path == "/cmd":
            c = parse_qs(url.query).get("c", [""])[0].strip()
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
    global ser

    port = PORT or find_console_port()
    if port:
        try:
            ser = open_retry(port)
            time.sleep(0.5)
            # DTR/RTS drive the UART cable's auto-reset circuit. On the OTG CDC
            # port they are meaningless, and some stacks treat a DTR drop as
            # "host went away" - so only touch them on a real UART adapter.
            if "303A" not in (find_hwid(port) or "").upper():
                ser.setDTR(False)
                ser.setRTS(False)
            if wait_for_prompt(ser):
                print(f"console: {port}")
            else:
                print(f"console: {port} (no prompt yet)")
        except serial.SerialException as exc:
            print(f"console: FAILED on {port}: {exc}")
    else:
        print("console: no camtest port found")

    index = CAM_INDEX
    if index is None:
        if ser is not None:
            index = identify_camera(ser)
        else:
            print("camera: no console, cannot identify - pass an index argument")
    if index is None:
        print("camera: no stream responded to the knobs - is the OTG cable in?")
    else:
        print(f"camera: index {index}")
        threading.Thread(target=capture_loop, args=(index,), daemon=True).start()

    srv = ThreadingHTTPServer(("127.0.0.1", HTTP_PORT), Handler)
    print(f"\n  http://127.0.0.1:{HTTP_PORT}\n")
    srv.serve_forever()


if __name__ == "__main__":
    main()
