const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('typescript');

const source = fs.readFileSync(path.join(__dirname, '../src/components/calibration/records.ts'), 'utf8');
const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
const sandbox = { exports: {} };
vm.runInNewContext(compiled, sandbox);
const { cameraRecords, readyIntrinsic, simulated } = sandbox.exports;
const record = JSON.parse(fs.readFileSync(path.join(__dirname, '../../calibrations/node-0-sim.json'), 'utf8'));
const calibration = { intrinsics: [
  { file: 'node-0-sim.json', record },
  { file: 'node-1-vga.json', record: { ...record, node_id: 1, source: undefined, solution: { ...record.solution, rms: 0.42 } } },
  { file: 'node-2-vga.json', record: { ...record, node_id: 2, solution: { ...record.solution, rms: 0.4 } } },
] };
assert.equal(cameraRecords(calibration, 0).length, 1);
assert.equal(simulated(calibration.intrinsics[0]), true);
assert.equal(readyIntrinsic(calibration, 0, 'vga'), undefined, 'simulated file cannot qualify');
assert.equal(readyIntrinsic(calibration, 1, 'hd'), undefined, 'VGA cannot qualify HD');
assert.equal(readyIntrinsic(calibration, 1, 'vga').record.solution.rms, 0.42);
assert.equal(readyIntrinsic(calibration, 2, 'vga'), undefined, 'simulated source cannot qualify');
calibration.intrinsics.push({ file: 'node-1-sim.json', record: { ...record, node_id: 1 } });
assert.equal(readyIntrinsic(calibration, 1, 'vga'), undefined, 'duplicate host records must block the current solver');
console.log('calibration record gate: simulated file/source and resolution checks passed');
