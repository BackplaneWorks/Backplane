import type { SandboxRow } from "./sandbox";

/** The hub's rows as the page has them: what is in force and what is chosen, with each project that has a profile of its own; then, folded, the projects
 *  that follow the hub's, and what each profile allows with what this machine can enforce. No row is left out. */
export function sandboxFolds(rows: readonly SandboxRow[]): { shown: SandboxRow[]; projects: SandboxRow[]; details: SandboxRow[] } {
  const shown: SandboxRow[] = [], projects: SandboxRow[] = [], details: SandboxRow[] = [];
  let machine = false;
  for (const r of rows) {
    if (r.label === "What this machine can enforce" && !r.project) machine = true;
    if (r.project) (r.changed ? shown : projects).push(r);
    else if (machine || (/^(Workspace|Strict) allows$/.test(r.label) && !r.path)) details.push(r);
    else if (r.label !== "Projects" || r.path) shown.push(r);
  }
  return { shown, projects, details };
}
