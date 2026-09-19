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
export type WhiteBalanceMode =
  | "auto" | "sunny" | "cloudy" | "office" | "home" | "off";

export interface PreviewConfig {
  transport: CameraTransport;
  timing: CaptureTiming;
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

/* Measured JPEG sizes at quality 20 on this fleet. */
const BYTES_PER_FRAME: Record<PreviewResolution, number> = {
  qvga: 2900, vga: 9000, hd: 27000, sxga: 45000, fhd: 60000,
};

/* Exposure is in ROWS and the OV5640 requires exposure < VTS. VTS is a
 * property of the capture envelope, not a constant. */
const VTS_BY_RESOLUTION: Record<PreviewResolution, number> = {
  qvga: 500, vga: 984, hd: 744, sxga: 984, fhd: 984,
};

const UDP_BUDGET_BYTES_PER_S = 1_000_000;
const FLEET_NODES = 4;

export function previewMaxFps(settings: PreviewConfig): number {
  if (settings.color === "gray") return 5;
  if (settings.timing === "synchronized") {
    /* The ceiling is the shared UDP budget, not the sensor. Four nodes at
     * HD/15 demand 1.62 MB/s against 1 MB/s; the link then sheds frames from
     * arbitrary nodes, which presents as cameras that "do not work". */
    const perFrame = BYTES_PER_FRAME[settings.resolution] * FLEET_NODES;
    const fits = Math.floor(UDP_BUDGET_BYTES_PER_S / perFrame);
    return Math.max(5, Math.min(120, fits));
  }
  // A requested cap is not a guaranteed sensor or network delivery rate.
  return 120;
}

export function normalizePreviewConfig(settings: PreviewConfig): PreviewConfig {
  const next = { ...settings };
  next.transport = "udp";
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
     * A fixed 256 rows is ~5 ms at QVGA. In a dim room these sensors clip to
     * black rather than degrading gracefully, which looked like two dead
     * cameras. Scale with the envelope and start bright. */
    if (next.exposureLines < 0) {
      next.exposureLines = Math.floor(VTS_BY_RESOLUTION[next.resolution] * 0.8);
    }
    if (next.gain < 0) next.gain = 24;
    if (next.whiteBalance === "auto") next.whiteBalance = "office";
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
