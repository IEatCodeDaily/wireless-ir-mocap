# Shared HD packet pacing

Evidence:224642 HD20/35/50 has ENOMEM sender failures and expired assemblies with strong RSSI (-44/-44/-49dBm), and node0 health latency up to3.484s. Return-to-quality20 improves substantially without source changes, so quality gains are confounded by time-varying load/scene; no winner is promoted.

Hold firmware442f, radio52, exact sensor/JPEG geometry, quality20 and three nodes constant. Compare1000KB/s burst4,1000 burst1,500 burst1,250 burst1, then1000 burst4. Distinct clientFPS, completedUDP FPS, per-node send errors/retries/expiry and health latency must all be retained. Lowering offered byte budget can cap FPS; select a Pareto tradeoff only after repeated60s pairs, not aggregate-only improvement. No default change from a single30s result.
