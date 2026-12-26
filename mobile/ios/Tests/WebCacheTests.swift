import Foundation

// swiftc WebCache.swift main.swift (scripts/mobile/ios-unit-tests.sh): the files of an old web cache go, what lies beside them stays, nothing new is written
var wrong = 0
func check(_ ok: Bool, _ what: String) { if !ok { wrong += 1; print("FAIL", what) } }
let fm = FileManager.default, dir = fm.temporaryDirectory.appendingPathComponent("web-cache-" + UUID().uuidString, isDirectory: true)
try! fm.createDirectory(at: dir.appendingPathComponent("fsCachedData"), withIntermediateDirectories: true)
try! fm.createDirectory(at: dir.appendingPathComponent("com.apple.metal"), withIntermediateDirectories: true)
for n in ["Cache.db", "Cache.db-wal", "Cache.db-shm", "fsCachedData/A1", "com.apple.metal/keep"] { try! Data("x".utf8).write(to: dir.appendingPathComponent(n)) }
WebCache.clear(dir)
check(try! fm.contentsOfDirectory(atPath: dir.path) == ["com.apple.metal"], "only the cache's own files go")
check(fm.fileExists(atPath: dir.appendingPathComponent("com.apple.metal/keep").path), "what lies beside them is whole")
WebCache.clear(dir); WebCache.clear(dir.appendingPathComponent("nothing here"))
try! fm.removeItem(at: dir)

WebCache.memoryOnly()
check(URLCache.shared.diskCapacity == 0 && URLCache.shared.memoryCapacity > 0, "memory only")
check(URLSession.shared.configuration.urlCache?.diskCapacity == 0, "URLSession.shared has it")
check(URLSessionConfiguration.default.urlCache?.diskCapacity == 0, "and so has a session made later")

print(wrong == 0 ? "ok" : "\(wrong) failed"); exit(wrong == 0 ? 0 : 1)
