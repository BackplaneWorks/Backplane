#if targetEnvironment(simulator)
import XCTest

// Time the existing picture run. Both endpoints include XCTest synchronization.
// Keep observations per case, including unsuccessful attempts, out of the app.
enum MatrixTiming {
    static func record(_ metric: String, since start: TimeInterval, file: URL,
                       sample: String = "", succeeded: Bool = true) {
        let elapsed = (ProcessInfo.processInfo.systemUptime - start) * 1000
        let row: [String: Any] = ["metric": metric, "ms": elapsed,
                                  "sample": sample, "succeeded": succeeded]
        do {
            var data = try JSONSerialization.data(withJSONObject: row, options: [.sortedKeys])
            data.append(10)
            if !FileManager.default.fileExists(atPath: file.path) {
                try data.write(to: file, options: .withoutOverwriting)
            } else {
                let handle = try FileHandle(forWritingTo: file)
                defer { try? handle.close() }
                try handle.seekToEnd()
                try handle.write(contentsOf: data)
            }
        } catch {
            XCTFail("Could not save matrix timing: \(error)")
        }
    }
}

extension XCTestCase {
    // Call once per test, after the picture, on a scrollable thread at its end.
    // Read hitch metrics from the result bundle. Missing metrics are unknown.
    @MainActor func matrixScroll(_ transcript: XCUIElement) {
        guard transcript.exists, transcript.isHittable, transcript.frame.height >= 100 else {
            XCTFail("No usable transcript for scroll measurement")
            return
        }
        let options = XCTMeasureOptions()
        options.iterationCount = 3
        measure(metrics: [XCTOSSignpostMetric.scrollingAndDecelerationMetric], options: options) {
            transcript.swipeDown()
            transcript.swipeUp()
        }
    }
}
#endif
