import type { Day } from "../bindings/Day";
import type { Trigger } from "../bindings/Trigger";

export const DAYS: Day[] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
export const DAY_LETTERS: Record<Day, string> = { mon: "L", tue: "M", wed: "M", thu: "J", fri: "V", sat: "S", sun: "D" };
export const DAY_NAMES: Record<Day, string> = {
  mon: "Lundi",
  tue: "Mardi",
  wed: "Mercredi",
  thu: "Jeudi",
  fri: "Vendredi",
  sat: "Samedi",
  sun: "Dimanche",
};
const DAY_SHORT: Record<Day, string> = { mon: "Lun", tue: "Mar", wed: "Mer", thu: "Jeu", fri: "Ven", sat: "Sam", sun: "Dim" };

/** One-line description of a trigger. */
export function triggerSummary(t: Trigger): string {
  const folders = t.type === "idle" ? "" : t.folders.filter(Boolean).join(", ");
  switch (t.type) {
    case "fileAppeared":
      return folders;
    case "atTime": {
      const when = t.date
        ? `Le ${t.date} à ${t.time}`
        : t.days.length === 0
          ? `Chaque jour à ${t.time}`
          : `${DAYS.filter((d) => t.days.includes(d)).map((d) => DAY_SHORT[d]).join(", ")} à ${t.time}`;
      return folders ? `${when} · ${folders}` : when;
    }
    case "idle": {
      const limits = [
        t.maxNetworkKibPerS !== null && `< ${t.maxNetworkKibPerS} Kio/s`,
        t.maxCpuPercent !== null && `< ${t.maxCpuPercent} % CPU`,
      ].filter(Boolean);
      return `Inactif ${t.minutes} min` + (limits.length ? ` (${limits.join(", ")})` : "");
    }
  }
}
