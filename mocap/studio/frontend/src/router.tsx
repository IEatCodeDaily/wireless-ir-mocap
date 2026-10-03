import { createRootRoute, createRoute, createRouter, Outlet, Navigate } from "@tanstack/react-router";
import { lazy, Suspense } from "react";
import RootLayout from "@/app/layout";

const NodesPage = lazy(() => import("@/app/page"));
const CameraPage = lazy(() => import("@/app/camera/page"));
const FirmwarePage = lazy(() => import("@/app/firmware/page"));
const PatternPage = lazy(() => import("@/app/pattern/page"));
const CalibrationPage = lazy(() => import("@/app/calibration/page"));
const TrackingPage = lazy(() => import("@/app/tracking/page"));
const SyncSweepPage = lazy(() => import("@/app/sync-sweep/page"));
const RecordingsPage = lazy(() => import("@/app/recordings/page"));
const StopwatchPage = lazy(() => import("@/app/stopwatch/page"));
const ArmPage = lazy(() => import("@/app/arm/page"));

const rootRoute = createRootRoute({
  component: () => (
    <RootLayout>
      <Suspense fallback={<div className="p-6 text-sm text-muted-foreground">Loading…</div>}>
        <Outlet />
      </Suspense>
    </RootLayout>
  ),
});

const routes = [
  createRoute({ getParentRoute: () => rootRoute, path: "/", component: NodesPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/camera", component: CameraPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/firmware", component: FirmwarePage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/pattern", component: PatternPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/calibration", validateSearch: (search: Record<string, unknown>) => ({ tab: search.tab === "intrinsic" || search.tab === "extrinsic" ? search.tab : "all" as "all" | "intrinsic" | "extrinsic" }), component: CalibrationPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/intrinsic", component: () => <Navigate to="/calibration" search={{ tab: "intrinsic" }} replace /> }),
  createRoute({ getParentRoute: () => rootRoute, path: "/extrinsic", component: () => <Navigate to="/calibration" search={{ tab: "extrinsic" }} replace /> }),
  createRoute({ getParentRoute: () => rootRoute, path: "/sync-sweep", component: SyncSweepPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/tracking", component: TrackingPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/recordings", validateSearch: (search: Record<string, unknown>): { open?: string } => (typeof search.open === "string" ? { open: search.open } : {}), component: RecordingsPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/stopwatch", component: StopwatchPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/arm", component: ArmPage }),
];

export const router = createRouter({ routeTree: rootRoute.addChildren(routes) });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
