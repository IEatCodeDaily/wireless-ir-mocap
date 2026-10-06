import { useId } from "react";
import { cn } from "@/lib/utils";
import { Segmented } from "@/components/segmented";

/* The one labelled slider + exact number entry used for exposure, gain and
 * every other ranged setting. `onCommit` fires when a drag or typed value is
 * released, for callers that push to hardware only on release. `onAutoChange`
 * adds an Auto/Manual pill for sensor loops that take -1 as "auto"; the row
 * keeps its shape in both modes so neighbouring fields never shift. */
export function SliderField({ label, value, min, max, step = 1, unit, hint, disabled, className, onChange, onCommit, auto = false, onAutoChange }: {
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  unit?: string;
  hint?: React.ReactNode;
  disabled?: boolean;
  className?: string;
  onChange: (value: number) => void;
  onCommit?: () => void;
  auto?: boolean;
  onAutoChange?: (auto: boolean) => void;
}) {
  const id = useId();
  const set = (raw: string) => { const next = Number(raw); if (raw !== "" && Number.isFinite(next)) onChange(Math.min(max, Math.max(min, next))); };
  return <div className={cn("min-w-36 space-y-1", className)}>
    {/* flex-wrap: in a narrow column the Auto/Manual pill + number box drop under the label instead of clipping. */}
    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 text-xs font-medium text-muted-foreground">
      <label htmlFor={id} className="min-w-[4.5rem] truncate" title={label}>{label}{hint && <span className="font-normal"> · {hint}</span>}</label>
      <span className="flex shrink-0 items-center gap-1.5">
        {onAutoChange && <Segmented size="sm" label={`${label} mode`} value={auto ? "auto" : "manual"} disabled={disabled}
          options={[{ value: "auto", label: "Auto" }, { value: "manual", label: "Manual" }]}
          onChange={(mode) => onAutoChange(mode === "auto")} />}
        <input aria-label={`${label} value`} type="number" min={min} max={max} step={step} value={auto ? "" : value} placeholder={auto ? "auto" : undefined} disabled={disabled || auto}
          className="h-6 w-16 rounded-md border border-input bg-transparent px-1 text-right text-xs text-foreground tabular-nums outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-60 dark:bg-input/30"
          onChange={(event) => set(event.target.value)} onBlur={onCommit} onKeyDown={(event) => { if (event.key === "Enter") onCommit?.(); }} />
        {unit && <span>{unit}</span>}
      </span>
    </div>
    <input id={id} type="range" min={min} max={max} step={step} value={auto ? min : value} disabled={disabled || auto}
      className="h-2 w-full cursor-pointer accent-primary disabled:cursor-not-allowed disabled:opacity-60"
      onChange={(event) => onChange(Number(event.target.value))} onPointerUp={onCommit} onKeyUp={onCommit} />
  </div>;
}
