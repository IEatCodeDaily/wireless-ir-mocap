# Mocap Studio frontend

Reviewed 5 September 2026. The active frontend uses React, Vite and TanStack Router. It communicates with the standalone Rust server over HTTP and WebSocket. It does not use a Next.js runtime or the former Python backend.

Run `pnpm install --frozen-lockfile`, then `pnpm dev` for development at `http://127.0.0.1:3002`. The Rust server must run on port 3001; Vite proxies `/api` and `/ws`. For production, `pnpm build` writes `dist/`, which the Rust server serves at `http://127.0.0.1:3001`.

`pnpm lint` currently performs TypeScript checking (`tsc --noEmit`); it is not an ESLint rule suite. `pnpm build` performs that same check and a Vite production build. There is no dedicated frontend unit-test script. The Studio tool tests live in `../tools/` and the [test ledger](../../../docs/TESTING.md) identifies unit versus hardware-dependent tests.

Pages: Nodes, Tracking, Camera, Intrinsic, Extrinsic, Pattern and Firmware. Camera preview and Tracking are different firmware paths. Tracking presently requests free-running capture and publishes a single-point reconstruction when calibration is available. Do not label its `pose3d` event as full rigid-body pose.

Intrinsic calibration counts **inner corners**. Its default 8 by 6 inner corners requires a 9 by 7 square board. Record varied views, solve, then use Save to node and verify. Historical August screenshots in the thesis guide are not a current UI specification.
