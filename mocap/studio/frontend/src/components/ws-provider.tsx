"use client";

import { useWebSocket } from "@/lib/store";

/** Opens the backend websocket once. Its status pill lives in the sidebar
 * footer so it can never cover page content. */
export function WebSocketProvider({ children }: { children: React.ReactNode }) {
  useWebSocket();
  return <>{children}</>;
}
