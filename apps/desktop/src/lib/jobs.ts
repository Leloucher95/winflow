import type { JobRow } from "../bindings/JobRow";

/** Status of a queued/running job as shown in Historique (spec §6.6.8). */
export function jobStatusLabel(job: JobRow): string {
  if (job.state === "running") {
    if (!job.frozen) return "Attente de fin d'écriture";
    return `En cours (étape ${job.stepIndex + 1}/${job.stepCount ?? "?"})`;
  }
  if (job.attempts === 0) return "En attente";
  const date = new Date(job.nextAttemptAt);
  const time = Number.isNaN(date.getTime())
    ? job.nextAttemptAt
    : date.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  return `Nouvel essai à ${time} (${job.attempts + 1}/${job.maxAttempts})`;
}
