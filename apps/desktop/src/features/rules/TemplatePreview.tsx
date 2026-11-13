import { useEffect, useState } from "react";
import { previewTemplate } from "../../api";

const SAMPLE_FILE = "scan.pdf";
const DEBOUNCE_MS = 300;

/** « Aperçu : … » of a rename template on `scan.pdf`, or the template error in red. */
export function TemplatePreview({ template }: { template: string }) {
  const [state, setState] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    let cancelled = false;
    const timer = setTimeout(() => {
      previewTemplate(template, SAMPLE_FILE)
        .then((name) => !cancelled && setState({ ok: true, text: `Aperçu : ${name}` }))
        .catch((e) => !cancelled && setState({ ok: false, text: String(e) }));
    }, DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [template]);

  if (!state) return null;
  return <p className={state.ok ? "text-sm text-muted-foreground" : "text-sm text-destructive"}>{state.text}</p>;
}
