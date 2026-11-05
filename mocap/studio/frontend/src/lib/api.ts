import type { NodeTuning } from "@/components/per-camera-tuning";

// Typed HTTP client for the standalone Rust Studio server. In development,
// Vite proxies /api and /ws; production can use the same-origin paths.

async function responseText(response: Response): Promise<string> {
  const text = await response.text();
  if (!response.ok) throw new Error(text || `request failed (${response.status})`);
  return text;
}

async function getJson<T>(path: string): Promise<T> {
  const response = await fetch(path, { cache: "no-store" });
  if (!response.ok) throw new Error(await response.text() || `request failed (${response.status})`);
  return response.json() as Promise<T>;
}

async function postText(path: string, body?: unknown): Promise<string> {
  /* Send "{}" rather than no body at all. Declaring Content-Type:
   * application/json with an EMPTY body makes Axum's Json extractor try to
   * parse zero bytes, which fails with "EOF while parsing a value at line 1
   * column 0" even where the handler takes Option<Json<T>> - the header says
   * a body is coming, so the extractor commits to reading one. */
  return responseText(await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
    body: JSON.stringify(body ?? {}),
  }));
}

async function postJson<T>(path: string, body?: unknown): Promise<T> {
  const response = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
    body: JSON.stringify(body ?? {}),
  });
  if (!response.ok) throw new Error(await response.text() || `request failed (${response.status})`);
  return response.json() as Promise<T>;
}

/* Robot arm (server: arm_routes.rs). Robot-frame mm unless named _world / world. */
export type V3 = [number, number, number];
export interface ArmConfig {
  follow: { distance_mm: number; max_speed_mm_s: number; max_accel_mm_s2: number; drift_gain: number; stiffness: number; lead_s: number; deadband_mm: number };
  /* Joint envelope above floor_z_mm, off the base rim; joint_limits only tighten the manual's. */
  workspace: { floor_z_mm: number; no_go_r_mm: number; no_go_z_mm: number; joint_limits: [number, number][] };
  speed_pct: number;
  cp_accel_mm_s2: number;
  /* Tracked rigid body on the end effector (Tracking page name). */
  ee_body: string;
  /* IR residual over residual_mm for `frames` ticks, or a controller lost-step (lost_step_deg) = untrusted. */
  trust: { residual_mm: number; frames: number; lost_step_deg: number };
}
/* world = r * robot + t (mm). */
export interface ArmCalibration { r: [V3, V3, V3]; t: V3; tool_offset_mm: V3; rms_mm: number; max_mm: number; points: number; body: string }
export interface ArmStatus {
  connected: string | null;
  sim_ee: boolean;
  /* Finished a Home on this connection; the server refuses motion until then. */
  homed: boolean;
  mode: "idle" | "moving" | "calibrating" | "following";
  pose: { xyz: V3; joints: [number, number, number, number] } | null;
  alarms: { code: number; kind: "limit" | "lost_step" | "other"; name: string }[];
  /* The reported pose is believed; false = moved or lost steps: re-home. */
  trusted: boolean;
  untrusted_why: string | null;
  /* |IR - reported|, mm, last ~10 s; null = body not seen that tick (NaN on the wire). */
  residual_history: (number | null)[];
  /** Control loop rate, Hz (following on a Dobot). */
  loop_hz: number;
  /** Median serial exchange per control cycle, ms. */
  serial_ms: number;
  /** A Home is running. */
  homing?: boolean;
  error: string | null;
  /* The last move was out of reach: this is what was asked, `goal` where it went. */
  clamped_from: V3 | null;
  ee_ir: V3 | null;
  ee_seen: boolean;
  ee_reported_world: V3 | null;
  ee_error_mm: number | null;
  /* Table, shoulder, elbow, wrist, tool: world mm once calibrated, robot frame before. */
  skeleton: V3[] | null;
  candidates: { id: number; position: V3; distance_mm: number | null }[];
  target: V3 | null;
  target_id: number | null;
  target_lost: boolean;
  drift_mm: V3;
  follow: { desired_world: V3; desired_robot: V3; command_robot: V3 | null; distance_mm: number; error_mm: number; clamped: boolean } | null;
  /* Move in flight: robot frame, and in the drawing frame of `skeleton`. */
  goal: V3 | null;
  goal_view: V3 | null;
  calibration: ArmCalibration | null;
  calibration_progress: [number, number, number] | null;
  config: ArmConfig;
}
export interface ArmPort { name: string; vid: number; pid: number; product: string | null; likely_dobot: boolean }

/* Rigid-body constellation, body-frame millimetres (server: tracking::RigidBody). */
export interface RigidBody { name: string; points_mm: [number, number, number][]; enabled: boolean }

const nodePath = (port: string) => `/api/nodes/${encodeURIComponent(port)}`;

export interface NodeState {
  port: string; // COMxx (USB-CDC) or net@<ip>
  usb_serial: string;
  vid: number;
  pid: number;
  description: string;
  role: string; // NODE (current) | INITIATOR (legacy)
  node_id: number | null;
  leader_id: number | null;
  firmware_protocol: number | null;
  is_ftmcs: boolean;
  online: boolean;
  ip_address: string | null;
  connection: string; // "usb" | "wifi" | "both"
  camera_running: boolean;
  sync_valid: boolean;
  drift_ppm: number | null;
  resid_ns_std: number | null;
  resid_ns_max: number | null;
  r2: number | null;
  rtt_med_ns: number | null;
  /** ms since last successful clock-sync round; null on older firmware. */
  sync_age_ms?: number | null;
  /** eFuse MAC, 12 lowercase hex; null on firmware before the status mac field. */
  mac?: string | null;
  last_status_at: number | null;
  last_error: string | null;
}

export interface IntrinsicEntry {
  camera_id: number;
  intrinsic_matrix: number[][];
  distortion_coef: number[];
  rotation: number;
}

export interface CalibrationResult {
  camera_id: number;
  rms: number;
  K: number[][];
  dist: number[];
  n_images: number;
  image_size: [number, number];
  per_image_errors: number[];
  pushed_to_node: boolean;
  saved_to_config: boolean;
}

export interface IntrinsicCalibrationSolution {
  rms: number;
  k: number[][];
  dist: number[];
  image_size: [number, number];
  n_images: number;
  per_image_errors: number[];
  accepted_indices: number[];
  rejected_indices: number[];
  quality: {
    recorded: number;
    detected: number;
    diverse: number;
    coverage_bins: number;
    scale_ratio: number;
    angle_span_deg: number;
    outliers_rejected: number;
  };
  fov_x_deg: number;
  fov_y_deg: number;
  pushed_to_node: boolean;
  verified_on_node: boolean;
}

export interface CameraFrame {
  format: "jpeg" | "gray";
  transport: "usb" | "tcp" | "udp";
  width: number;
  height: number;
  tickUs: number;
  captureUs: number;
  data: Uint8Array;
  streamGeneration: number;
  sourceGeneration: number;
  sourceSequence: number;
  sourceReplaced: number;
  sourceArrivalUs: number;
}

export interface TrackingStatus {
  running: boolean;
  resolution: string;
  phase: "stopped" | "starting" | "running" | "stopping" | "degraded";
  generation: number;
  active_node_ids: number[];
  detect: { pose_hz: number; quorum_yield: number; late_observations: number; rig_ready: boolean };
  last_error: string | null;
  recording: {
    active: boolean;
    path: string | null;
    enqueued: number;
    written: number;
    dropped: number;
    write_errors: number;
  };
}

export type CameraTransport = "auto" | "usb" | "wifi" | "udp";

export interface OperationStatus {
  kind: string;
  phase: "running" | "completed" | "failed" | "cancelled";
  started_unix_ms: number;
  updated_unix_ms: number;
  request: Record<string, unknown>;
  progress: Record<string, unknown>;
  result: unknown | null;
  error: string | null;
}

export interface SyncSweepNodeStats {
  node_id: number;
  frames: number;
  slots_present: number;
  slots_missing: number;
  duplicate_slots: number;
  median_interval_us: number | null;
  p95_interval_us: number | null;
  max_interval_us: number | null;
  measured_fps: number;
  median_bytes: number | null;
  min_bytes: number | null;
  max_bytes: number | null;
  width: number | null;
  height: number | null;
  median_offset_us: number | null;
}

export interface SyncSweepNodeTelemetry {
  node_id: number;
  frames_published: number | null;
  grab_attempts: number | null;
  grab_failures: number | null;
  transport_drops: number | null;
  tx_sent: number | null;
  tx_replaced: number | null;
  stale_rejects: number | null;
  clock_failures: number | null;
  trigger_failures: number | null;
  trigger_slots: number | null;
  invalid_waits: number | null;
  queue_age_max_us: number | null;
  queue_age_samples: number | null;
  admission_skipped_before_copy: number | null;
  admission_replaced: number | null;
  admission_queue_failed: number | null;
  rssi_dbm: number | null;
  txpower_quarter_dbm: number | null;
  psram_free: number | null;
  internal_free: number | null;
  error: string | null;
}

export type SyncSweepStream = "camera" | "tracking";

export interface SyncSweepTrial {
  resolution: string;
  fps: number;
  stream: SyncSweepStream;
  cameras: number;
  camera_ids: number[];
  slots_seen: number;
  slots_all_cameras: number;
  full_slot_yield: number;
  full_slots_per_s: number;
  spread_median_us: number | null;
  spread_p95_us: number | null;
  spread_max_us: number | null;
  median_bytes: number | null;
  measured_s: number;
  nodes: SyncSweepNodeStats[];
  telemetry: SyncSweepNodeTelemetry[];
  verdict: string;
  reason: string;
}

export interface HardwareCheck {
  node_id: number | null;
  port: string | null;
  verdict: "PASS" | "FAIL" | "UNSUPPORTED" | "ERROR";
  runs: number;
  errors: number;
  xor_bits: number;
  temp_c: number | null;
  mac: string | null;
  detail: string;
}

export interface SyncSweepHistoryEntry {
  started_unix_ms: number;
  completed_unix_ms: number;
  rerun_path: string | null;
  request: { resolutions?: string[]; candidates_fps?: number[]; dwell_ms?: number; target_node_ids?: number[]; stream?: SyncSweepStream };
  report: {
    estimator_window_us: number;
    cameras: number[];
    stream: SyncSweepStream;
    trials: SyncSweepTrial[];
    /* PSRAM check per board, before and after the trials; absent in old runs. */
    hardware?: HardwareCheck[];
    profiles: { resolution: string; fps: number; spread_median_us: number | null; full_slot_yield: number; full_slots_per_s: number }[];
  };
}

export interface SavedCalibration {
  intrinsics: {
    file: string;
    record: {
      node_id: number;
      resolution: string;
      source?: string;
      solution: { k: number[][]; dist: number[]; rms?: number; reproj_error?: number; image_size?: [number, number] };
    } | null;
  }[];
  extrinsics: {
    world: string;
    n_images: number;
    extrinsics: { camera_id: number; R: number[][]; t: number[]; reproj_error: number }[];
  } | null;
  extrinsics_solved_unix_ms: number | null;
}

export interface SystemStatus {
  control: { mode: "idle" | "preview" | "sync-sweep" | "tracking" | "full-calibration" | "intrinsic" | "extrinsic"; [key: string]: unknown };
  preview: { session: number; config: { resolution: string; transport: string; target_node_ids: number[]; synchronized: boolean; shutter_mode?: "rolling" | "frex" | null; prefer_jpeg: boolean; capture_fps: number; jpeg_quality: number; exposure_lines: number; gain: number; white_balance: number; brightness: number; contrast: number; saturation: number; sharpness: number } } | null;
  full_calibration: Record<string, unknown> | null;
  tracking: TrackingStatus & { resolution: string };
  intrinsic: { calibration_id: number; key: string; node_id: number; preview_session: number; recorded: number; target_frames: number; phase: string; attempts: number; board_seen_rate: number; coverage: boolean[]; auto_enabled: boolean; last_reject_reason: string | null }[];
  recording: { active: boolean; source: string | null; path: string | null; recorded: number; dropped: number };
  operations: OperationStatus[];
}

async function getCameraFrame(
  port: string,
  session: number,
  signal?: AbortSignal,
  after?: Pick<CameraFrame, "sourceGeneration" | "sourceSequence">,
): Promise<CameraFrame> {
  const query = new URLSearchParams({ session: String(session) });
  if (after) {
    query.set("after_source_generation", String(after.sourceGeneration));
    query.set("after_sequence", String(after.sourceSequence));
  }
  const response = await fetch(`${nodePath(port)}/frame?${query}`, {
    cache: "no-store",
    signal,
  });
  if (!response.ok) {
    throw new Error(await response.text() || `camera request failed (${response.status})`);
  }
  const metadata = (name: string) => {
    const value = response.headers.get(name);
    if (value === null || !/^\d+$/.test(value)) {
      throw new Error(`camera response is missing ${name}`);
    }
    const parsed = Number(value);
    if (!Number.isSafeInteger(parsed)) throw new Error(`invalid ${name}`);
    return parsed;
  };
  const streamGeneration = metadata("x-ftmcs-stream-generation");
  if (streamGeneration !== session) throw new Error("stale camera stream generation");
  const buf = new Uint8Array(
    await response.arrayBuffer(),
  );
  if (buf.length < 26) throw new Error("empty camera frame");
  const marker = buf[0];
  if (![0x54, 0x47, 0x74, 0x67, 0x55, 0x56].includes(marker)) {
    throw new Error(`unknown camera frame marker 0x${marker.toString(16)}`);
  }
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const width = view.getUint32(1, true);
  const height = view.getUint32(5, true);
  const tickUs = Number(view.getBigUint64(9, true));
  const captureUs = Number(view.getBigUint64(17, true));
  if (!width || !height) throw new Error("invalid camera frame dimensions");
  const data = buf.subarray(25);
  const isGray = marker === 0x47 || marker === 0x67 || marker === 0x56;
  const frameTransport = marker === 0x55 || marker === 0x56
    ? "udp"
    : marker === 0x74 || marker === 0x67
      ? "usb"
      : "tcp";
  if (isGray && data.length !== width * height) {
    throw new Error(
      `gray frame length ${data.length} does not match ${width}x${height}`,
    );
  }
  return {
    format: isGray ? "gray" : "jpeg",
    transport: frameTransport,
    width,
    height,
    tickUs,
    captureUs,
    data,
    streamGeneration,
    sourceGeneration: metadata("x-ftmcs-source-generation"),
    sourceSequence: metadata("x-ftmcs-source-sequence"),
    sourceReplaced: metadata("x-ftmcs-source-replaced"),
    sourceArrivalUs: metadata("x-ftmcs-source-arrival-us"),
  };
}

export const api = {
  getNodes: () => getJson<NodeState[]>("/api/nodes"),
  /* Diagnostics the server kept while no drawer was listening. Optional: the
   * live stream still works if this fails, so it resolves to [] instead of
   * throwing. */
  getDiagnostics: () =>
    getJson<
      { direction: "sent" | "reply" | "error"; target: string; text: string; at_ms: number }[]
    >("/api/diagnostics").catch(() => []),
  refreshNodes: async () => {
    const response = await fetch("/api/nodes/refresh", {
      method: "POST",
      headers: { "X-Mocap-Studio": "1" },
    });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<NodeState[]>;
  },
  assignId: (port: string, nodeId: number) =>
    postText(`${nodePath(port)}/id`, { id: nodeId }),
  restartNode: (port: string) => postText(`${nodePath(port)}/restart`),
  rawCommand: (port: string, cmd: string) =>
    postText(`${nodePath(port)}/command`, { cmd }),
  camDetect: (port: string) =>
    postText(`${nodePath(port)}/command`, { cmd: "cam detect" }),
  camOn: (port: string, res = "vga") =>
    postText(`${nodePath(port)}/command`, { cmd: `cam on ${res} gray` }),
  camOff: (port: string) => postText(`${nodePath(port)}/camera/off`),
  identify: (port: string) => postText(`${nodePath(port)}/identify`),
  otaFirmware: async (ip: string, firmware: File, token: string, expectedNodeId?: number | null) => {
    if (!firmware.name.toLowerCase().endsWith(".bin")) {
      throw new Error("select an ESP-IDF application .bin file");
    }
    let previousPartition: string | undefined;
    try {
      const before = await fetch(`http://${ip}:8082/health`, { cache: "no-store" });
      if (before.ok) {
        const health = (await before.json()) as { partition?: string };
        previousPartition = health.partition;
      }
    } catch {
      // A legacy OTA-capable node may not expose the complete health shape.
    }
    let response: Response;
    try {
      response = await fetch(`/api/firmware/ota?ip=${encodeURIComponent(ip)}`, {
        method: "POST",
        headers: {
          "Content-Type": "application/octet-stream",
          "X-OTA-Token": token,
          "X-Mocap-Studio": "1",
        },
        body: firmware,
      });
    } catch {
      throw new Error(
        "could not reach the Studio OTA proxy or the node's Wi-Fi OTA service",
      );
    }
    const responseText = await response.text();
    if (!response.ok) {
      throw new Error(responseText || `OTA upload failed (${response.status})`);
    }
    let message = responseText;
    let expectedBuildId: string | undefined;
    let targetPartition: string | undefined;
    try {
      const accepted = JSON.parse(responseText) as {
        message?: string;
        build_id?: string;
        partition?: string;
      };
      message = accepted.message ?? responseText;
      expectedBuildId = accepted.build_id;
      targetPartition = accepted.partition;
    } catch {
      // Compatibility for the first update from firmware predating build IDs.
    }
    // An accepted upload is not yet a successful update. Wait through the
    // reboot and require the new firmware health endpoint to come back with
    // the same node identity. The firmware itself confirms the rollback slot
    // only after remaining stable for 15 seconds.
    const deadline = Date.now() + 45_000;
    let lastError = "node has not returned";
    while (Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 750));
      try {
        const healthResponse = await fetch(`http://${ip}:8082/health`, {
          method: "GET",
          cache: "no-store",
        });
        if (!healthResponse.ok) {
          lastError = `health check returned ${healthResponse.status}`;
          continue;
        }
        const health = (await healthResponse.json()) as {
          ok?: boolean;
          node_id?: number;
          fw_proto?: number;
          partition?: string;
          build_id?: string;
        };
        if (!health.ok || health.fw_proto !== 1) {
          lastError = "invalid firmware health response";
          continue;
        }
        if (expectedNodeId != null && health.node_id !== expectedNodeId) {
          throw new Error(
            `OTA verification reached node ${health.node_id}, expected node ${expectedNodeId}`,
          );
        }
        if (expectedBuildId && health.build_id !== expectedBuildId) {
          lastError = `node returned build ${health.build_id ?? "unknown"}, expected ${expectedBuildId}`;
          continue;
        }
        if (targetPartition && health.partition !== targetPartition) {
          lastError = `node booted ${health.partition ?? "unknown"}, expected ${targetPartition}`;
          continue;
        }
        if (!targetPartition && previousPartition && health.partition === previousPartition) {
          lastError = `node returned on the previous partition ${previousPartition}`;
          continue;
        }
        await new Promise((resolve) => setTimeout(resolve, 16_000));
        const confirmedResponse = await fetch(`http://${ip}:8082/health`, {
          method: "GET",
          cache: "no-store",
        });
        if (!confirmedResponse.ok) {
          throw new Error(`post-confirmation health check returned ${confirmedResponse.status}`);
        }
        const confirmed = (await confirmedResponse.json()) as {
          ok?: boolean;
          node_id?: number;
          partition?: string;
          build_id?: string;
        };
        if (!confirmed.ok || confirmed.node_id !== health.node_id) {
          throw new Error("node failed the rollback-confirmation health check");
        }
        if (expectedBuildId && confirmed.build_id !== expectedBuildId) {
          throw new Error(`node rolled back to build ${confirmed.build_id ?? "unknown"}`);
        }
        if (targetPartition && confirmed.partition !== targetPartition) {
          throw new Error(`node rolled back to ${confirmed.partition ?? "an unknown partition"}`);
        }
        return `${message}\nVerified node ${confirmed.node_id} on ${confirmed.partition ?? "OTA partition"} after rollback confirmation`;
      } catch (error: unknown) {
        lastError = error instanceof Error ? error.message : String(error);
        if (lastError.startsWith("OTA verification reached")) throw error;
      }
    }
    throw new Error(`upload was accepted, but post-reboot verification failed: ${lastError}`);
  },
  uartFlashFirmware: async (port: string, firmware: File) => {
    if (!firmware.name.toLowerCase().endsWith(".bin")) {
      throw new Error("select an ESP-IDF application .bin file");
    }
    return responseText(await fetch(`/api/firmware/uart?port=${encodeURIComponent(port)}`, {
      method: "POST",
      headers: { "Content-Type": "application/octet-stream", "X-Mocap-Studio": "1" },
      body: firmware,
    }));
  },
  startTracking: (spec?: { target_node_ids?: number[]; resolution?: string; fps?: number; min_area?: number; threshold?: number; min_cameras?: number; two_ray_gate_mm?: number }) =>
    postText("/api/tracking/start", spec),
  stopTracking: () => postText("/api/tracking/stop"),
  /* The knobs of the last start (saved by the server per studio); fields absent before the first. */
  trackingSettings: () => getJson<{ resolution?: string; fps?: number; min_area?: number; threshold?: number; min_cameras?: number; two_ray_gate_mm?: number }>("/api/tracking/settings"),
  /* Live per-camera marker detections. Poll while tracking to answer "is this
   * camera seeing the markers right now"; age_ms distinguishes "detecting
   * nothing" from "node stopped sending". */
  trackingDetections: () =>
    getJson<{
      cameras: {
        node_id: number;
        sequence: number;
        capture_us: number;
        width: number;
        height: number;
        row_period_ns: number;
        markers: [number, number, number, number, number][];
        fps: number;
        marker_count: number;
        age_ms: number;
      }[];
    }>("/api/tracking/detections"),
  trackingStatus: () => getJson<TrackingStatus>("/api/tracking/status"),
  // Tauri returns marker + dimensions + bytes: T=JPEG, G=packed 8-bit Y.
  frame: (
    port: string,
    ip: string,
    session: number,
    preferJpeg = false,
    resolution = "vga",
    transport: CameraTransport = "auto",
    synchronized = false,
    captureFps = 0,
    signal?: AbortSignal,
    after?: Pick<CameraFrame, "sourceGeneration" | "sourceSequence">,
  ) => {
    void ip;
    void preferJpeg;
    void resolution;
    void transport;
    void synchronized;
    void captureFps;
    return getCameraFrame(port, session, signal, after);
  },
  startCameraSession: async (config: {
    target_node_ids?: number[];
    node_tuning?: Record<string, NodeTuning>;
    prefer_jpeg: boolean;
    resolution: string;
    transport: CameraTransport;
    synchronized: boolean;
    /* Only honoured for synchronized capture; omitted leaves the node's
     * current shutter untouched. */
    shutter_mode?: "rolling" | "frex";
    capture_fps: number;
    jpeg_quality: number;
    exposure_lines: number;
    gain: number;
    white_balance: number;
    brightness: number;
    contrast: number;
    saturation: number;
    sharpness: number;
  } = {
    prefer_jpeg: true,
    resolution: "vga",
    transport: "auto",
    synchronized: false,
    capture_fps: 0,
    jpeg_quality: 20,
    exposure_lines: -1,
    gain: -1,
    white_balance: 0,
    brightness: 0,
    contrast: 0,
    saturation: 0,
    sharpness: 0,
  }) => {
    const response = await fetch("/api/camera/configure", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
      body: JSON.stringify(config),
    });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<{ session: number }>;
  },
  stopCameraPreviews: () => postText("/api/camera/stop"),
  /* Sweep exposure x gain on the live tracking stream; keeps each camera's dimmest setting that still sees every marker. */
  autotuneExposure: async () => {
    const response = await fetch("/api/tracking/autotune-exposure", { method: "POST", headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" }, body: "{}" });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<{ chosen: Record<string, [number, number]> }>;
  },
  cameraTuningState: () =>
    getJson<
      {
        node_id: number;
        online: boolean;
        exposure_rows: number | null;
        gain: number | null;
        hts: number | null;
        vts: number | null;
        row_period_ns: number | null;
        exposure_us: number | null;
        max_exposure_rows: number | null;
        error: string | null;
      }[]
    >("/api/camera/tuning-state"),
  /* Per-node sensor tuning. Sent through the same /api/camera/tune endpoint as
   * the fleet-wide controls; absent nodes and absent fields fall back to the
   * global values, so this only overrides what the user actually set. */
  tuneCamerasPerNode: (nodeTuning: Record<string, unknown>, onlyNodes?: number[]) =>
    /* onlyNodes: tune just these nodes' exposure/gain and keep each node's
     * stored quality/WB. Without it the server re-tunes EVERY node and a node
     * absent from node_tuning falls back to the fleet default (auto exposure). */
    postText("/api/camera/tune", onlyNodes ? { node_tuning: nodeTuning, target_node_ids: onlyNodes, keep_other: true } : { node_tuning: nodeTuning }),
  /* Rerun recording. Records what the hub RECEIVES, independent of which
   * preview happens to be on screen. `dropped` is surfaced deliberately:
   * silently losing frames is the failure mode worth showing. */
  startRecording: (source: string, label?: string) =>
    postJson<{ recording: boolean; source: string; path: string }>(
      "/api/recording/start",
      { source, label },
    ),
  stopRecording: () =>
    postJson<{ recording: boolean; path: string | null; recorded: number; dropped: number }>(
      "/api/recording/stop",
      {},
    ),
  recordingStatus: () =>
    getJson<{
      recording: boolean;
      source: string | null;
      path: string | null;
      recorded: number;
      dropped: number;
    }>("/api/recording/status"),
  /* Sensor-only update: applies exposure/gain/white balance to the running
   * stream without restarting the preview session. */
  tuneCameras: async (config: {
    jpeg_quality: number;
    exposure_lines: number;
    gain: number;
    white_balance: number;
    brightness: number;
    contrast: number;
    saturation: number;
    sharpness: number;
    keep_other?: boolean;
    target_node_ids?: number[];
    node_tuning?: Record<string, unknown>;
  }) => {
    const response = await fetch("/api/camera/tune", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
      body: JSON.stringify(config),
    });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<{ session: number }>;
  },
  frameUrl: async (
    port: string,
    ip: string,
    session: number,
    preferJpeg = true,
    resolution = "vga",
    signal?: AbortSignal,
  ) => {
    void ip;
    void preferJpeg;
    void resolution;
    const frame = await getCameraFrame(port, session, signal);
    if (frame.format === "jpeg") {
      const jpeg = frame.data.slice().buffer as ArrayBuffer;
      return URL.createObjectURL(new Blob([jpeg], { type: "image/jpeg" }));
    }
    // Encode native Y8 as an 8-bit BMP without a JPEG round trip. Calibration
    // preview must show the exact luminance geometry used by tracking.
    const stride = (frame.width + 3) & ~3;
    const pixelOffset = 14 + 40 + 256 * 4;
    const bytes = new Uint8Array(pixelOffset + stride * frame.height);
    const view = new DataView(bytes.buffer);
    bytes[0] = 0x42; bytes[1] = 0x4d;
    view.setUint32(2, bytes.length, true);
    view.setUint32(10, pixelOffset, true);
    view.setUint32(14, 40, true);
    view.setInt32(18, frame.width, true);
    view.setInt32(22, frame.height, true);
    view.setUint16(26, 1, true);
    view.setUint16(28, 8, true);
    view.setUint32(34, stride * frame.height, true);
    for (let value = 0; value < 256; value += 1) {
      const offset = 54 + value * 4;
      bytes[offset] = value; bytes[offset + 1] = value; bytes[offset + 2] = value;
    }
    for (let row = 0; row < frame.height; row += 1) {
      const source = row * frame.width;
      const target = pixelOffset + (frame.height - 1 - row) * stride;
      bytes.set(frame.data.subarray(source, source + frame.width), target);
    }
    return URL.createObjectURL(new Blob([bytes], { type: "image/bmp" }));
  },
  operations: () => getJson<OperationStatus[]>("/api/operations"),
  systemStatus: () => getJson<SystemStatus>("/api/system/status"),
  savedCalibration: () => getJson<SavedCalibration>("/api/calibration"),
  rigidBodies: () => getJson<RigidBody[]>("/api/tracking/bodies"),
  saveRigidBodies: async (bodies: RigidBody[]) => JSON.parse(await responseText(await fetch("/api/tracking/bodies", {
    method: "PUT",
    headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
    body: JSON.stringify(bodies),
  }))) as RigidBody[],
  updateFullCalibration: (snapshot: Record<string, unknown>) => postJson<Record<string, unknown>>("/api/full-calibration/status", snapshot),
  startFullCalibration: (request: Record<string, unknown>) => postJson<Record<string, unknown>>("/api/full-calibration/start", request),
  solveFullCalibration: () => postJson<Record<string, unknown>>("/api/full-calibration/solve", {}),
  stopActivity: (kind: string) => postText(`/api/system/activities/${encodeURIComponent(kind)}/stop`),
  startSyncQualification: (request: {
    resolutions: string[];
    dwell_ms: number;
    target_node_ids: number[];
    candidates_fps?: number[];
    stream?: SyncSweepStream;
  }) => postJson<OperationStatus>("/api/camera/sync-sweep", request),
  syncSweepHistory: () => getJson<SyncSweepHistoryEntry[]>("/api/camera/sync-sweep/history"),
  // Below: not yet ported to Rust (phases 2/3). Present so the UI imports
  // resolve; calling them rejects with a clear message.
  setNodeIp: (port: string, ip: string) => {
    void port;
    void ip;
    return Promise.reject(new Error("setNodeIp: handled by Rust auto-discovery"));
  },
  startIntrinsicCalibration: (port: string, opts: {
    cols: number;
    rows: number;
    square_size_mm: number;
    resolution: string;
    transport: "udp" | "usb";
    capture_fps: number;
    target_frames: number;
    hmirror: boolean;
    vflip: boolean;
    jpeg_quality: number;
    exposure_lines: number;
    gain: number;
  }) => postJson<{
    calibration_id: number;
    preview_session: number;
    target_frames: number;
  }>(`${nodePath(port)}/calibration/start`, opts),
  setIntrinsicAuto: (port: string, calibrationId: number, enabled: boolean) => postJson<{ enabled: boolean }>(`${nodePath(port)}/calibration/${calibrationId}/auto`, { enabled }),
  recordIntrinsicFrame: (port: string, calibrationId: number) => postJson<{
    calibration_id: number;
    recorded: number;
    target_frames: number;
    duplicate: boolean;
  }>(`${nodePath(port)}/calibration/${calibrationId}/record`),
  solveIntrinsicCalibration: (port: string, calibrationId: number, pattern: {
    cols: number;
    rows: number;
    square_size_mm: number;
  }) => postJson<IntrinsicCalibrationSolution>(
    `${nodePath(port)}/calibration/${calibrationId}/solve`,
    pattern,
  ),
  cancelIntrinsicCalibration: (port: string, calibrationId: number) =>
    postText(`${nodePath(port)}/calibration/${calibrationId}/cancel`),
  saveIntrinsicCalibration: (port: string, calibrationId: number) =>
    postJson<IntrinsicCalibrationSolution>(
      `${nodePath(port)}/calibration/${calibrationId}/save`,
    ),
  getIntrinsics: () => Promise.resolve([] as IntrinsicEntry[]),
  getExtrinsics: () => Promise.resolve([]),
  /* Live wand bundle solve / world re-base from the tracking centroid stream. */
  solveWand: (body: { markers_mm: [number, number, number][]; seconds?: number; baseline_mm?: number }) =>
    postJson<{ rms_px: number; ticks: number; packets: number; notes: string[]; solution: { extrinsics: { camera_id: number; R: number[][]; t: number[]; reproj_error: number }[] } }>("/api/extrinsics/wand", body),
  zeroWorld: (body: { markers_mm: [number, number, number][]; seconds?: number }) =>
    postJson<{ ticks: number; notes: string[]; solution: { extrinsics: { camera_id: number; R: number[][]; t: number[]; reproj_error: number }[] } }>("/api/extrinsics/zero", body),
  solveExtrinsics: async (payload: {
    target: "checkerboard_magenta" | "checkerboard_ambiguous" | "ir_constellation";
    cols: number;
    rows: number;
    square_size_mm: number;
    constellation_points_mm: [number, number, number][];
    frames: { camera_id: number; jpeg_base64: string }[];
  }) => {
    const response = await fetch("/api/extrinsics/solve", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
      body: JSON.stringify(payload),
    });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<{
      world: string;
      n_images: number;
      extrinsics: {
        camera_id: number;
        R: number[][];
        t: number[];
        reproj_error: number;
      }[];
    }>;
  },
  arm: () => getJson<ArmStatus>("/api/arm"),
  armPorts: () => getJson<ArmPort[]>("/api/arm/ports"),
  armConnect: (driver: "dobot" | "sim", port?: string) => postText("/api/arm/connect", { driver, port }),
  armDisconnect: () => postText("/api/arm/disconnect"),
  armStop: () => postText("/api/arm/stop"),
  armHome: () => postText("/api/arm/home"),
  armClearAlarms: () => postText("/api/arm/clear-alarms"),
  armCalibrate: () => postText("/api/arm/calibrate"),
  armFollow: (enabled: boolean, target_id?: number) => postText("/api/arm/follow", { enabled, target_id }),
  armMove: (xyz: [number, number, number], frame: "robot" | "world" = "robot") => postText("/api/arm/move", { xyz, frame }),
  armConfig: async (config: ArmConfig) => JSON.parse(await responseText(await fetch("/api/arm/config", {
    method: "PUT",
    headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
    body: JSON.stringify(config),
  }))) as ArmConfig,
  detectExtrinsicBlobs: async (frames: { camera_id: number; jpeg_base64: string }[]) => {
    const response = await fetch("/api/extrinsics/detect", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Mocap-Studio": "1" },
      body: JSON.stringify(frames),
    });
    if (!response.ok) throw new Error(await response.text());
    return response.json() as Promise<{ camera_id: number; blobs: [number, number, number][]; error?: string }[]>;
  },
};
