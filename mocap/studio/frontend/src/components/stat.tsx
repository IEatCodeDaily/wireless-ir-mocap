import { cn } from "@/lib/utils";

/* Label over a tabular value: one stat tile style for every page. */
export function Stat({ label, value, className, size = "sm" }: { label: string; value: React.ReactNode; className?: string; size?: "sm" | "lg" }) {
  return <div className="min-w-0 leading-tight">
    <p className="text-xs text-muted-foreground">{label}</p>
    <p className={cn("font-semibold tabular-nums", size === "lg" ? "text-2xl" : "text-base", className)}>{value}</p>
  </div>;
}
