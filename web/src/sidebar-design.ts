export type DesignPaths = { root?: string; pcb?: string; sch?: string };
export type DesignFiles = () => Promise<DesignPaths>;
type Design = "board" | "schematic";

interface DesignHost {
  current(): string;
  visible(thread: string, kind: Design): boolean;
  focus(): void;
  select(thread: string, show: (files?: DesignFiles) => void): Promise<void>;
  create(project: string, select: (thread: string) => Promise<void>): Promise<void>;
  open(kind: Design, thread: string, files?: DesignFiles): void;
  generation(): number;
}

// The shortcut supplies the destination in place of restoring the thread's
// last pane. Nothing after the thread.open reply should change the viewer.
export function sidebarDesign(host: DesignHost) {
  let latest = 0;
  return (project: string, thread: string | undefined, kind: Design) => {
    const press = ++latest;
    const generation = host.generation();
    const select = async (id: string) => {
      if (press !== latest || generation !== host.generation()) return;
      if (id === host.current()) {
        if (host.visible(id, kind)) host.focus();
        else host.open(kind, id);
        return;
      }
      await host.select(id, files => {
        if (press === latest && host.current() === id) host.open(kind, id, files);
      });
    };
    return thread ? select(thread) : host.create(project, select);
  };
}

// The viewer and the management strip can need the same paths, in either
// order. Share just this selection's request, never a later press or retry.
export function designFiles<T>(load: () => Promise<T>) {
  let pending: Promise<T> | undefined;
  return () => pending ??= load();
}
