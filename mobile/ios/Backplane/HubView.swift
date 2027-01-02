import SwiftUI

// The Hub screen (docs/PHONE-DATA.md): native, on plain HTTP, reachable with the socket down.
// What it shows is HubRescue's; the buttons are the hub's. The same as Android's HubScreen.kt.
struct DataHubView: View {
    let client: DataClient
    @Environment(\.scenePhase) private var phase
    @State private var http: HubHttp?
    @State private var fetch: HubFetch = .loading
    @State private var asking: HubAction?
    @State private var sending = false
    @State private var answer = ""
    @State private var progress = ""
    @State private var waitFrom: Date?
    @State private var moved = false
    @State private var sentCount = 0

    private struct Wait: Equatable { var from: Date?; var active: Bool }
    private var busy: Bool { sending || waitFrom != nil }

    private var statusTone: DStateTone {
        switch fetch {
        case .loading: return .accent
        case .got(let s): return s.hasGuard ? .good : .warn
        case .refused, .unreachable: return .bad
        }
    }

    private var statusSymbol: String {
        switch fetch {
        case .loading: return "arrow.triangle.2.circlepath"
        case .got(let s): return s.hasGuard ? "checkmark.circle.fill" : "exclamationmark.triangle.fill"
        case .refused: return "lock.slash.fill"
        case .unreachable: return "wifi.slash"
        }
    }

    private func load() async {
        let f = await http?.status() ?? .unreachable
        fetch = f
        if case .got(let s) = f, let n = s.notice { client.heardNotice(n) }
    }

    private func send(_ a: HubAction) {
        sending = true; answer = ""; progress = ""; sentCount += 1
        Task {
            let after = HubRescue.after(await http?.control(a.id) ?? .unreachable)
            answer = after.text; sending = false
            if after.poll { moved = false; waitFrom = Date() }
        }
    }

    // ends with the screen, pauses with the app; the three minutes keep counting from the send
    private func poll() async {
        guard let from = waitFrom, phase == .active else { return }
        while !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(HubRescue.pollMs))
            if Task.isCancelled { return }
            let h = await http?.health()
            if Task.isCancelled { return }
            let s = HubRescue.step(h, elapsedMs: Int64(Date().timeIntervalSince(from) * 1000), moved: moved)
            moved = s.moved; progress = s.text
            if s.done { await load(); waitFrom = nil; return }
        }
    }

    var body: some View {
        let panel = HubRescue.panel(fetch)
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.gutter) {
                hubStatusCard(panel: panel)

                if !answer.isEmpty || !progress.isEmpty {
                    hubActivityCard
                }

                if !panel.actions.isEmpty {
                    hubActionsGroup(panel.actions)
                }

                if fetch != .loading {
                    Button(Tr.t("Refresh")) {
                        fetch = .loading
                        Task { await load() }
                    }
                    .buttonStyle(KitButton(kind: .tinted, wide: true))
                    .disabled(busy)
                    .accessibilityIdentifier("hub.refresh")
                }

                if !panel.incidents.isEmpty {
                    hubIncidentsGroup(panel.incidents)
                }
            }
            .padding(Kit.Space.gutter)
            .frame(maxWidth: 600, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(Kit.ground)
        .dataBar(Tr.t("Hub"))
        .kitHaptic(.sent, trigger: sentCount)
        .task {
            http = client.hubHttp(); await load()
            #if DEBUG
            // a check without hands: BACKPLANE_HUB_ACT names an action to ask about, !name sends it as if confirmed
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_HUB_ACT"],
               let a = HubRescue.panel(fetch).actions.first(where: { $0.id == t.replacingOccurrences(of: "!", with: "") }) {
                if t.hasPrefix("!") { send(a) } else { asking = a }
            }
            #endif
        }
        .task(id: Wait(from: waitFrom, active: phase == .active)) { await poll() }
        .alert(
            Tr.t(asking?.label ?? "") + "?",
            isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } }),
            presenting: asking
        ) { a in
            Button(streamed(Tr.t(a.label))) { send(a) }
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { a in
            if !a.text.isEmpty { Text(Tr.t(a.text)) }
        }
    }

    private func hubStatusCard(panel: HubPanel) -> some View {
        HStack(alignment: .top, spacing: Kit.Space.medium) {
            ZStack {
                Circle()
                    .fill(statusTone.badgeFill)
                    .frame(width: 42, height: 42)
                if fetch == .loading {
                    ProgressView().tint(statusTone.foreground)
                } else {
                    Image(systemName: statusSymbol)
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(statusTone.foreground)
                }
            }
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                if !client.hubName.isEmpty {
                    Text(client.hubName)
                        .dmono(12, bold: true)
                        .foregroundStyle(Kit.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Text(Tr.t(panel.text))
                    .font(Kit.TypeRole.rowStrong)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("hub.text")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .kitCard()
    }

    private var hubActivityCard: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if !answer.isEmpty {
                HStack(spacing: Kit.Space.small) {
                    if busy { ProgressView().controlSize(.small) }
                    Text(Tr.t(answer))
                        .font(Kit.TypeRole.detail.weight(.medium))
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("hub.answer")
                }
            }
            if !progress.isEmpty {
                Text(Tr.t(progress))
                    .dmono(12)
                    .foregroundStyle(Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("hub.progress")
            }
        }
        .kitCard()
    }

    private func hubActionsGroup(_ actions: [HubAction]) -> some View {
        DInsetGroup {
            ForEach(Array(actions.enumerated()), id: \.element.id) { idx, a in
                if idx > 0 { DInsetDivider() }
                Button { asking = a } label: {
                    HStack(spacing: Kit.Space.medium) {
                        Text(Tr.t(a.label))
                            .font(Kit.TypeRole.rowStrong)
                            .foregroundStyle(busy ? Kit.tertiary : (a.id == "restart" ? Kit.accent : Kit.ink))
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: Kit.Space.small)
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(Kit.tertiary)
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, Kit.Space.gutter)
                    .padding(.vertical, Kit.Space.medium)
                    .frame(minHeight: Kit.touch)
                }
                .buttonStyle(KitRowPress())
                .disabled(busy)
                .accessibilityIdentifier("hub.action." + a.id)
            }
        }
    }

    private func hubIncidentsGroup(_ incidents: [HubIncident]) -> some View {
        DInsetGroup {
            ForEach(Array(incidents.enumerated()), id: \.offset) { idx, i in
                if idx > 0 { DInsetDivider() }
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    Text(dStamp(Int(i.atMs)))
                        .dmono(11)
                        .foregroundStyle(Kit.tertiary)
                    Text(Tr.t([i.what, i.why, i.did].filter { !$0.isEmpty }.joined(separator: " · ")))
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.medium)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// The hub's own word that something is off (hello `notice`), one line; a tap opens the Hub screen.
struct DataHubBanner: View {
    let client: DataClient
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if !client.notice.text.isEmpty {
            let tone: DStateTone = client.notice.warn ? .warn : .neutral
            NavigationLink(value: DPage(name: "hub")) {
                HStack(spacing: Kit.Space.medium) {
                    Image(systemName: client.notice.warn ? "exclamationmark.triangle.fill" : "info.circle.fill")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(tone.foreground)
                        .accessibilityHidden(true)
                    Text(Tr.t(client.notice.text))
                        .font(Kit.TypeRole.detail.weight(.medium))
                        .foregroundStyle(Kit.ink)
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.small)
                .frame(minHeight: Kit.touch)
                .background(tone.bannerFill)
                .overlay(alignment: .bottom) {
                    Rectangle()
                        .fill(contrast == .increased ? tone.foreground : Kit.hairline)
                        .frame(height: contrast == .increased ? 1 : 0.5)
                }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("hub.banner")
        }
    }
}

/// The alerts banner is due again a week after its Not now (laterAt, seconds since 1970), at once when it was never pressed or the clock moved back before it.
func alertsDue(now: Double, laterAt: Double) -> Bool { laterAt <= 0 || now < laterAt || now - laterAt >= 7 * 24 * 60 * 60 }

/// Alerts, offered on Inbox only as an inset rounded card with a close button: Allow alerts shows the system's question, close hides it for a week (DataClient.alertsLater, alertsDue).
struct DataAlertsBanner: View {
    let client: DataClient
    @Environment(\.duoDense) private var dense
    @Environment(\.dynamicTypeSize) private var typeSize

    /// On a short screen: one line where it fits, else the words and the two answers under them, no card.
    private var short: some View {
        let words = Text(Tr.t("Bub can alert you when a thread needs you."))
            .font(Kit.TypeRole.detail.weight(.medium))
            .foregroundStyle(Kit.ink)
        let allow = Button { Task { await client.enablePush(ask: true) } } label: {
            Text(Tr.t("Allow alerts"))
                .font(Kit.TypeRole.detail.weight(.semibold))
                .foregroundStyle(Kit.accent)
                .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                .multilineTextAlignment(.leading)
                .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("alerts.allow")
        let later = KitIconButton(symbol: "xmark", label: Tr.t("Not now"), tint: Kit.secondary) {
            client.alertsLater()
        }
        .accessibilityIdentifier("alerts.later")

        return ViewThatFits(in: .horizontal) {
            HStack(spacing: Kit.Space.small) {
                Image(systemName: "bell.badge.fill")
                    .font(.subheadline)
                    .foregroundStyle(Kit.accent)
                    .accessibilityHidden(true)
                words.lineLimit(1).fixedSize()
                Spacer(minLength: 0)
                allow
                later
            }
            VStack(alignment: .leading, spacing: 0) {
                words.fixedSize(horizontal: false, vertical: true).padding(.top, Kit.Space.small).padding(.trailing, Kit.Space.medium)
                HStack(spacing: 0) { allow; Spacer(minLength: 0); later }
            }
        }
        .padding(.leading, Kit.Space.gutter)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(DStateTone.accent.bannerFill)
    }

    var body: some View {
        if client.alertsAsk && client.conn == .online, dense {
            short
        } else if client.alertsAsk && client.conn == .online {
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                HStack(alignment: .top, spacing: Kit.Space.medium) {
                    ZStack {
                        RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
                            .fill(DStateTone.accent.badgeFill)
                            .frame(width: 36, height: 36)
                        Image(systemName: "bell.badge.fill")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(Kit.accent)
                    }
                    .accessibilityHidden(true)

                    Text(Tr.t("Bub can alert you when a thread needs you."))
                        .font(Kit.TypeRole.detail.weight(.medium))
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, Kit.Space.hair)

                    Spacer(minLength: Kit.Space.tight)

                    KitIconButton(symbol: "xmark", label: Tr.t("Not now"), tint: Kit.secondary) {
                        client.alertsLater()
                    }
                    .padding(.top, -10)
                    .padding(.trailing, -10)
                    .accessibilityIdentifier("alerts.later")
                }

                Button(Tr.t("Allow alerts")) { Task { await client.enablePush(ask: true) } }
                    .buttonStyle(KitButton(kind: .filled, wide: true))
                    .accessibilityIdentifier("alerts.allow")
            }
            .kitCard()
            .padding(.horizontal, Kit.Space.gutter)
            .padding(.vertical, Kit.Space.small)
        }
    }
}

/// The one-time telemetry notice (DataClient.telemetryNotice), one line: Turn off turns telemetry off, Settings opens this app's Settings, ✕ closes it.
/// "shown" goes once it is really on screen: drawn while the app is active.
struct DataTelemetryBanner: View {
    let client: DataClient
    @Environment(\.scenePhase) private var phase
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        if let n = client.telemetryNotice {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                HStack(alignment: .top, spacing: Kit.Space.small) {
                    Text(Tr.t(n.text))
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, Kit.Space.tight)
                    KitIconButton(symbol: "xmark", label: Tr.t("Close"), tint: Kit.secondary) {
                        client.telemetryAct("close")
                    }
                    .padding(.top, -8)
                    .padding(.trailing, -10)
                    .accessibilityIdentifier("telemetry.close")
                }
                FlowRow(spacing: Kit.Space.small) {
                    Button(streamed(n.off.isEmpty ? Tr.t("Turn off") : Tr.t(n.off))) { client.telemetryAct("off") }
                        .buttonStyle(.kitTinted)
                        .accessibilityIdentifier("telemetry.off")
                    Button(streamed(n.settings.isEmpty ? Tr.t("Settings") : Tr.t(n.settings))) { client.openSettings = true }
                        .buttonStyle(.kitPlain)
                        .accessibilityIdentifier("telemetry.settings")
                }
            }
            .padding(.horizontal, Kit.Space.gutter)
            .padding(.vertical, Kit.Space.small)
            .background(Kit.card)
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(Kit.hairline)
                    .frame(height: contrast == .increased ? 1 : 0.5)
            }
            .task(id: "\(n.token)|\(phase == .active)") {
                if phase == .active { client.telemetryShown(n.token) }
            }
        }
    }
}

/// The GitHub star suggestion (DataClient.star): a compact card under the top bar, the hub's title on one line, then one row: Star on GitHub
/// (opens the page, decides open), Later (a week, decides later) and a dim Don't ask again (decides dismiss). It waits for a pause (DStarOffer.due).
struct DataStarBanner: View {
    let client: DataClient
    @Environment(\.openURL) private var openURL

    var body: some View {
        if let s = client.star,
           DStarOffer.due(
               s,
               running: client.threads.contains { $0.state == "working" || $0.state == "asking" },
               typing: client.drafts.values.contains { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
           ) {
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                HStack(spacing: Kit.Space.medium) {
                    ZStack {
                        RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
                            .fill(DStateTone.accent.badgeFill)
                            .frame(width: 34, height: 34)
                        Image(systemName: "star.fill")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(Kit.accent)
                    }
                    .accessibilityHidden(true)

                    Text(Tr.t(s.text))
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                }
                FlowRow(spacing: Kit.Space.small) {
                    Button(streamed(Tr.t(s.label.isEmpty ? "Star on GitHub" : s.label))) {
                        if let u = URL(string: s.url) { openURL(u) }
                        client.starDecide("open")
                    }
                    .buttonStyle(.kitFilled)
                    .accessibilityIdentifier("star.open")

                    Button(Tr.t("Later")) { client.starDecide("later") }
                        .buttonStyle(.kitTinted)
                        .accessibilityIdentifier("star.later")

                    Button(Tr.t("Don't ask again")) { client.starDecide("dismiss") }
                        .buttonStyle(.kitPlain)
                        .accessibilityIdentifier("star.dismiss")
                }
            }
            .kitCard()
            .padding(.horizontal, Kit.Space.gutter)
            .padding(.vertical, Kit.Space.small)
        }
    }
}

/// A 0.14 home coming across (DataClient.migration): the hub's title, its bar and the first two of its lines, as the notice banner; a tap opens the card.
/// It has no close: it goes when one of the card's buttons is answered.
struct DataMigrationBanner: View {
    let client: DataClient
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if let c = client.migration.card {
            Button { client.migrationOpen = true } label: {
                VStack(alignment: .leading, spacing: Kit.Space.tight + 2) {
                    HStack(spacing: Kit.Space.small) {
                        Circle().fill(dMigColor(c)).frame(width: 8, height: 8)
                        Text(Tr.t(c.title))
                            .font(Kit.TypeRole.detail.weight(.semibold))
                            .foregroundStyle(Kit.ink)
                            .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(Kit.tertiary)
                            .accessibilityHidden(true)
                    }
                    if let f = c.fill { DMigBar(fill: f, height: 4) }
                    ForEach(Array(c.short.enumerated()), id: \.offset) { _, l in
                        Text(Tr.t(l))
                            .dmono(11)
                            .foregroundStyle(Kit.secondary)
                            .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                    }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.small + 2)
                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                .background(Kit.card)
                .overlay(alignment: .bottom) {
                    Rectangle()
                        .fill(Kit.hairline)
                        .frame(height: contrast == .increased ? 1 : 0.5)
                }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("migration.banner")
        }
    }
}

/// The whole card: title, body, bar, every line and the hub's buttons (onboard.act). While it runs it has no button; it closes back to the banner.
struct DataMigrationCard: View {
    let client: DataClient
    var body: some View {
        ScrollView {
            if let c = client.migration.card {
                VStack(alignment: .leading, spacing: Kit.Space.gutter) {
                    HStack(spacing: Kit.Space.medium) {
                        Circle().fill(dMigColor(c)).frame(width: 10, height: 10)
                        Text(Tr.t(c.title))
                            .font(Kit.TypeRole.title)
                            .foregroundStyle(Kit.ink)
                            .accessibilityIdentifier("migration.title")
                    }
                    if !c.body.isEmpty {
                        Text(Tr.t(c.body))
                            .font(Kit.TypeRole.row)
                            .foregroundStyle(Kit.ink)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let f = c.fill { DMigBar(fill: f, height: 6) }
                    if !c.lines.isEmpty {
                        VStack(alignment: .leading, spacing: Kit.Space.tight) {
                            ForEach(Array(c.lines.enumerated()), id: \.offset) { _, l in
                                Text(Tr.t(l))
                                    .dmono(12)
                                    .foregroundStyle(Kit.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .kitCard(padding: Kit.Space.medium)
                    }
                    if !c.buttons.isEmpty {
                        FlowRow(spacing: Kit.Space.small) {
                            ForEach(Array(c.buttons.enumerated()), id: \.offset) { _, b in
                                Button(streamed(Tr.t(b.label))) { client.migrationAct(b) }
                                    .buttonStyle(KitButton(kind: b.on ? .filled : .tinted))
                                    .disabled(client.migrationBusy)
                                    .accessibilityIdentifier("migration.button.\(b.value)")
                            }
                        }
                    }
                    if !client.migrationError.isEmpty {
                        DCalloutBanner(tone: .warn, symbol: "exclamationmark.triangle.fill", title: Tr.t(client.migrationError))
                    }
                }
                .padding(Kit.Space.gutter)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(Kit.ground)
        .presentationDetents([.medium, .large])
        .dataSheet()
        .accessibilityIdentifier("migration.card")
    }
}

/// The import's bar: the hairline colour, filled in accent to the hub's pct. Moves only when a frame comes.
struct DMigBar: View {
    let fill: Double
    var height: CGFloat = 4
    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(Kit.well)
                Capsule().fill(Kit.accentFill).frame(width: max(0, min(1, fill)) * g.size.width)
            }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

func dMigColor(_ c: DMigCard) -> Color {
    switch c.state {
    case "failed": return Kit.bad
    case "done": return Kit.good
    default: return Kit.accent
    }
}
