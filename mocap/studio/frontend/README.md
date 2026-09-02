# Mocap Studio frontend

Browser-native React UI built with Vite and TanStack Router.

The production Rust server serves the built app and API together at
`http://127.0.0.1:3001`. The development server uses port 3002 and proxies
`/api` and `/ws` to the Rust server.

```powershell
pnpm install
pnpm dev
```
