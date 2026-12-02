import AuthenticationServices
import UIKit

// The browser part of Sign in with Backplane Enterprise: the system's sign-in sheet (ASWebAuthenticationSession) opens the server's start page and
// comes back with the address the server sent the browser to (backplane://enterprise/callback?code=…). One sheet is one browser session from start
// to callback, which the server's binding cookie needs; it shares Safari's cookies, so a person already signed in to their identity provider is not
// asked again. The sheet takes the callback itself: the address never reaches the app's own URL handler, and no other app can claim it.
@MainActor
enum EnterpriseAuth {
    enum Outcome { case back(String), cancelled, failed }

    private final class Anchor: NSObject, ASWebAuthenticationPresentationContextProviding {
        func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
            let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            return scenes.flatMap(\.windows).first { $0.isKeyWindow } ?? scenes.first.map { ASPresentationAnchor(windowScene: $0) } ?? ASPresentationAnchor()
        }
    }
    private static let anchor = Anchor()
    private static var live: ASWebAuthenticationSession?

    /// One sheet's answer, given once: by the sheet, or by run when the sheet would not start.
    @MainActor private final class Once {
        private var k: CheckedContinuation<Outcome, Never>?
        let round: Int
        init(_ k: CheckedContinuation<Outcome, Never>, round: Int) { self.k = k; self.round = round }
        func answer(_ o: Outcome) {
            guard let k else { return }
            self.k = nil
            if EnterpriseAuth.round == round { EnterpriseAuth.live = nil }
            k.resume(returning: o)
        }
    }
    private static var round = 0

    static func run(_ page: URL) async -> Outcome {
        live?.cancel()
        round += 1
        let mine = round
        return await withCheckedContinuation { (k: CheckedContinuation<Outcome, Never>) in
            let once = Once(k, round: mine)
            let s = ASWebAuthenticationSession(url: page, callbackURLScheme: EnterpriseLogic.callbackScheme) { url, error in
                let back = url?.absoluteString
                let cancelled = (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin
                Task { @MainActor in once.answer(back.map { .back($0) } ?? (cancelled ? .cancelled : .failed)) }
            }
            s.presentationContextProvider = anchor
            s.prefersEphemeralWebBrowserSession = false
            live = s
            if !s.start() { once.answer(.failed) }
        }
    }
}
