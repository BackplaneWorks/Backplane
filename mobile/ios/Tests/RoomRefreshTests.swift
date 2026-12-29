import Foundation

// swiftc RoomRefresh.swift main.swift (scripts/mobile/ios-unit-tests.sh):
// room polling token lifecycle, error classification, and response application.
var wrong = 0
func check(_ ok: Bool, _ what: String) { if !ok { wrong += 1; print("FAIL", what) } }

// Polling is active only when the scene is active AND the hub socket is online.
check(RoomRefresh.token(room: "r2", active: false, online: true, connection: 1, revision: 0) == nil, "inactive/background pauses polling")
check(RoomRefresh.token(room: "r2", active: true, online: false, connection: 1, revision: 0) == nil, "offline/connecting pauses polling")
check(RoomRefresh.token(room: "r2", active: false, online: false, connection: 1, revision: 0) == nil, "background+offline pauses polling")

let t1 = RoomRefresh.token(room: "r2", active: true, online: true, connection: 1, revision: 0)
check(t1 == RoomRefresh(room: "r2", connection: 1, revision: 0), "active+online produces token")

// Any room change, reconnect, or send/delete revision produces a distinct token so polling restarts immediately.
let tReconnect = RoomRefresh.token(room: "r2", active: true, online: true, connection: 2, revision: 0)
let tMoved = RoomRefresh.token(room: "r2", active: true, online: true, connection: 1, revision: 1)
let tOtherRoom = RoomRefresh.token(room: "r3", active: true, online: true, connection: 1, revision: 0)
check(t1 != tReconnect, "reconnect changes token")
check(t1 != tMoved, "send or delete revision changes token")
check(t1 != tOtherRoom, "switching rooms changes token")

// Only an explicit `ROOM_DELETED` error code counts as confirmed room deletion.
check(RoomRefresh.isRoomDeleted(code: "ROOM_DELETED"), "confirmed ROOM_DELETED error detected")
check(!RoomRefresh.isRoomDeleted(code: "ERROR"), "untyped ERROR (e.g. startup/mirror unknown room) stays transient")
check(!RoomRefresh.isRoomDeleted(code: "OFFLINE"), "offline is transient")
check(!RoomRefresh.isRoomDeleted(code: "TIMEOUT"), "timeout is transient")

guard let t1, let tReconnect, let tMoved, let tOtherRoom else { exit(1) }

let existing = ["m1", "m2"]

// A transient failure must keep existing posts visible instead of blanking the room.
check(RoomRefresh.apply(existing: existing, outcome: .transientFailure, started: t1, current: t1) == existing, "transient failure preserves existing posts")

// An authoritative empty page ([]) replaces existing posts (e.g. last post deleted).
check(RoomRefresh.apply(existing: existing, outcome: .posts([]), started: t1, current: t1) == [], "authoritative empty page clears posts")

// Confirmed room deletion clears stale posts.
check(RoomRefresh.apply(existing: existing, outcome: .deleted, started: t1, current: t1) == [], "deleted room clears stale posts")

// A fresh non-empty page replaces existing posts when the token still matches.
check(RoomRefresh.apply(existing: existing, outcome: .posts(["m1", "m2", "m3"]), started: t1, current: t1) == ["m1", "m2", "m3"], "fresh page updates posts")

// A stale response from an earlier connection, earlier revision, other room, or while offline/backgrounded is ignored.
check(RoomRefresh.apply(existing: existing, outcome: .posts(["old"]), started: t1, current: tReconnect) == existing, "stale connection response ignored")
check(RoomRefresh.apply(existing: existing, outcome: .posts(["old"]), started: t1, current: tMoved) == existing, "stale pre-send/delete response ignored")
check(RoomRefresh.apply(existing: existing, outcome: .posts(["other"]), started: t1, current: tOtherRoom) == existing, "other room response ignored")
check(RoomRefresh.apply(existing: existing, outcome: .deleted, started: t1, current: tOtherRoom) == existing, "deleted response for previous room ignored")
check(RoomRefresh.apply(existing: existing, outcome: .posts([]), started: t1, current: nil) == existing, "response arriving while offline/backgrounded ignored")

print(wrong == 0 ? "ok" : "\(wrong) failed")
exit(wrong == 0 ? 0 : 1)
