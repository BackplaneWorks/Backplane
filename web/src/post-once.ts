// A swarm post that ended in an error may still have reached the hub: the answer was late or the line fell. The words stay in the
// form, and posting them again unchanged is the same post to the hub, which makes one with a known id once (as SentOnce for messages).
export interface PostPart { name: string; data: string }

export class PostOnce {
  private readonly open = new Map<string, { what: string; clientId: string }>();

  /** The id for this post to `room`: the one it already went out with, when nothing in it has changed since. */
  start(room: string, text: string, parts: ReadonlyArray<PostPart>, newId: () => string): string {
    const what = JSON.stringify([text.trim(), ...parts.map((p) => [p.name, p.data])]);
    const last = this.open.get(room);
    if (last?.what === what) return last.clientId;
    const clientId = newId();
    this.open.set(room, { what, clientId });
    return clientId;
  }

  /** The hub has it: the same words again are a new post. */
  done(room: string): void { this.open.delete(room); }
}
