/* Synchronized-preview configuration rules.
 *
 * Extracted from the camera page so the normalization can be tested without
 * mounting the UI. These rules are load-bearing: each one encodes a fault
 * that reached the fleet and looked like broken hardware.
 */
import type { CameraTransport } from "@/lib/api";

export type PreviewResolution = "qvga" | "vga" | "hd" | "sxga" | "fhd";
export type ColorMode = "gray" | "color";
export type CaptureTiming = "unsynchronized" | "synchronized";
/* Synchronized-capture shutter. Rolling is the default: it imaged the IR LED
 * on every node where FREX dropped one, and its intra-frame skew is corrected
 * per marker from row_period_ns. FREX stays selectable for comparison. */
export type ShutterMode = "rolling" | "frex";
export type WhiteBalanceMode =
  | "auto" | "sunny" | "cloudy" | "office" | "home" | "off";

export interface PreviewConfig {
  transport: CameraTransport;
  timing: CaptureTiming;
  shutterMode: ShutterMode;
  color: ColorMode;
  resolution: PreviewResolution;
  fpsCap: number;
  jpegQuality: number;
  exposureLines: number;
  gain: number;
  whiteBalance: WhiteBalanceMode;
  brightness: number;
  contrast: number;
  saturation: number;
  sharpness: number;
}

export const MJPEG_CAPTURE_FPS: Record<PreviewResolution, readonly number[]> = {
  qvga: [120, 100, 90, 60, 50, 30, 25, 20, 15, 10, 5],
  vga: [90, 60, 50, 30, 25, 20, 15, 10, 5],
  hd: [60, 50, 30, 25, 20, 15, 10, 5],
  sxga: [30, 25, 20, 15, 10, 5],
  fhd: [30, 25, 20, 15, 10, 5],
};

/* Exposure is in ROWS and the OV5640 requires exposure < VTS. VTS is a
 * property of the capture envelope, not a constant. */
const VTS_BY_RESOLUTION: Record<PreviewResolution, number> = {
  qvga: 500, vga: 984, hd: 744, sxga: 984, fhd: 984,
};

/* Hard ceiling per resolution: what the sensor/DVP path can present at all.
 *
 * This is NOT a bandwidth guess. The previous rule divided a hardcoded
 * 1 MB/s "UDP budget" by a hardcoded frame size, which computed VGA = 27 and
 * silently overrode any operator choice - including 35, which a four-node
 * sweep then measured at 96% full-slot yield (430/448 slots). A model that
 * contradicts the measurement is worse than no model: the sweep exists to
 * answer this question with evidence, so the UI must not pre-empt it. */
const SENSOR_MAX_FPS: Record<PreviewResolution, number> = {
  qvga: 120, vga: 60, hd: 30, sxga: 20, fhd: 15,
};

export function previewMaxFps(settings: PreviewConfig): number {
  if (settings.color === "gray") return 5;
  if (settings.timing === "synchronized") return SENSOR_MAX_FPS[settings.resolution];
  // A requested cap is not a guaranteed sensor or network delivery rate.
  return 120;
}

export function normalizePreviewConfig(settings: PreviewConfig): PreviewConfig {
  const next = { ...settings };
  /* Honour the requested transport instead of forcing one.
   *
   * This used to hard-assign "udp", which silently discarded a USB selection:
   * the UI offered the choice and the server implemented it, but every config
   * arrived as UDP regardless. USB is the better link when a node is cabled -
   * no Wi-Fi contention, no packet loss, higher sustained bitrate - so it is
   * the preferred default, while UDP stays fully supported because it is the
   * real deployment transport for tracking across untethered nodes.
   *
   * Only fall back when the request is missing or not one we support. */
  /* Wi-Fi UDP is the only transport the Camera page offers (nodes run
   * untethered). A saved "usb" from before that would request USB while the
   * pill showed nothing selected, so anything else lands on UDP. */
  if (next.transport !== "udp") {
    next.transport = "udp";
  }
  /* Guard the persisted value: v8 settings in localStorage predate this
   * field, and an unknown string would be rejected by the server. */
  if (next.shutterMode !== "rolling" && next.shutterMode !== "frex") {
    next.shutterMode = "rolling";
  }
  if (next.color === "gray") next.resolution = "qvga";
  if (next.timing === "synchronized") {
    /* Synchronized capture runs at every resolution the sensor exposes. It
     * was pinned to QVGA while the larger envelopes were unproven, which made
     * synchronized VGA/HD unreachable from the UI even though the firmware
     * supports them - measured since at VGA: 14.9-15.1 fps on all four nodes
     * with every node reaching the hub. Colour stays forced because the
     * synchronized path transports JPEG. */
    next.color = "color";

    /* FREX controls the physical shutter, so automatic exposure/gain/WB loops
     * fight the external trigger and pump brightness. Deterministic starting
     * values, still editable in Sensor tuning.
     *
     * Exposure is a FRACTION OF VTS, and 0.8 was far too hot for the larger
     * envelopes: VGA's VTS is 984, so 0.8 asked for 787 rows - about 80% of
     * the frame period - and delivered a pure white image on this rig, which
     * read as "synchronized VGA does not work". QVGA survived only because
     * its VTS is half as long.
     *
     * 0.25 keeps the same "start bright enough to see something" intent
     * without clipping, and Sensor tuning remains the real control: these
     * sensors want per-scene exposure, not a constant. */
    if (next.exposureLines < 0) {
      next.exposureLines = Math.max(
        32,
        Math.floor(VTS_BY_RESOLUTION[next.resolution] * 0.25),
      );
    }
    if (next.gain < 0) next.gain = 8;
  }
  const maximum = previewMaxFps(next);
  if (next.fpsCap > maximum) next.fpsCap = maximum;
  if (
    next.transport !== "udp" &&
    next.timing === "synchronized" &&
    next.color === "color" &&
    next.fpsCap > 0
  ) {
    next.fpsCap = MJPEG_CAPTURE_FPS[next.resolution].find((fps) => fps <= next.fpsCap) ?? 5;
  }
  return next;
}
