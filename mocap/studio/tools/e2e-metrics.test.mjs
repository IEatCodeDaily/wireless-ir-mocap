import assert from "node:assert/strict";
import test from "node:test";

import {
  acceptSequence,
  computeTrackingWindow,
  trackingWindowPass,
} from "./e2e-metrics.mjs";

const limits = {
  minimumHostFps: 20,
  maximumGapRatio: 0.05,
  minimumDeliveryRatio: 0.90,
  maximumDeliveryRatio: 1.05,
  minimumCoverageRatio: 0.90,
  maximumFirstDelayMs: 100,
  maximumFinalAgeMs: 100,
};

test("a short late burst cannot certify a mostly dead interval", () => {
  const metrics = computeTrackingWindow({
    count: 30, gaps: 0, firstAt: 9000, lastAt: 9970,
  }, 300, 0, 10_000);
  assert.equal(trackingWindowPass(metrics, limits), false);
  assert.ok(metrics.deliveryRatio < 0.2);
  assert.ok(metrics.coverageRatio < 0.2);
});

test("a fully covered, lossless interval passes", () => {
  const metrics = computeTrackingWindow({
    count: 300, gaps: 0, firstAt: 20, lastAt: 9980,
  }, 300, 0, 10_000);
  assert.equal(trackingWindowPass(metrics, limits), true);
});

test("an impossible delivery ratio exposes mismatched measurement windows", () => {
  const metrics = computeTrackingWindow({
    count: 330, gaps: 0, firstAt: 20, lastAt: 9980,
  }, 300, 0, 10_000);
  assert.ok(metrics.deliveryRatio > 1.05);
  assert.equal(trackingWindowPass(metrics, limits), false);
});

test("sequence accounting accepts wrap and rejects duplicates/backward packets", () => {
  const stats = { lastSequence: 0xfffffffe, gaps: 0, reordered: 0 };
  assert.equal(acceptSequence(stats, 0xffffffff), true);
  assert.equal(acceptSequence(stats, 0), true);
  assert.equal(acceptSequence(stats, 0), false);
  assert.equal(acceptSequence(stats, 0xffffffff), false);
  assert.equal(stats.reordered, 2);
  assert.equal(stats.gaps, 0);
});
