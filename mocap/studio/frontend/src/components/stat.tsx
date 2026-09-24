import { cn } from "@/lib/utils";

/* Label over a tabular value: one stat tile style for every page. */
/* `warning` renders as a fixed-size badge beside the label (full text in the
 * tooltip), so a message appearing or changing never reflows the tile. */
export function Stat({ label, value, className, size = "sm", warning }: { label: string; value: React.ReactNode; className?: string; size?: "sm" | "lg"; warning?: string | null }) {
  return <div className="min-w-0 leading-tight">
    <p className="flex items-center gap-1.5 text-xs text-muted-foreground">{label}
      {warning && <span role="status" title={warning} aria-label={warning} className="inline-flex h-4 max-w-40 cursor-help items-center truncate rounded-full bg-amber-400/15 px-1.5 text-[10px] font-medium text-amber-400 ring-1 ring-amber-400/30">⚠ {warning}</span>}
    </p>
    <p className={cn("font-semibold tabular-nums", size === "lg" ? "text-2xl" : "text-base", className)}>{value}</p>
  </div>;
}
