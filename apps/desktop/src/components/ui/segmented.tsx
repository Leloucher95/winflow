import { useId } from "react"
import type { LucideIcon } from "lucide-react"
import { cn } from "@/lib/utils"

type Option<T extends string> = { value: T; label: string; icon?: LucideIcon }

/** A short choice shown in full. Native radios: the arrow keys and screen readers work without code. */
function Segmented<T extends string>({
  label,
  hideLabel = false,
  options,
  value,
  onChange,
  columns,
}: {
  label: string
  hideLabel?: boolean
  options: Option<T>[]
  value: T
  onChange: (value: T) => void
  /** Tiles on this many columns, instead of a single row. */
  columns?: 1 | 2
}) {
  const name = useId()
  return (
    <fieldset className="flex min-w-0 flex-col gap-1.5">
      <legend className={cn("mb-1.5 text-sm leading-none font-medium", hideLabel && "sr-only")}>{label}</legend>
      <div
        className={cn(
          columns
            ? cn("grid gap-1.5", columns === 2 && "grid-cols-2")
            : "flex w-fit max-w-full rounded-lg bg-muted p-0.5"
        )}
      >
        {options.map(({ value: v, label: text, icon: Icon }) => (
          <label
            key={v}
            className={cn(
              "flex cursor-pointer items-center gap-2 text-sm transition-colors select-none has-focus-visible:ring-3 has-focus-visible:ring-ring/50",
              columns
                ? "rounded-lg border px-2.5 py-2 hover:bg-muted has-checked:border-foreground has-checked:bg-muted"
                : "rounded-md px-2.5 py-1 text-muted-foreground has-checked:bg-background has-checked:text-foreground has-checked:shadow-sm"
            )}
          >
            <input
              type="radio"
              className="sr-only"
              name={name}
              value={v}
              checked={v === value}
              onChange={() => onChange(v)}
            />
            {Icon && <Icon className="size-4 shrink-0" aria-hidden="true" />}
            {text}
          </label>
        ))}
      </div>
    </fieldset>
  )
}

export { Segmented }
