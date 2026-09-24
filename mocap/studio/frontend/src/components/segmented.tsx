import { cn } from "@/lib/utils";

/* Pill selector for small fixed choice sets (auto/manual, transport, shutter).
 * Every option stays visible, so a two-way choice is one click instead of a
 * dropdown round trip. Radio semantics: one value, arrow keys move it. */
export function Segmented<T extends string>({ label, value, options, onChange, disabled, size = "md", className }: {
  label: string;
  value: T;
  options: { value: T; label: React.ReactNode; disabled?: boolean; title?: string }[];
  onChange: (value: T) => void;
  disabled?: boolean;
  size?: "sm" | "md";
  className?: string;
}) {
  const enabled = options.filter((option) => !option.disabled);
  const step = (delta: number) => {
    const index = enabled.findIndex((option) => option.value === value);
    const next = enabled[(index + delta + enabled.length) % enabled.length];
    if (next) onChange(next.value);
  };
  return <div role="radiogroup" aria-label={label} aria-disabled={disabled || undefined}
    className={cn("inline-flex w-fit items-center rounded-full bg-muted p-0.5", size === "sm" ? "h-6" : "h-8", disabled && "opacity-60", className)}
    onKeyDown={(event) => {
      if (disabled) return;
      if (event.key === "ArrowRight" || event.key === "ArrowDown") { event.preventDefault(); step(1); }
      if (event.key === "ArrowLeft" || event.key === "ArrowUp") { event.preventDefault(); step(-1); }
    }}>
    {options.map((option) => {
      const checked = option.value === value;
      return <button key={option.value} type="button" role="radio" aria-checked={checked} title={option.title}
        tabIndex={checked || (!enabled.some((o) => o.value === value) && option === enabled[0]) ? 0 : -1}
        disabled={disabled || option.disabled}
        onClick={() => onChange(option.value)}
        className={cn("h-full whitespace-nowrap rounded-full font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50",
          size === "sm" ? "px-2 text-[11px]" : "px-3 text-xs",
          checked ? "bg-background text-foreground shadow-sm ring-1 ring-border dark:bg-primary/20 dark:text-foreground dark:ring-primary/40" : "text-muted-foreground hover:text-foreground")}>
        {option.label}
      </button>;
    })}
  </div>;
}
