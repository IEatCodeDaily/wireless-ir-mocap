#!/usr/bin/env node

// Duration-based camera transport/resolution gate. Configuration is POST-only;
// frame GETs carry only the immutable preview session. JPEG rows are entropy-
// decoded by one persistent ffmpeg process per node, not merely SOI/EOI checked.

import { spawn } from "node:child_process";
import { appendFile } from "node:fs/promises";

const base = process.env.STUDIO_URL ?? "http://127.0.0.1:3001";
const durationMs = Number(process.env.MATRIX_DURATION_MS ?? 5_000);
const rounds = Number(process.env.MATRIX_ROUNDS ?? 3);
const requestTimeoutMs = Number(process.env.REQUEST_TIMEOUT_MS ?? 30_000);
const ffmpegBin = process.env.FFMPEG_BIN ?? "ffmpeg";
const outputPath = process.env.E2E_OUTPUT;
const expectedNodeIds = (process.env.EXPECTED_NODE_IDS ?? "0,1,2")
  .split(",").map((value) => Number(value.trim())).sort((a, b) => a - b);
const selectedProfiles = (process.env.MATRIX_PROFILES ?? "")
  .split(",").map((value) => value.trim()).filter(Boolean);

if (!Number.isFinite(durationMs) || durationMs < 1_000 ||
    !Number.isInteger(rounds) || rounds < 1 ||
    !Number.isFinite(requestTimeoutMs) || requestTimeoutMs <= 0 ||
    expectedNodeIds.length === 0 ||
    expectedNodeIds.some((id) => !Number.isInteger(id) || id < 0)) {
  throw new Error("valid MATRIX_DURATION_MS, MATRIX_ROUNDS, REQUEST_TIMEOUT_MS, and EXPECTED_NODE_IDS are required");
}

const allRows = [
  ...["qvga", "vga", "hd", "fhd"].map((resolution) => ({
    name: `usb-mjpeg-free-${resolution}`, transport: "usb", resolution,
    jpeg: true, synchronized: false, expectedMarker: "t", expectedReject: resolution === "hd",
  })),
  ...["qvga", "vga", "hd", "fhd"].map((resolution) => ({
    name: `usb-mjpeg-sync-${resolution}`, transport: "usb", resolution,
    jpeg: true, synchronized: true, expectedMarker: "t", expectedReject: resolution === "hd",
  })),
  { name: "usb-y8-qvga", transport: "usb", resolution: "qvga", jpeg: false,
    synchronized: false, expectedMarker: "g", expectedReject: false },
  ...["qvga", "vga", "hd", "fhd"].map((resolution) => ({
    name: `tcp-y8-${resolution}`, transport: "wifi", resolution,
    jpeg: false, synchronized: false, expectedMarker: "G", expectedReject: resolution === "hd",
  })),
  { name: "udp-mjpeg-sync-qvga", transport: "udp", resolution: "qvga", jpeg: true,
    synchronized: true, expectedMarker: "U", expectedReject: false },
];
const rows = selectedProfiles.length
  ? allRows.filter((row) => selectedProfiles.includes(row.name))
  : allRows;
if (rows.length === 0 || (selectedProfiles.length && rows.length !== selectedProfiles.length)) {
  throw new Error(`MATRIX_PROFILES contains an unknown profile; available: ${allRows.map((row) => row.name).join(",")}`);
}

const geometry = {
  qvga: [320, 240], vga: [640, 480], hd: [1280, 720], fhd: [1920, 1080],
};

function timeout(init = {}) {
  return { ...init, signal: init.signal ?? AbortSignal.timeout(requestTimeoutMs) };
}

async function checked(url, init) {
  const response = await fetch(url, timeout(init));
  if (!response.ok) throw new Error(`${response.status} ${await response.text()}`);
  return response;
}

async function post(path, body) {
  return checked(`${base}${path}`, {
    method: "POST",
    headers: {
      "X-Mocap-Studio": "1",
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

async function command(node, cmd) {
  return (await post(`/api/nodes/${encodeURIComponent(node.key)}/command`, { cmd })).text();
}

async function discoverNodes() {
  const discovered = (await (await checked(`${base}/api/nodes`)).json())
    .filter((node) => node.online && node.node_id !== null)
    .sort((a, b) => a.node_id - b.node_id)
    // Bind canary traffic to the stable firmware node ID. A USB descriptor
    // transition can temporarily replace the registry's mutable `net@IP`/COM
    // key even though it is still the same physical node.
    .map((node) => ({ id: node.node_id, key: `id:${node.node_id}` }));
  const nodes = discovered.filter((node) => expectedNodeIds.includes(node.id));
  const actual = nodes.map((node) => node.id);
  if (actual.join(",") !== expectedNodeIds.join(",")) {
    throw new Error(`missing requested node IDs ${expectedNodeIds.join(",")}; discovered ${discovered.map((node) => node.id).join(",")}`);
  }
  return nodes;
}

function percentile(values, fraction) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * fraction))];
}

class JpegDecoder {
  constructor(label) {
    this.frames = 0;
    this.stderr = "";
    this.stdout = "";
    this.child = spawn(ffmpegBin, [
      "-hide_banner", "-loglevel", "warning", "-f", "image2pipe", "-c:v", "mjpeg",
      "-i", "pipe:0", "-fps_mode", "passthrough", "-f", "framehash", "pipe:1",
    ], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
    this.child.stdout.on("data", (chunk) => { this.stdout += chunk.toString(); });
    this.child.stderr.on("data", (chunk) => {
      this.stderr = (this.stderr + chunk.toString()).slice(-65_536);
    });
    this.done = new Promise((resolve, reject) => {
      this.child.once("error", (error) => reject(new Error(`${label}: launch ffmpeg: ${error.message}`)));
      this.child.once("close", (code) => {
        this.frames = this.stdout.split(/\r?\n/)
          .filter((line) => line.trim() && !line.startsWith("#")).length;
        if (code === 0) resolve();
        else reject(new Error(`${label}: ffmpeg exited ${code}: ${this.stderr.trim()}`));
      });
    });
  }

  async write(jpeg) {
    if (!this.child.stdin.write(jpeg)) {
      await new Promise((resolve) => this.child.stdin.once("drain", resolve));
    }
  }

  async finish() {
    this.child.stdin.end();
    await this.done;
    if (this.stderr.trim()) throw new Error(`JPEG decoder warning/error: ${this.stderr.trim()}`);
    return this.frames;
  }
}

async function pull(session, node, row) {
  const started = performance.now();
  const response = await checked(
    `${base}/api/nodes/${encodeURIComponent(node.key)}/frame?session=${session}`,
  );
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length < 26) throw new Error(`node ${node.id}: short frame envelope`);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const [expectedWidth, expectedHeight] = geometry[row.resolution];
  const marker = String.fromCharCode(bytes[0]);
  const width = view.getUint32(1, true);
  const height = view.getUint32(5, true);
  if (marker !== row.expectedMarker || width !== expectedWidth || height !== expectedHeight) {
    throw new Error(`node ${node.id}: expected ${row.expectedMarker}/${expectedWidth}x${expectedHeight}; got ${marker}/${width}x${height}`);
  }
  const header = (name) => {
    const value = response.headers.get(name);
    if (value === null || !/^\d+$/.test(value)) throw new Error(`node ${node.id}: missing ${name}`);
    return BigInt(value);
  };
  const generation = header("x-ftmcs-stream-generation");
  if (generation !== BigInt(session)) throw new Error(`node ${node.id}: stale stream generation ${generation}`);
  return {
    marker, width, height, body: bytes.subarray(25), latencyMs: performance.now() - started,
    sequence: header("x-ftmcs-source-sequence"),
    replaced: header("x-ftmcs-source-replaced"),
    arrivalUs: header("x-ftmcs-source-arrival-us"),
  };
}

function sequenceDelta(current, previous, marker) {
  if (current > previous) return current - previous;
  if (marker === "U" && previous <= 0xffff_ffffn && current <= 0xffff_ffffn) {
    return (1n << 32n) - previous + current;
  }
  throw new Error(`source sequence regressed ${previous} -> ${current}`);
}

function parseStatsLine(text, prefix) {
  const line = text.split(/\r?\n/).find((candidate) => candidate.startsWith(`${prefix}:`));
  if (!line) throw new Error(`missing ${prefix} stats in command reply`);
  const values = {};
  for (const match of line.matchAll(/([a-z_]+)=([^\s]+)/g)) {
    const parts = match[2].split("/").map(Number);
    if (parts.some((value) => !Number.isFinite(value))) continue;
    values[match[1]] = parts.length === 1 ? parts[0] : parts;
  }
  return values;
}

function firmwareDelta(row, beforeText, afterText, elapsedMs) {
  if (row.transport === "usb") {
    const before = parseStatsLine(beforeText, "uvc");
    const after = parseStatsLine(afterText, "uvc");
    const capture = after.capture[0] - before.capture[0];
    const attempts = after.capture[1] - before.capture[1];
    const transferred = after.xfer[0] - before.xfer[0];
    const starts = after.xfer[1] - before.xfer[1];
    return {
      capture_frames: capture, capture_attempts: attempts,
      transfer_frames: transferred, transfer_starts: starts,
      capture_fps: Number((capture * 1000 / elapsedMs).toFixed(3)),
      transfer_fps: Number((transferred * 1000 / elapsedMs).toFixed(3)),
      rejected: after.rejected - before.rejected,
      source_bad: after.source_bad - before.source_bad,
      packet_bad: after.packet_bad - before.packet_bad,
      sensor_tier: after.sensor_tier,
    };
  }
  if (row.transport === "udp" || row.synchronized) {
    const before = parseStatsLine(beforeText, "sync");
    const after = parseStatsLine(afterText, "sync");
    const frames = after.frames - before.frames;
    return {
      capture_frames: frames,
      capture_fps: Number((frames * 1000 / elapsedMs).toFixed(3)),
      grab_attempts: after.grabs - before.grabs,
      grab_failures: after.grab_fail - before.grab_fail,
      stale_rejects: after.stale - before.stale,
      trigger_failures: after.trigger_fail - before.trigger_fail,
      transport_sent: after.tx_sent - before.tx_sent,
      transport_drops: after.tx_drop - before.tx_drop,
      transport_replaced: after.tx_replaced - before.tx_replaced,
    };
  }
  return null;
}

async function collectNode(session, node, row) {
  for (let warmup = 0; warmup < 3; warmup++) await pull(session, node, row);
  const firmwareBefore = await command(node, "cam stats");
  const firmwareStarted = performance.now();
  const decoder = row.jpeg ? new JpegDecoder(`${row.name}/node${node.id}`) : null;
  const measuredStarted = performance.now();
  const deadline = measuredStarted + durationMs;
  const samples = [];
  let gaps = 0n;
  while (performance.now() < deadline) {
    const frame = await pull(session, node, row);
    if (row.jpeg) {
      if (frame.body[0] !== 0xff || frame.body[1] !== 0xd8 ||
          frame.body.at(-2) !== 0xff || frame.body.at(-1) !== 0xd9) {
        throw new Error(`node ${node.id}: malformed JPEG envelope`);
      }
      await decoder.write(frame.body);
    } else if (frame.body.length !== frame.width * frame.height) {
      throw new Error(`node ${node.id}: raw payload ${frame.body.length} != ${frame.width * frame.height}`);
    }
    if (samples.length) {
      const delta = sequenceDelta(frame.sequence, samples.at(-1).sequence, frame.marker);
      if (delta > 1n) gaps += delta - 1n;
    }
    samples.push(frame);
  }
  const firmwareAfter = await command(node, "cam stats");
  const firmwareElapsedMs = performance.now() - firmwareStarted;
  const decoded = decoder ? await decoder.finish() : samples.length;
  const measuredElapsedMs = performance.now() - measuredStarted;
  if (decoded !== samples.length) {
    throw new Error(`node ${node.id}: decoder produced ${decoded}/${samples.length} frames`);
  }
  if (samples.length < 2) throw new Error(`node ${node.id}: fewer than two measured frames`);
  const elapsedUs = samples.at(-1).arrivalUs - samples[0].arrivalUs;
  const sourceFps = elapsedUs > 0n ? Number(BigInt(samples.length - 1) * 1_000_000_000n / elapsedUs) / 1000 : 0;
  const replaced = samples.at(-1).replaced - samples[0].replaced;
  return {
    node: node.id,
    frames: samples.length,
    http_fps: Number((samples.length * 1000 / measuredElapsedMs).toFixed(3)),
    decode_fps: Number((decoded * 1000 / measuredElapsedMs).toFixed(3)),
    host_ingest_fps: Number(sourceFps.toFixed(3)),
    source_gaps: Number(gaps),
    source_replaced: Number(replaced),
    decode_errors: 0,
    firmware: firmwareDelta(row, firmwareBefore, firmwareAfter, firmwareElapsedMs),
    latency_p50_ms: Number(percentile(samples.map((sample) => sample.latencyMs), 0.5).toFixed(3)),
    latency_p95_ms: Number(percentile(samples.map((sample) => sample.latencyMs), 0.95).toFixed(3)),
  };
}

async function emit(record) {
  const line = JSON.stringify(record);
  console.log(line);
  if (outputPath) await appendFile(outputPath, `${line}\n`);
}

function isExpectedProfileRejection(error) {
  return /^400\s/.test(error?.message ?? String(error));
}

const nodes = await discoverNodes();
let failed = false;
for (let round = 1; round <= rounds; round++) {
  for (const row of rows) {
    let record;
    try {
      const configured = await post("/api/camera/configure", {
        target_node_ids: expectedNodeIds,
        prefer_jpeg: row.jpeg,
        resolution: row.resolution,
        transport: row.transport,
        synchronized: row.synchronized,
        capture_fps: 0,
        jpeg_quality: 20,
        exposure_lines: row.synchronized ? 64 : -1,
        gain: row.synchronized ? 8 : -1,
        white_balance: row.synchronized ? 3 : 0,
        brightness: 0,
        contrast: 0,
        saturation: 0,
        sharpness: 0,
      });
      const { session } = await configured.json();
      if (row.expectedReject) {
        const result = await Promise.allSettled(nodes.map((node) => pull(session, node, row)));
        const reasons = result.filter((item) => item.status === "rejected")
          .map((item) => item.reason);
        if (result.some((item) => item.status === "fulfilled") ||
            reasons.some((error) => !isExpectedProfileRejection(error))) {
          failed = true;
          record = { round, profile: row.name, expected_reject: true, pass: false,
            error: "expected a structured HTTP 400 profile rejection from every node" };
        } else {
          record = { round, profile: row.name, expected_reject: true, pass: true };
        }
      } else {
        const results = await Promise.all(nodes.map((node) => collectNode(session, node, row)));
        record = { round, profile: row.name, session, expected_reject: false, nodes: results, pass: true };
      }
    } catch (error) {
      if (row.expectedReject && isExpectedProfileRejection(error)) {
        record = { round, profile: row.name, expected_reject: true, pass: true,
          rejection: error.message };
      } else {
        failed = true;
        record = { round, profile: row.name, expected_reject: false, pass: false,
          error: error.message };
      }
    } finally {
      await post("/api/camera/stop").catch((error) => {
        failed = true;
        record = { ...(record ?? { round, profile: row.name }), pass: false,
          cleanup_error: error.message };
      });
    }
    await emit(record);
  }
}

if (failed) process.exitCode = 1;
