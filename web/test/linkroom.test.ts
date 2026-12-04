import { expect, test } from "bun:test";
import { swarmOfRoomLink } from "../src/linkroom";

// A swarm Bub links to (`backplane://room/<id>` or `backplane://conv/room%3A<id>`): the hub resolves it to its room and says it is a swarm.
test("a room link to a swarm opens its board, a plain room does not", () => {
  expect(swarmOfRoomLink({ room: "r1796352091-3612551", swarm: true })).toBe("r1796352091-3612551");
  expect(swarmOfRoomLink({ room: "r2", swarm: false })).toBe("");
  expect(swarmOfRoomLink({ room: "r2" })).toBe("");
  expect(swarmOfRoomLink({ swarm: true })).toBe("");
});
