import Foundation

// Pure mobile onboarding state machine shared in design and test cases (test/mobile/onboarding_cases.json)
// with Android's OnboardingLogic.kt. Foundation only so Tests/OnboardingLogicTests.swift compiles it alone.
enum OnboardingLogic {
    enum Step: String, Equatable, CaseIterable {
        case welcome
        case choice
        case enterpriseSignIn
        case localSetup
        case ready
    }

    enum Mode: String, Equatable {
        case undecided
        case enterprise
        case local
    }

    enum SignInStatus: Equatable {
        case idle
        case waiting
        case error(String)
        case expired
    }

    struct State: Equatable {
        var step: Step
        var mode: Mode
        var repair: Bool
        var adding: Bool
        var enterpriseSignedIn: Bool
        var orgName: String
        var email: String
        var policyState: String
        var seatTier: String
        var pricingEnabled: Bool
        var localHubName: String
        var signInStatus: SignInStatus

        var canGoBack: Bool {
            switch step {
            case .welcome:
                return false
            case .choice:
                return !adding
            case .enterpriseSignIn:
                return true
            case .localSetup:
                return !repair
            case .ready:
                return true
            }
        }

        var visibleSteps: [Step] {
            if repair { return [.localSetup] }
            switch mode {
            case .enterprise:
                return [.choice, .enterpriseSignIn, .ready]
            case .undecided, .local:
                return [.choice, .localSetup, .ready]
            }
        }

        var skippedSteps: [Step] {
            guard mode == .enterprise, enterpriseSignedIn, !OnboardingLogic.isPolicyBlocking(policyState) else {
                return []
            }
            return [.localSetup]
        }

        /// 1-based step index within `visibleSteps`, or nil on Welcome / single-step repair.
        var stepProgress: (current: Int, total: Int)? {
            let steps = visibleSteps
            guard steps.count > 1, let idx = steps.firstIndex(of: step) else { return nil }
            return (idx + 1, steps.count)
        }
    }

    enum Action: Equatable {
        case start
        case chooseEnterprise
        case chooseLocal
        case back
        case enterpriseWaiting
        case enterpriseError(String)
        case enterpriseExpired
        case enterpriseCancelWait
        case enterpriseSignedIn(orgName: String, email: String, policyState: String, seatTier: String, pricingEnabled: Bool)
        case enterpriseSignedOut
        case switchToLocal
        case localPaired(hubName: String)
    }

    static func initial(repair: Bool, adding: Bool, enterpriseSignedIn: Bool, orgName: String = "", email: String = "", policyState: String = "", seatTier: String = "", pricingEnabled: Bool = false) -> State {
        if repair {
            return State(
                step: .localSetup, mode: .local, repair: true, adding: false,
                enterpriseSignedIn: enterpriseSignedIn, orgName: clean(orgName), email: clean(email),
                policyState: clean(policyState), seatTier: clean(seatTier), pricingEnabled: pricingEnabled,
                localHubName: "", signInStatus: .idle
            )
        }
        if enterpriseSignedIn && !adding && !isPolicyBlocking(policyState) {
            return State(
                step: .ready, mode: .enterprise, repair: false, adding: false,
                enterpriseSignedIn: true, orgName: clean(orgName), email: clean(email),
                policyState: clean(policyState), seatTier: clean(seatTier), pricingEnabled: pricingEnabled,
                localHubName: "", signInStatus: .idle
            )
        }
        return State(
            step: adding ? .choice : .welcome,
            mode: .undecided,
            repair: false,
            adding: adding,
            enterpriseSignedIn: enterpriseSignedIn,
            orgName: clean(orgName),
            email: clean(email),
            policyState: clean(policyState),
            seatTier: clean(seatTier),
            pricingEnabled: pricingEnabled,
            localHubName: "",
            signInStatus: .idle
        )
    }

    static func reduce(_ state: State, _ action: Action) -> State {
        var next = state
        switch action {
        case .start:
            if next.step == .welcome {
                next.step = .choice
            }

        case .chooseEnterprise:
            next.mode = .enterprise
            next.signInStatus = .idle
            if next.enterpriseSignedIn && !isPolicyBlocking(next.policyState) {
                next.step = .ready
            } else {
                next.step = .enterpriseSignIn
            }

        case .chooseLocal:
            next.mode = .local
            next.signInStatus = .idle
            next.step = .localSetup

        case .back:
            switch next.step {
            case .welcome:
                break
            case .choice:
                if !next.adding { next.step = .welcome }
            case .enterpriseSignIn:
                next.signInStatus = .idle
                next.step = .choice
            case .localSetup:
                if !next.repair { next.step = .choice }
            case .ready:
                if next.mode == .enterprise {
                    next.step = .choice
                } else {
                    next.step = .localSetup
                }
            }

        case .enterpriseWaiting:
            next.signInStatus = .waiting

        case .enterpriseError(let msg):
            next.signInStatus = .error(clean(msg))

        case .enterpriseExpired:
            next.signInStatus = .expired

        case .enterpriseCancelWait:
            if next.signInStatus == .waiting {
                next.signInStatus = .idle
            }

        case .enterpriseSignedIn(let orgName, let email, let policyState, let seatTier, let pricingEnabled):
            let cleanPolicy = clean(policyState)
            next.mode = .enterprise
            next.orgName = clean(orgName)
            next.email = clean(email)
            next.policyState = cleanPolicy
            next.seatTier = clean(seatTier)
            next.pricingEnabled = pricingEnabled
            if isPolicyBlocking(cleanPolicy) {
                // Fail-closed: do not auto-skip when org policy is revoked/invalid/unverified.
                next.enterpriseSignedIn = false
                next.step = .enterpriseSignIn
                next.signInStatus = .error(policyErrorKey(cleanPolicy))
            } else {
                next.enterpriseSignedIn = true
                next.signInStatus = .idle
                next.step = .ready
            }

        case .enterpriseSignedOut:
            next.enterpriseSignedIn = false
            next.orgName = ""
            next.email = ""
            next.policyState = ""
            next.seatTier = ""
            next.pricingEnabled = false
            next.signInStatus = .idle
            if next.step == .ready && next.mode == .enterprise {
                next.step = .enterpriseSignIn
            }

        case .switchToLocal:
            next.mode = .local
            next.signInStatus = .idle
            next.step = .localSetup

        case .localPaired(let hubName):
            next.mode = .local
            next.localHubName = clean(hubName)
            next.step = .ready
        }
        return next
    }

    /// Fail-closed policy check matching native/gpui/src/screens/enterprise.rs.
    static func isPolicyBlocking(_ policyState: String) -> Bool {
        switch clean(policyState).lowercased() {
        case "revoked", "invalid", "unverified":
            return true
        default:
            return false
        }
    }

    static func policyErrorKey(_ policyState: String) -> String {
        switch clean(policyState).lowercased() {
        case "revoked": return "enterprise.policy.revoked"
        case "unverified": return "enterprise.policy.unverified"
        default: return "enterprise.policy.invalid"
        }
    }

    struct OrgSummary: Equatable {
        let key: String
        let org: String
    }

    /// Single-line summary of what the organization configured on Ready.
    static func orgSummary(orgName: String, hasCloudHub: Bool) -> OrgSummary {
        let o = clean(orgName)
        if o.isEmpty {
            return OrgSummary(key: "onboard.enterprise.configured.org", org: "")
        }
        return OrgSummary(
            key: hasCloudHub ? "onboard.enterprise.configured.cloud" : "onboard.enterprise.configured.both",
            org: o
        )
    }

    /// Returns a pricing catalog key ONLY when the organization has pricing enabled for the seat tier.
    static func pricingKey(seatTier: String, pricingEnabled: Bool) -> String? {
        guard pricingEnabled else { return nil }
        switch clean(seatTier).lowercased() {
        case "enterprise_full", "full":
            return "onboard.enterprise.pricing.full"
        case "bot_only":
            return "onboard.enterprise.pricing.botonly"
        default:
            return nil
        }
    }

    /// Classifies an error string as an expired sign-in/session error so live flows dispatch `.enterpriseExpired`.
    static func isExpiredError(_ message: String) -> Bool {
        let m = clean(message).lowercased()
        if m.isEmpty { return false }
        return m.contains("expired") || m.contains("expiró") || m.contains("期限が切れ") || m.contains("401")
    }

    /// Classifies an error string as an unreachable/network error so the UI auto-expands the server URL field.
    static func isUnreachableError(_ message: String) -> Bool {
        let m = clean(message).lowercased()
        if m.isEmpty { return false }
        return m.contains("reach") || m.contains("unreachable") || m.contains("conectar al servidor") || m.contains("接続できません") || m.contains("timed out")
    }

    /// Middle-truncates long identifiers/emails cleanly so both iOS and Android preserve prefix and domain.
    static func middleTruncate(_ text: String, maxChars: Int = 40) -> String {
        let s = clean(text)
        guard maxChars >= 8, s.count > maxChars else { return s }
        let keep = maxChars - 1
        let head = (keep + 1) / 2
        let tail = keep - head
        return String(s.prefix(head)) + "…" + String(s.suffix(tail))
    }

    private static func clean(_ s: String) -> String {
        s.trimmingCharacters(in: .whitespacesAndNewlines).filter { !$0.isNewline }
    }
}
