/* Shared sync measurement for the sweep.
 *
 * WHY THIS EXISTS, in one measurement: the sweep used to count slots by
 * polling `snapshot_all()`, which returns each node's NEWEST frame. Any frame
 * produced and replaced between two polls is gone forever - the same
 * structural ceiling documented in frame_recorder.rs, which measured ~74-79%
 * fidelity for a polling reader no matter how fast it spun. That is why sweep
 * yields wandered and never settled at a believable 100%: the missing frames
 * were a measurement artefact, not a fleet fault.
 *
 * This probe is fed from the publish paths instead, which see 100% of frames
 * by construction, so a slot is missing only when a camera really missed it.
 *
 * It serves both stream types, which do NOT share a timing model:
 *   - camera stream:   JPEG over UDP, every frame carries the shared trigger
 *                      instant `tick_us`, so slots are exact.
 *   - tracking stream: IRP1 centroids carry only the node's own `capture_us`
 *                      (tick_us is 0 on the wire), so slots are recovered by
 *                      quantising capture time to the commanded period.
 * Mixing them would compare a network-bound path against a compute-bound one
 * and call the difference "sync". */
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Above the longest supported sweep window (90 s * 2.2), bounded even on floods.
const MAX_LIFETIME: Duration = Duration::from_secs(240);
const MAX_OBSERVATIONS: usize = 65_536;

pub struct Measurement<'a>(&'a SyncProbe, Instant);
impl Measurement<'_> {
    pub fn finish(self) -> Option<ProbeStats> { self.0.finish() }
}
impl Drop for Measurement<'_> {
    fn drop(&mut self) {
        let mut tally = self.0.inner.lock().expect("sync probe");
        if tally.as_ref().is_some_and(|t| t.started == self.1) { tally.take(); }
    }
}

/// How a slot identity is derived from an observation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SlotSource {
    /// Frames carry the shared trigger instant; group on it directly.
    TriggerTick,
    /// Only per-node capture time exists; quantise to this period (µs).
    QuantizedCapture(u64),
}

#[derive(Clone, Copy)]
pub struct Observation {
    pub node_id: u8,
    /// Shared trigger instant, or 0 when the wire format has none.
    pub tick_us: u64,
    /// The node's own capture time.
    pub capture_us: u64,
    /// Payload size in bytes; 0 for centroid packets with no image.
    pub bytes: usize,
    pub width: u16,
    pub height: u16,
}

#[derive(Default, Clone)]
struct NodeTally {
    frames: u64,
    duplicate_slots: u64,
    bytes_total: u64,
    bytes_min: u64,
    bytes_max: u64,
    last_capture_us: u64,
    intervals_us: Vec<u64>,
    first_capture_us: u64,
    dimensions: Vec<(u16, u16)>,
}

struct Tally {
    cameras: Vec<u8>,
    slot_source: SlotSource,
    slots: HashMap<u64, HashMap<u8, u64>>,
    per_node: HashMap<u8, NodeTally>,
    started: Instant,
    observations: usize,
}

/// Per-node evidence for one trial. Reported even when a node contributes
/// nothing, because "node 3 sent zero frames" is the finding, not a blank.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct NodeStats {
    pub node_id: u8,
    pub frames: u64,
    /// Slots where every camera was present and this node took part.
    pub slots_present: u64,
    /// Full-fleet slots this node was absent from.
    pub slots_missing: u64,
    pub duplicate_slots: u64,
    pub median_interval_us: Option<u64>,
    pub p95_interval_us: Option<u64>,
    pub max_interval_us: Option<u64>,
    /// Measured delivery rate from this node's own capture timestamps.
    pub measured_fps: f64,
    pub median_bytes: Option<u64>,
    pub min_bytes: Option<u64>,
    pub max_bytes: Option<u64>,
    pub width: Option<u16>,
    pub height: Option<u16>,
    /// Median offset from the slot's earliest camera; shows WHICH node lags.
    pub median_offset_us: Option<u64>,
}

#[derive(Default)]
pub struct ProbeStats {
    pub slots_seen: usize,
    pub slots_all_cameras: usize,
    pub spreads_us: Vec<u64>,
    pub sizes: Vec<usize>,
    pub elapsed_s: f64,
    pub nodes: Vec<NodeStats>,
    pub dimensions: Vec<(u16, u16)>,
}

#[derive(Default)]
pub struct SyncProbe {
    inner: Mutex<Option<Tally>>,
}

fn percentile(sorted: &[u64], fraction: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let index = ((sorted.len() as f64 * fraction) as usize).min(sorted.len() - 1);
    Some(sorted[index])
}

impl SyncProbe {
    pub fn measure(&self, cameras: &[u8], slot_source: SlotSource) -> Measurement<'_> {
        let started = Instant::now();
        self.start_at(cameras, slot_source, started);
        Measurement(self, started)
    }

    pub fn start(&self, cameras: &[u8], slot_source: SlotSource) {
        self.start_at(cameras, slot_source, Instant::now());
    }

    fn start_at(&self, cameras: &[u8], slot_source: SlotSource, started: Instant) {
        let mut guard = self.inner.lock().expect("sync probe");
        *guard = Some(Tally {
            cameras: cameras.to_vec(),
            slot_source,
            slots: HashMap::new(),
            per_node: HashMap::new(),
            started,
            observations: 0,
        });
    }

    /// Hot path: called from the UDP publish loop and the IRP1 receive loop.
    /// Does nothing at all unless a sweep armed it.
    pub fn observe(&self, observation: Observation) {
        let Ok(mut guard) = self.inner.lock() else { return };
        if guard.as_ref().is_some_and(|t| t.started.elapsed() >= MAX_LIFETIME || t.observations >= MAX_OBSERVATIONS) {
            // Discard rather than report a truncated measurement as complete.
            *guard = None;
            return;
        }
        let Some(tally) = guard.as_mut() else { return };
        if !tally.cameras.contains(&observation.node_id) {
            return;
        }
        let slot = match tally.slot_source {
            SlotSource::TriggerTick => observation.tick_us,
            /* Round to the nearest period so two cameras that straddle a
             * boundary still land in the same slot; truncation would split
             * them and invent a missed frame. */
            SlotSource::QuantizedCapture(period) if period > 0 => {
                (observation.capture_us + period / 2) / period
            }
            SlotSource::QuantizedCapture(_) => observation.capture_us,
        };
        if slot == 0 {
            return;
        }
        tally.observations += 1;
        let node = tally.per_node.entry(observation.node_id).or_default();
        node.frames += 1;
        node.bytes_total += observation.bytes as u64;
        if observation.bytes > 0 {
            node.bytes_min = if node.bytes_min == 0 {
                observation.bytes as u64
            } else {
                node.bytes_min.min(observation.bytes as u64)
            };
            node.bytes_max = node.bytes_max.max(observation.bytes as u64);
        }
        if observation.width > 0 {
            node.dimensions.push((observation.width, observation.height));
        }
        if node.first_capture_us == 0 {
            node.first_capture_us = observation.capture_us;
        }
        if node.last_capture_us != 0 && observation.capture_us > node.last_capture_us {
            node.intervals_us
                .push(observation.capture_us - node.last_capture_us);
        }
        node.last_capture_us = node.last_capture_us.max(observation.capture_us);

        let entry = tally.slots.entry(slot).or_default();
        if entry.insert(observation.node_id, observation.capture_us).is_some() {
            /* Two frames in one slot means the slot identity is wrong for this
             * cadence - worth reporting rather than silently overwriting. */
            node.duplicate_slots += 1;
        }
    }

    /// Stop measuring and summarise. Returns None if the probe was never armed.
    pub fn finish(&self) -> Option<ProbeStats> {
        let tally = self.inner.lock().expect("sync probe").take()?;
        if tally.started.elapsed() >= MAX_LIFETIME { return None; }
        let elapsed_s = tally.started.elapsed().as_secs_f64().max(0.001);
        let camera_count = tally.cameras.len();

        let mut spreads = Vec::new();
        let mut slots_all = 0usize;
        let mut present: HashMap<u8, u64> = HashMap::new();
        let mut missing: HashMap<u8, u64> = HashMap::new();
        let mut offsets: HashMap<u8, Vec<u64>> = HashMap::new();
        for members in tally.slots.values() {
            if members.len() == camera_count {
                slots_all += 1;
                let earliest = members.values().copied().min().unwrap_or(0);
                let latest = members.values().copied().max().unwrap_or(0);
                spreads.push(latest.saturating_sub(earliest));
                for (node_id, capture_us) in members {
                    *present.entry(*node_id).or_default() += 1;
                    offsets
                        .entry(*node_id)
                        .or_default()
                        .push(capture_us.saturating_sub(earliest));
                }
            } else {
                /* Only blame a node for a slot the rest of the fleet answered;
                 * a slot nobody hit is a fleet-wide miss, not one node's. */
                for node_id in &tally.cameras {
                    if !members.contains_key(node_id) && !members.is_empty() {
                        *missing.entry(*node_id).or_default() += 1;
                    }
                }
            }
        }

        let mut sizes = Vec::new();
        let mut dimensions: Vec<(u16, u16)> = Vec::new();
        let mut nodes = Vec::new();
        for node_id in &tally.cameras {
            let tally_node = tally.per_node.get(node_id).cloned().unwrap_or_default();
            let mut intervals = tally_node.intervals_us.clone();
            intervals.sort_unstable();
            let mut node_offsets = offsets.remove(node_id).unwrap_or_default();
            node_offsets.sort_unstable();
            let span_us = tally_node
                .last_capture_us
                .saturating_sub(tally_node.first_capture_us);
            let measured_fps = if span_us > 0 && tally_node.frames > 1 {
                ((tally_node.frames - 1) as f64) * 1_000_000.0 / span_us as f64
            } else {
                0.0
            };
            for _ in 0..tally_node.frames.min(4096) {
                if tally_node.bytes_total > 0 {
                    sizes.push((tally_node.bytes_total / tally_node.frames.max(1)) as usize);
                }
            }
            let dimension = tally_node.dimensions.first().copied();
            if let Some(dimension) = dimension {
                dimensions.push(dimension);
            }
            nodes.push(NodeStats {
                node_id: *node_id,
                frames: tally_node.frames,
                slots_present: present.get(node_id).copied().unwrap_or(0),
                slots_missing: missing.get(node_id).copied().unwrap_or(0),
                duplicate_slots: tally_node.duplicate_slots,
                median_interval_us: percentile(&intervals, 0.5),
                p95_interval_us: percentile(&intervals, 0.95),
                max_interval_us: intervals.last().copied(),
                measured_fps: (measured_fps * 100.0).round() / 100.0,
                median_bytes: (tally_node.frames > 0 && tally_node.bytes_total > 0)
                    .then(|| tally_node.bytes_total / tally_node.frames),
                min_bytes: (tally_node.bytes_min > 0).then_some(tally_node.bytes_min),
                max_bytes: (tally_node.bytes_max > 0).then_some(tally_node.bytes_max),
                width: dimension.map(|(width, _)| width),
                height: dimension.map(|(_, height)| height),
                median_offset_us: percentile(&node_offsets, 0.5),
            });
        }
        nodes.sort_by_key(|node| node.node_id);

        Some(ProbeStats {
            slots_seen: tally.slots.len(),
            slots_all_cameras: slots_all,
            spreads_us: spreads,
            sizes,
            elapsed_s,
            nodes,
            dimensions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(probe: &SyncProbe, node_id: u8, tick_us: u64, capture_us: u64) {
        probe.observe(Observation {
            node_id,
            tick_us,
            capture_us,
            bytes: 2000,
            width: 320,
            height: 240,
        });
    }

    #[tokio::test]
    async fn review_probe_abort_and_bounds_disarm() {
        let probe = std::sync::Arc::new(SyncProbe::default());
        let worker = probe.clone();
        let (ready, armed) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _measurement = worker.measure(&[0], SlotSource::TriggerTick);
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        armed.await.unwrap();
        task.abort(); let _ = task.await;
        assert!(probe.finish().is_none(), "aborted measurement remained armed");
        let old = probe.measure(&[0], SlotSource::TriggerTick);
        let new = probe.measure(&[1], SlotSource::TriggerTick);
        drop(old);
        assert!(new.finish().is_some(), "old guard disarmed a new measurement");
        probe.start(&[0], SlotSource::TriggerTick);
        for tick in 1..=MAX_OBSERVATIONS + 1 { observe(&probe, 0, tick as u64, tick as u64); }
        assert!(probe.finish().is_none(), "probe exceeded observation cap");
        probe.start(&[0], SlotSource::TriggerTick);
        probe.inner.lock().unwrap().as_mut().unwrap().started = Instant::now() - MAX_LIFETIME;
        observe(&probe, 0, 1, 1);
        assert!(probe.finish().is_none(), "expired probe remained armed");
    }

    #[test]
    fn full_slots_need_every_camera_so_a_lone_node_cannot_score_perfect() {
        /* The bug this guards: sweeping one camera made "every camera was
         * present" trivially true, reporting 100% yield and 0 us spread for a
         * fleet that was never measured. */
        let probe = SyncProbe::default();
        probe.start(&[0, 2], SlotSource::TriggerTick);
        observe(&probe, 0, 1000, 1000);
        observe(&probe, 0, 2000, 2000);
        let stats = probe.finish().expect("armed");
        assert_eq!(stats.slots_seen, 2);
        assert_eq!(stats.slots_all_cameras, 0, "one camera is not the fleet");
        let missing = stats.nodes.iter().find(|n| n.node_id == 2).expect("node 2");
        assert_eq!(missing.frames, 0);
        assert_eq!(missing.slots_missing, 2, "the absent node must be named");
    }

    #[test]
    fn spread_and_offsets_identify_the_lagging_node() {
        let probe = SyncProbe::default();
        probe.start(&[0, 1], SlotSource::TriggerTick);
        observe(&probe, 0, 1000, 1000);
        observe(&probe, 1, 1000, 1300); // node 1 is 300 us late
        observe(&probe, 0, 2000, 2000);
        observe(&probe, 1, 2000, 2300);
        let stats = probe.finish().expect("armed");
        assert_eq!(stats.slots_all_cameras, 2);
        assert_eq!(stats.spreads_us, vec![300, 300]);
        let lagging = stats.nodes.iter().find(|n| n.node_id == 1).expect("node 1");
        assert_eq!(lagging.median_offset_us, Some(300));
        let leading = stats.nodes.iter().find(|n| n.node_id == 0).expect("node 0");
        assert_eq!(leading.median_offset_us, Some(0));
    }

    #[test]
    fn tracking_slots_quantise_capture_time_because_irp1_has_no_trigger() {
        /* Centroid packets carry tick_us = 0, so grouping on the trigger would
         * put every node in one bogus slot. */
        let probe = SyncProbe::default();
        probe.start(&[0, 1], SlotSource::QuantizedCapture(33_333));
        observe(&probe, 0, 0, 100_000);
        observe(&probe, 1, 0, 102_000); // same frame period, slightly later
        observe(&probe, 0, 0, 133_333);
        observe(&probe, 1, 0, 135_000);
        let stats = probe.finish().expect("armed");
        assert_eq!(stats.slots_seen, 2, "two periods, not four");
        assert_eq!(stats.slots_all_cameras, 2);
    }

    #[test]
    fn measured_fps_comes_from_the_nodes_own_capture_clock() {
        let probe = SyncProbe::default();
        probe.start(&[0], SlotSource::TriggerTick);
        for index in 0..11u64 {
            observe(&probe, 0, 1000 + index, 1_000_000 + index * 100_000);
        }
        let stats = probe.finish().expect("armed");
        let node = &stats.nodes[0];
        assert_eq!(node.frames, 11);
        assert_eq!(node.median_interval_us, Some(100_000));
        assert!((node.measured_fps - 10.0).abs() < 0.01, "{}", node.measured_fps);
    }

    #[test]
    fn an_unarmed_probe_ignores_traffic_and_reports_nothing() {
        let probe = SyncProbe::default();
        observe(&probe, 0, 1000, 1000);
        assert!(probe.finish().is_none());
    }
}
