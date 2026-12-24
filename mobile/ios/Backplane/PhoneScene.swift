import UIKit

/// The phone's window scene. SwiftUI draws the window; this hears the icon's menu, whether the press started the app or found it running. The car's scene is its own
/// (CarPlayScene), and may be there first.
final class PhoneScene: UIResponder, UIWindowSceneDelegate {
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        if let i = options.shortcutItem { Self.take(i) }
    }
    func windowScene(_ scene: UIWindowScene, performActionFor i: UIApplicationShortcutItem, completionHandler done: @escaping (Bool) -> Void) { done(Self.take(i)) }

    @discardableResult static func take(_ i: UIApplicationShortcutItem) -> Bool {
        let info = (i.userInfo ?? [:]).compactMapValues { $0 as? String }
        guard let r = HomeActions.route(i.type, info) else { return false }
        SurfaceRouter.go(r)
        return true
    }
    static func show(_ all: [HomeAction]) {
        let new = all.map { a in UIApplicationShortcutItem(type: a.kind, localizedTitle: a.title, localizedSubtitle: a.subtitle.isEmpty ? nil : a.subtitle, icon: UIApplicationShortcutIcon(systemImageName: a.icon), userInfo: a.info.mapValues { $0 as NSString }) }
        UIApplication.shared.shortcutItems = new
    }
}
