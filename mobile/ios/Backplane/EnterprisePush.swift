import Foundation
import Observation
import Security
import UIKit

// The person's Backplane Enterprise account on this phone. Signing in (in the browser, EnterpriseAuth.swift, or with a pasted account token, bpe_u_...) gives:
//   - their Cloud Hubs: listed, woken and connected to through the Enterprise server (EnterpriseLogic.swift has the rules);
//   - push: when a hub has no APNs key of its own the Enterprise server holds it, and the phone registers its APNs token there directly
//     (the hub hands alerts to the server, native/host/src/push/enterprise.rs).
// The token lives in the Keychain, readable after the first unlock and never synced or backed up; the server's URL, the org and the account's email
// are not secret and stay in UserDefaults.
enum EnterpriseStore {
    private static let service = (Bundle.main.bundleIdentifier ?? "dev.backplane.mobile") + ".enterprise"
    private static let account = "token"
    private static let apnsAccount = "last_apns_token"

    private static func query(_ acct: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service,
         kSecAttrAccount as String: acct]
    }

    static func load(_ acct: String = account) -> String? {
        var q = query(acct)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &out)
        if status != errSecSuccess, status != errSecItemNotFound { NSLog("enterprise: keychain read %d", Int(status)) }
        guard status == errSecSuccess, let data = out as? Data, let s = String(data: data, encoding: .utf8), !s.isEmpty else { return nil }
        return s
    }

    @discardableResult static func save(_ value: String, account acct: String = account) -> Bool {
        let q = query(acct)
        let update: [String: Any] = [kSecValueData as String: Data(value.utf8),
                                     kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        var status = SecItemUpdate(q as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var add = q
            for (k, v) in update { add[k] = v }
            status = SecItemAdd(add as CFDictionary, nil)
        }
        if status != errSecSuccess { NSLog("enterprise: keychain %d", Int(status)) }
        return status == errSecSuccess
    }

    static func delete() {
        SecItemDelete(query(account) as CFDictionary)
        SecItemDelete(query(apnsAccount) as CFDictionary)
    }

    static func loadLastApnsToken() -> String? { load(apnsAccount) }
    @discardableResult static func saveLastApnsToken(_ token: String) -> Bool { save(token, account: apnsAccount) }
}

@MainActor
@Observable
final class EnterprisePush {
    static let shared = EnterprisePush()

    private static let urlKey = "app.enterprise.url"
    private static let emailKey = "app.enterprise.email"
    private static let orgKey = "app.enterprise.org"
    private static let userIdKey = "app.enterprise.userid"
    private static let mayCreateKey = "app.enterprise.maycreate"

    private(set) var baseURL: String
    private(set) var accountEmail: String
    private(set) var signedIn: Bool
    /// The org slug the person last signed in with ("" for Google / GitHub): the form starts with it.
    private(set) var org: String
    /// UUID of the signed-in user from GET /v1/me (required for assignedUserId on POST /v1/vms).
    private(set) var userId: String
    /// True when GET /v1/me permissions include vm:manage.
    private(set) var mayCreate: Bool
    var busy = false
    var lastError = ""
    var lastStatus = ""
    /// The token stopped being accepted: the person signs in again (the account and its hubs stay listed until they do or sign out).
    private(set) var expired = false

    // Cloud Hubs
    private(set) var hubs: [EnterpriseLogic.CloudHub] = []
    private(set) var hubsLoaded = false
    var hubsError = ""
    /// Hubs the person asked to wake that are not online yet.
    private(set) var waking: Set<String> = []
    /// True while POST /v1/vms is creating a Cloud Hub for this account.
    private(set) var creating = false
    /// Hub ID to auto-connect as soon as it transitions to online (wake-on-open / post-create).
    var autoConnectHubId: String? = nil
    private var watch: Task<Void, Never>?

    private init() {
        let d = UserDefaults.standard
        let url = d.string(forKey: Self.urlKey) ?? ""
        baseURL = url
        accountEmail = d.string(forKey: Self.emailKey) ?? ""
        org = d.string(forKey: Self.orgKey) ?? ""
        userId = d.string(forKey: Self.userIdKey) ?? ""
        mayCreate = d.bool(forKey: Self.mayCreateKey)
        signedIn = !url.isEmpty && EnterpriseStore.load() != nil
    }

    /// https:// (or http:// for loopback tests) with no trailing slash, else nil.
    static func normalize(_ s: String) -> String? { EnterpriseLogic.normalize(s) }

    private func request(_ base: String, _ path: String, token: String?, method: String = "GET", body: [String: Any]? = nil) -> URLRequest? {
        guard let url = URL(string: base + path) else { return nil }
        var r = URLRequest(url: url, timeoutInterval: 15)
        r.httpMethod = method
        if let token { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try? JSONSerialization.data(withJSONObject: body)
        }
        return r
    }
    /// The status and the body, 0 when the server was not reached. Never the error's own text: it can carry the address and its query.
    private func send(_ r: URLRequest?) async -> (Int, Data) {
        guard let r, let (d, resp) = try? await URLSession.shared.data(for: r) else { return (0, Data()) }
        return ((resp as? HTTPURLResponse)?.statusCode ?? 0, d)
    }
    private func words(_ code: Int) -> String {
        switch code {
        case 0: return Tr.k("mobile.enterprise.err.unreachable")
        case 401: return Tr.k("mobile.enterprise.expired")
        case 429: return Tr.t("Too many tries, wait a moment")
        default: return Tr.t("The server answered") + " (\(code))"
        }
    }

    // MARK: signing in

    /// Checks the token against the server and keeps it. nil on success, else what to tell the person.
    func signIn(urlString: String, token: String, org: String = "") async -> String? {
        guard let base = Self.normalize(urlString) else { return Tr.t("The server address must start with https://") }
        let t = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return Tr.t("Enter your account token") }
        guard let req = request(base, "/v1/me", token: t) else { return Tr.t("The server address is not valid") }
        busy = true; defer { busy = false }
        let (code, data) = await send(req)
        switch code {
        case 200:
            let o = try? JSONSerialization.jsonObject(with: data)
            let prof = EnterpriseLogic.parseProfile(o)
            let email = prof?.email ?? ((o as? [String: Any])?["email"] as? String ?? "")
            let uid = prof?.userId ?? ""
            let canCreate = prof?.mayCreate ?? false
            let slug = EnterpriseLogic.org(org)
            guard EnterpriseStore.save(t) else { return Tr.t("The token could not be saved on this phone") }
            let d = UserDefaults.standard
            d.set(base, forKey: Self.urlKey); d.set(email, forKey: Self.emailKey); d.set(slug, forKey: Self.orgKey)
            d.set(uid, forKey: Self.userIdKey); d.set(canCreate, forKey: Self.mayCreateKey)
            if base != baseURL { hubs = []; hubsLoaded = false }
            baseURL = base; accountEmail = email; self.org = slug; userId = uid; mayCreate = canCreate
            signedIn = true; expired = false; lastError = ""; lastStatus = ""; hubsError = ""
            return nil
        case 401, 403: return Tr.t("That token was not accepted")
        default: return words(code)
        }
    }

    /// Sign in with Backplane Enterprise, in the browser: the org's identity provider when an org is named, else Google or GitHub (provider).
    /// nil on success, "" when the person closed the sheet, else what to tell them.
    func signInWithBrowser(urlString: String, org: String, provider: String) async -> String? {
        guard let base = Self.normalize(urlString) else { return Tr.t("The server address must start with https://") }
        let slug = EnterpriseLogic.org(org)
        busy = true; defer { busy = false }
        var idp = ""
        if !slug.isEmpty {
            let q = slug.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? slug
            let (code, data) = await send(request(base, "/v1/auth/providers?org=" + q, token: nil))
            guard code == 200 else { return words(code) }
            idp = EnterpriseLogic.pickProvider((try? JSONSerialization.jsonObject(with: data)) as? [[String: Any]] ?? [], want: provider)
            guard !idp.isEmpty else { return Tr.k("mobile.enterprise.org.unknown") }
        }
        let verifier = EnterpriseLogic.newVerifier()
        let start = EnterpriseLogic.startURL(base: base, org: slug, provider: provider, idp: idp, challenge: EnterpriseLogic.challenge(verifier))
        guard let page = URL(string: start) else { return Tr.t("The server address is not valid") }
        let code: String
        switch await EnterpriseAuth.run(page) {
        case .cancelled: return ""
        case .failed: return Tr.k("mobile.enterprise.failed")
        case .back(let url):
            switch EnterpriseLogic.callback(url) {
            case .code(let c): code = c
            case .failed(let why): return why.isEmpty ? Tr.k("mobile.enterprise.failed") : Tr.k("mobile.enterprise.failed") + " (\(why))"
            case .other: return Tr.k("mobile.enterprise.failed")
            }
        }
        let (status, data) = await send(request(base, "/v1/auth/desktop/token", token: nil, method: "POST",
                                                body: ["code": code, "codeVerifier": verifier, "deviceName": UIDevice.current.name]))
        guard (200..<300).contains(status) else { return status == 401 ? Tr.k("mobile.enterprise.failed") : words(status) }
        guard let token = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any])?["token"] as? String, !token.isEmpty else { return Tr.k("mobile.enterprise.failed") }
        busy = false
        return await signIn(urlString: base, token: token, org: slug)
    }

    /// Takes this phone off the server (best effort), then forgets the account.
    func signOut(apnsToken: String?) async {
        watch?.cancel(); watch = nil
        let effectiveToken = apnsToken ?? EnterpriseStore.loadLastApnsToken()
        if !baseURL.isEmpty, let t = EnterpriseStore.load() {
            if let effectiveToken { _ = await send(request(baseURL, "/v1/push/devices/unregister", token: t, method: "POST", body: ["token": effectiveToken])) }
            _ = await send(request(baseURL, "/v1/auth/logout", token: t, method: "POST"))
        }
        EnterpriseStore.delete()
        UserDefaults.standard.removeObject(forKey: Self.urlKey)
        UserDefaults.standard.removeObject(forKey: Self.emailKey)
        UserDefaults.standard.removeObject(forKey: Self.userIdKey)
        UserDefaults.standard.removeObject(forKey: Self.mayCreateKey)
        baseURL = ""; accountEmail = ""; userId = ""; mayCreate = false; signedIn = false; expired = false; lastError = ""; lastStatus = ""
        hubs = []; hubsLoaded = false; hubsError = ""; waking = []; creating = false; autoConnectHubId = nil
    }

    /// Tells the server this phone's APNs token (and whether alerts are muted). Nothing when not signed in.
    func registerDevice(token: String, env: String, bundle: String, muted: Bool) async {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load() else { return }
        if !signedIn { signedIn = true }
        let body: [String: Any] = ["token": token, "platform": "ios", "kind": "alert", "env": env, "bundle": bundle, "deviceName": UIDevice.current.name, "muted": muted]
        let (code, _) = await send(request(baseURL, "/v1/push/devices", token: t, method: "POST", body: body))
        if (200..<300).contains(code) {
            EnterpriseStore.saveLastApnsToken(token)
            lastError = ""; lastStatus = muted ? Tr.t("Registered, alerts off") : Tr.t("Registered")
        }
        else if code == 401 || code == 403 { lastStatus = ""; lastError = Tr.t("Sign-in expired or revoked"); if code == 401 { expired = true } }
        else if code != 0 { lastStatus = ""; lastError = Tr.t("The server answered") + " (\(code))" }
    }

    // MARK: Cloud Hubs

    /// The person's Cloud Hubs, from the server. Keeps the list it had when the server cannot be reached.
    func refreshHubs() async {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load() else { return }
        let (code, data) = await send(request(baseURL, "/v1/vms", token: t))
        guard code == 200 else {
            if code == 401 { expired = true }
            // 403: this account may not use Cloud Hubs at all: none to show, nothing wrong
            if code == 403 { hubs = []; hubsLoaded = true; hubsError = "" } else { hubsError = words(code) }
            return
        }
        hubs = EnterpriseLogic.hubs(try? JSONSerialization.jsonObject(with: data))
        hubsLoaded = true; hubsError = ""; expired = false
        waking = waking.filter { id in hubs.contains { $0.id == id && EnterpriseLogic.status($0) != .online } }
    }

    /// Refreshes `/v1/me` to keep `userId` and `mayCreate` (`vm:manage`) current.
    func refreshProfile() async {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load() else { return }
        let (code, data) = await send(request(baseURL, "/v1/me", token: t))
        guard code == 200, let prof = EnterpriseLogic.parseProfile(try? JSONSerialization.jsonObject(with: data)) else { return }
        let d = UserDefaults.standard
        if !prof.email.isEmpty { accountEmail = prof.email; d.set(prof.email, forKey: Self.emailKey) }
        userId = prof.userId; mayCreate = prof.mayCreate
        d.set(prof.userId, forKey: Self.userIdKey); d.set(prof.mayCreate, forKey: Self.mayCreateKey)
    }

    /// Creates a new Cloud Hub assigned to the signed-in user (`POST /v1/vms` with `assignedUserId`) and polls until online.
    /// Refuses to create an unassigned hub when `userId` is missing/invalid; retries once with a fresh name on HTTP 409.
    func createHub(autoConnect: Bool = true) async {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load(), !creating else { return }
        creating = true; hubsError = ""
        if userId.isEmpty || !mayCreate { await refreshProfile() }
        guard mayCreate else {
            creating = false
            hubsError = Tr.k("cloud.onboard.err.admin")
            return
        }
        let taken = hubs.map(\.name)
        var name = EnterpriseLogic.freshName(taken: taken)
        guard var body = EnterpriseLogic.createBody(name: name, userId: userId) else {
            creating = false
            hubsError = Tr.k("cloud.onboard.err.create")
            return
        }
        var (code, data) = await send(request(baseURL, "/v1/vms", token: t, method: "POST", body: body))
        if code == 409 {
            await refreshHubs()
            switch EnterpriseLogic.resolveCreateConflict(triedName: name, meUserId: userId, afterHubs: hubs) {
            case .adopt(let existingId):
                creating = false
                if autoConnect { autoConnectHubId = existingId }
                if let existing = hubs.first(where: { $0.id == existingId }), EnterpriseLogic.canWake(existing) {
                    await wake(existingId)
                } else {
                    waking.insert(existingId)
                    watchWaking()
                }
                return
            case .retry(let nextName):
                name = nextName
                if let retryBody = EnterpriseLogic.createBody(name: name, userId: userId) {
                    body = retryBody
                    (code, data) = await send(request(baseURL, "/v1/vms", token: t, method: "POST", body: body))
                }
            }
        }
        creating = false
        guard (200..<300).contains(code) else {
            if code == 401 { expired = true; hubsError = Tr.k("mobile.enterprise.expired") }
            else if code == 402 { hubsError = Tr.k("cloud.onboard.err.quota") }
            else if code == 403 { hubsError = Tr.k("cloud.onboard.err.admin") }
            else if code == 0 || code == 429 { hubsError = words(code) }
            else { hubsError = Tr.k("cloud.onboard.err.create") + " (\(code))" }
            return
        }
        if let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
           let id = (o["id"] as? String)?.lowercased(), EnterpriseLogic.isUUID(id) {
            waking.insert(id)
            if autoConnect { autoConnectHubId = id }
        }
        await refreshHubs()
        watchWaking()
    }

    /// Wakes a sleeping Cloud Hub and marks it for automatic connection once online.
    func wakeAndOpen(_ id: String) async {
        autoConnectHubId = id
        await wake(id)
    }

    /// Starts a stopped Cloud Hub and keeps the list fresh until it is online.
    func wake(_ id: String) async {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load(), EnterpriseLogic.isUUID(id) else { return }
        waking.insert(id); hubsError = ""
        let (code, _) = await send(request(baseURL, "/v1/vms/" + id + "/wake", token: t, method: "POST"))
        guard (200..<300).contains(code) else {
            waking.remove(id)
            if code == 401 { expired = true }
            hubsError = code == 404 || code == 403 ? Tr.k("mobile.enterprise.err.notyours") : code == 0 || code == 401 || code == 429 ? words(code) : Tr.k("mobile.enterprise.err.wake") + " (\(code))"
            return
        }
        await refreshHubs()
        watchWaking()
    }
    /// While a woken hub is still starting: the list again every few seconds, for at most five minutes.
    private func watchWaking() {
        guard watch == nil else { return }
        watch = Task { [weak self] in
            for _ in 0..<100 {
                try? await Task.sleep(for: .seconds(3))
                guard !Task.isCancelled, let self, !self.waking.isEmpty else { break }
                await self.refreshHubs()
            }
            self?.waking = []; self?.watch = nil
        }
    }

    /// The pairing link of a Cloud Hub: its address on the Enterprise server with this account's token (Pairing.mount reads it). nil when signed out.
    func link(for id: String) -> String? {
        guard !baseURL.isEmpty, let t = EnterpriseStore.load(), EnterpriseLogic.isUUID(id) else { return nil }
        return EnterpriseLogic.hubBase(base: baseURL, id: id) + "/#token=" + t
    }
    /// A Cloud Hub's name by its id, for the hub list ("" when it is not one of this account's).
    func name(of id: String) -> String { hubs.first { $0.id == id }?.name ?? "" }
}
