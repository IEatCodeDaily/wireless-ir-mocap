// Zustand state fed by the standalone Rust server's WebSocket event stream.

"use client";

import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";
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
  /* UI-only: the metrics drawer is opened from the sidebar footer. */
  metricsOpen: boolean;
  setMetricsOpen: (open: boolean) => void;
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
  metricsOpen: false,
  setMetricsOpen: (metricsOpen) => set({ metricsOpen }),
  setNodes: (nodes) => set({ nodes }),
  setTelemetry: (t) => set((s) => ({ telemetry: { ...s.telemetry, [t.port]: t } })),
  setCalibration: (calibration) => set({ calibration }),
  setWsConnected: (v) => set({ wsConnected: v, ...(v ? { wsEverConnected: true } : {}) }),
}));

/* Server-pushed snapshots (pub-sub): each event body is the matching GET
 * route's body, written straight into that query's cache. Pages fetch once
 * and never poll. */
const PUSHED_QUERIES: Record<string, string[]> = {
  system_status: ["system-status"],
  tracking_status: ["tracking-status"],
  saved_calibration: ["saved-calibration"],
  camera_tuning_state: ["camera-tuning-state"],
  rigid_bodies: ["rigid-bodies"],
  arm: ["arm"],
};

/* High-rate pushes (centroids, poses) reach React at most this often. */
export const UI_FLUSH_MS = 50;

// Mounted once via the layout's <WebSocketProvider>.
export function useWebSocket() {
  const setNodes = useStore((s) => s.setNodes);
  const setCalibration = useStore((s) => s.setCalibration);
  const setWsConnected = useStore((s) => s.setWsConnected);
  const queryClient = useQueryClient();

  useEffect(() => {
    let mounted = true;
    let socket: WebSocket | undefined;
    let reconnect: number | undefined;
    let retryMs = 250;
    let pendingDetections: Record<number, Detection> = {};
    let flush: number | undefined;
    let opened = false;

    /* Seed only until the WS connection snapshot (the server sends `nodes`
     * first on every connect) lands; a slower GET must never overwrite it. */
    let wsNodes = false;
    api.getNodes().then((nodes) => {
      if (mounted && !wsNodes) setNodes(nodes);
    }, () => undefined);

    const connect = () => {
      if (!mounted) return;
      const protocol = location.protocol === "https:" ? "wss:" : "ws:";
      socket = new WebSocket(`${protocol}//${location.host}/ws`);
      socket.onopen = () => {
        retryMs = 250;
        setWsConnected(true);
        /* Events missed while disconnected are gone; the server re-sends
         * status snapshots on connect, and anything else refetches once. */
        if (opened) void queryClient.invalidateQueries();
        opened = true;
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
          wsNodes = true;
          setNodes(payload.nodes);
        } else if (event.event in PUSHED_QUERIES) {
          queryClient.setQueryData(PUSHED_QUERIES[event.event], event.payload);
        } else if (event.event === "calibration") {
          setCalibration(event.payload as CalibrationProgress);
        } else if (event.event === "centroids") {
          /* ~cameras x fps events/s (~120): coalesce into one store write per
           * UI_FLUSH_MS. Per animation frame (60/s) re-rendered the tracking
           * page ~3400 DOM changes/s; 20/s is more than anyone reads. */
          const packet = event.payload as { camera_id: number; sequence: number; width: number; height: number; fps: number; markers: Detection["markers"] };
          pendingDetections[packet.camera_id] = { node_id: packet.camera_id, sequence: packet.sequence, width: packet.width, height: packet.height, fps: packet.fps, markers: packet.markers, marker_count: packet.markers.length, received_ms: Date.now() };
          flush ??= window.setTimeout(() => {
            flush = undefined;
            const batch = pendingDetections;
            pendingDetections = {};
            useStore.setState((state) => ({ detections: { ...state.detections, ...batch } }));
          }, UI_FLUSH_MS);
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
      if (flush !== undefined) window.clearTimeout(flush);
      socket?.close();
    };
  }, [queryClient, setCalibration, setNodes, setWsConnected]);
}
