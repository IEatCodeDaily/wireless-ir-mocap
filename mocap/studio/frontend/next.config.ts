import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // Static export for Tauri packaging (no server-side features — the Rust
  // backend is in-process via Tauri IPC, not an HTTP server).
  output: "export",
};

export default nextConfig;
