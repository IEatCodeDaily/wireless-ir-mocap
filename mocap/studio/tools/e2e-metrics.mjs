export function acceptSequence(stats, sequence) {
  if (stats.lastSequence !== undefined) {
    const delta = (sequence - stats.lastSequence) >>> 0;
    if (delta === 0 || delta >= 0x80000000) {
      stats.reordered++;
      return false;
    }
    stats.gaps += delta - 1;
  }
  stats.lastSequence = sequence;
  return true;
}

export function computeTrackingWindow(host, firmwareFrames, startedAt, endedAt) {
  const durationMs = endedAt - startedAt;
  const hostElapsedSeconds = host.count > 1
    ? (host.lastAt - host.firstAt) / 1000 : durationMs / 1000;
  return {
    hostFps: host.count > 1 ? (host.count - 1) / hostElapsedSeconds : 0,
    gapRatio: host.count + host.gaps > 0
      ? host.gaps / (host.count + host.gaps) : 1,
    deliveryRatio: firmwareFrames > 0 ? host.count / firmwareFrames : 0,
    coverageRatio: host.count > 1
      ? (host.lastAt - host.firstAt) / durationMs : 0,
    firstDelayMs: host.firstAt > 0 ? host.firstAt - startedAt : Infinity,
    finalAgeMs: host.lastAt > 0 ? endedAt - host.lastAt : Infinity,
  };
}

export function trackingWindowPass(metrics, limits) {
  return metrics.hostFps >= limits.minimumHostFps &&
    metrics.gapRatio <= limits.maximumGapRatio &&
    metrics.deliveryRatio >= limits.minimumDeliveryRatio &&
    metrics.deliveryRatio <= limits.maximumDeliveryRatio &&
    metrics.coverageRatio >= limits.minimumCoverageRatio &&
    metrics.firstDelayMs <= limits.maximumFirstDelayMs &&
    metrics.finalAgeMs <= limits.maximumFinalAgeMs;
}
