package dev.backplane.mobile

// Pure Kotlin mobile onboarding state machine shared in design and test cases (test/mobile/onboarding_cases.json)
// with iOS's OnboardingLogic.swift. Zero Android framework imports so OnboardingLogicTest runs directly on JVM.
object OnboardingLogic {
    enum class Step {
        WELCOME,
        CHOICE,
        ENTERPRISE_SIGN_IN,
        LOCAL_SETUP,
        READY,
    }

    enum class Mode {
        UNDECIDED,
        ENTERPRISE,
        LOCAL,
    }

    sealed class SignInStatus {
        object Idle : SignInStatus()
        object Waiting : SignInStatus()
        data class Error(val message: String) : SignInStatus()
        object Expired : SignInStatus()
    }

    data class StepProgress(val current: Int, val total: Int)

    data class State(
        val step: Step,
        val mode: Mode,
        val repair: Boolean,
        val adding: Boolean,
        val enterpriseSignedIn: Boolean,
        val orgName: String,
        val email: String,
        val policyState: String,
        val seatTier: String,
        val pricingEnabled: Boolean,
        val localHubName: String,
        val signInStatus: SignInStatus,
    ) {
        val canGoBack: Boolean
            get() = when (step) {
                Step.WELCOME -> false
                Step.CHOICE -> !adding
                Step.ENTERPRISE_SIGN_IN -> true
                Step.LOCAL_SETUP -> !repair
                Step.READY -> true
            }

        val visibleSteps: List<Step>
            get() = if (repair) {
                listOf(Step.LOCAL_SETUP)
            } else when (mode) {
                Mode.ENTERPRISE -> listOf(Step.CHOICE, Step.ENTERPRISE_SIGN_IN, Step.READY)
                Mode.UNDECIDED, Mode.LOCAL -> listOf(Step.CHOICE, Step.LOCAL_SETUP, Step.READY)
            }

        val skippedSteps: List<Step>
            get() = if (mode == Mode.ENTERPRISE && enterpriseSignedIn && !isPolicyBlocking(policyState)) {
                listOf(Step.LOCAL_SETUP)
            } else {
                emptyList()
            }

        val stepProgress: StepProgress?
            get() {
                val steps = visibleSteps
                if (steps.size <= 1) return null
                val idx = steps.indexOf(step)
                return if (idx >= 0) StepProgress(idx + 1, steps.size) else null
            }
    }

    sealed class Action {
        object Start : Action()
        object ChooseEnterprise : Action()
        object ChooseLocal : Action()
        object Back : Action()
        object EnterpriseWaiting : Action()
        data class EnterpriseError(val message: String) : Action()
        object EnterpriseExpired : Action()
        object EnterpriseCancelWait : Action()
        data class EnterpriseSignedIn(
            val orgName: String,
            val email: String,
            val policyState: String = "",
            val seatTier: String = "",
            val pricingEnabled: Boolean = false,
        ) : Action()
        object EnterpriseSignedOut : Action()
        object SwitchToLocal : Action()
        data class LocalPaired(val hubName: String) : Action()
    }

    fun initial(
        repair: Boolean,
        adding: Boolean,
        enterpriseSignedIn: Boolean,
        orgName: String = "",
        email: String = "",
        policyState: String = "",
        seatTier: String = "",
        pricingEnabled: Boolean = false,
    ): State {
        if (repair) {
            return State(
                step = Step.LOCAL_SETUP,
                mode = Mode.LOCAL,
                repair = true,
                adding = false,
                enterpriseSignedIn = enterpriseSignedIn,
                orgName = clean(orgName),
                email = clean(email),
                policyState = clean(policyState),
                seatTier = clean(seatTier),
                pricingEnabled = pricingEnabled,
                localHubName = "",
                signInStatus = SignInStatus.Idle,
            )
        }
        if (enterpriseSignedIn && !adding && !isPolicyBlocking(policyState)) {
            return State(
                step = Step.READY,
                mode = Mode.ENTERPRISE,
                repair = false,
                adding = false,
                enterpriseSignedIn = true,
                orgName = clean(orgName),
                email = clean(email),
                policyState = clean(policyState),
                seatTier = clean(seatTier),
                pricingEnabled = pricingEnabled,
                localHubName = "",
                signInStatus = SignInStatus.Idle,
            )
        }
        return State(
            step = if (adding) Step.CHOICE else Step.WELCOME,
            mode = Mode.UNDECIDED,
            repair = false,
            adding = adding,
            enterpriseSignedIn = enterpriseSignedIn,
            orgName = clean(orgName),
            email = clean(email),
            policyState = clean(policyState),
            seatTier = clean(seatTier),
            pricingEnabled = pricingEnabled,
            localHubName = "",
            signInStatus = SignInStatus.Idle,
        )
    }

    fun reduce(state: State, action: Action): State = when (action) {
        Action.Start -> if (state.step == Step.WELCOME) state.copy(step = Step.CHOICE) else state

        Action.ChooseEnterprise -> {
            val nextStep = if (state.enterpriseSignedIn && !isPolicyBlocking(state.policyState)) {
                Step.READY
            } else {
                Step.ENTERPRISE_SIGN_IN
            }
            state.copy(mode = Mode.ENTERPRISE, signInStatus = SignInStatus.Idle, step = nextStep)
        }

        Action.ChooseLocal -> state.copy(mode = Mode.LOCAL, signInStatus = SignInStatus.Idle, step = Step.LOCAL_SETUP)

        Action.Back -> when (state.step) {
            Step.WELCOME -> state
            Step.CHOICE -> if (!state.adding) state.copy(step = Step.WELCOME) else state
            Step.ENTERPRISE_SIGN_IN -> state.copy(signInStatus = SignInStatus.Idle, step = Step.CHOICE)
            Step.LOCAL_SETUP -> if (!state.repair) state.copy(step = Step.CHOICE) else state
            Step.READY -> if (state.mode == Mode.ENTERPRISE) state.copy(step = Step.CHOICE) else state.copy(step = Step.LOCAL_SETUP)
        }

        Action.EnterpriseWaiting -> state.copy(signInStatus = SignInStatus.Waiting)

        is Action.EnterpriseError -> state.copy(signInStatus = SignInStatus.Error(clean(action.message)))

        Action.EnterpriseExpired -> state.copy(signInStatus = SignInStatus.Expired)

        Action.EnterpriseCancelWait -> if (state.signInStatus is SignInStatus.Waiting) {
            state.copy(signInStatus = SignInStatus.Idle)
        } else {
            state
        }

        is Action.EnterpriseSignedIn -> {
            val cleanPolicy = clean(action.policyState)
            if (isPolicyBlocking(cleanPolicy)) {
                state.copy(
                    mode = Mode.ENTERPRISE,
                    enterpriseSignedIn = false,
                    orgName = clean(action.orgName),
                    email = clean(action.email),
                    policyState = cleanPolicy,
                    seatTier = clean(action.seatTier),
                    pricingEnabled = action.pricingEnabled,
                    step = Step.ENTERPRISE_SIGN_IN,
                    signInStatus = SignInStatus.Error(policyErrorKey(cleanPolicy)),
                )
            } else {
                state.copy(
                    mode = Mode.ENTERPRISE,
                    enterpriseSignedIn = true,
                    orgName = clean(action.orgName),
                    email = clean(action.email),
                    policyState = cleanPolicy,
                    seatTier = clean(action.seatTier),
                    pricingEnabled = action.pricingEnabled,
                    step = Step.READY,
                    signInStatus = SignInStatus.Idle,
                )
            }
        }

        Action.EnterpriseSignedOut -> state.copy(
            enterpriseSignedIn = false,
            orgName = "",
            email = "",
            policyState = "",
            seatTier = "",
            pricingEnabled = false,
            signInStatus = SignInStatus.Idle,
            step = if (state.step == Step.READY && state.mode == Mode.ENTERPRISE) Step.ENTERPRISE_SIGN_IN else state.step,
        )

        Action.SwitchToLocal -> state.copy(
            mode = Mode.LOCAL,
            signInStatus = SignInStatus.Idle,
            step = Step.LOCAL_SETUP,
        )

        is Action.LocalPaired -> state.copy(
            mode = Mode.LOCAL,
            localHubName = clean(action.hubName),
            step = Step.READY,
        )
    }

    /** Fail-closed policy check matching native/gpui/src/screens/enterprise.rs. */
    fun isPolicyBlocking(policyState: String): Boolean = when (clean(policyState).lowercase()) {
        "revoked", "invalid", "unverified" -> true
        else -> false
    }

    fun policyErrorKey(policyState: String): String = when (clean(policyState).lowercase()) {
        "revoked" -> "enterprise.policy.revoked"
        "unverified" -> "enterprise.policy.unverified"
        else -> "enterprise.policy.invalid"
    }

    data class OrgSummary(val key: String, val org: String)

    /** Single-line summary of what the organization configured on Ready. */
    fun orgSummary(orgName: String, hasCloudHub: Boolean): OrgSummary {
        val o = clean(orgName)
        if (o.isEmpty()) return OrgSummary("onboard.enterprise.configured.org", "")
        return OrgSummary(
            if (hasCloudHub) "onboard.enterprise.configured.cloud" else "onboard.enterprise.configured.both",
            o,
        )
    }

    /** Returns a pricing catalog key ONLY when the organization has pricing enabled for the seat tier. */
    fun pricingKey(seatTier: String, pricingEnabled: Boolean): String? {
        if (!pricingEnabled) return null
        return when (clean(seatTier).lowercase()) {
            "enterprise_full", "full" -> "onboard.enterprise.pricing.full"
            "bot_only" -> "onboard.enterprise.pricing.botonly"
            else -> null
        }
    }

    /** Classifies an error string as an expired sign-in/session error so live flows dispatch EnterpriseExpired. */
    fun isExpiredError(message: String): Boolean {
        val m = clean(message).lowercase()
        if (m.isEmpty()) return false
        return m.contains("expired") || m.contains("expiró") || m.contains("期限が切れ") || m.contains("401")
    }

    /** Classifies an error string as an unreachable/network error so the UI auto-expands the server URL field. */
    fun isUnreachableError(message: String): Boolean {
        val m = clean(message).lowercase()
        if (m.isEmpty()) return false
        return m.contains("reach") || m.contains("unreachable") || m.contains("conectar al servidor") || m.contains("接続できません") || m.contains("timed out")
    }

    /** Middle-truncates long identifiers/emails cleanly so both iOS and Android preserve prefix and domain. */
    fun middleTruncate(text: String, maxChars: Int = 40): String {
        val s = clean(text)
        if (maxChars < 8 || s.length <= maxChars) return s
        val keep = maxChars - 1
        val head = (keep + 1) / 2
        val tail = keep - head
        return s.take(head) + "…" + s.takeLast(tail)
    }

    private fun clean(s: String): String = s.trim().replace("\r", "").replace("\n", "")
}
