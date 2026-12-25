import Foundation

#if DEBUG
enum Stall {
    static let on = ProcessInfo.processInfo.environment["BACKPLANE_STALL"] == "1"
}
#endif
