import { useState } from "react";
import { Button } from "@/components/ui/button";
import { AgentBanner } from "./features/agent/AgentBanner";
import { AutostartToggle } from "./features/agent/AutostartToggle";
import { HistoryPage } from "./features/history/HistoryPage";
import { RulesPage } from "./features/rules/RulesPage";

type Tab = "rules" | "history";

export default function App() {
  const [tab, setTab] = useState<Tab>("rules");
  return (
    <div className="mx-auto flex max-w-5xl flex-col gap-4 p-6">
      <AgentBanner />
      <header className="flex items-center justify-between">
        <h1 className="text-2xl font-semibold">Winflow</h1>
        <nav className="flex gap-2" aria-label="Sections">
          <Button variant={tab === "rules" ? "default" : "ghost"} onClick={() => setTab("rules")}>
            Règles
          </Button>
          <Button variant={tab === "history" ? "default" : "ghost"} onClick={() => setTab("history")}>
            Historique
          </Button>
        </nav>
      </header>
      <main>{tab === "rules" ? <RulesPage /> : <HistoryPage />}</main>
      <footer className="border-t pt-3">
        <AutostartToggle />
      </footer>
    </div>
  );
}
