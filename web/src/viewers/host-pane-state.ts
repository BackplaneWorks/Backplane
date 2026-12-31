export type ViewerTarget = { path?: string; line?: number };

/** A System or Files rail button can own a pane showing a different page. */
export class PaneDestination {
  constructor(readonly rail: string, public target?: ViewerTarget, public page = rail) {}

  navigate(page: string, path: string): void {
    if (!page || (this.page === page && (this.target?.path ?? "") === path)) return;
    this.page = page;
    this.target = path ? { path } : undefined;
  }
}
