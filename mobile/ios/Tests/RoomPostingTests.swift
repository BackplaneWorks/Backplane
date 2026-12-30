import Foundation

// swiftc RoomPosting.swift main.swift (scripts/mobile/ios-unit-tests.sh):
// a room's post on its way and the draft typed meanwhile never touch each other.
var wrong = 0
func check(_ ok: Bool, _ what: String) { if !ok { wrong += 1; print("FAIL", what) } }

var disk: [String: String] = [:]
func open(_ box: String = "hub room/r1") -> RoomPosting {
    RoomPosting(box: box, get: { disk[$0] }, put: { disk[$0] = $1.isEmpty ? nil : $1 })
}
let box = "hub room/r1", key = RoomPosting.postKey("hub room/r1")
let a = Data([1]), b = Data([2])

// the draft is on disk as it is typed; white space alone is no post
disk[box] = "kept"
let r = open()
check(r.draft == "kept", "the draft is restored")
r.draft = " \n"; check(r.begin() == nil && r.draft == " \n", "white space alone is no post")

// Post empties the field at once; what is typed and attached next is apart
r.draft = " first "; r.images = [a]
let first = r.begin(id: "p1")
check(first == .init(id: "p1", text: "first", images: [a]), "the post is what was typed")
check(r.draft.isEmpty && r.images.isEmpty && r.sending, "the field is free at once")
check(disk[box] == nil && disk[key] == "p1\nfirst", "on disk as the post, no longer as the draft")
r.draft = "second"; r.images = [b]
check(r.begin() == nil && r.retry() == nil, "no second post while one is on its way")
r.remove(); check(r.post == first, "one on its way is not removed")

// refused: the correction stays, Retry sends the original under its id
r.answered("p1", error: "The hub did not answer")
check(!r.sending && r.error == "The hub did not answer" && r.post == first, "it waits for the person")
check(r.draft == "second" && r.images == [b] && disk[box] == "second", "a failure leaves the draft")
check(r.begin() == nil, "the correction does not overtake it")
check(r.retry() == first && r.sending && r.error.isEmpty, "Retry is the same post")
check(r.retry() == nil, "one Retry at a time")

// a late yes clears only the post, also when the same words were typed again
r.draft = "first"
r.answered("p1", error: nil)
check(r.post == nil && !r.sending && disk[key] == nil, "sent")
check(r.draft == "first" && r.images == [b] && disk[box] == "first", "a late answer leaves the draft")

// the room shows it before (or without) the answer; an old answer does not touch the next post
_ = r.begin(id: "p2")
r.seen(["p1", "xp2"]); check(r.post?.id == "p2", "another post's id is not it")
r.seen(["p1", "p2"]); check(r.post == nil, "shown in the room is sent")
r.draft = "third"; _ = r.begin(id: "p3")
r.answered("p2", error: "TIMEOUT"); check(r.sending && r.post?.id == "p3", "an old answer changes nothing")
r.seen(["pm1.p3"]); check(r.post == nil, "a swarm on another machine names it with a prefix")

// the app ended on the way: not sent, its words and id kept, the draft beside it
r.draft = "one\ntwo"; _ = r.begin(id: "p4"); r.draft = "next"
let again = open()
check(again.post == .init(id: "p4", text: "one\ntwo", images: []) && !again.sending, "restored as not sent")
check(again.draft == "next", "with the draft beside it")
check(open("hub room/r2").post == nil, "each room has its own")
again.remove(); check(again.post == nil && disk[key] == nil && again.draft == "next", "Remove takes only the post")

// a picture alone
r.answered("p4", error: nil); r.draft = ""; r.images = [a]
check(r.begin(id: "p5") == .init(id: "p5", text: "", images: [a]) && disk[key] == nil, "a picture alone is a post")

print(wrong == 0 ? "ok room posting" : "\(wrong) wrong"); exit(wrong == 0 ? 0 : 1)
