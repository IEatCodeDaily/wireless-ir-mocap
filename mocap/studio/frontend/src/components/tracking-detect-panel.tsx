"use client";

/* Live "is tracking actually detecting?" readout for the Camera page.
 *
 * The preview image cannot answer this: each node runs blob detection onboard
 * and sends only centroids over UDP, so a camera can show a bright LED in the
 * preview while its detector finds nothing. This polls the centroids the
 * server actually received.
 *
 * age_ms is shown alongside the count because "0 markers" and "node stopped
 * sending" look identical if you only report a count. */

import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";

/* A frame older than this means the node went quiet rather than found nothing.
 * Generous vs the ~25-40 fps the nodes sustain, so a brief hiccup is not
 * reported as a fault. */
const STALE_MS = 1500;

export function TrackingDetectPanel({ enabled }: { enabled: boolean }) {
  const { data, error } = useQuery({
    queryKey: ["tracking-detections"],
    queryFn: api.trackingDetections,
    /* Only poll while the caller says tracking is live; otherwise this is a
     * request every 250ms for data that cannot change. */
    enabled,
    refetchInterval: 250,
  });

  if (!enabled) {
    return (
      <p className="text-xs text-muted-foreground">
        Start tracking to see live marker detections.
      </p>
    );
  }

  if (error) {
    return (
      <p className="text-xs text-destructive">
        Detection feed unavailable: {String(error)}
      </p>
    );
  }

  const cameras = data?.cameras ?? [];

  if (cameras.length === 0) {
    return (
      <p className="text-xs text-muted-foreground">
        No centroid packets received yet.
      </p>
    );
  }

  return (
    <div className="space-y-2">
      <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
        {cameras.map((cam) => {
          const stale = cam.age_ms > STALE_MS;
          const detecting = !stale && cam.marker_count > 0;
          return (
            <div
              key={cam.node_id}
              className="rounded-md border p-2 text-xs"
              /* Colour is a redundant cue only: the text states the state, so
               * this stays readable without colour vision. */
              data-detecting={detecting}
            >
              <div className="flex items-center justify-between">
                <span className="font-medium">Node {cam.node_id}</span>
                <span
                  className={
                    stale
                      ? "text-destructive"
                      : detecting
                        ? "text-emerald-600 dark:text-emerald-400"
                        : "text-muted-foreground"
                  }
                >
                  {stale
                    ? `stale ${cam.age_ms} ms`
                    : detecting
                      ? `${cam.marker_count} marker${cam.marker_count === 1 ? "" : "s"}`
                      : "no markers"}
                </span>
              </div>
              <div className="mt-1 text-muted-foreground">
                {cam.width}x{cam.height} · seq {cam.sequence}
              </div>
              {/* Show the first few centroids: enough to confirm the blob sits
                * where the LED is, without turning this into a data dump. */}
              {cam.markers.slice(0, 3).map(([x, y], index) => (
                <div key={index} className="font-mono text-[11px]">
                  ({x.toFixed(1)}, {y.toFixed(1)})
                </div>
              ))}
              {cam.marker_count > 3 && (
                <div className="text-[11px] text-muted-foreground">
                  +{cam.marker_count - 3} more
                </div>
              )}
            </div>
          );
        })}
      </div>
      <p className="text-[11px] text-muted-foreground">
        Marker times are rolling-shutter corrected per row (row_period_ns), so
        they match the instants the estimator groups on.
      </p>
    </div>
  );
}
