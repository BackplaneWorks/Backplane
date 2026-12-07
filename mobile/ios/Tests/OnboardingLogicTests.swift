import Foundation

// Runs against test/mobile/onboarding_cases.json:
// xcrun swiftc -O -o onboarding-test OnboardingLogic.swift main.swift && ./onboarding-test onboarding_cases.json
var passed = 0
var failed = 0

func check(_ cond: Bool, _ msg: String) {
    if cond {
        passed += 1
    } else {
        failed += 1
        fputs("FAIL: \(msg)\n", stderr)
    }
}

func stepName(_ s: OnboardingLogic.Step) -> String { s.rawValue }
func modeName(_ m: OnboardingLogic.Mode) -> String { m.rawValue }

let path = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "test/mobile/onboarding_cases.json"
guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)),
      let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
    fputs("cannot read \(path)\n", stderr)
    exit(2)
}

if let cases = root["initial"] as? [[String: Any]] {
    for c in cases {
        let name = c["name"] as? String ?? "?"
        let st = OnboardingLogic.initial(
            repair: c["repair"] as? Bool ?? false,
            adding: c["adding"] as? Bool ?? false,
            enterpriseSignedIn: c["enterpriseSignedIn"] as? Bool ?? false
        )
        check(stepName(st.step) == (c["expectStep"] as? String), "\(name): step \(st.step)")
        check(modeName(st.mode) == (c["expectMode"] as? String), "\(name): mode \(st.mode)")
        check(st.canGoBack == (c["expectCanGoBack"] as? Bool), "\(name): canGoBack \(st.canGoBack)")
        check(st.visibleSteps.map(stepName) == (c["expectVisibleSteps"] as? [String]), "\(name): visibleSteps \(st.visibleSteps)")
        check(st.skippedSteps.map(stepName) == (c["expectSkippedSteps"] as? [String]), "\(name): skippedSteps \(st.skippedSteps)")
    }
}

if let cases = root["transitions"] as? [[String: Any]] {
    for c in cases {
        let name = c["name"] as? String ?? "?"
        let initObj = c["initial"] as? [String: Any] ?? [:]
        var st = OnboardingLogic.initial(
            repair: initObj["repair"] as? Bool ?? false,
            adding: initObj["adding"] as? Bool ?? false,
            enterpriseSignedIn: initObj["enterpriseSignedIn"] as? Bool ?? false
        )
        for a in (c["actions"] as? [[String: Any]] ?? []) {
            switch a["op"] as? String ?? "" {
            case "start": st = OnboardingLogic.reduce(st, .start)
            case "chooseEnterprise": st = OnboardingLogic.reduce(st, .chooseEnterprise)
            case "chooseLocal": st = OnboardingLogic.reduce(st, .chooseLocal)
            case "back": st = OnboardingLogic.reduce(st, .back)
            case "enterpriseWaiting": st = OnboardingLogic.reduce(st, .enterpriseWaiting)
            case "enterpriseCancelWait": st = OnboardingLogic.reduce(st, .enterpriseCancelWait)
            case "enterpriseExpired": st = OnboardingLogic.reduce(st, .enterpriseExpired)
            case "enterpriseSignedOut": st = OnboardingLogic.reduce(st, .enterpriseSignedOut)
            case "switchToLocal": st = OnboardingLogic.reduce(st, .switchToLocal)
            case "localPaired": st = OnboardingLogic.reduce(st, .localPaired(hubName: a["hubName"] as? String ?? ""))
            case "enterpriseSignedIn":
                st = OnboardingLogic.reduce(st, .enterpriseSignedIn(
                    orgName: a["orgName"] as? String ?? "",
                    email: a["email"] as? String ?? "",
                    policyState: a["policyState"] as? String ?? "",
                    seatTier: a["seatTier"] as? String ?? "",
                    pricingEnabled: a["pricingEnabled"] as? Bool ?? false
                ))
            default: check(false, "\(name): unknown op")
            }
        }
        check(stepName(st.step) == (c["expectStep"] as? String), "\(name): step \(st.step)")
        check(modeName(st.mode) == (c["expectMode"] as? String), "\(name): mode \(st.mode)")
        check(st.canGoBack == (c["expectCanGoBack"] as? Bool), "\(name): canGoBack \(st.canGoBack)")
        check(st.visibleSteps.map(stepName) == (c["expectVisibleSteps"] as? [String]), "\(name): visibleSteps \(st.visibleSteps)")
        check(st.skippedSteps.map(stepName) == (c["expectSkippedSteps"] as? [String]), "\(name): skippedSteps \(st.skippedSteps)")
    }
}

if let cases = root["orgSummary"] as? [[String: Any]] {
    for c in cases {
        let res = OnboardingLogic.orgSummary(
            orgName: c["orgName"] as? String ?? "",
            hasCloudHub: c["hasCloudHub"] as? Bool ?? false
        )
        check(res.key == (c["expectKey"] as? String), "orgSummary key \(res.key)")
        check(res.org == (c["expectOrg"] as? String), "orgSummary org \(res.org)")
    }
}

if let cases = root["pricing"] as? [[String: Any]] {
    for c in cases {
        let got = OnboardingLogic.pricingKey(
            seatTier: c["seatTier"] as? String ?? "",
            pricingEnabled: c["pricingEnabled"] as? Bool ?? false
        ) ?? ""
        check(got == (c["expectKey"] as? String), "pricing \(got)")
    }
}

if let cases = root["policyBlocking"] as? [[String: Any]] {
    for c in cases {
        let got = OnboardingLogic.isPolicyBlocking(c["policyState"] as? String ?? "")
        check(got == (c["expectBlocked"] as? Bool), "policyBlocking \(got)")
    }
}

// Step progress checks
do {
    var st = OnboardingLogic.initial(repair: false, adding: false, enterpriseSignedIn: false)
    check(st.stepProgress == nil, "welcome has no step progress")
    st = OnboardingLogic.reduce(st, .start)
    check(st.stepProgress?.current == 1 && st.stepProgress?.total == 3, "choice is 1/3")
    st = OnboardingLogic.reduce(st, .chooseEnterprise)
    check(st.stepProgress?.current == 2 && st.stepProgress?.total == 3, "enterprise sign-in is 2/3")
    st = OnboardingLogic.reduce(st, .enterpriseWaiting)
    check(st.signInStatus == .waiting, "waiting status set")
    st = OnboardingLogic.reduce(st, .enterpriseCancelWait)
    check(st.signInStatus == .idle, "cancel returns to idle")
    st = OnboardingLogic.reduce(st, .enterpriseExpired)
    check(st.signInStatus == .expired, "expired status set")
    st = OnboardingLogic.reduce(st, .enterpriseSignedIn(orgName: "Acme", email: "a@acme.example", policyState: "active", seatTier: "enterprise_full", pricingEnabled: true))
    check(st.stepProgress?.current == 3 && st.stepProgress?.total == 3, "enterprise ready is 3/3")
    check(OnboardingLogic.isExpiredError("Sign-in expired. Try again."), "expired classified")
    check(OnboardingLogic.isExpiredError("HTTP 401 unauthorized"), "401 classified as expired")
    check(!OnboardingLogic.isExpiredError("Cannot reach server"), "unreachable is not expired")
    check(OnboardingLogic.isUnreachableError("Cannot reach server. Check the address and try again."), "unreachable classified")
    check(!OnboardingLogic.isUnreachableError("Invalid token"), "invalid token is not unreachable")
    let trunc = OnboardingLogic.middleTruncate("alexandra.k.engineering-lead@northwestern-precision-avionics.example.com", maxChars: 40)
    check(trunc.count == 40 && trunc.contains("…") && trunc.hasPrefix("alexandra") && trunc.hasSuffix("example.com"), "middleTruncate preserves prefix and domain")
}

print("\(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
