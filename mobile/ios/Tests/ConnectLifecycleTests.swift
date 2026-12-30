import Foundation

var passed = 0
var failed = 0

func check(_ cond: Bool, _ name: String, _ got: Any = "") {
    if cond {
        passed += 1
    } else {
        failed += 1
        print("FAIL \(name): got \(got)")
    }
}

var photos = PhotoBatch()
let press = PhotoBatch.Press(hub: "home", thread: "A", draft: "/spawn test")
func readyToSend() -> Bool { press.ready(photos, hub: "home", thread: "A", text: "/spawn test") }
let slow = photos.begin()
check(!readyToSend(), "a delayed picture holds Send")
let fast = photos.begin()
check(photos.finish(fast, complete: true) && !readyToSend(), "second finished first")
check(photos.finish(slow, complete: true) && readyToSend(), "both photos ready for spawn")
check(!press.ready(photos, hub: "home", thread: "B", text: press.draft), "changed thread")
check(!press.ready(photos, hub: "away", thread: "A", text: press.draft), "changed hub")
check(!press.ready(photos, hub: "home", thread: "A", text: "new"), "changed draft")
let broken = photos.begin(), other = photos.begin()
check(photos.finish(broken, complete: false) && !readyToSend(), "one photo failed")
check(photos.finish(other, complete: true) && !photos.busy && !readyToSend(), "last success cannot send a partial batch")
let expired = photos.begin()
photos.expire()
check(!photos.busy && !readyToSend() && !photos.finish(expired, complete: true), "timeout releases Send and drops late result")

check(ConnectLifecycle.ownsDraft("/intent", visible: "/intent", saved: "/intent"), "unchanged command")
check(!ConnectLifecycle.ownsDraft("/intent", visible: "next", saved: "/intent"), "new visible draft")
check(!ConnectLifecycle.ownsDraft("/intent", visible: "/intent", saved: "next"), "edited in reopened thread")
check(!ConnectLifecycle.ownsDraft("/intent", visible: "/intent", saved: nil), "already cleared")
var folderRead = FolderRead()
let homeRead = folderRead.begin()
folderRead.edited = true
check(folderRead.accepts(homeRead) && !folderRead.fillsPath(homeRead), "show the home listing but keep the typed path")
let folderA = folderRead.begin(), folderB = folderRead.begin()
check(!folderRead.accepts(folderA) && folderRead.fillsPath(folderB), "last folder tap fills the list and untouched field")

// 1. Cold launch race: scenePhase -> .active 100ms after init connect() must NOT kill the in-flight handshake.
let coldActive = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "connecting", needsRepair: false,
    hasTask: true, hasSyncedLists: false, secondsSinceConnectStart: 0.1, secondsSinceHeard: 0.1
)
check(coldActive == .waitInFlight, "cold launch in-flight connect preserved", coldActive)

// 2. Stale prewarm/background .connecting (>= 5s) IS replaced immediately on foreground.
let staleConnecting = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "connecting", needsRepair: false,
    hasTask: true, hasSyncedLists: false, secondsSinceConnectStart: 6.0, secondsSinceHeard: 6.0
)
check(staleConnecting == .reconnect, "stale connecting replaced on foreground", staleConnecting)

// 3. Online socket whose initial synchronise never completed triggers resync instead of staying blank.
let halfSynced = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "online", needsRepair: false,
    hasTask: true, hasSyncedLists: false, secondsSinceConnectStart: 1.0, secondsSinceHeard: 2.0
)
check(halfSynced == .resync, "online without listSub/listsLoaded triggers resync", halfSynced)

// 4. Online socket that is healthy and synced does fast ping check.
let healthy = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "online", needsRepair: false,
    hasTask: true, hasSyncedLists: true, secondsSinceConnectStart: 10.0, secondsSinceHeard: 5.0
)
check(healthy == .ping, "healthy online socket pings", healthy)

// 5. Online socket silent > 20s reconnects immediately.
let staleOnline = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "online", needsRepair: false,
    hasTask: true, hasSyncedLists: true, secondsSinceConnectStart: 30.0, secondsSinceHeard: 25.0
)
check(staleOnline == .reconnect, "silent >20s online socket reconnects", staleOnline)

// 6. Keychain prewarm recovery: no link on foreground retries Keychain unless explicitly unpaired.
let prewarmMissing = ConnectLifecycle.foregroundAction(
    hasLink: false, explicitlyUnpaired: false, conn: "offline", needsRepair: false,
    hasTask: false, hasSyncedLists: false, secondsSinceConnectStart: nil, secondsSinceHeard: 0
)
check(prewarmMissing == .reloadPairing, "missing link retries pairing store", prewarmMissing)

let unpaired = ConnectLifecycle.foregroundAction(
    hasLink: false, explicitlyUnpaired: true, conn: "offline", needsRepair: false,
    hasTask: false, hasSyncedLists: false, secondsSinceConnectStart: nil, secondsSinceHeard: 0
)
check(unpaired == .none, "explicitly unpaired does not reload", unpaired)

// 7. Needs repair does not spam reconnect on foreground.
let repair = ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "offline", needsRepair: true,
    hasTask: false, hasSyncedLists: false, secondsSinceConnectStart: nil, secondsSinceHeard: 0
)
check(repair == .none, "needsRepair does not auto-reconnect", repair)

// 8. Watchdog enforces 10s connect timeout (not 40s) with 2s polling while connecting.
check(
    ConnectLifecycle.watchdogAction(conn: "connecting", secondsSinceConnectStart: 4.0, secondsSinceHeard: 4.0) == .sleep(seconds: 2),
    "connecting polls every 2s before 10s"
)
check(
    ConnectLifecycle.watchdogAction(conn: "connecting", secondsSinceConnectStart: 10.5, secondsSinceHeard: 10.5) == .timeout(reason: "The hub did not answer"),
    "connecting times out at 10s"
)
check(
    ConnectLifecycle.watchdogAction(conn: "online", secondsSinceConnectStart: 20.0, secondsSinceHeard: 15.0) == .sleep(seconds: 10),
    "online polls every 10s"
)
check(
    ConnectLifecycle.watchdogAction(conn: "online", secondsSinceConnectStart: 50.0, secondsSinceHeard: 41.0) == .timeout(reason: "silent"),
    "online times out after 40s silence"
)
check(
    ConnectLifecycle.watchdogAction(conn: "offline", secondsSinceConnectStart: nil, secondsSinceHeard: 100.0) == .stop,
    "offline stops watchdog"
)

// 9. Network path change recovery.
check(
    ConnectLifecycle.networkChangeAction(
        wasSatisfied: false, nowSatisfied: true, interfaceKeyChanged: true,
        conn: "offline", needsRepair: false, hasLink: true, secondsSinceConnectStart: nil
    ) == .reconnect,
    "offline reconnects immediately when network returns"
)
check(
    ConnectLifecycle.networkChangeAction(
        wasSatisfied: nil, nowSatisfied: true, interfaceKeyChanged: true,
        conn: "connecting", needsRepair: false, hasLink: true, secondsSinceConnectStart: 0.3
    ) == .none,
    "initial path callback does not interrupt fresh connect"
)
check(
    ConnectLifecycle.networkChangeAction(
        wasSatisfied: true, nowSatisfied: true, interfaceKeyChanged: true,
        conn: "connecting", needsRepair: false, hasLink: true, secondsSinceConnectStart: 3.0
    ) == .reconnect,
    "interface change after 2s replaces stuck connect"
)
check(
    ConnectLifecycle.networkChangeAction(
        wasSatisfied: true, nowSatisfied: true, interfaceKeyChanged: true,
        conn: "online", needsRepair: false, hasLink: true, secondsSinceConnectStart: 30.0
    ) == .verifyOnline,
    "interface change while online verifies socket"
)

// 10. Delayed closeThread(old) must not clobber newly opened thread's subscription.
check(!ConnectLifecycle.dismissDeleted("t1", open: "t1", accepted: false), "refused delete stays")
check(!ConnectLifecycle.dismissDeleted("t1", open: "t2", accepted: true), "late delete leaves newer thread")
check(ConnectLifecycle.dismissDeleted("t1", open: "t1", accepted: true), "confirmed deletion closes its thread")
check(ConnectLifecycle.shouldCloseActiveThread(closingId: "t1", currentOpenId: "t1") == true, "closing active thread allowed")
check(ConnectLifecycle.shouldCloseActiveThread(closingId: "t1", currentOpenId: "t2") == false, "closing older thread does not kill t2")
check(ConnectLifecycle.shouldCloseActiveThread(closingId: "t1", currentOpenId: nil) == false, "closing when none open is no-op")

// 11. Coming back: how long the hub may be silent before the socket is replaced. `at`: when it answers (nil: never); the dictation goes on until `until`.
func back(_ at: Double?, _ until: Double) async -> (ok: Bool, after: Double) {
    var now = 0.0
    let ok = await ConnectLifecycle.answers(wait: { now += $0 }, answered: { at.map { now >= $0 } ?? false }, dictating: { now < until })
    return (ok, now)
}
for (at, until, ok, after) in [(1.0, 0, true, 1.2), (1.3, 0, false, 1.2), (nil, 0, false, 1.2)] as [(Double?, Double, Bool, Double)] {
    let r = await back(at, until); check(r.ok == ok && abs(r.after - after) < 0.01, "without a dictation the wait is what it was, answer \(String(describing: at))", r)
}
for at in [1.3, 2.5, 4.0, 4.9] { let r = await back(at, 60); check(r.ok && r.after < at + 0.21, "a hub silent for \(at) s keeps the dictation", r) }
let gone = await back(nil, 60); check(!gone.ok && gone.after >= 4.99 && gone.after < 5.21, "a hub that is gone is noticed while dictating", gone)
let ended = await back(nil, 3); check(!ended.ok && ended.after >= 2.99 && ended.after < 3.21, "the short wait counts again once the last words are gone", ended)
check(ConnectLifecycle.foregroundAction(
    hasLink: true, explicitlyUnpaired: false, conn: "online", needsRepair: false,
    hasTask: true, hasSyncedLists: true, secondsSinceConnectStart: 30.0, secondsSinceHeard: 25.0, dictating: true
) == .ping, "a dictation's silent socket is asked first")

check(!ConnectLifecycle.acceptsSearch("a", current: "ab", cancelled: false), "different query")
check(!ConnectLifecycle.acceptsSearch("a", current: "a", cancelled: true), "old search after returning to a")
check(ConnectLifecycle.acceptsSearch("a", current: "a", cancelled: false), "latest result")
check(ConnectLifecycle.callWait("review.page", page: "checks") == 180, "the checks may take three minutes", ConnectLifecycle.callWait("review.page", page: "checks"))
for (m, page) in [("review.page", "bom"), ("review.page", "release"), ("review.tick", ""), ("thread.open", ""), ("viewer.watch", "checks")] {
    check(ConnectLifecycle.callWait(m, page: page) == 25, "\(m) \(page) keeps its limit", ConnectLifecycle.callWait(m, page: page))
}

print("ConnectLifecycleTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
