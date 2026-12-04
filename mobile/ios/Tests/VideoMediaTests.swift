// VideoMediaCore (Backplane/VideoMediaCore.swift): video extension detection and duration formatting.
// Compiled with VideoMediaCore.swift alone, outside the app (as the other iOS unit tests).
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") {
    if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") }
}

for n in ["clip.mp4", "demo.MOV", "screen.m4v", "capture.webm", "phone.3gp", "rec.mkv"] {
    check(VideoMediaCore.isVideo(name: n), "isVideo(\(n))")
}
for n in ["photo.jpg", "diagram.png", "spec.pdf", "noext", ""] {
    check(!VideoMediaCore.isVideo(name: n), "!isVideo(\(n))")
}

check(VideoMediaCore.formatDuration(0) == "", "duration 0")
check(VideoMediaCore.formatDuration(-5) == "", "duration negative")
check(VideoMediaCore.formatDuration(.nan) == "", "duration nan")
check(VideoMediaCore.formatDuration(9.2) == "0:09", "duration 9.2s", VideoMediaCore.formatDuration(9.2))
check(VideoMediaCore.formatDuration(65.0) == "1:05", "duration 65s", VideoMediaCore.formatDuration(65.0))
check(VideoMediaCore.formatDuration(3661.0) == "1:01:01", "duration 3661s", VideoMediaCore.formatDuration(3661.0))

print("VideoMediaTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
