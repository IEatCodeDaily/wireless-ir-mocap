#!/usr/bin/env node

// Hardware E2E for the drop-tolerant synchronized SCF1 camera path.
// Uses only the Studio HTTP API so it exercises the same configuration,
// receiver, validation, and frame handoff as the browser UI.

const base = process.env.STUDIO_URL ?? "http://127.0.0.1:3001";
const framesPerNode = Number(process.argv[2] ?? 60);
const rounds = Number(process.argv[3] ?? 2);
const jpegQuality = Number(process.argv[4] ?? 20);
const faultUvc = process.env.FAULT_UVC === "1";
const requestTimeoutMs = Number(process.env.REQUEST_TIMEOUT_MS ?? 30_000);
const minimumFps = Number(process.env.MIN_FPS ?? 18);
const minimumCommonRatio = Number(process.env.MIN_COMMON_RATIO ?? 0.9);
const maximumSpreadP95Us = Number(process.env.MAX_SPREAD_P95_US ?? 5_000);
const outputPath = process.env.E2E_OUTPUT;
const expectedNodeIds = (process.env.EXPECTED_NODE_IDS ?? "0,1,2")
  .split(",").map((value) => Number(value.trim())).sort((a, b) => a - b);

for (const [name, value] of Object.entries({
  framesPerNode, rounds, jpegQuality, requestTimeoutMs, minimumFps,
  minimumCommonRatio, maximumSpreadP95Us,
})) {
  if (!Number.isFinite(value) || value < 0) throw new Error(`invalid ${name}: ${value}`);
}
if (!Number.isInteger(framesPerNode) || framesPerNode < 2 ||
    !Number.isInteger(rounds) || rounds < 1 ||
    expectedNodeIds.length === 0 ||
    expectedNodeIds.some((id) => !Number.isInteger(id) || id < 0)) {
  throw new Error("frames>=2, rounds>=1, and valid EXPECTED_NODE_IDS are required");
}

function withTimeout(init = {}, timeoutMs = requestTimeoutMs) {
  return { ...init, signal: init.signal ?? AbortSignal.timeout(timeoutMs) };
}

async function checked(url, init) {
  const response = await fetch(url, withTimeout(init));
  if (!response.ok) {
    throw new Error(`${response.status} ${await response.text()}`);
  }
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

async function discoverNodes() {
  const response = await checked(`${base}/api/nodes`);
  const nodes = (await response.json())
    .filter((node) => node.online && node.node_id !== null && node.ip_address)
    .sort((a, b) => a.node_id - b.node_id)
    .map((node) => [node.node_id, node.port]);
  if (nodes.length === 0) {
    throw new Error("no online Wi-Fi camera nodes discovered by Studio");
  }
  const actual = nodes.map(([id]) => id);
  if (actual.join(",") !== expectedNodeIds.join(",")) {
    throw new Error(`expected node IDs ${expectedNodeIds.join(",")}; discovered ${actual.join(",")}`);
  }
  return nodes;
}

function u64(bytes, offset) {
  return Number(new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(offset, true));
}

async function collect(session, id, ip, count = framesPerNode) {
  const query = new URLSearchParams({ session: String(session) });
  const samples = [];
  const startedAt = performance.now();
  for (let i = 0; i < count; i++) {
    const response = await checked(`${base}/api/nodes/${ip}/frame?${query}`);
    const generation = Number(response.headers.get("x-ftmcs-stream-generation"));
    const sequence = Number(response.headers.get("x-ftmcs-source-sequence"));
    if (generation !== session || !Number.isInteger(sequence)) {
      throw new Error(`node ${id}: missing/stale source metadata`);
    }
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (bytes.length < 29 || bytes[0] !== 0x55) throw new Error(`node ${id}: invalid UDP envelope`);
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const width = view.getUint32(1, true);
    const height = view.getUint32(5, true);
    const jpeg = bytes.subarray(25);
    if (width !== 320 || height !== 240 || jpeg[0] !== 0xff || jpeg[1] !== 0xd8 ||
        jpeg.at(-2) !== 0xff || jpeg.at(-1) !== 0xd9) {
      throw new Error(`node ${id}: corrupt ${width}x${height} JPEG (${jpeg.length} bytes)`);
    }
    samples.push({ tick: u64(bytes, 9), capture: u64(bytes, 17), bytes: jpeg.length, sequence });
  }
  return { id, ip, samples, elapsedMs: performance.now() - startedAt };
}

function percentile(values, fraction) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * fraction))];
}

function summarize(results) {
  const summaries = results.map(({ id, samples, elapsedMs }) => {
    const elapsed = samples.at(-1).tick - samples[0].tick;
    const fps = elapsed > 0 ? (samples.length - 1) * 1e6 / elapsed : 0;
    const latency = samples.map((s) => s.capture - s.tick);
    let sequenceGaps = 0;
    for (let index = 1; index < samples.length; index++) {
      const delta = (samples[index].sequence - samples[index - 1].sequence) >>> 0;
      if (delta > 1 && delta < 0x80000000) sequenceGaps += delta - 1;
    }
    return {
      node: id,
      frames: samples.length,
      source_fps: Number(fps.toFixed(3)),
      wall_fps: Number((samples.length * 1000 / elapsedMs).toFixed(3)),
      latency_p50_us: percentile(latency, 0.5),
      latency_p95_us: percentile(latency, 0.95),
      latency_min_us: Math.min(...latency),
      latency_max_us: Math.max(...latency),
      jpeg_bytes_p50: percentile(samples.map((s) => s.bytes), 0.5),
      source_sequence_gaps: sequenceGaps,
    };
  });
  const byNode = results.map(({ samples }) => new Map(samples.map((s) => [s.tick, s.capture])));
  const common = [...byNode[0].keys()].filter((tick) => byNode.slice(1).every((m) => m.has(tick)));
  const spreads = common.map((tick) => {
    const captures = byNode.map((m) => m.get(tick));
    return Math.max(...captures) - Math.min(...captures);
  });
  const commonRatio = common.length / Math.min(...results.map(({ samples }) => samples.length));
  return {
    nodes: summaries,
    common_ticks: common.length,
    common_tick_ratio: Number(commonRatio.toFixed(4)),
    capture_spread_p50_us: spreads.length ? percentile(spreads, 0.5) : null,
    capture_spread_p95_us: spreads.length ? percentile(spreads, 0.95) : null,
    capture_spread_max_us: spreads.length ? Math.max(...spreads) : null,
  };
}

function validate(summary) {
  const failures = [];
  for (const node of summary.nodes) {
    if (node.source_fps < minimumFps) {
      failures.push(`node ${node.node} source FPS ${node.source_fps} < ${minimumFps}`);
    }
    if (node.wall_fps < minimumFps * 0.75) {
      failures.push(`node ${node.node} wall FPS ${node.wall_fps} < ${minimumFps * 0.75}`);
    }
  }
  if (summary.common_tick_ratio < minimumCommonRatio) {
    failures.push(`common tick ratio ${summary.common_tick_ratio} < ${minimumCommonRatio}`);
  }
  if (summary.capture_spread_p95_us === null ||
      summary.capture_spread_p95_us > maximumSpreadP95Us) {
    failures.push(`capture spread p95 ${summary.capture_spread_p95_us}us > ${maximumSpreadP95Us}us`);
  }
  return failures;
}

async function emit(record) {
  const line = JSON.stringify(record);
  console.log(line);
  if (outputPath) {
    const { appendFile } = await import("node:fs/promises");
    await appendFile(outputPath, `${line}\n`);
  }
}

const nodes = await discoverNodes();
let failed = false;
let previousSession;
try {
 for (let round = 1; round <= rounds; round++) {
  const configured = await post("/api/camera/configure", {
    prefer_jpeg: true,
    resolution: "qvga",
    transport: "udp",
    synchronized: true,
    capture_fps: 0,
    jpeg_quality: jpegQuality,
    exposure_lines: 128,
    gain: 8,
    white_balance: 3,
    brightness: 0,
    contrast: 0,
    saturation: 0,
    sharpness: 0,
  });
  const { session } = await configured.json();
  if (session === previousSession) throw new Error(`round ${round} reused preview session ${session}`);
  previousSession = session;
  // Arm every node and wait for its first valid frame before starting the
  // measured interval. Control commands are intentionally serialized by the
  // Studio, so measuring immediately would give the early node a head start
  // and under-count otherwise identical common cadence ticks.
  await Promise.all(nodes.map(([id, key]) => collect(session, id, key, 1)));
  const collecting = Promise.all(nodes.map(([id, key]) => collect(session, id, key)));
  if (faultUvc) {
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await Promise.all(nodes.map(([, key]) => post(`/api/nodes/${encodeURIComponent(key)}/command`, {
      cmd: "mode uvc 320 jpeg --nomesh",
    })));
  }
  const results = await collecting;
  const summary = summarize(results);
  const failures = validate(summary);
  if (failures.length > 0) failed = true;
  await emit({
    round,
    session,
    jpeg_quality: jpegQuality,
    fault_uvc: faultUvc,
    thresholds: { minimum_fps: minimumFps, minimum_common_ratio: minimumCommonRatio,
      maximum_spread_p95_us: maximumSpreadP95Us },
    ...summary,
    pass: failures.length === 0,
    failures,
  });
  if (round < rounds) await post("/api/camera/stop");
 }
} finally {
  await post("/api/camera/stop").catch((error) =>
    { failed = true; console.error(`cleanup failed: ${error.message}`); });
}

if (failed) process.exitCode = 1;
