"use client";

import { Link, useRouterState } from "@tanstack/react-router";
import { Bot, Cpu, Activity, Grid3x3, HardDriveUpload, PanelRightOpen, PlayCircle, Radar, Timer, TimerReset, Video } from "lucide-react";
import { useStore } from "@/lib/store";
import { cn } from "@/lib/utils";

const NAV = [
  { href: "/", label: "Nodes", icon: Cpu },
  { href: "/camera", label: "Camera", icon: Video },
  { href: "/firmware", label: "Firmware", icon: HardDriveUpload },
  { href: "/pattern", label: "Pattern", icon: Grid3x3 },
  { href: "/calibration", label: "Calibration", icon: Activity },
  { href: "/tracking", label: "Tracking", icon: Radar },
  { href: "/arm", label: "Arm", icon: Bot },
  { href: "/sync-sweep", label: "Sync sweep", icon: Timer },
  { href: "/recordings", label: "Recordings", icon: PlayCircle },
  { href: "/stopwatch", label: "Stopwatch", icon: TimerReset },
];

export function Sidebar() {
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  const wsConnected = useStore((s) => s.wsConnected);
  const wsEverConnected = useStore((s) => s.wsEverConnected);
  const metricsOpen = useStore((s) => s.metricsOpen);
  const setMetricsOpen = useStore((s) => s.setMetricsOpen);
  return (
    <aside className="flex w-56 shrink-0 flex-col border-r border-border bg-card/50">
      <div className="flex items-center gap-2 px-5 py-5">
        <Activity className="h-5 w-5 text-primary" />
        <span className="font-semibold tracking-tight">Mocap Studio</span>
      </div>
      <nav className="flex flex-col gap-1 px-3">
        {NAV.map((item) => {
          const active = pathname === item.href;
          const Icon = item.icon;
          return (
            <Link
              key={item.href}
              to={item.href}
              className={cn(
                "flex items-center gap-3 rounded-md px-3 py-2 text-sm transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring",
                active
                  ? "bg-primary/15 text-primary font-medium"
                  : "text-muted-foreground hover:bg-muted hover:text-foreground"
              )}
            >
              <Icon className="h-4 w-4" />
              {item.label}
            </Link>
          );
        })}
      </nav>
      <div className="mt-auto space-y-2 border-t border-border px-3 py-3 text-xs">
        <button
          type="button"
          aria-pressed={metricsOpen}
          onClick={() => setMetricsOpen(!metricsOpen)}
          className="flex w-full items-center gap-3 rounded-md px-3 py-2 text-sm text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <PanelRightOpen className="h-4 w-4" />
          Node metrics
        </button>
        <div role="status" aria-live="polite" className="flex items-center justify-between px-3 text-muted-foreground">
          <span>ESP32-S3 IR Mocap</span>
          <span className={cn("flex items-center gap-1.5 font-medium", wsConnected ? "text-green-400" : "text-amber-400")}>
            <span className={cn("h-2 w-2 rounded-full", wsConnected ? "bg-green-400" : "animate-pulse bg-amber-400")} />
            {wsConnected ? "live" : wsEverConnected ? "reconnecting…" : "connecting…"}
          </span>
        </div>
      </div>
    </aside>
  );
}
