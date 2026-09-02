#!/usr/bin/env node

import {
  acceptSequence,
  computeTrackingWindow,
  trackingWindowPass,
} from "./e2e-metrics.mjs";

// Native-Y8 tracking hardware gate. Discovers current Studio nodes, measures
// firmware frame deltas, and always stops tracking even when an assertion fails.

const base = process.env.STUDIO_URL ?? "http://127.0.0.1:3001";
const sampleSeconds = Number(process.argv[2] ?? 10);
const minimumFps = Number(process.argv[3] ?? 30);
const warmupSeconds = Number(process.env.WARMUP_SECONDS ?? 3);
const requestTimeoutMs = Number(process.env.REQUEST_TIMEOUT_MS ?? 30_000);
const minimumHostFps = Number(process.env.MIN_HOST_FPS ?? minimumFps * 0.8);
const maximumGapRatio = Number(process.env.MAX_WS_GAP_RATIO ?? 0.05);
const minimumDeliveryRatio = Number(process.env.MIN_HOST_DELIVERY_RATIO ?? 0.90);
const maximumDeliveryRatio = Number(process.env.MAX_HOST_DELIVERY_RATIO ?? 1.05);
const minimumCoverageRatio = Number(process.env.MIN_HOST_COVERAGE_RATIO ?? 0.90);
const maximumFirstDelayMs = Number(process.env.MAX_FIRST_DELAY_MS ??
  Math.max(100, 3000 / Math.max(minimumHostFps, 1)));
const maximumFinalAgeMs = Number(process.env.MAX_FINAL_AGE_MS ??
  Math.max(100, 3000 / Math.max(minimumHostFps, 1)));
const expectedNodeIds = (process.env.EXPECTED_NODE_IDS ?? "0,1,2")
  .split(",").map((value) => Number(value.trim())).sort((a, b) => a - b);
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

for (const [name, value] of Object.entries({
  sampleSeconds, minimumFps, warmupSeconds, requestTimeoutMs,
  minimumHostFps, maximumGapRatio, minimumDeliveryRatio,
  maximumDeliveryRatio,
  minimumCoverageRatio, maximumFirstDelayMs, maximumFinalAgeMs,
})) {
  if (!Number.isFinite(value) || value < 0) throw new Error(`invalid ${name}: ${value}`);
}
if (sampleSeconds <= 0 || requestTimeoutMs <= 0) {
  throw new Error("sampleSeconds and REQUEST_TIMEOUT_MS must be greater than zero");
}
for (const [name, value] of Object.entries({
  maximumGapRatio, minimumDeliveryRatio, minimumCoverageRatio,
})) {
  if (value < 0 || value > 1) throw new Error(`${name} must be between 0 and 1`);
}
if (maximumDeliveryRatio < 1 || maximumDeliveryRatio > 2) {
  throw new Error("maximumDeliveryRatio must be between 1 and 2");
}
if (expectedNodeIds.length === 0 || expectedNodeIds.some((id) => !Number.isInteger(id) || id < 0)) {
  throw new Error("EXPECTED_NODE_IDS must be a comma-separated list of non-negative integers");
}

async function checked(path, init) {
  const response = await fetch(`${base}${path}`, {
    ...init,
    signal: init?.signal ?? AbortSignal.timeout(requestTimeoutMs),
  });
  if (!response.ok) throw new Error(`${response.status} ${await response.text()}`);
  return response;
}

async function post(path, body) {
  return checked(path, {
    method: "POST",
    headers: {
      "X-Mocap-Studio": "1",
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

async function discoverNodes() {
  const response = await checked("/api/nodes");
  const nodes = (await response.json())
    .filter((node) => node.online && node.node_id !== null)
    .sort((a, b) => a.node_id - b.node_id);
  if (nodes.length === 0) throw new Error("no online tracking nodes discovered by Studio");
  const actual = nodes.map((node) => node.node_id).sort((a, b) => a - b);
  if (actual.join(",") !== expectedNodeIds.join(",")) {
    throw new Error(`expected node IDs ${expectedNodeIds.join(",")}; discovered ${actual.join(",")}`);
  }
  return nodes;
}

async function command(node, cmd) {
  const response = await post(`/api/nodes/${encodeURIComponent(node.port)}/command`, { cmd });
  return response.text();
}

function parseStats(text) {
  const line = text.split(/\r?\n/).find((entry) => entry.startsWith("track:"));
  if (!line) throw new Error(`missing track stats in reply: ${text.trim()}`);
  const values = Object.fromEntries(
    [...line.matchAll(/([a-z_]+)=([^\s]+)/g)].map((match) => [match[1], match[2]]),
  );
  const number = (key) => {
    const value = Number(values[key]);
    if (!Number.isFinite(value)) throw new Error(`invalid ${key} in: ${line}`);
    return value;
  };
  return {
    running: number("running"),
    measured: number("measured"),
    frames: number("frames"),
    acquired: number("acquired"),
    captureFail: number("capture_fail"),
    detectorOverflow: number("detector_overflow"),
    txDrop: number("tx_drop"),
  };
}

const nodes = await discoverNodes();
let failed = false;
let collecting = false;
let websocketFailed = false;
let websocketLagged = 0;
let sampleStartedAt = 0;
const received = new Map(expectedNodeIds.map((id) => [id, {
  count: 0, firstAt: 0, lastAt: 0, lastSequence: undefined,
  streamIdentity: undefined, restarts: 0,
  gaps: 0, reordered: 0, clockInvalid: 0, invalidBootNonce: 0,
}]));
const wsUrl = new URL("/ws", base);
wsUrl.protocol = wsUrl.protocol === "https:" ? "wss:" : "ws:";
const ws = new WebSocket(wsUrl);
await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("timeout opening Studio WebSocket")), 5_000);
  ws.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
  ws.addEventListener("error", () => { clearTimeout(timer); reject(new Error("Studio WebSocket failed")); }, { once: true });
});
ws.addEventListener("message", (message) => {
  if (!collecting) return;
  let event;
  try { event = JSON.parse(String(message.data)); } catch { return; }
  if (event.event === "ws_lag") {
    websocketLagged += Number(event.payload?.skipped ?? 0);
    websocketFailed = true;
    return;
  }
  if (event.event !== "centroids") return;
  const packet = event.payload;
  const stats = received.get(packet.camera_id);
  if (!stats) return;
  const now = performance.now();
  const streamIdentity = `${packet.source_ip}:${packet.boot_nonce}`;
  if (!Number.isInteger(packet.boot_nonce) || packet.boot_nonce === 0) {
    stats.invalidBootNonce++;
  }
  if (stats.streamIdentity !== streamIdentity) {
    if (stats.streamIdentity !== undefined) stats.restarts++;
    stats.streamIdentity = streamIdentity;
    stats.lastSequence = undefined;
  }
  if (!acceptSequence(stats, packet.sequence)) return;
  stats.firstAt ||= now;
  stats.lastAt = now;
  stats.count++;
  if ((packet.flags & 0x01) === 0) stats.clockInvalid++;
});
ws.addEventListener("close", () => { if (collecting) websocketFailed = true; });
ws.addEventListener("error", () => { if (collecting) websocketFailed = true; });
try {
  await post("/api/tracking/start");
  await delay(warmupSeconds * 1000);
  const before = await Promise.all(nodes.map(async (node) => ({
    node, stats: parseStats(await command(node, "cam stats")),
  })));
  sampleStartedAt = performance.now();
  collecting = true;
  await delay(sampleSeconds * 1000);
  const after = await Promise.all(nodes.map(async (node) => ({
    node, stats: parseStats(await command(node, "cam stats")),
  })));
  const sampleEndedAt = performance.now();
  collecting = false;
  const actualSampleSeconds = (sampleEndedAt - sampleStartedAt) / 1000;

  const results = after.map((sample, index) => {
    const initial = before[index].stats;
    const frames = sample.stats.frames - initial.frames;
    const acquired = sample.stats.acquired - initial.acquired;
    const observedFps = frames / actualSampleSeconds;
    const captureFailures = sample.stats.captureFail - initial.captureFail;
    const detectorOverflows = sample.stats.detectorOverflow - initial.detectorOverflow;
    const transportDrops = sample.stats.txDrop - initial.txDrop;
    const host = received.get(sample.node.node_id);
    const window = computeTrackingWindow(host, frames, sampleStartedAt, sampleEndedAt);
    const { hostFps, gapRatio, deliveryRatio, coverageRatio,
      firstDelayMs, finalAgeMs } = window;
    const windowPass = trackingWindowPass(window, {
      minimumHostFps, maximumGapRatio, minimumDeliveryRatio,
      maximumDeliveryRatio,
      minimumCoverageRatio, maximumFirstDelayMs, maximumFinalAgeMs,
    });
    const pass = sample.stats.running === 1 && observedFps >= minimumFps &&
      captureFailures === 0 && detectorOverflows === 0 && transportDrops === 0 &&
      acquired >= frames && windowPass &&
      host.reordered === 0 && host.restarts === 0 && host.invalidBootNonce === 0 &&
      host.clockInvalid === 0 && !websocketFailed;
    if (!pass) failed = true;
    return {
      node_id: sample.node.node_id,
      route: sample.node.port,
      observed_fps: Number(observedFps.toFixed(2)),
      firmware_lifetime_fps: sample.stats.measured,
      frames, acquired, capture_failures: captureFailures,
      detector_overflows: detectorOverflows,
      transport_drops: transportDrops, pass,
      host_frames: host.count,
      host_fps: Number(hostFps.toFixed(2)),
      host_gap_ratio: Number(gapRatio.toFixed(4)),
      host_delivery_ratio: Number(deliveryRatio.toFixed(4)),
      host_coverage_ratio: Number(coverageRatio.toFixed(4)),
      host_first_delay_ms: Number.isFinite(firstDelayMs) ? Number(firstDelayMs.toFixed(1)) : null,
      host_reordered: host.reordered,
      host_stream_restarts: host.restarts,
      host_invalid_boot_nonce: host.invalidBootNonce,
      host_clock_invalid: host.clockInvalid,
      host_final_age_ms: Number.isFinite(finalAgeMs) ? Number(finalAgeMs.toFixed(1)) : null,
    };
  });
  console.log(JSON.stringify({ requested_sample_seconds: sampleSeconds,
    actual_sample_seconds: Number(actualSampleSeconds.toFixed(3)),
    minimum_fps: minimumFps, websocket_failed: websocketFailed,
    websocket_lagged: websocketLagged, results }, null, 2));
} finally {
  collecting = false;
  ws.close();
  await post("/api/tracking/stop").catch((error) => {
    failed = true;
    console.error(`cleanup failed: ${error.message}`);
  });
}

if (failed) process.exitCode = 1;
