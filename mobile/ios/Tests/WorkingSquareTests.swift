import Foundation

// The working square's poses are the desktop's, five steps a second. Run: ios-unit-tests.sh (the argument is native/gpui/src).
func check(_ ok: Bool, _ what: String) { if !ok { print("FAIL \(what)"); exit(1) } }
func near(_ a: Double, _ b: Double) -> Bool { abs(a - b) < 1e-9 }

let poses = WorkingSquare.poses
check(poses.count == 6, "six poses a breath")
for (p, want) in zip(poses, [0, 2.0 / 9, 7.0 / 9, 1, 7.0 / 9, 2.0 / 9]) { check(near(p, want), "pose \(p), not \(want)") }
check(near(Double(poses.count) / WorkingSquare.breath, 5), "five steps a second")
for i in poses.indices { check(abs(poses[i] - poses[(i + 1) % poses.count]) > 0.2, "step \(i) shows") }
check(near(WorkingSquare.size(0), 5) && near(WorkingSquare.size(1), WorkingSquare.side), "5 to 12 points")
check(near(WorkingSquare.opacity(0), 0.45) && near(WorkingSquare.opacity(1), 1), "pale to full")

// what the desktop's source says, so the two cannot drift apart unseen
let src = CommandLine.arguments[1]
let part = try String(contentsOfFile: src + "/part.rs", encoding: .utf8), timeline = try String(contentsOfFile: src + "/screens/timeline.rs", encoding: .utf8)
check(part.contains("PULSE: Duration = Duration::from_millis(\(Int((WorkingSquare.step * 1000).rounded())))"), "the desktop's step")
check(part.contains("bounce(ease_in_out)((ms / step * step % \(Int((WorkingSquare.breath * 1000).rounded())))"), "the desktop's breath")
check(timeline.contains("size(px(5. + 7. * d)).opacity(0.45 + 0.55 * d)"), "the desktop's size and opacity")

// and nothing in the row redraws in the app's own process
let style = try String(contentsOfFile: src + "/../../../mobile/ios/Backplane/DataStyle.swift", encoding: .utf8)
check(!style.contains("repeatForever"), "no SwiftUI animation without an end")
print("working square ok")
