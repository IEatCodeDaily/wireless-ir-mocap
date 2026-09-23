// Zustand state fed by the standalone Rust server's WebSocket event stream.

"use client";

import { useEffect } from "react";
import { create } from "zustand";
import { api, type NodeState, type CalibrationResult } from "./api";

/* One camera's newest centroid packet, from the per-packet `centroids` WS
 * event. received_ms is local arrival time; staleness is judged against it. */
export interface Detection {
  node_id: number;
  sequence: number;
  width: number;
  height: number;
  fps: number;
  markers: { x: number; y: number; area: number; peak: number }[];
  marker_count: number;
  received_ms: number;
}

export const STUDIO_EVENT = "mocap-studio-event";

export interface StudioEvent<T = unknown> {
  event: string;
  payload: T;
}

export interface TelemetryUpdate {
  port: string;
  node_id?: number;
  drift_ppm?: number;
  resid_ns_std?: number;
  resid_ns_max?: number;
  r2?: number;
  rtt_med_ns?: number;
}

export interface CalibrationProgress {
  port: string;
  calibration_id?: number;
  phase: string;
  rms?: number;
  n_images?: number;
  K?: number[][];
  dist?: number[][];
  per_image_errors?: number[];
  done?: number;
  total?: number;
  message?: string;
  points?: number[][];
  confidences?: number[];
  n_tracks?: number;
  n_cams?: number;
  n_points?: number;
  timestamp?: number;
  frame?: number;
  recording?: string;
  csv?: string;
}

interface AppState {
  nodes: NodeState[];
  telemetry: Record<string, TelemetryUpdate>;
  calibration: CalibrationProgress | null;
  wsConnected: boolean;
  wsEverConnected: boolean;
  detections: Record<number, Detection>;
  setNodes: (nodes: NodeState[]) => void;
  setTelemetry: (t: TelemetryUpdate) => void;
  setCalibration: (c: CalibrationProgress | null) => void;
  setWsConnected: (v: boolean) => void;
}

export const useStore = create<AppState>((set) => ({
  nodes: [],
  telemetry: {},
  calibration: null,
  wsConnected: false,
  wsEverConnected: false,
  detections: {},
  setNodes: (nodes) => set({ nodes }),
  setTelemetry: (t) => set((s) => ({ telemetry: { ...s.telemetry, [t.port]: t } })),
  setCalibration: (calibration) => set({ calibration }),
  setWsConnected: (v) => set({ wsConnected: v, ...(v ? { wsEverConnected: true } : {}) }),
}));

// Mounted once via the layout's <WebSocketProvider>.
export function useWebSocket() {
  const setNodes = useStore((s) => s.setNodes);
  const setCalibration = useStore((s) => s.setCalibration);
  const setWsConnected = useStore((s) => s.setWsConnected);

  useEffect(() => {
    let mounted = true;
    let socket: WebSocket | undefined;
    let reconnect: number | undefined;
    let retryMs = 250;
    let pendingDetections: Record<number, Detection> = {};
    let flush: number | undefined;

    // Seed the store eagerly: the Rust poll thread may have already emitted the
    // first `nodes` event before our listen() registration lands, so pull the
    // current state now instead of waiting up to 5s for the next poll.
    api.getNodes().then((nodes) => {
      if (mounted) setNodes(nodes);
    });

    const connect = () => {
      if (!mounted) return;
      const protocol = location.protocol === "https:" ? "wss:" : "ws:";
      socket = new WebSocket(`${protocol}//${location.host}/ws`);
      socket.onopen = () => {
        retryMs = 250;
        setWsConnected(true);
      };
      socket.onmessage = (message) => {
        let event: StudioEvent;
        try {
          event = JSON.parse(String(message.data)) as StudioEvent;
        } catch {
          return;
        }
        if (event.event === "nodes") {
          const payload = event.payload as { nodes: NodeState[] };
          setNodes(payload.nodes);
        } else if (event.event === "calibration") {
          setCalibration(event.payload as CalibrationProgress);
        } else if (event.event === "centroids") {
          /* ~cameras x fps events/s: coalesce into one store write per
           * animation frame so React renders at display rate, not packet rate. */
          const packet = event.payload as { camera_id: number; sequence: number; width: number; height: number; fps: number; markers: Detection["markers"] };
          pendingDetections[packet.camera_id] = { node_id: packet.camera_id, sequence: packet.sequence, width: packet.width, height: packet.height, fps: packet.fps, markers: packet.markers, marker_count: packet.markers.length, received_ms: Date.now() };
          flush ??= requestAnimationFrame(() => {
            flush = undefined;
            const batch = pendingDetections;
            pendingDetections = {};
            useStore.setState((state) => ({ detections: { ...state.detections, ...batch } }));
          });
        }
        window.dispatchEvent(new CustomEvent(STUDIO_EVENT, { detail: event }));
      };
      socket.onclose = () => {
        setWsConnected(false);
        if (!mounted) return;
        reconnect = window.setTimeout(connect, retryMs);
        retryMs = Math.min(retryMs * 2, 5000);
      };
      socket.onerror = () => socket?.close();
    };
    connect();

    return () => {
      mounted = false;
      if (reconnect !== undefined) window.clearTimeout(reconnect);
      socket?.close();
    };
  }, [setCalibration, setNodes, setWsConnected]);
}
