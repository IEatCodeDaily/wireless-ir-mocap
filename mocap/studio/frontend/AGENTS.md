# Frontend instructions

The current application is React/Vite with TanStack Router; the old Next.js-generated instructions were stale. Read `package.json`, `src/router.tsx` and the relevant page/API code before changing behavior.

Run `pnpm build` for TypeScript checking and production bundling. `pnpm lint` currently only runs the TypeScript checker. The standalone Rust server serves production on 3001; development runs on 3002 and proxies `/api` and `/ws`. Keep device control behind the existing API and preserve explicit session/generation checks. Consult `../../../docs/KNOWN_ISSUES.md` for unvalidated timing and tracking behavior.
