import SwiftUI

/// Redesigned Executive Focus & Chief-of-Staff screen built on DesignKit.
/// Driven 100% by the hub's `focus.*` RPCs. Replaces 30 pt boxed buttons with 44 pt KitButton
/// actions, native overflow menus, and clean Kit.card surfaces on Kit.ground.
struct HomeFocusView: View {
    let client: DataClient

    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var loading = true
    @State private var errorMessage: String?
    @State private var snapshot = HomeFocusSnapshot()
    @State private var briefTab = "morning"
    @State private var actionTick = 0
    @State private var errorTick = 0

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.Space.large) {
                    errorBanner
                    guardrailStrip
                    briefSection.id("brief")
                    if !snapshot.decisions.isEmpty {
                        decisionsSection.id("decisions")
                        pillarsSection.id("pillars")
                    } else {
                        pillarsSection.id("pillars")
                        decisionsSection.id("decisions")
                    }
                    radarSection.id("radar")
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.medium)
            }
            .background(Kit.ground.ignoresSafeArea())
            .refreshable { await reload() }
            .navigationTitle(Tr.t("Executive Focus"))
            .navigationBarTitleDisplayMode(.large)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    KitIconButton(symbol: "arrow.clockwise", label: Tr.t("Refresh"), tint: Kit.secondary) {
                        Task { await reload() }
                    }
                    .accessibilityIdentifier("focus.refresh")
                }
            }
            .task { await initialLoad(proxy: proxy) }
            .kitHaptic(.sent, trigger: actionTick)
            .kitHaptic(.failed, trigger: errorTick)
        }
    }

    @ViewBuilder private var errorBanner: some View {
        if let err = errorMessage, !err.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Image(systemName: KitStatus.failed.symbol)
                    .foregroundStyle(Kit.bad)
                Text(verbatim: err)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.bad)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .kitCard(padding: Kit.Space.medium)
            .accessibilityIdentifier("focus.error")
        }
    }

    private var guardrailStrip: some View {
        VStack(alignment: .leading, spacing: Kit.Space.tight) {
            Text(Tr.t("Chief of Staff"))
                .font(Kit.TypeRole.meta.weight(.semibold))
                .foregroundStyle(Kit.accent)
            Text(Tr.t(snapshot.soloCalendar
                      ? "Guardrails: emails & external invites staged · solo blocks on"
                      : "Guardrails: emails & external invites staged"))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("focus.guardrails")
    }

    // MARK: Brief & EOD Sweep

    private var briefSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSwitch(label: Tr.t("Executive Focus"), items: [("morning", Tr.t("Morning Brief")), ("eod", Tr.t("EOD Sweep"))], chosen: $briefTab, id: "focus.brief.picker")

            if briefTab == "morning" {
                morningBriefBody
            } else {
                eodSweepBody
            }
        }
        .kitCard()
    }

    @ViewBuilder private var morningBriefBody: some View {
        if let mb = snapshot.morningBrief {
            if !mb.summary.isEmpty {
                Text(verbatim: mb.summary)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(mb.topMovers) { mover in
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                        Text(verbatim: String(format: "%02d", mover.index))
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .monospacedDigit()
                            .foregroundStyle(Kit.accent)
                        if !mover.kind.isEmpty {
                            Text(verbatim: mover.kind)
                                .font(Kit.TypeRole.meta.weight(.medium))
                                .foregroundStyle(Kit.secondary)
                        }
                        Spacer(minLength: Kit.Space.small)
                        if !mover.detail.isEmpty {
                            Text(verbatim: mover.detail)
                                .font(Kit.TypeRole.meta)
                                .monospacedDigit()
                                .foregroundStyle(Kit.tertiary)
                        }
                    }
                    Text(verbatim: mover.title)
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    if !mover.pillarTitle.isEmpty {
                        Text(verbatim: mover.pillarTitle)
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                    }
                }
                .padding(Kit.Space.medium)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            }
        } else {
            Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private var eodSweepBody: some View {
        if let eod = snapshot.eodSweep {
            if !eod.summary.isEmpty {
                Text(verbatim: eod.summary)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !eod.shipped.isEmpty {
                VStack(alignment: .leading, spacing: Kit.Space.small - Kit.Space.hair) {
                    ForEach(eod.shipped) { item in
                        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                            Image(systemName: KitStatus.done.symbol)
                                .imageScale(.small)
                                .foregroundStyle(Kit.good)
                            Text(verbatim: item.displayLabel)
                                .font(Kit.TypeRole.detail.weight(.medium))
                                .foregroundStyle(Kit.ink)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.horizontal, Kit.Space.medium)
                        .padding(.vertical, Kit.Space.small)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                    }
                }
            }
            ForEach(eod.overnightProposals) { proposal in
                overnightRow(briefId: eod.id, proposal: proposal)
            }
        } else {
            Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func overnightRow(briefId: String, proposal: HomeFocusOvernightProposal) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            Text(verbatim: proposal.title)
                .font(Kit.TypeRole.rowStrong)
                .foregroundStyle(Kit.ink)
                .fixedSize(horizontal: false, vertical: true)
            if !proposal.prompt.isEmpty {
                Text(verbatim: proposal.prompt)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if proposal.isLaunched {
                KitStatusLabel(status: .done, word: Tr.t("Running overnight"))
            } else {
                Button(Tr.t("Run overnight")) {
                    Task { await callAndApply("focus.overnight.launch", ["briefId": briefId, "proposalId": proposal.id], recordAction: true) }
                }
                .buttonStyle(.kitFilled)
                .accessibilityIdentifier("focus.overnight.\(proposal.id)")
            }
        }
        .padding(Kit.Space.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
    }

    // MARK: Decisions Waiting on You

    private var decisionsSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: HomeFocusSnapshot.sectionHeading(Tr.t("DECISIONS WAITING ON YOU")), count: snapshot.decisions.count)
            if snapshot.decisions.isEmpty {
                Text(Tr.t("Clear queue. No decisions waiting on your sign-off."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                ForEach(snapshot.decisions) { d in
                    decisionCard(d)
                }
            }
        }
    }

    private func decisionCard(_ d: HomeFocusDecision) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                if !d.kindLabel.isEmpty {
                    Text(verbatim: d.kindLabel)
                        .font(Kit.TypeRole.meta.weight(.semibold))
                        .foregroundStyle(Kit.accent)
                }
                Spacer(minLength: Kit.Space.small)
                if !d.dueLabel.isEmpty {
                    KitStatusLabel(status: d.isUrgent ? .needs : .waiting, word: d.dueLabel)
                }
            }

            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                Text(verbatim: d.title)
                    .font(Kit.TypeRole.title)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
                if !d.context.isEmpty {
                    mdText(d.context)
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .tint(Kit.accent)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            if let staged = d.staged {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small - Kit.Space.hair) {
                        Image(systemName: staged.symbol)
                            .imageScale(.small)
                            .foregroundStyle(Kit.secondary)
                        mdText(staged.head)
                            .font(Kit.TypeRole.meta.weight(.medium))
                            .foregroundStyle(Kit.ink)
                            .tint(Kit.accent)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if !staged.prose.isEmpty {
                        Text(verbatim: staged.prose)
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(Kit.Space.medium)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            }

            if !d.guardrailNote.isEmpty {
                Text(verbatim: d.guardrailNote)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            decisionActions(d)
        }
        .kitCard()
        .accessibilityIdentifier("focus.decision.\(d.id)")
    }

    @ViewBuilder private func decisionActions(_ d: HomeFocusDecision) -> some View {
        let approveBtn = Button(Tr.t("Approve")) {
            Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "approve"], recordAction: true) }
        }
        .buttonStyle(KitButton(kind: .filled, wide: typeSize.isAccessibilitySize))
        .accessibilityIdentifier("focus.decision.approve.\(d.id)")

        let delegateBtn = Button(Tr.t("Delegate")) {
            Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "delegate"], recordAction: true) }
        }
        .buttonStyle(KitButton(kind: .tinted, wide: typeSize.isAccessibilitySize))
        .accessibilityIdentifier("focus.decision.delegate.\(d.id)")

        let snoozeBtn = Button(Tr.t("Snooze")) {
            Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "snooze"], recordAction: true) }
        }
        .buttonStyle(.kitPlain)
        .accessibilityIdentifier("focus.decision.snooze.\(d.id)")

        let dropMenu = Menu {
            Button(Tr.t("Drop"), systemImage: "trash", role: .destructive) {
                Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "drop"], recordAction: true) }
            }
        } label: {
            moreLabel
        }
        .accessibilityLabel(Tr.t("More"))
        .accessibilityIdentifier("focus.decision.more.\(d.id)")

        let fullMenu = Menu {
            Button(Tr.t("Snooze"), systemImage: "clock") {
                Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "snooze"], recordAction: true) }
            }
            Button(Tr.t("Drop"), systemImage: "trash", role: .destructive) {
                Task { await callAndApply("focus.decision.act", ["id": d.id, "action": "drop"], recordAction: true) }
            }
        } label: {
            moreLabel
        }
        .accessibilityLabel(Tr.t("More"))
        .accessibilityIdentifier("focus.decision.more.\(d.id)")

        if typeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                approveBtn
                HStack(spacing: Kit.Space.small) {
                    delegateBtn
                    fullMenu
                }
            }
        } else {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Kit.Space.small) {
                    approveBtn
                    delegateBtn
                    snoozeBtn
                    Spacer(minLength: 0)
                    dropMenu
                }
                HStack(spacing: Kit.Space.small) {
                    approveBtn
                    delegateBtn
                    Spacer(minLength: 0)
                    fullMenu
                }
            }
        }
    }

    private var moreLabel: some View {
        Image(systemName: "ellipsis.circle")
            .font(.title3)
            .foregroundStyle(Kit.secondary)
            .frame(minWidth: Kit.touch, minHeight: Kit.touch)
            .contentShape(Rectangle())
    }

    // MARK: Focus Pillars

    private var pillarsSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: HomeFocusSnapshot.sectionHeading(Tr.t("NORTH STAR · FOCUS PILLARS")), count: snapshot.pillars.count)
            if snapshot.pillars.isEmpty {
                Text(Tr.t("Ask your Uberbot to set your 3–5 Focus Pillars."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                ForEach(snapshot.pillars) { p in
                    VStack(alignment: .leading, spacing: Kit.Space.tight) {
                        HStack(alignment: .firstTextBaseline) {
                            Text(verbatim: String(format: "%02d", p.index))
                                .font(Kit.TypeRole.meta.weight(.semibold))
                                .monospacedDigit()
                                .foregroundStyle(Kit.accent)
                            Spacer()
                            if p.openDecisions > 0 {
                                KitStatusLabel(status: .waiting, word: "\(p.openDecisions) \(Tr.t("Waiting").lowercased())")
                            }
                        }
                        Text(verbatim: p.title)
                            .font(Kit.TypeRole.rowStrong)
                            .foregroundStyle(Kit.ink)
                            .fixedSize(horizontal: false, vertical: true)
                        if !p.detail.isEmpty {
                            Text(verbatim: p.detail)
                                .font(Kit.TypeRole.detail)
                                .foregroundStyle(Kit.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .kitCard(padding: Kit.Space.medium + Kit.Space.hair)
                    .accessibilityIdentifier("focus.pillar.\(p.id)")
                }
            }
        }
    }

    // MARK: Drifting & Pending Radar

    private var radarSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: HomeFocusSnapshot.sectionHeading(Tr.t("DRIFTING & PENDING RADAR")), count: snapshot.radar.count)
            if snapshot.radar.isEmpty {
                Text(Tr.t("Nothing drifting. Commitments and active projects are on track."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                ForEach(snapshot.radar) { item in
                    radarCard(item)
                }
            }
        }
    }

    private func radarCard(_ item: HomeFocusRadarItem) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Text(verbatim: item.title)
                    .font(Kit.TypeRole.rowStrong)
                    .foregroundStyle(Kit.ink)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if !item.reason.isEmpty {
                    Text(verbatim: item.reason)
                        .font(Kit.TypeRole.meta.weight(.medium))
                        .foregroundStyle(Kit.warn)
                        .lineLimit(1)
                }
            }
            if !item.context.isEmpty {
                mdText(item.context)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .tint(Kit.accent)
                    .fixedSize(horizontal: false, vertical: true)
            }
            radarActions(item)
        }
        .kitCard(padding: Kit.Space.medium + Kit.Space.hair)
        .accessibilityIdentifier("focus.radar.\(item.id)")
    }

    private func radarActions(_ item: HomeFocusRadarItem) -> some View {
        let primaryLabel = item.isIdle ? Tr.t("Delegate") : Tr.t("Resume")
        let secondaryLabel = item.isIdle ? Tr.t("Resume") : Tr.t("Delegate")
        let primaryBtn = Button(primaryLabel) {
            Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": item.primaryAction], recordAction: true) }
        }
        .buttonStyle(.kitTinted)
        .accessibilityIdentifier("focus.radar.primary.\(item.id)")

        let secondaryBtn = Button(secondaryLabel) {
            Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": item.secondaryAction], recordAction: true) }
        }
        .buttonStyle(.kitPlain)
        .accessibilityIdentifier("focus.radar.secondary.\(item.id)")

        let parkBtn = Button(Tr.t("Park")) {
            Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": "park"], recordAction: true) }
        }
        .buttonStyle(.kitPlain)
        .accessibilityIdentifier("focus.radar.park.\(item.id)")

        let archiveMenu = Menu {
            Button(Tr.t("Archive"), systemImage: "archivebox") {
                Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": "archive"], recordAction: true) }
            }
        } label: {
            moreLabel
        }
        .accessibilityLabel(Tr.t("More"))
        .accessibilityIdentifier("focus.radar.more.\(item.id)")

        let fullMenu = Menu {
            Button(Tr.t("Park"), systemImage: "pause.circle") {
                Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": "park"], recordAction: true) }
            }
            Button(Tr.t("Archive"), systemImage: "archivebox") {
                Task { await callAndApply("focus.radar.act", ["id": item.id, "source": item.source, "action": "archive"], recordAction: true) }
            }
        } label: {
            moreLabel
        }
        .accessibilityLabel(Tr.t("More"))
        .accessibilityIdentifier("focus.radar.more.\(item.id)")

        return ViewThatFits(in: .horizontal) {
            HStack(spacing: Kit.Space.small) {
                primaryBtn
                secondaryBtn
                parkBtn
                Spacer(minLength: 0)
                archiveMenu
            }
            HStack(spacing: Kit.Space.small) {
                primaryBtn
                secondaryBtn
                Spacer(minLength: 0)
                fullMenu
            }
        }
    }

    // MARK: helpers & RPC

    private func mdText(_ raw: String) -> Text {
        if let attr = try? AttributedString(markdown: raw, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)) {
            return Text(attr)
        }
        return Text(verbatim: raw)
    }

    private func initialLoad(proxy: ScrollViewProxy) async {
        #if DEBUG
        let mode = ProcessInfo.processInfo.environment["BACKPLANE_FOCUS_SCROLL"] ?? ""
        if mode == "eod" { briefTab = "eod" }
        #endif
        await reload()
        #if DEBUG
        let scrollTarget = ProcessInfo.processInfo.environment["BACKPLANE_FOCUS_SCROLL"] ?? ""
        if scrollTarget == "decisions" || scrollTarget == "radar" {
            try? await Task.sleep(for: .milliseconds(350))
            proxy.scrollTo(scrollTarget, anchor: .top)
        }
        #endif
    }

    private func reload() async {
        await callAndApply("focus.get", [:], recordAction: false)
    }

    private func callAndApply(_ method: String, _ params: [String: Any], recordAction: Bool) async {
        loading = true
        defer { loading = false }
        do {
            let raw: FocusJSONValue = try await client.call(method, params)
            snapshot = HomeFocusSnapshot.parse(reply: raw.dict)
            errorMessage = nil
            if recordAction { actionTick += 1 }
        } catch {
            errorMessage = error.localizedDescription
            errorTick += 1
        }
    }
}
