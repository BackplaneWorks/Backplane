import SwiftUI
import UIKit

/// Persists non-secret org policy and seat-tier metadata fetched from `/v1/me` on iOS.
private enum OnboardingProfileCache {
    private static let orgNameKey = "app.enterprise.orgName"
    private static let policyKey = "app.enterprise.policyState"
    private static let seatKey = "app.enterprise.seatTier"
    private static let pricingKey = "app.enterprise.pricingEnabled"

    static func load() -> (orgName: String, policyState: String, seatTier: String, pricingEnabled: Bool) {
        let d = UserDefaults.standard
        return (
            d.string(forKey: orgNameKey) ?? "",
            d.string(forKey: policyKey) ?? "",
            d.string(forKey: seatKey) ?? "",
            d.bool(forKey: pricingKey)
        )
    }

    static func save(_ profile: EnterpriseLogic.AccountProfile) {
        let d = UserDefaults.standard
        if !profile.orgName.isEmpty { d.set(profile.orgName, forKey: orgNameKey) }
        d.set(profile.policyState, forKey: policyKey)
        d.set(profile.seatTier, forKey: seatKey)
        d.set(profile.pricingEnabled, forKey: pricingKey)
    }

    static func clear() {
        let d = UserDefaults.standard
        d.removeObject(forKey: orgNameKey)
        d.removeObject(forKey: policyKey)
        d.removeObject(forKey: seatKey)
        d.removeObject(forKey: pricingKey)
    }

    static func fetchAndSave(baseURL: String) async -> EnterpriseLogic.AccountProfile? {
        guard let token = EnterpriseStore.load(),
              let base = EnterpriseLogic.normalize(baseURL),
              let url = URL(string: base + "/v1/me") else { return nil }
        var req = URLRequest(url: url, timeoutInterval: 10)
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        guard let (data, resp) = try? await URLSession.shared.data(for: req),
              (resp as? HTTPURLResponse)?.statusCode == 200,
              let json = try? JSONSerialization.jsonObject(with: data),
              let profile = EnterpriseLogic.parseProfile(json) else { return nil }
        save(profile)
        return profile
    }
}

/// Full first-run onboarding flow on iOS, driven by the pure `OnboardingLogic` state machine:
/// Welcome → Choice (equal-weight Enterprise vs Local) → Enterprise Sign-In OR Local Pairing → Ready.
struct OnboardingView: View {
    @Bindable var client: DataClient
    var initialLink: String = ""
    var status: String = ""
    var repair: Bool = false
    var adding: Bool = false
    var onDemo: (() -> Void)? = nil
    var onComplete: (String) -> Void

    private let ep = EnterprisePush.shared
    @Environment(\.verticalSizeClass) private var vSize

    @State private var state: OnboardingLogic.State
    @State private var link: String
    @State private var hubAddress = ""
    @State private var code = ""
    @State private var scanning = false
    @State private var invalidLink = false

    // Enterprise sign-in form fields
    @State private var serverURL = EnterpriseLogic.defaultServer
    @State private var serverShown = false
    @State private var orgSlug = ""
    @State private var token = ""
    @State private var tokenShown = false
    @State private var lastProvider: EnterpriseLogic.BrowserProvider = .google

    // Cancellable in-flight auth task + generation guard so Cancel/Back can never be overwritten
    @State private var authTask: Task<Void, Never>? = nil
    @State private var authGen = 0

    // Preview overrides (DEBUG only, for deterministic visual verification)
    @State private var previewHubs: [EnterpriseLogic.CloudHub]? = nil

    @FocusState private var linkFocused: Bool
    @FocusState private var codeFocused: Bool

    @MainActor
    init(
        client: DataClient,
        link: String = "",
        status: String = "",
        repair: Bool = false,
        adding: Bool = false,
        onDemo: (() -> Void)? = nil,
        onComplete: @escaping (String) -> Void
    ) {
        self.client = client
        self.initialLink = link
        self.status = status
        self.repair = repair
        self.adding = adding
        self.onDemo = onDemo
        self.onComplete = onComplete
        self._link = State(initialValue: link)

        let ep = EnterprisePush.shared
        let cached = OnboardingProfileCache.load()
        var initialState = OnboardingLogic.initial(
            repair: repair,
            adding: adding,
            enterpriseSignedIn: ep.signedIn,
            orgName: cached.orgName.isEmpty ? ep.org : cached.orgName,
            email: ep.accountEmail,
            policyState: cached.policyState,
            seatTier: cached.seatTier,
            pricingEnabled: cached.pricingEnabled
        )
        var initialTokenShown = false
        var initialServerShown = false
        #if DEBUG
        if let preset = ProcessInfo.processInfo.environment["BACKPLANE_ONBOARD_PREVIEW"], !preset.isEmpty {
            let cfg = Self.previewPreset(preset)
            initialState = cfg.state
            self._previewHubs = State(initialValue: cfg.hubs)
            initialTokenShown = cfg.tokenShown
            initialServerShown = cfg.serverShown
        }
        #endif
        self._state = State(initialValue: initialState)
        self._tokenShown = State(initialValue: initialTokenShown)
        self._serverShown = State(initialValue: initialServerShown)
    }

    private var isLandscape: Bool { vSize == .compact }
    private var displayedHubs: [EnterpriseLogic.CloudHub] { previewHubs ?? ep.hubs }
    private var canConnectLink: Bool { Pairing.key(link) != nil }
    private var canConnectCode: Bool { Pairing.codeLink(address: hubAddress, code: code) != nil }
    private var canConnectLocal: Bool { canConnectLink || canConnectCode }

    var body: some View {
        VStack(spacing: 0) {
            if state.step != .welcome {
                topBar
            }

            if state.step == .welcome && !isLandscape {
                welcomePortraitBody
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: isLandscape ? 16 : 22) {
                        switch state.step {
                        case .welcome:
                            welcomeLandscapeBody
                        case .choice:
                            choiceBody
                        case .enterpriseSignIn:
                            enterpriseSignInBody
                        case .localSetup:
                            localSetupBody
                        case .ready:
                            readyBody
                        }
                    }
                    .frame(maxWidth: isLandscape ? 640 : 520, alignment: .leading)
                    .padding(.horizontal, isLandscape ? 28 : 24)
                    .padding(.top, isLandscape ? 12 : 20)
                    .padding(.bottom, isLandscape ? 36 : 28)
                    .frame(maxWidth: .infinity)
                }
                .scrollDismissesKeyboard(.interactively)
            }
        }
        .background(BackplaneDesign.background.ignoresSafeArea())
        .navigationBarTitleDisplayMode(.inline)
        .fullScreenCover(isPresented: $scanning) {
            ScanView { handleLocalConnect($0) }
        }
        .onAppear {
            #if DEBUG
            if let lang = ProcessInfo.processInfo.environment["BACKPLANE_ONBOARD_LANG"], !lang.isEmpty {
                AppSettings.shared.lang = lang
            }
            if let theme = ProcessInfo.processInfo.environment["BACKPLANE_ONBOARD_THEME"], !theme.isEmpty {
                AppSettings.shared.appearance = theme
            }
            if ProcessInfo.processInfo.environment["BACKPLANE_ONBOARD_LANDSCAPE"] == "1" {
                if let scene = UIApplication.shared.connectedScenes.first as? UIWindowScene {
                    scene.requestGeometryUpdate(.iOS(interfaceOrientations: .landscapeRight))
                }
            }
            #endif
            if !ep.org.isEmpty, orgSlug.isEmpty { orgSlug = ep.org }
        }
        .onChange(of: ep.signedIn) { _, signedIn in
            guard previewHubs == nil else { return }
            if !signedIn, state.step == .ready, state.mode == .enterprise {
                OnboardingProfileCache.clear()
                state = OnboardingLogic.reduce(state, .enterpriseSignedOut)
            }
        }
    }

    // MARK: - Top Bar & Step Indicator (bars only, zero redundant text)

    private var topBar: some View {
        HStack(spacing: 12) {
            if state.canGoBack {
                Button {
                    cancelInFlightAuth()
                    state = OnboardingLogic.reduce(state, .back)
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 13, weight: .semibold))
                        Text(Tr.t("Back"))
                            .dui(14, weight: .medium)
                    }
                    .foregroundStyle(BackplaneDesign.dim)
                    .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.back")
            }

            Spacer()

            if let prog = state.stepProgress {
                HStack(spacing: 5) {
                    ForEach(1...prog.total, id: \.self) { idx in
                        RoundedRectangle(cornerRadius: 2)
                            .fill(idx <= prog.current ? BackplaneDesign.accent : BackplaneDesign.line)
                            .frame(width: 24, height: 3.5)
                    }
                }
                .accessibilityLabel(streamed(Tr.mobile_onboard_step(n: "\(prog.current)", total: "\(prog.total)")))
                .accessibilityIdentifier("onboard.progress")
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 10)
        .padding(.bottom, 8)
        .background(BackplaneDesign.background)
    }

    // MARK: - Step 1: Welcome (vertically centered hero + thumb-reachable bottom CTAs)

    private var welcomePortraitBody: some View {
        VStack(alignment: .leading, spacing: 0) {
            Spacer()
            welcomeHero
            Spacer()
            welcomeActions
                .padding(.bottom, 16)
        }
        .frame(maxWidth: 520, alignment: .leading)
        .padding(.horizontal, 24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var welcomeLandscapeBody: some View {
        VStack(alignment: .leading, spacing: 20) {
            welcomeHero
            welcomeActions
        }
    }

    private var welcomeHero: some View {
        VStack(alignment: .leading, spacing: 14) {
            BrandMark(size: 52)
            Text(Tr.k("onboard.welcome.title"))
                .dui(28, weight: .bold)
                .foregroundStyle(BackplaneDesign.text)
                .accessibilityIdentifier("onboard.welcome.title")
            Text(Tr.k("onboard.welcome.subhead"))
                .dui(15)
                .foregroundStyle(BackplaneDesign.dim)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("onboard.welcome.subhead")
        }
    }

    private var welcomeActions: some View {
        VStack(spacing: 10) {
            Button(Tr.k("onboard.welcome.cta")) {
                state = OnboardingLogic.reduce(state, .start)
            }
            .buttonStyle(PairActionStyle())
            .accessibilityIdentifier("onboard.welcome.cta")

            if let onDemo, !adding {
                Button(action: onDemo) {
                    Text(Tr.k("native.demo.try"))
                        .dui(15, weight: .semibold)
                        .frame(maxWidth: .infinity, minHeight: 46)
                        .foregroundStyle(BackplaneDesign.text)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("pair.demo")
            }
        }
    }

    // MARK: - Step 2: Choice (Equal-Weight Enterprise vs Local)

    private var choiceBody: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.k("onboard.choice.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.choice.title")
                Text(Tr.k("onboard.choice.subhead"))
                    .dui(14)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("onboard.choice.subhead")
            }

            if isLandscape {
                HStack(alignment: .top, spacing: 12) {
                    enterpriseChoiceCard
                    localChoiceCard
                }
            } else {
                VStack(spacing: 12) {
                    enterpriseChoiceCard
                    localChoiceCard
                }
            }
        }
    }

    private var enterpriseChoiceCard: some View {
        choiceCard(
            icon: "cloud",
            title: Tr.k("onboard.choice.enterprise.title"),
            desc: Tr.k("onboard.choice.enterprise.desc"),
            cta: Tr.k("onboard.choice.enterprise.cta"),
            id: "onboard.choice.enterprise"
        ) {
            state = OnboardingLogic.reduce(state, .chooseEnterprise)
        }
    }

    private var localChoiceCard: some View {
        choiceCard(
            icon: "laptopcomputer",
            title: Tr.k("onboard.choice.local.title"),
            desc: Tr.k("onboard.choice.local.desc"),
            cta: Tr.k("onboard.choice.local.cta"),
            id: "onboard.choice.local"
        ) {
            state = OnboardingLogic.reduce(state, .chooseLocal)
        }
    }

    private func choiceCard(icon: String, title: String, desc: String, cta: String, id: String, action: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Image(systemName: icon)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(BackplaneDesign.accent)
                    .frame(width: 34, height: 34)
                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                Text(title)
                    .dui(17, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.text)
                    .lineLimit(2)
            }
            Text(desc)
                .dui(14)
                .foregroundStyle(BackplaneDesign.dim)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button(action: action) {
                Text(cta)
                    .dui(15, weight: .semibold)
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .foregroundStyle(BackplaneDesign.text)
                    .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: DRadius.control)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("\(id).cta")
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(id)
    }

    // MARK: - Step 3A: Enterprise Sign-In

    private var enterpriseSignInBody: some View {
        let isWaiting = state.signInStatus == .waiting || ep.busy
        return VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.k("onboard.enterprise.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.enterprise.title")
                if !isWaiting {
                    Text(Tr.k("onboard.enterprise.subhead"))
                        .dui(14)
                        .foregroundStyle(BackplaneDesign.dim)
                        .accessibilityIdentifier("onboard.enterprise.subhead")
                }
            }

            if isWaiting {
                waitingCard
            } else {
                if case .error(let msg) = state.signInStatus {
                    let banner = resolveErrorBanner(msg)
                    unifiedStatusBanner(title: banner.title, detail: banner.detail)
                } else if state.signInStatus == .expired || ep.expired {
                    unifiedStatusBanner(title: Tr.k("onboard.enterprise.error.expired"), detail: "")
                }

                enterpriseForm
            }
        }
    }

    private var waitingCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 12) {
                ProgressView()
                Text(Tr.k("onboard.enterprise.waiting.title"))
                    .dui(16, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.text)
            }
            Text(Tr.k("onboard.enterprise.waiting.desc"))
                .dui(14)
                .foregroundStyle(BackplaneDesign.dim)
                .fixedSize(horizontal: false, vertical: true)
            McpFlow(spacing: 10, align: .leading) {
                Button(Tr.k("onboard.enterprise.waiting.open")) {
                    startBrowserSignIn(provider: lastProvider)
                }
                .buttonStyle(DButton())
                .accessibilityIdentifier("onboard.enterprise.open")

                Button(Tr.k("onboard.enterprise.waiting.cancel")) {
                    cancelInFlightAuth()
                    state = OnboardingLogic.reduce(state, .enterpriseCancelWait)
                }
                .buttonStyle(DButton())
                .accessibilityIdentifier("onboard.enterprise.cancel")
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
        .accessibilityIdentifier("onboard.enterprise.waiting")
    }

    private func unifiedStatusBanner(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 14))
                    .foregroundStyle(BackplaneDesign.bad)
                Text(title)
                    .dui(14, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.bad)
            }
            if !detail.isEmpty {
                Text(detail)
                    .dui(13)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(BackplaneDesign.bad.opacity(0.6), fill: BackplaneDesign.bad.opacity(0.08), radius: DRadius.control)
        .accessibilityIdentifier("onboard.enterprise.error")
    }

    /// Maps policy & unreachable errors to dedicated plain-language titles and single-line bodies.
    private func resolveErrorBanner(_ raw: String) -> (title: String, detail: String) {
        switch raw {
        case "enterprise.policy.revoked":
            return (Tr.k("onboard.enterprise.policy.revoked.title"), Tr.k("onboard.enterprise.policy.revoked.body"))
        case "enterprise.policy.unverified":
            return (Tr.k("onboard.enterprise.policy.unverified.title"), Tr.k("onboard.enterprise.policy.unverified.body"))
        case "enterprise.policy.invalid":
            return (Tr.k("onboard.enterprise.policy.invalid.title"), Tr.k("onboard.enterprise.policy.invalid.body"))
        case "onboard.enterprise.error.unreachable":
            return (Tr.k("onboard.enterprise.error.unreachable.title"), Tr.k("onboard.enterprise.error.unreachable"))
        case "onboard.enterprise.error.expired":
            return (Tr.k("onboard.enterprise.error.expired"), "")
        default:
            if OnboardingLogic.isUnreachableError(raw) {
                return (Tr.k("onboard.enterprise.error.unreachable.title"), Tr.k("onboard.enterprise.error.unreachable"))
            }
            return (Tr.k("onboard.enterprise.error.title"), Tr.t(raw))
        }
    }

    private var enterpriseForm: some View {
        let orgTrimmed = orgSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        let urlTrimmed = serverURL.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(alignment: .leading, spacing: 12) {
            TextField(Tr.k("enterprise.org.optional"), text: $orgSlug)
                .dui(14)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .padding(.horizontal, 12)
                .frame(height: 44)
                .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                .accessibilityIdentifier("enterprise.org")

            if orgTrimmed.isEmpty {
                Button(Tr.k("onboard.enterprise.google")) {
                    startBrowserSignIn(provider: .google)
                }
                .buttonStyle(PairActionStyle())
                .disabled(urlTrimmed.isEmpty)
                .accessibilityIdentifier("enterprise.signin.google")

                Button {
                    startBrowserSignIn(provider: .github)
                } label: {
                    Text(Tr.k("onboard.enterprise.github"))
                        .dui(15, weight: .semibold)
                        .frame(maxWidth: .infinity, minHeight: 46)
                        .foregroundStyle(BackplaneDesign.text)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                }
                .buttonStyle(.plain)
                .disabled(urlTrimmed.isEmpty)
                .accessibilityIdentifier("enterprise.signin.github")
            } else {
                Button(Tr.k("onboard.enterprise.browser")) {
                    startBrowserSignIn(provider: .organization)
                }
                .buttonStyle(PairActionStyle())
                .disabled(urlTrimmed.isEmpty)
                .accessibilityIdentifier("enterprise.signin.sso")
            }

            McpFlow(spacing: 16, align: .leading) {
                Button(streamed(Tr.k(tokenShown ? "onboard.enterprise.token.hide" : "onboard.enterprise.token.toggle"))) {
                    tokenShown.toggle()
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
                .buttonStyle(.plain)
                .accessibilityIdentifier("enterprise.token.toggle")

                Button(Tr.k("mobile.onboard.server.custom")) {
                    serverShown.toggle()
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
                .buttonStyle(.plain)
                .accessibilityIdentifier("enterprise.server.toggle")
            }

            if serverShown {
                VStack(alignment: .leading, spacing: 6) {
                    Text(Tr.k("onboard.enterprise.server.label"))
                        .dui(12, weight: .medium)
                        .foregroundStyle(BackplaneDesign.dim)
                    TextField(Tr.k("onboard.enterprise.server.label"), text: $serverURL, prompt: Text(verbatim: streamed(EnterpriseLogic.defaultServer)))
                        .dmono(13)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .padding(.horizontal, 12)
                        .frame(height: 42)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        .accessibilityIdentifier("enterprise.url")
                }
            }

            if tokenShown {
                VStack(alignment: .leading, spacing: 8) {
                    Text(Tr.k("onboard.enterprise.token.label"))
                        .dui(12, weight: .medium)
                        .foregroundStyle(BackplaneDesign.dim)
                    SecureField(Tr.k("enterprise.token.placeholder"), text: $token, prompt: Text(Tr.k("enterprise.token.placeholder")))
                        .dmono(13)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(.horizontal, 12)
                        .frame(height: 42)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        .accessibilityIdentifier("enterprise.token")
                    Button {
                        startTokenSignIn()
                    } label: {
                        Text(Tr.k("onboard.enterprise.token.cta"))
                            .dui(15, weight: .semibold)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .foregroundStyle(urlTrimmed.isEmpty || token.trimmingCharacters(in: .whitespaces).isEmpty ? BackplaneDesign.faint : BackplaneDesign.text)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    }
                    .buttonStyle(.plain)
                    .disabled(urlTrimmed.isEmpty || token.trimmingCharacters(in: .whitespaces).isEmpty)
                    .accessibilityIdentifier("enterprise.signin.token")
                }
            }
        }
    }

    private func cancelInFlightAuth() {
        authGen += 1
        authTask?.cancel()
        authTask = nil
    }

    private func startBrowserSignIn(provider: EnterpriseLogic.BrowserProvider) {
        cancelInFlightAuth()
        let gen = authGen
        lastProvider = provider
        state = OnboardingLogic.reduce(state, .enterpriseWaiting)
        let targetURL = serverURL
        let targetOrg = orgSlug
        authTask = Task {
            let err = await ep.signInWithBrowser(urlString: targetURL, org: targetOrg, provider: provider.rawValue)
            guard gen == authGen, !Task.isCancelled else { return }
            await finishEnterpriseAuth(err, serverURL: targetURL, gen: gen)
        }
    }

    private func startTokenSignIn() {
        cancelInFlightAuth()
        let gen = authGen
        state = OnboardingLogic.reduce(state, .enterpriseWaiting)
        let targetURL = serverURL
        let targetTok = token
        let targetOrg = orgSlug
        authTask = Task {
            let err = await ep.signIn(urlString: targetURL, token: targetTok, org: targetOrg)
            guard gen == authGen, !Task.isCancelled else { return }
            await finishEnterpriseAuth(err, serverURL: targetURL, gen: gen)
        }
    }

    private func finishEnterpriseAuth(_ problem: String?, serverURL: String, gen: Int) async {
        guard gen == authGen, !Task.isCancelled else { return }
        if let problem, !problem.isEmpty {
            if OnboardingLogic.isUnreachableError(problem) {
                serverShown = true
            }
            if OnboardingLogic.isExpiredError(problem) {
                state = OnboardingLogic.reduce(state, .enterpriseExpired)
            } else {
                state = OnboardingLogic.reduce(state, .enterpriseError(problem))
            }
            return
        }
        token = ""
        tokenShown = false
        client.refreshCloudLinks()
        async let profileTask = OnboardingProfileCache.fetchAndSave(baseURL: serverURL)
        await ep.refreshHubs()
        let profile = await profileTask
        guard gen == authGen, !Task.isCancelled else { return }
        if client.apnsToken != nil { await client.registerEnterprise() } else { await client.enablePush(ask: true) }
        let cached = OnboardingProfileCache.load()
        let resolvedOrg = (profile?.orgName.isEmpty == false ? profile?.orgName : nil) ?? (cached.orgName.isEmpty ? ep.org : cached.orgName)
        let resolvedEmail = (profile?.email.isEmpty == false ? profile?.email : nil) ?? ep.accountEmail
        let resolvedPolicy = profile?.policyState ?? cached.policyState
        let resolvedSeat = profile?.seatTier ?? cached.seatTier
        let resolvedPricing = profile?.pricingEnabled ?? cached.pricingEnabled
        state = OnboardingLogic.reduce(state, .enterpriseSignedIn(
            orgName: resolvedOrg,
            email: resolvedEmail,
            policyState: resolvedPolicy,
            seatTier: resolvedSeat,
            pricingEnabled: resolvedPricing
        ))
    }

    // MARK: - Step 3B: Local Setup (QR / Link + Paste / Short Code)

    private var localSetupBody: some View {
        VStack(alignment: .leading, spacing: 18) {
            VStack(alignment: .leading, spacing: 6) {
                Text(repair ? Tr.t("Re-pair this device") : Tr.k("mobile.onboard.local.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.local.title")
                Text(Tr.k("mobile.onboard.local.subhead"))
                    .dui(14)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
                if !status.isEmpty {
                    Text(Tr.t(status))
                        .dui(13)
                        .foregroundStyle(PhaseColor.warn)
                        .accessibilityIdentifier("pair.status")
                }
            }

            Button { scanning = true } label: {
                Label(Tr.k("native.pair.scan"), systemImage: "qrcode.viewfinder")
            }
            .buttonStyle(PairActionStyle())
            .accessibilityIdentifier("pair.scan")

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    TextField(Tr.t("Enter link or code"), text: $link, prompt: Text(verbatim: "http://host:3787/pair#invite=…"))
                        .dmono(14)
                        .focused($linkFocused)
                        .privacySensitive()
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .submitLabel(.go)
                        .onSubmit { handleLocalConnect(link) }
                        .accessibilityIdentifier("pair.address")
                    Button(Tr.t("Paste")) {
                        if let s = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty {
                            link = s
                            invalidLink = false
                        }
                    }
                    .dui(13, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.accent)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 38)
                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                    .fixedSize()
                    .accessibilityIdentifier("pair.paste")
                }
                .padding(.leading, 12)
                .padding(.trailing, 6)
                .frame(minHeight: 46)
                .dbox(invalidLink ? PhaseColor.bad : BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)

                if invalidLink {
                    Text(Tr.t("Enter a valid hub address or pairing link."))
                        .dui(13)
                        .foregroundStyle(PhaseColor.bad)
                        .accessibilityIdentifier("pair.address.error")
                }

                if canConnectLocal {
                    Button(Tr.k("native.pair.connect")) {
                        if canConnectLink { handleLocalConnect(link) }
                        else if let val = Pairing.codeLink(address: hubAddress, code: code) { handleLocalConnect(val) }
                    }
                    .buttonStyle(PairActionStyle())
                    .accessibilityIdentifier("pair.connect")
                }
            }

            if !linkFocused {
                VStack(alignment: .leading, spacing: 10) {
                    Button(Tr.t("Type a short code")) {
                        codeFocused = !codeFocused
                    }
                    .dui(14, weight: .medium)
                    .foregroundStyle(BackplaneDesign.dim)
                    .frame(minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("pair.shortcode.toggle")

                    if codeFocused {
                        TextField(Tr.t("Hub address"), text: $hubAddress)
                            .dmono(14)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .submitLabel(.next)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 44)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        TextField(Tr.t("8-character code"), text: $code)
                            .dmono(14)
                            .textInputAutocapitalization(.characters)
                            .autocorrectionDisabled()
                            .privacySensitive()
                            .submitLabel(.go)
                            .onSubmit {
                                if let val = Pairing.codeLink(address: hubAddress, code: code) { handleLocalConnect(val) }
                                else { invalidLink = true }
                            }
                            .padding(.horizontal, 12)
                            .frame(minHeight: 44)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    }
                }
            }
        }
    }

    private func handleLocalConnect(_ text: String) {
        guard Pairing.key(text) != nil else { invalidLink = true; return }
        invalidLink = false
        link = ""
        onComplete(text)
    }

    // MARK: - Step 4: Ready (Enterprise OR Local)

    private var readyBody: some View {
        VStack(alignment: .leading, spacing: 18) {
            if state.mode == .enterprise {
                enterpriseReadyBody
            } else {
                localReadyBody
            }
        }
    }

    private var enterpriseReadyBody: some View {
        let orgDisplay = state.orgName.isEmpty ? ep.org : state.orgName
        let emailDisplay = state.email.isEmpty ? ep.accountEmail : state.email
        let summary = OnboardingLogic.orgSummary(orgName: orgDisplay, hasCloudHub: !displayedHubs.isEmpty)
        let summaryText: String = {
            switch summary.key {
            case "onboard.enterprise.configured.cloud":
                return Tr.onboard_enterprise_configured_cloud(org: summary.org)
            case "onboard.enterprise.configured.both":
                return Tr.onboard_enterprise_configured_both(org: summary.org)
            default:
                return Tr.onboard_enterprise_configured_org(org: orgDisplay.isEmpty ? Tr.k("mobile.enterprise.title") : orgDisplay)
            }
        }()
        let pricingKey = OnboardingLogic.pricingKey(seatTier: state.seatTier, pricingEnabled: state.pricingEnabled)
        let primaryHub = displayedHubs.first { EnterpriseLogic.canConnect($0) }
        let progress = EnterpriseLogic.cloudProgress(
            signedIn: true,
            signingIn: false,
            hubsLoaded: previewHubs != nil || ep.hubsLoaded,
            hubs: displayedHubs,
            creating: ep.creating,
            waking: !ep.waking.isEmpty,
            pairing: ep.autoConnectHubId != nil && primaryHub?.id == ep.autoConnectHubId,
            connected: false,
            error: previewHubs == nil ? ep.hubsError : "",
            mayCreate: previewHubs != nil || ep.mayCreate
        )
        let stepperErr: String = {
            if previewHubs != nil { return "" }
            if !ep.hubsError.isEmpty { return ep.hubsError }
            if ep.hubsLoaded && displayedHubs.isEmpty && !ep.mayCreate { return Tr.k("cloud.onboard.err.admin") }
            return ""
        }()

        return VStack(alignment: .leading, spacing: isLandscape ? 12 : 16) {
            Text(Tr.k("onboard.ready.title"))
                .dui(24, weight: .bold)
                .foregroundStyle(BackplaneDesign.text)
                .accessibilityIdentifier("onboard.ready.title")

            // Live 5-phase Cloud Hub onboarding stepper (Signing in -> Creating Cloud Hub -> Booting -> Pairing this device -> Ready)
            cloudProgressStepper(progress, error: stepperErr, isLandscape: isLandscape)

            // Single org-configured summary card (no duplicate org name in subhead)
            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(BackplaneDesign.ok)
                        .padding(.top, 2)
                    Text(summaryText)
                        .dui(14, weight: .medium)
                        .foregroundStyle(BackplaneDesign.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if !emailDisplay.isEmpty {
                    Text(OnboardingLogic.middleTruncate(emailDisplay, maxChars: 42))
                        .dmono(12)
                        .foregroundStyle(BackplaneDesign.dim)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .accessibilityIdentifier("onboard.ready.email")
                }
                if let pricingKey {
                    Text(Tr.k(pricingKey))
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.dim)
                        .lineLimit(1)
                        .accessibilityIdentifier("onboard.ready.pricing")
                }
            }
            .padding(isLandscape ? 11 : 14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
            .accessibilityIdentifier("onboard.ready.orgcard")

            // Single focal primary CTA driven by live Cloud Hub onboarding progress
            Group {
                switch progress.action {
                case .openWorkspace(let hubId):
                    Button(Tr.k("onboard.ready.cta")) {
                        ep.autoConnectHubId = nil
                        client.connectCloud(hubId)
                    }
                    .buttonStyle(PairActionStyle())
                    .accessibilityIdentifier("onboard.ready.cta")
                case .wakeAndOpen(let hubId):
                    Button(Tr.k("cloud.onboard.wake.open")) {
                        Task { await ep.wakeAndOpen(hubId) }
                    }
                    .buttonStyle(PairActionStyle())
                    .accessibilityIdentifier("onboard.ready.wakeopen")
                case .createHub:
                    Button(Tr.k("cloud.onboard.create")) {
                        Task { await ep.createHub() }
                    }
                    .buttonStyle(PairActionStyle())
                    .accessibilityIdentifier("onboard.ready.create")
                case .retry:
                    Button(Tr.k("cloud.onboard.retry")) {
                        Task {
                            ep.hubsError = ""
                            if displayedHubs.isEmpty { await ep.createHub() }
                            else if let stopped = displayedHubs.first(where: { EnterpriseLogic.canWake($0) }) { await ep.wakeAndOpen(stopped.id) }
                            else { await ep.refreshHubs() }
                        }
                    }
                    .buttonStyle(PairActionStyle())
                    .accessibilityIdentifier("onboard.ready.retry")
                case .none:
                    let busyLabel: String = switch progress.phase {
                    case .creating: Tr.k("cloud.onboard.creating")
                    case .booting: Tr.k("cloud.onboard.booting")
                    case .pairing: Tr.k("cloud.onboard.pairing")
                    default: Tr.k("onboard.ready.cta")
                    }
                    Button(busyLabel) {}
                        .buttonStyle(PairActionStyle())
                        .disabled(true)
                        .accessibilityIdentifier("onboard.ready.cta")
                }
            }
            .onChange(of: ep.hubs) { _, newHubs in
                guard previewHubs == nil, let target = ep.autoConnectHubId else { return }
                if let ready = newHubs.first(where: { $0.id == target && EnterpriseLogic.canConnect($0) }) {
                    ep.autoConnectHubId = nil
                    client.connectCloud(ready.id)
                }
            }

            // Cloud Hubs (primary hub marked with accent border, no duplicate Connect button)
            VStack(alignment: .leading, spacing: isLandscape ? 8 : 10) {
                HStack {
                    Text(Tr.k("mobile.enterprise.hubs").uppercased())
                        .dmono(11, bold: true)
                        .foregroundStyle(BackplaneDesign.faint)
                    Spacer()
                    if previewHubs == nil {
                        Button(Tr.k("mobile.enterprise.refresh")) {
                            Task { await ep.refreshHubs() }
                        }
                        .buttonStyle(DButton(compact: true))
                        .accessibilityIdentifier("enterprise.hubs.refresh")
                    }
                }

                if displayedHubs.isEmpty {
                    Text(Tr.k("mobile.enterprise.hubs.none"))
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.dim)
                } else {
                    ForEach(displayedHubs) { hub in
                        cloudHubCard(hub, isPrimaryTarget: hub.id == primaryHub?.id)
                    }
                }
            }

            // Reversible footer — both links use the exact same quiet secondary style
            HStack(spacing: 16) {
                Button(Tr.k("mobile.onboard.switch.local")) {
                    state = OnboardingLogic.reduce(state, .switchToLocal)
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .frame(minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.switch.local")

                Spacer()

                Button(Tr.k("mobile.enterprise.signout")) {
                    Task {
                        OnboardingProfileCache.clear()
                        client.forgetCloudHubs()
                        await ep.signOut(apnsToken: client.apnsToken)
                        state = OnboardingLogic.reduce(state, .enterpriseSignedOut)
                    }
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .frame(minHeight: 44, alignment: .trailing)
                .contentShape(Rectangle())
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.enterprise.signout")
            }
        }
    }

    private func cloudHubCard(_ h: EnterpriseLogic.CloudHub, isPrimaryTarget: Bool) -> some View {
        let status = EnterpriseLogic.status(h)
        return HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(h.name)
                    .dmono(14, bold: true)
                    .foregroundStyle(BackplaneDesign.text)
                    .lineLimit(1)
                    .truncationMode(.tail)
                HStack(spacing: 6) {
                    Circle()
                        .fill(status == .online ? BackplaneDesign.ok : BackplaneDesign.dim)
                        .frame(width: 7, height: 7)
                    Text(hubStatusText(status))
                        .dmono(11)
                        .foregroundStyle(status == .online ? BackplaneDesign.ok : BackplaneDesign.dim)
                    if !h.region.isEmpty {
                        Text(h.region)
                            .dmono(11)
                            .foregroundStyle(BackplaneDesign.faint)
                            .lineLimit(1)
                    }
                }
            }
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            .layoutPriority(1)
            if isPrimaryTarget {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 16))
                    .foregroundStyle(BackplaneDesign.accent)
            } else if EnterpriseLogic.canConnect(h) {
                Button(Tr.k("mobile.enterprise.hub.connect")) {
                    client.connectCloud(h.id)
                }
                .buttonStyle(DButton())
                .fixedSize()
                .accessibilityIdentifier("enterprise.hub.connect.\(h.id)")
            } else if ep.waking.contains(h.id) || status == .starting {
                ProgressView()
            } else if EnterpriseLogic.canWake(h) {
                Button(Tr.k("mobile.enterprise.hub.wake")) {
                    Task { await ep.wake(h.id) }
                }
                .buttonStyle(DButton())
                .fixedSize()
                .accessibilityIdentifier("enterprise.hub.wake.\(h.id)")
            }
        }
        .padding(isLandscape ? 10 : 12)
        .dbox(isPrimaryTarget ? BackplaneDesign.accent.opacity(0.6) : BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
    }

    private func cloudProgressStepper(_ progress: EnterpriseLogic.CloudProgress, error: String, isLandscape: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(EnterpriseLogic.CloudPhase.allCases, id: \.self) { phase in
                let done = progress.completed.contains(phase)
                let active = progress.phase == phase && !done
                let failed = active && progress.failed
                HStack(spacing: 8) {
                    if done {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 13))
                            .foregroundStyle(BackplaneDesign.ok)
                    } else if failed {
                        Image(systemName: "exclamationmark.circle.fill")
                            .font(.system(size: 13))
                            .foregroundStyle(BackplaneDesign.bad)
                    } else if active {
                        ProgressView().scaleEffect(0.7).frame(width: 13, height: 13)
                    } else {
                        Circle()
                            .stroke(BackplaneDesign.line, lineWidth: 1.5)
                            .frame(width: 11, height: 11)
                            .padding(.horizontal, 1)
                    }
                    Text(cloudPhaseLabel(phase))
                        .dui(13, weight: active ? .semibold : .regular)
                        .foregroundStyle(failed ? BackplaneDesign.bad : (done || active ? BackplaneDesign.text : BackplaneDesign.faint))
                }
                .accessibilityIdentifier("onboard.cloud.phase.\(phase.rawValue)")
            }
            if !error.isEmpty {
                Text(error)
                    .dmono(11)
                    .foregroundStyle(BackplaneDesign.bad)
                    .padding(.top, 2)
                    .accessibilityIdentifier("onboard.cloud.error")
            }
        }
        .padding(isLandscape ? 10 : 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(progress.failed ? BackplaneDesign.bad.opacity(0.6) : BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
        .accessibilityIdentifier("onboard.cloud.stepper")
    }

    private func cloudPhaseLabel(_ phase: EnterpriseLogic.CloudPhase) -> String {
        switch phase {
        case .signingIn: return Tr.k("cloud.onboard.phase.signing.in")
        case .creating: return Tr.k("cloud.onboard.phase.creating")
        case .booting: return Tr.k("cloud.onboard.phase.booting")
        case .pairing: return Tr.k("cloud.onboard.phase.pairing")
        case .ready: return Tr.k("cloud.onboard.phase.ready")
        }
    }

    private func hubStatusText(_ s: EnterpriseLogic.Status) -> String {
        switch s {
        case .online: return Tr.k("mobile.enterprise.hub.online")
        case .starting: return Tr.k("mobile.enterprise.hub.starting")
        case .stopping: return Tr.k("mobile.enterprise.hub.stopping")
        case .stopped: return Tr.k("cloud.onboard.sleeping")
        }
    }

    private var localReadyBody: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(Tr.k("onboard.ready.title"))
                .dui(24, weight: .bold)
                .foregroundStyle(BackplaneDesign.text)
                .accessibilityIdentifier("onboard.ready.title")

            if !state.localHubName.isEmpty {
                HStack(spacing: 10) {
                    Circle().fill(BackplaneDesign.ok).frame(width: 8, height: 8)
                    Text(state.localHubName)
                        .dmono(14, bold: true)
                        .foregroundStyle(BackplaneDesign.text)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Text(Tr.k("mobile.enterprise.hub.online"))
                        .dmono(11)
                        .foregroundStyle(BackplaneDesign.ok)
                }
                .padding(14)
                .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
            }

            Button(Tr.k("onboard.ready.cta")) {
                if !link.isEmpty { handleLocalConnect(link) }
            }
            .buttonStyle(PairActionStyle())
            .accessibilityIdentifier("onboard.ready.cta")
        }
    }

    // MARK: - DEBUG Preview Presets

    #if DEBUG
    private struct PreviewConfig {
        let state: OnboardingLogic.State
        let hubs: [EnterpriseLogic.CloudHub]?
        let tokenShown: Bool
        let serverShown: Bool
    }

    private static func previewPreset(_ name: String) -> PreviewConfig {
        let sampleHubs = [
            EnterpriseLogic.CloudHub(id: "00000000-0000-4000-8000-000000000001", name: "acme-lab-hub", state: "running", tunnel: "connected", region: "us-west"),
            EnterpriseLogic.CloudHub(id: "00000000-0000-4000-8000-000000000002", name: "pcb-build-node", state: "stopped", tunnel: "", region: "eu-central"),
        ]
        var st = OnboardingLogic.initial(repair: false, adding: false, enterpriseSignedIn: false)
        switch name {
        case "welcome":
            return PreviewConfig(state: st, hubs: nil, tokenShown: false, serverShown: false)
        case "choice":
            return PreviewConfig(state: OnboardingLogic.reduce(st, .start), hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_idle":
            st = OnboardingLogic.reduce(st, .start)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .chooseEnterprise), hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_token":
            st = OnboardingLogic.reduce(st, .start)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .chooseEnterprise), hubs: nil, tokenShown: true, serverShown: false)
        case "enterprise_server":
            st = OnboardingLogic.reduce(st, .start)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .chooseEnterprise), hubs: nil, tokenShown: false, serverShown: true)
        case "enterprise_waiting":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .enterpriseWaiting), hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_error":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .enterpriseError("onboard.enterprise.error.unreachable")), hubs: nil, tokenShown: false, serverShown: true)
        case "enterprise_expired":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .enterpriseExpired), hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_policy_blocked":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                orgName: "Acme Hardware",
                email: "alex@acme.example",
                policyState: "revoked",
                seatTier: "enterprise_full",
                pricingEnabled: false
            ))
            return PreviewConfig(state: st, hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_policy_unverified":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                orgName: "Acme Hardware",
                email: "alex@acme.example",
                policyState: "unverified",
                seatTier: "enterprise_full",
                pricingEnabled: false
            ))
            return PreviewConfig(state: st, hubs: nil, tokenShown: false, serverShown: false)
        case "local_setup":
            st = OnboardingLogic.reduce(st, .start)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .chooseLocal), hubs: nil, tokenShown: false, serverShown: false)
        case "local_ready":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseLocal)
            return PreviewConfig(state: OnboardingLogic.reduce(st, .localPaired(hubName: "bench-workstation.local")), hubs: nil, tokenShown: false, serverShown: false)
        case "enterprise_ready":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                orgName: "Acme Hardware",
                email: "alex@acme.example",
                policyState: "active",
                seatTier: "enterprise_full",
                pricingEnabled: true
            ))
            return PreviewConfig(state: st, hubs: sampleHubs, tokenShown: false, serverShown: false)
        case "enterprise_ready_botonly":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                orgName: "Acme Hardware",
                email: "sam@acme.example",
                policyState: "active",
                seatTier: "bot_only",
                pricingEnabled: true
            ))
            return PreviewConfig(state: st, hubs: sampleHubs, tokenShown: false, serverShown: false)
        case "enterprise_ready_long":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                orgName: "Northwestern Precision Avionics & Embedded Systems Corp",
                email: "alexandra.k.engineering-lead@northwestern-precision-avionics.example.com",
                policyState: "active",
                seatTier: "bot_only",
                pricingEnabled: true
            ))
            return PreviewConfig(state: st, hubs: sampleHubs, tokenShown: false, serverShown: false)
        default:
            return PreviewConfig(state: st, hubs: nil, tokenShown: false, serverShown: false)
        }
    }
    #endif
}
