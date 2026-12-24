import { useState } from "react";
import type { Rule } from "./bindings/Rule";
import { RuleEditor } from "./features/editor/RuleEditor";
import { HistoryPage } from "./features/history/HistoryPage";
import { RulesPage } from "./features/rules/RulesPage";
import { PauseBanner } from "./features/shell/PauseBanner";
import { PowerBanner } from "./features/shell/PowerBanner";
import { Sidebar, type Page } from "./features/shell/Sidebar";
import { useAgentStatus } from "./features/shell/useAgentStatus";

export default function App() {
  const [page, setPage] = useState<Page>("rules");
  /** The rule open in the editor (`undefined`: a new one), or `null`. */
  const [editing, setEditing] = useState<Rule | undefined | null>(null);
  const { status, refresh } = useAgentStatus();
  return (
    <div className="flex h-screen flex-col">
      {status?.pendingPower && <PowerBanner pending={status.pendingPower} refresh={refresh} />}
      {status && (status.pause || status.heldFiles > 0) && (
        // A new banner once the pause is over: an error of the pause does not outlive it.
        <PauseBanner key={status.pause ? "pause" : "held"} status={status} refresh={refresh} />
      )}
      {editing !== null ? (
        <div className="min-h-0 flex-1">
          <RuleEditor initial={editing} onDone={() => setEditing(null)} onCancel={() => setEditing(null)} />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1">
          <Sidebar page={page} onPage={setPage} status={status} refresh={refresh} />
          <main className="min-w-0 flex-1 overflow-y-auto p-6">
            {page === "rules" ? <RulesPage onEdit={setEditing} /> : <HistoryPage />}
          </main>
        </div>
      )}
    </div>
  );
}
