// Sent messages with pictures on disk (Backplane/SentPhotos.swift). Android: SentPhotosTest.kt, the same cases. Compiled with that file alone, outside
// the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
let fm = FileManager.default
func fresh() -> URL { fm.temporaryDirectory.appendingPathComponent("sent-photos-" + UUID().uuidString) }
func message(_ id: String, _ at: Int = 1, hub: String = "h", size: Int = 1000, key: String? = "k") -> SentPhotos.Message {
    .init(hub: hub, thread: "t1", clientId: id, words: "words", text: "words\n\n[attachment: /a b]", at: at, pictures: [.init(key: key, name: "photo-1.jpg", mime: "image/jpeg", data: Data((0..<size).map { UInt8($0 & 255) }))],
          replyTo: ["id": "m1", "text": "quoted"], voice: "{\"stt\":\"x\"}", files: [.init(name: "a b", path: "/a b")], older: ["o1", "o2"])
}
do { let d = fresh(); check(SentPhotos(dir: d).keep(message("a")), "kept"); check(SentPhotos(dir: d).of("h") == [message("a")], "comes back as it was")
    SentPhotos(dir: d).keep(message("b", key: nil)); check(SentPhotos(dir: d).one("b") == message("b", key: nil) && SentPhotos(dir: d).one("c") == nil, "one, without a key")
    check((try? d.resourceValues(forKeys: [.isExcludedFromBackupKey]))?.isExcludedFromBackup == true, "no part of the backups"); try? fm.removeItem(at: d) }
do { let d = fresh(), s = SentPhotos(dir: d); s.keep(message("z", 1)); s.keep(message("a", 3)); s.keep(message("m", 2)); s.keep(message("x", 0, hub: "other"))
    check(s.of("h").map(\.clientId) == ["z", "m", "a"], "in the order sent"); s.drop("m"); check(s.of("h").map(\.clientId) == ["z", "a"], "dropped")
    s.forget("h"); check(s.of("h").isEmpty && s.of("other").count == 1, "only the forgotten hub's go"); try? fm.removeItem(at: d) }
// "Not sent" outlives the app and waits for the person; Retry takes the mark away; Remove leaves nothing
do { let d = fresh(), s = SentPhotos(dir: d); s.keep(message("a")); s.keep(message("b", 2)); s.notSent("a", true); s.notSent("gone", true)
    check(SentPhotos(dir: d).of("h").map(\.notSent) == [true, false] && s.one("a")?.notSent == true, "not sent outlives the app")
    check(Set((try? fm.contentsOfDirectory(atPath: d.path)) ?? []) == ["a", "b"], "no mark without a message")
    s.notSent("a", false); check(SentPhotos(dir: d).one("a")?.notSent == false, "Retry: it goes on"); s.notSent("a", true); s.drop("a"); s.drop("b")
    check((try? fm.contentsOfDirectory(atPath: d.path)) == [], "Remove leaves nothing"); try? fm.removeItem(at: d) }
do { let d = fresh(), s = SentPhotos(dir: d, cap: 4_000); check(s.keep(message("a", size: 2_000)) && !s.keep(message("b", size: 3_000)), "not over the cap")
    check(s.of("h").map(\.clientId) == ["a"], "the first stays"); s.drop("a"); check(s.keep(message("b", size: 3_000)), "room again"); try? fm.removeItem(at: d) }
// a disk that takes nothing: it says so, and leaves nothing half
do { let d = fresh(), s = SentPhotos(dir: d); try? Data("a file where the folder should be".utf8).write(to: d)
    check(!s.keep(message("a")) && s.of("h").isEmpty && s.one("a") == nil, "a failed write only means not kept"); s.drop("a"); s.forget("h"); try? fm.removeItem(at: d) }
do { let d = fresh(), s = SentPhotos(dir: d); s.keep(message("a")); try? fm.setAttributes([.posixPermissions: 0o500], ofItemAtPath: d.path); let ok = s.keep(message("b", 2)); try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: d.path)
    check(!ok && s.of("h").map(\.clientId) == ["a"], "a folder that takes no more: what is there stays"); try? fm.removeItem(at: d) }
// A partial restore or an unreadable file must not erase the rest of the message.
do { let d = fresh(), s = SentPhotos(dir: d); defer { try? fm.removeItem(at: d) }
    s.keep(message("a")); s.keep(message("b"))
    for (name, hub) in [("a/message.json", "other"), ("b/0", "h")] {
        let file = d.appendingPathComponent(name), held = d.appendingPathComponent("held")
        try fm.moveItem(at: file, to: held)
        check(!s.of(hub).contains { $0.clientId == String(name.prefix(1)) }, "skip incomplete")
        try? fm.moveItem(at: held, to: file)
        check(s.one(String(name.prefix(1))) == message(String(name.prefix(1))), "restored " + name)
    }
}
// Interrupted writes stay hidden.
do { let d = fresh(), s = SentPhotos(dir: d); for (i, id) in ["a", "b", "c", "d"].enumerated() { s.keep(message(id, i)) }
    try? fm.moveItem(at: d.appendingPathComponent("a"), to: d.appendingPathComponent("a.tmp")); try? fm.removeItem(at: d.appendingPathComponent("b/0")); try? Data(count: 10).write(to: d.appendingPathComponent("c/0"))
    check(s.of("h").map(\.clientId) == ["d"], "a half one does not come back"); try? fm.removeItem(at: d) }
do { let d = fresh(); defer { try? fm.removeItem(at: d) }
    let day = 86_400.0
    var clock = Date()
    let s = SentPhotos(dir: d, cap: 5_000, now: { clock })
    check(s.keep(message("a", size: 3000)), "seed")
    let tmp = d.appendingPathComponent("x.tmp"), picture = d.appendingPathComponent("a/0")
    try fm.createDirectory(at: tmp, withIntermediateDirectories: true)
    try Data(count: 2900).write(to: picture)
    clock = Date().addingTimeInterval(day / 2)
    check(s.of("h").isEmpty && fm.fileExists(atPath: tmp.path), "young stage stays")
    clock.addTimeInterval(day)
    check(!s.keep(message("b", size: 3000)) && !fm.fileExists(atPath: tmp.path), "old stage goes")
    clock.addTimeInterval(14 * day)
    check(s.keep(message("b", size: 3000)), "damaged message stops counting")
    try Data(count: 3000).write(to: picture)
    check(s.one("a") != nil && !s.keep(message("c", size: 3000)), "restored and counted")
}
print("sent photos: \(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
