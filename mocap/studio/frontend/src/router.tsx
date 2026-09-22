import { createRootRoute, createRoute, createRouter, Outlet } from "@tanstack/react-router";
import { lazy, Suspense } from "react";
import RootLayout from "@/app/layout";

const NodesPage = lazy(() => import("@/app/page"));
const CameraPage = lazy(() => import("@/app/camera/page"));
const FirmwarePage = lazy(() => import("@/app/firmware/page"));
const PatternPage = lazy(() => import("@/app/pattern/page"));
const FullCalibrationPage = lazy(() => import("@/app/calibration/page"));
const IntrinsicPage = lazy(() => import("@/app/intrinsic/page"));
const ExtrinsicPage = lazy(() => import("@/app/extrinsic/page"));
const TrackingPage = lazy(() => import("@/app/tracking/page"));
const SyncSweepPage = lazy(() => import("@/app/sync-sweep/page"));
const RecordingsPage = lazy(() => import("@/app/recordings/page"));
const StopwatchPage = lazy(() => import("@/app/stopwatch/page"));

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
  createRoute({ getParentRoute: () => rootRoute, path: "/calibration", component: FullCalibrationPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/intrinsic", component: IntrinsicPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/extrinsic", component: ExtrinsicPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/sync-sweep", component: SyncSweepPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/tracking", component: TrackingPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/recordings", component: RecordingsPage }),
  createRoute({ getParentRoute: () => rootRoute, path: "/stopwatch", component: StopwatchPage }),
];

export const router = createRouter({ routeTree: rootRoute.addChildren(routes) });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
