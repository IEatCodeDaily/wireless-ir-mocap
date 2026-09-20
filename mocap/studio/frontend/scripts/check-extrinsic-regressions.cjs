// Regression checks for the extrinsic page, runnable without a browser or
// device: executes the shipped source functions (role filter, capture busy
// handling) in a vm after transpiling the TSX. Exits non-zero on failure.
// Usage: node scripts/check-extrinsic-regressions.cjs (from frontend/)
const fs = require('fs');
const vm = require('vm');
const assert = require('assert');
const path = require('path');
const ts = require('typescript');

const root = path.resolve(__dirname, '..');
const page = fs.readFileSync(path.join(root, 'src/app/extrinsic/page.tsx'), 'utf8');
let failed = 0;
const check = (name, fn) => {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (error) {
    failed += 1;
    console.error(`FAIL ${name}: ${error.message}`);
  }
};

// The role filter must accept the NODE role current firmware emits and the
// legacy INITIATOR string, and only online nodes.
const filter = page.match(/const initiators = ([^;]+);/)[1];
check('online NODE role is eligible', () =>
  assert.equal(vm.runInNewContext(filter, { nodes: [{ online: true, role: 'NODE', node_id: 0 }] }).length, 1));
check('online INITIATOR role stays eligible', () =>
  assert.equal(vm.runInNewContext(filter, { nodes: [{ online: true, role: 'INITIATOR', node_id: 0 }] }).length, 1));
check('offline or foreign roles are excluded', () => {
  assert.equal(vm.runInNewContext(filter, { nodes: [
    { online: false, role: 'NODE', node_id: 0 },
    { online: true, role: 'RESPONDER', node_id: 1 },
  ] }).length, 0);
});

// A rejected camera session must reset the busy flag (the page used to
// latch capturing=true until a reload).
const fn = page.slice(
  page.indexOf('  async function captureFrames()'),
  page.indexOf('  async function loadSimulation()'),
);
const noop = () => {};
const sandbox = {
  initiators: [{ port: 'net@192.0.2.1', ip_address: '192.0.2.1', node_id: 0 }],
  setError: noop,
  setCapturing: (v) => { sandbox.capturing = v; },
  framesRef: { current: {} },
  setFrames: noop,
  setFrameErrors: noop,
  setCmdStatus: noop,
  jpegRef: { current: {} },
  URL: { revokeObjectURL: noop },
  setTimeout: (f) => f(),
  api: {
    rawCommand: async () => 'ok',
    startCameraSession: async () => { throw new Error('configuration failed'); },
  },
};
vm.createContext(sandbox);
vm.runInContext(
  ts.transpileModule(fn + '\nglobalThis.captureFrames = captureFrames;', {
    compilerOptions: { target: ts.ScriptTarget.ES2022 },
  }).outputText,
  sandbox,
);
(async () => {
  try { await sandbox.captureFrames(); } catch {}
  check('rejected capture resets the busy flag', () =>
    assert.equal(sandbox.capturing, false, 'capturing must be false after startCameraSession rejects'));
  if (failed > 0) {
    console.error(`${failed} check(s) failed`);
    process.exitCode = 1;
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
