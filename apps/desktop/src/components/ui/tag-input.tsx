import { useId, useState } from "react"
import { XIcon } from "lucide-react"
import { Label } from "@/components/ui/label"

/** A list typed as tags: Enter, a comma or leaving the field adds what was typed. */
function TagInput({
  label,
  value,
  onChange,
  parse,
  placeholder,
}: {
  label: string
  value: string[]
  onChange: (value: string[]) => void
  /** Turns typed (or pasted) text into clean tags. */
  parse: (text: string) => string[]
  placeholder?: string
}) {
  const id = useId()
  const [text, setText] = useState("")
  const add = (typed: string) => {
    const added = parse(typed).filter((t) => !value.includes(t))
    if (added.length > 0) onChange([...value, ...new Set(added)])
    setText("")
  }
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <div className="flex min-h-8 flex-wrap items-center gap-1 rounded-lg border border-input px-1.5 py-1 transition-colors focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50">
        {value.map((tag) => (
          <span key={tag} className="flex items-center gap-0.5 rounded-md bg-muted pl-1.5 font-mono text-xs">
            {tag}
            <button
              type="button"
              aria-label={`Retirer ${tag}`}
              className="rounded-md p-1 text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => onChange(value.filter((t) => t !== tag))}
            >
              <XIcon className="size-3" aria-hidden="true" />
            </button>
          </span>
        ))}
        <input
          id={id}
          className="min-w-16 flex-1 bg-transparent px-1 text-sm outline-none placeholder:text-muted-foreground"
          value={text}
          placeholder={value.length === 0 ? placeholder : undefined}
          onChange={(e) => (e.target.value.includes(",") ? add(e.target.value) : setText(e.target.value))}
          onBlur={() => add(text)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault()
              add(text)
            } else if (e.key === "Backspace" && text === "" && value.length > 0) {
              onChange(value.slice(0, -1))
            }
          }}
        />
      </div>
    </div>
  )
}

export { TagInput }
