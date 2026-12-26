import Foundation

/// What URLSession keeps of the hub's answers: in memory only. The system's own cache writes them into the app's Caches folder and leaves them there
/// after a hub is forgotten. Called first thing by the app and by each extension, before anything uses URLSession.shared.
enum WebCache {
    static func memoryOnly() {
        if let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first, let id = Bundle.main.bundleIdentifier {
            clear(caches.appendingPathComponent(id, isDirectory: true))
        }
        URLCache.shared = URLCache(memoryCapacity: 4 << 20, diskCapacity: 0)
    }
    /// What an earlier version left in `folder`: the cache's own files. Other things of the system lie beside them and stay.
    static func clear(_ folder: URL) {
        for n in ["Cache.db", "Cache.db-wal", "Cache.db-shm", "Cache.db-journal", "fsCachedData"] {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent(n))
        }
    }
}
