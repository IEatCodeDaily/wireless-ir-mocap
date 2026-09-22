"use client";

import { Link, useRouterState } from "@tanstack/react-router";
import { Camera, Cpu, Boxes, Activity, Grid3x3, HardDriveUpload, PlayCircle, Radar, Timer, TimerReset, Video } from "lucide-react";
import { cn } from "@/lib/utils";

const NAV = [
  { href: "/", label: "Nodes", icon: Cpu },
  { href: "/camera", label: "Camera", icon: Video },
  { href: "/firmware", label: "Firmware", icon: HardDriveUpload },
  { href: "/pattern", label: "Pattern", icon: Grid3x3 },
  { href: "/calibration", label: "Full calibration", icon: Activity },
  { href: "/intrinsic", label: "Intrinsic", icon: Camera },
  { href: "/extrinsic", label: "Extrinsic", icon: Boxes },
  { href: "/tracking", label: "Tracking", icon: Radar },
  { href: "/sync-sweep", label: "Sync sweep", icon: Timer },
  { href: "/recordings", label: "Recordings", icon: PlayCircle },
  { href: "/stopwatch", label: "Stopwatch", icon: TimerReset },
];

export function Sidebar() {
  const pathname = useRouterState({ select: (state) => state.location.pathname });
  return (
    <aside className="flex w-56 flex-col border-r border-border bg-card/50">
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
                "flex items-center gap-3 rounded-md px-3 py-2 text-sm transition-colors",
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
      <div className="mt-auto px-5 py-4 text-xs text-muted-foreground">
        ESP32-S3 IR Mocap
      </div>
    </aside>
  );
}
