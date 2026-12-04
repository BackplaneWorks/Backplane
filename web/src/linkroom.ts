// What a room link (`link.resolve` → `{kind: "room", room, swarm}`, native/host/src/data/link.rs) opens on the web: a swarm's board, by its room id.
// The web has no page for a plain room, so one says so instead of opening an empty board.
export function swarmOfRoomLink(res: { room?: string; swarm?: boolean }): string {
  return res.room && res.swarm ? res.room : "";
}
