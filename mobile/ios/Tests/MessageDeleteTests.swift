// MessageDelete (which messages and room posts offer Delete, what the hub is sent, what its removal does). Compiled with
// Backplane/MessageDelete.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh (CI's ios job). Android: MessageDeleteTest.kt.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

check(MessageDelete.of(id: "m1", kind: "user") && MessageDelete.of(id: "a1", kind: "assistant"), "the person's message and the agent's reply offer Delete", "")
check(!MessageDelete.of(id: "live:t1", kind: "assistant", live: true) && !MessageDelete.of(id: "live:t1", kind: "assistant") && !MessageDelete.of(id: "a1", kind: "assistant", live: true), "a reply still being written: none", "")
check(!MessageDelete.of(id: "c-1", kind: "user", sending: true) && !MessageDelete.of(id: "local:7", kind: "user"), "not yet on the hub: none", "")
check(!MessageDelete.of(id: "", kind: "user") && !MessageDelete.of(id: "@working:t1", kind: "assistant"), "no id, or a row that is no message: none", "")
for k in ["tool", "step", "note", "ask", "handoff", "term"] { check(!MessageDelete.of(id: "x1", kind: k), "a \(k) row does not", "") }
check(MessageDelete.post(room: "r1", id: "p1", from: "") && MessageDelete.post(room: "r1", id: "p1", from: "Ada"), "a room's post of the person's or a bot's", "")
check(!MessageDelete.post(room: "r1", id: "p1", from: "hub"), "a guard's own note stays", "")
check(!MessageDelete.post(room: "L~r1", id: "p1", from: "") && !MessageDelete.post(room: "r1", id: "", from: "") && !MessageDelete.post(room: "", id: "p1", from: ""), "another machine's room, or nothing to name: none", "")
check(MessageDelete.param(thread: "t1", id: "m1") == ["thread": "t1", "id": "m1"], "message.delete carries the thread and the entry's id", MessageDelete.param(thread: "t1", id: "m1"))
check(MessageDelete.postParam(room: "r1", id: "p1") == ["room": "r1", "id": "p1"], "room.post.delete carries the room and the post's id", MessageDelete.postParam(room: "r1", id: "p1"))
check(MessageDelete.refusal(" This reply is still being written. Stop the turn or wait for it to finish, then delete it. ", post: false) == "This reply is still being written. Stop the turn or wait for it to finish, then delete it.", "a refusal is the hub's sentence", "")
check(MessageDelete.refusal("", post: false) == "That message is not in this thread (it may already be deleted)." && MessageDelete.refusal("  ", post: true) == "That post is not in this room (it may already be deleted).", "no sentence: it is not there", "")
let l = ["m1", "a1", "m2"]
check(MessageDelete.without(l, id: "a1") { $0 } == ["m1", "m2"], "the hub's entry.removed drops that entry and nothing else", MessageDelete.without(l, id: "a1") { $0 } as Any)
check(MessageDelete.without(l, id: "zz") { $0 } == nil, "nothing to remove: nothing to redraw", "")
check(MessageDelete.without(["m1"], id: "m1") { $0 } == [], "the last message of a thread", "")

print("MessageDelete: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
