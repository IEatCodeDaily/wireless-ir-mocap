"use client";

import { useStore, useWebSocket } from "@/lib/store";

/** Opens the backend websocket once and shows connection status. */
export function WebSocketProvider({ children }: { children: React.ReactNode }) {
  useWebSocket();
  const wsConnected = useStore((s) => s.wsConnected);
  const wsEverConnected = useStore((s) => s.wsEverConnected);

  const label = wsConnected ? "live" : wsEverConnected ? "reconnecting…" : "connecting…";
  const color = wsConnected ? "green" : "amber";

  return (
    <>
      {children}
      <div
        role="status"
        aria-live="polite"
        className={`pointer-events-none fixed bottom-3 right-3 flex items-center gap-2 rounded-full px-3 py-1 text-xs font-medium ${
          color === "green"
            ? "bg-green-500/15 text-green-400"
            : "bg-amber-500/15 text-amber-400"
        }`}
      >
        <span
          className={`h-2 w-2 rounded-full ${
            color === "green" ? "bg-green-400" : "bg-amber-400 animate-pulse"
          }`}
        />
        {label}
      </div>
    </>
  );
}
