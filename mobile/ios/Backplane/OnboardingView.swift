import SwiftUI
import UIKit

/// Full first-run onboarding flow on iOS, driven by the pure `OnboardingLogic` state machine:
/// Welcome → Choice (equal-weight Enterprise vs Local) → Enterprise Sign-In OR Local Pairing → Ready.
/// Supports Portrait and Landscape, Dark and Light, and en/es/ja without clipping.
struct OnboardingView: View {
    @Bindable var client: DataClient
    var initialLink: String = ""
    var status: String = ""
    var repair: Bool = false
    var adding: Bool = false
    var onDemo: (() -> Void)? = nil
    var onComplete: (String) -> Void

    private let ep = EnterprisePush.shared
    @Environment(\.horizontalSizeClass) private var hSize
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
    @State private var localErr = ""

    // Preview overrides (DEBUG only, for deterministic visual verification)
    @State private var previewHubs: [EnterpriseLogic.CloudHub]? = nil

    @FocusState private var linkFocused: Bool
    @FocusState private var codeFocused: Bool

    @MainActor
    init(
        client: DataClient = DataClient.shared,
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
        var initialState = OnboardingLogic.initial(
            repair: repair,
            adding: adding,
            enterpriseSignedIn: ep.signedIn,
            orgName: ep.org,
            email: ep.accountEmail
        )
        #if DEBUG
        if let preset = ProcessInfo.processInfo.environment["BACKPLANE_ONBOARD_PREVIEW"], !preset.isEmpty {
            let (st, hubs) = Self.previewPreset(preset)
            initialState = st
            self._previewHubs = State(initialValue: hubs)
        }
        #endif
        self._state = State(initialValue: initialState)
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
            ScrollView {
                VStack(alignment: .leading, spacing: isLandscape ? 16 : 22) {
                    switch state.step {
                    case .welcome:
                        welcomeBody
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
                .padding(.vertical, isLandscape ? 16 : 24)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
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
            if signedIn, state.step == .enterpriseSignIn {
                state = OnboardingLogic.reduce(state, .enterpriseSignedIn(
                    orgName: ep.org,
                    email: ep.accountEmail,
                    policyState: "active",
                    seatTier: "",
                    pricingEnabled: false
                ))
            } else if !signedIn, state.step == .ready, state.mode == .enterprise {
                state = OnboardingLogic.reduce(state, .enterpriseSignedOut)
            }
        }
    }

    // MARK: - Top Bar & Step Indicator

    private var topBar: some View {
        HStack(spacing: 12) {
            if state.canGoBack {
                Button {
                    localErr = ""
                    state = OnboardingLogic.reduce(state, .back)
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 13, weight: .semibold))
                        Text(Tr.t("Back"))
                            .dui(14, weight: .medium)
                    }
                    .foregroundStyle(BackplaneDesign.dim)
                    .padding(.vertical, 6)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.back")
            }

            Spacer()

            if let prog = state.stepProgress {
                HStack(spacing: 8) {
                    Text(Tr.mobile_onboard_step(n: "\(prog.current)", total: "\(prog.total)"))
                        .dmono(11)
                        .foregroundStyle(BackplaneDesign.faint)
                        .lineLimit(1)
                    HStack(spacing: 4) {
                        ForEach(1...prog.total, id: \.self) { idx in
                            RoundedRectangle(cornerRadius: 2)
                                .fill(idx <= prog.current ? BackplaneDesign.accent : BackplaneDesign.line)
                                .frame(width: 20, height: 3)
                        }
                    }
                }
                .accessibilityIdentifier("onboard.progress")
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 10)
        .padding(.bottom, 8)
        .background(BackplaneDesign.background)
    }

    // MARK: - Step 1: Welcome

    private var welcomeBody: some View {
        VStack(alignment: .leading, spacing: 20) {
            if !isLandscape {
                Spacer(minLength: 24)
            }
            VStack(alignment: .leading, spacing: 12) {
                BrandMark(size: 48)
                Text(verbatim: "BACKPLANE")
                    .dmono(12, bold: true)
                    .tracking(2)
                    .foregroundStyle(BackplaneDesign.accent)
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

            VStack(spacing: 10) {
                Button(Tr.k("onboard.welcome.cta")) {
                    state = OnboardingLogic.reduce(state, .start)
                }
                .buttonStyle(PairActionStyle())
                .accessibilityIdentifier("onboard.welcome.cta")

                if let onDemo, !adding {
                    Button(action: onDemo) {
                        Label(Tr.k("native.demo.try"), systemImage: "cpu")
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
            icon: "building.2",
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
                    .frame(maxWidth: .infinity, minHeight: 42)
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
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.k("onboard.enterprise.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.enterprise.title")
                Text(Tr.k("onboard.enterprise.subhead"))
                    .dui(14)
                    .foregroundStyle(BackplaneDesign.dim)
                    .accessibilityIdentifier("onboard.enterprise.subhead")
            }

            if state.signInStatus == .waiting || ep.busy {
                waitingCard
            } else {
                if case .error(let msg) = state.signInStatus {
                    errorBanner(title: Tr.k("onboard.enterprise.error.title"), detail: msg)
                } else if state.signInStatus == .expired || ep.expired {
                    errorBanner(title: Tr.k("onboard.enterprise.error.expired"), detail: "")
                } else if !localErr.isEmpty || !ep.lastError.isEmpty {
                    errorBanner(title: Tr.k("onboard.enterprise.error.title"), detail: localErr.isEmpty ? ep.lastError : localErr)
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
            Button(Tr.k("onboard.enterprise.waiting.cancel")) {
                state = OnboardingLogic.reduce(state, .enterpriseCancelWait)
            }
            .buttonStyle(DButton())
            .accessibilityIdentifier("onboard.enterprise.cancel")
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
        .accessibilityIdentifier("onboard.enterprise.waiting")
    }

    private func errorBanner(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .dui(14, weight: .semibold)
                .foregroundStyle(BackplaneDesign.bad)
            if !detail.isEmpty {
                Text(Tr.t(detail))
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

    private var enterpriseForm: some View {
        let orgTrimmed = orgSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        let urlTrimmed = serverURL.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(alignment: .leading, spacing: 12) {
            TextField(Tr.k("mobile.enterprise.org"), text: $orgSlug)
                .dmono(14)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .padding(.horizontal, 12)
                .frame(height: 44)
                .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                .accessibilityIdentifier("enterprise.org")

            if orgTrimmed.isEmpty {
                Button(Tr.k("onboard.enterprise.google")) {
                    startBrowserSignIn(provider: "google")
                }
                .buttonStyle(PairActionStyle())
                .disabled(urlTrimmed.isEmpty)
                .accessibilityIdentifier("enterprise.signin.google")

                Button {
                    startBrowserSignIn(provider: "github")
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
                    startBrowserSignIn(provider: "")
                }
                .buttonStyle(PairActionStyle())
                .disabled(urlTrimmed.isEmpty)
                .accessibilityIdentifier("enterprise.signin.sso")
            }

            HStack(spacing: 16) {
                Button(Tr.k(tokenShown ? "onboard.enterprise.token.hide" : "onboard.enterprise.token.toggle")) {
                    tokenShown.toggle()
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.accent)
                .buttonStyle(.plain)
                .accessibilityIdentifier("enterprise.token.toggle")

                Button(Tr.k("mobile.onboard.server.custom")) {
                    serverShown.toggle()
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .buttonStyle(.plain)
                .accessibilityIdentifier("enterprise.server.toggle")
            }
            .padding(.top, 2)

            if serverShown {
                TextField(Tr.k("onboard.enterprise.server.label"), text: $serverURL, prompt: Text(verbatim: EnterpriseLogic.defaultServer))
                    .dmono(13)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .padding(.horizontal, 12)
                    .frame(height: 42)
                    .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    .accessibilityIdentifier("enterprise.url")
            }

            if tokenShown {
                VStack(alignment: .leading, spacing: 8) {
                    SecureField(Tr.k("enterprise.token.placeholder"), text: $token, prompt: Text(verbatim: "bpe_u_…"))
                        .dmono(13)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .padding(.horizontal, 12)
                        .frame(height: 42)
                        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        .accessibilityIdentifier("enterprise.token")
                    Button(Tr.k("onboard.enterprise.token.cta")) {
                        startTokenSignIn()
                    }
                    .buttonStyle(DButton())
                    .disabled(urlTrimmed.isEmpty || token.trimmingCharacters(in: .whitespaces).isEmpty)
                    .accessibilityIdentifier("enterprise.signin.token")
                }
            }
        }
    }

    private func startBrowserSignIn(provider: String) {
        localErr = ""
        state = OnboardingLogic.reduce(state, .enterpriseWaiting)
        Task {
            let err = await ep.signInWithBrowser(urlString: serverURL, org: orgSlug, provider: provider)
            await finishEnterpriseAuth(err)
        }
    }

    private func startTokenSignIn() {
        localErr = ""
        state = OnboardingLogic.reduce(state, .enterpriseWaiting)
        Task {
            let err = await ep.signIn(urlString: serverURL, token: token, org: orgSlug)
            await finishEnterpriseAuth(err)
        }
    }

    private func finishEnterpriseAuth(_ problem: String?) async {
        if let problem, !problem.isEmpty {
            localErr = problem
            state = OnboardingLogic.reduce(state, .enterpriseError(problem))
            return
        }
        token = ""
        tokenShown = false
        client.refreshCloudLinks()
        await ep.refreshHubs()
        if client.apnsToken != nil { await client.registerEnterprise() } else { await client.enablePush(ask: true) }
        state = OnboardingLogic.reduce(state, .enterpriseSignedIn(
            orgName: ep.org,
            email: ep.accountEmail,
            policyState: "active",
            seatTier: "",
            pricingEnabled: false
        ))
    }

    // MARK: - Step 3B: Local Setup (QR / Link / Short Code)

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
                    .padding(.horizontal, 10)
                    .frame(minHeight: 34)
                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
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
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 10) {
                        TextField(Tr.t("Hub address"), text: $hubAddress)
                            .dmono(14)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .submitLabel(.next)
                            .onSubmit { codeFocused = true }
                            .padding(.horizontal, 12)
                            .frame(minHeight: 44)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        TextField(Tr.t("8-character code"), text: $code)
                            .dmono(14)
                            .textInputAutocapitalization(.characters)
                            .autocorrectionDisabled()
                            .privacySensitive()
                            .focused($codeFocused)
                            .submitLabel(.go)
                            .onSubmit {
                                if let val = Pairing.codeLink(address: hubAddress, code: code) { handleLocalConnect(val) }
                                else { invalidLink = true }
                            }
                            .padding(.horizontal, 12)
                            .frame(minHeight: 44)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    }
                    .padding(.top, 10)
                } label: {
                    Text(Tr.t("Type a short code"))
                        .dui(14, weight: .medium)
                        .foregroundStyle(BackplaneDesign.dim)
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

        return VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.k("onboard.ready.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.ready.title")
                Text(orgDisplay.isEmpty ? Tr.k("onboard.ready.subhead.local") : Tr.onboard_ready_subhead_enterprise(org: orgDisplay))
                    .dui(14)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("onboard.ready.subhead")
            }

            // Org-configured summary card (1 line + account email + optional 1-line pricing)
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(BackplaneDesign.ok)
                    Text(summaryText)
                        .dui(14, weight: .medium)
                        .foregroundStyle(BackplaneDesign.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if !emailDisplay.isEmpty {
                    Text(emailDisplay)
                        .dmono(12)
                        .foregroundStyle(BackplaneDesign.dim)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .accessibilityIdentifier("onboard.ready.email")
                }
                if let pricingKey {
                    Text(Tr.k(pricingKey))
                        .dmono(12)
                        .foregroundStyle(BackplaneDesign.faint)
                        .lineLimit(1)
                        .accessibilityIdentifier("onboard.ready.pricing")
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
            .accessibilityIdentifier("onboard.ready.orgcard")

            // Cloud Hubs
            VStack(alignment: .leading, spacing: 10) {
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
                        cloudHubCard(hub)
                    }
                }
            }

            // Reversible footer
            HStack(spacing: 16) {
                Button(Tr.k("mobile.onboard.switch.local")) {
                    state = OnboardingLogic.reduce(state, .switchToLocal)
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.accent)
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.switch.local")

                Spacer()

                Button(Tr.k("mobile.enterprise.signout")) {
                    Task {
                        client.forgetCloudHubs()
                        await ep.signOut(apnsToken: client.apnsToken)
                        state = OnboardingLogic.reduce(state, .enterpriseSignedOut)
                    }
                }
                .dui(13, weight: .medium)
                .foregroundStyle(BackplaneDesign.dim)
                .buttonStyle(.plain)
                .accessibilityIdentifier("onboard.enterprise.signout")
            }
            .padding(.top, 4)
        }
    }

    private func cloudHubCard(_ h: EnterpriseLogic.CloudHub) -> some View {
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
            Spacer()
            if EnterpriseLogic.canConnect(h) {
                Button(Tr.k("mobile.enterprise.hub.connect")) {
                    client.connectCloud(h.id)
                }
                .buttonStyle(DButton(primary: true))
                .accessibilityIdentifier("enterprise.hub.connect.\(h.id)")
            } else if ep.waking.contains(h.id) || status == .starting {
                ProgressView()
            } else if EnterpriseLogic.canWake(h) {
                Button(Tr.k("mobile.enterprise.hub.wake")) {
                    Task { await ep.wake(h.id) }
                }
                .buttonStyle(DButton())
                .accessibilityIdentifier("enterprise.hub.wake.\(h.id)")
            }
        }
        .padding(12)
        .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
    }

    private func hubStatusText(_ s: EnterpriseLogic.Status) -> String {
        switch s {
        case .online: return Tr.k("mobile.enterprise.hub.online")
        case .starting: return Tr.k("mobile.enterprise.hub.starting")
        case .stopping: return Tr.k("mobile.enterprise.hub.stopping")
        case .stopped: return Tr.k("mobile.enterprise.hub.stopped")
        }
    }

    private var localReadyBody: some View {
        VStack(alignment: .leading, spacing: 18) {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.k("onboard.ready.title"))
                    .dui(24, weight: .bold)
                    .foregroundStyle(BackplaneDesign.text)
                    .accessibilityIdentifier("onboard.ready.title")
                Text(Tr.k("onboard.ready.subhead.local"))
                    .dui(14)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
            }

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
    private static func previewPreset(_ name: String) -> (OnboardingLogic.State, [EnterpriseLogic.CloudHub]?) {
        let sampleHubs = [
            EnterpriseLogic.CloudHub(id: "00000000-0000-4000-8000-000000000001", name: "acme-lab-hub", state: "running", tunnel: "connected", region: "us-west"),
            EnterpriseLogic.CloudHub(id: "00000000-0000-4000-8000-000000000002", name: "pcb-build-node", state: "stopped", tunnel: "", region: "eu-central"),
        ]
        var st = OnboardingLogic.initial(repair: false, adding: false, enterpriseSignedIn: false)
        switch name {
        case "welcome":
            return (st, nil)
        case "choice":
            return (OnboardingLogic.reduce(st, .start), nil)
        case "enterprise_idle":
            st = OnboardingLogic.reduce(st, .start)
            return (OnboardingLogic.reduce(st, .chooseEnterprise), nil)
        case "enterprise_waiting":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return (OnboardingLogic.reduce(st, .enterpriseWaiting), nil)
        case "enterprise_error":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return (OnboardingLogic.reduce(st, .enterpriseError("Cannot reach server. Check the address and try again.")), nil)
        case "enterprise_expired":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseEnterprise)
            return (OnboardingLogic.reduce(st, .enterpriseExpired), nil)
        case "local_setup":
            st = OnboardingLogic.reduce(st, .start)
            return (OnboardingLogic.reduce(st, .chooseLocal), nil)
        case "local_ready":
            st = OnboardingLogic.reduce(st, .start)
            st = OnboardingLogic.reduce(st, .chooseLocal)
            return (OnboardingLogic.reduce(st, .localPaired(hubName: "bench-workstation.local")), nil)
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
            return (st, sampleHubs)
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
            return (st, sampleHubs)
        default:
            return (st, nil)
        }
    }
    #endif
}
