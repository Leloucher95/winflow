/** What follows « en pause »: when it ends, with the day unless it is today. Empty without an end. */
export function untilText(until: string | null, now = new Date()): string {
  if (until === null) return "";
  const end = new Date(until);
  const time = end.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  if (end.toDateString() === now.toDateString()) return ` jusqu'à ${time}`;
  return ` jusqu'au ${end.toLocaleDateString("fr-FR", { weekday: "long", day: "numeric", month: "long" })} à ${time}`;
}
