import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // Proxy /api to the FastAPI backend on :8000 during dev.
  async rewrites() {
    return [
      { source: "/api/:path*", destination: "http://127.0.0.1:8000/api/:path*" },
      { source: "/ws", destination: "http://127.0.0.1:8000/ws" },
    ];
  },
};

export default nextConfig;
