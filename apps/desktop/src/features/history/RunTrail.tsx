import type { ReactNode } from "react";
import { FolderDownIcon, TriangleAlertIcon, type LucideIcon } from "lucide-react";
import type { RunRow } from "../../bindings/RunRow";
import { baseName } from "../../lib/flow";
import { stepIcon, stepLabel, TONE_CLASS, type Tone } from "../../lib/kinds";
import { cn } from "@/lib/utils";

/** The path a file took, step by step. A run stops at its failed step: nothing follows it. */
export function RunTrail({ run }: { run: RunRow }) {
  return (
    <div className="flex flex-col gap-2">
      <ol className="flex flex-col">
        {run.sourcePath && (
          <Stop icon={FolderDownIcon} tone="when" title="Fichier arrivé">
            {" : "}
            <FilePlace path={run.sourcePath} />
          </Stop>
        )}
        {run.steps.map((s, i) => (
          <Stop key={i} icon={stepIcon(s.action)} tone={s.action === "branch" ? "if" : "then"} title={stepLabel(s.action)}>
            {s.label && ` · Cas : ${s.label}`}
            {s.error ? (
              <span className="text-destructive">
                {" "}
                <TriangleAlertIcon data-testid="failed" className="inline size-3.5 align-[-2px]" aria-hidden="true" />
                {"Échec : "}
                <span className="break-words">{s.error}</span>
              </span>
            ) : (
              s.output &&
              s.output !== s.input && (
                <>
                  {" : "}
                  <FilePlace path={s.output} />
                </>
              )
            )}
          </Stop>
        ))}
      </ol>
      {run.error && run.steps.length === 0 && <p className="text-destructive">{run.error}</p>}
      {run.finalPath && <p className="break-all text-muted-foreground">Fichier final : {run.finalPath}</p>}
    </div>
  );
}

function Stop({ icon: Icon, tone, title, children }: { icon: LucideIcon; tone: Tone; title: string; children: ReactNode }) {
  return (
    <li className="relative flex items-start gap-2.5 pb-2.5 not-last:before:absolute not-last:before:top-7 not-last:before:bottom-0 not-last:before:left-3.5 not-last:before:w-px not-last:before:bg-border">
      <span className={cn("flex size-7 shrink-0 items-center justify-center rounded-md", TONE_CLASS[tone])}>
        <Icon className="size-4" aria-hidden="true" />
      </span>
      <span className="min-w-0 pt-1">
        <span className="font-medium">{title}</span>
        {children}
      </span>
    </li>
  );
}

function FilePlace({ path }: { path: string }) {
  const name = baseName(path);
  return (
    <span className="break-all">
      {name}
      <span className="text-muted-foreground"> dans {path.slice(0, -name.length - 1)}</span>
    </span>
  );
}
