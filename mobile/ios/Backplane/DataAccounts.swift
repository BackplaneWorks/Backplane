import SwiftUI
import UIKit

// Settings, Accounts (feature "accounts"; docs/PHONE-DATA.md): the hub's Claude and Codex accounts, and their sign-in from this phone. The hub runs the provider's own sign-in
// and decides every word and button here (native/host/src/settings/accounts_phone.rs); the phone opens the sign-in page in the browser and, for Claude, sends back the code
// that page shows. No password is ever typed here. The same screens as the Android app's DataAccounts.kt.

struct DAccountsPage: Decodable { var providers: [DAccProvider]; var error: String; var note: String
    /// the hub's own Claude sign-in, when it knows it (an older hub sends none)
    var own: [DAccRow]?
    /// the accounts by person (host settings/accounts_people.rs): drawn instead of `own` and the Claude and Codex lists when the hub sends them
    var people: [DPerson]? }
/// One person: their email and each login of theirs (Claude, Codex, a sync token) with its state and a bar a limit window; `profile` "" has no account page.
struct DPerson: Decodable, Identifiable { var key: String; var title: String; var logins: [DLogin]; var id: String { key } }
struct DLogin: Decodable, Identifiable {
    var provider: String; var title: String; var kind: String; var profile: String; var plan: String; var state: String; var line: String; var tone: String
    var hold: String; var out: Bool; var `default`: Bool; var bars: [DAccBar]; var note: String; var also: [String]; var label: String
    /// whose lines its bars are on the usage charts, with each bar's `window`; an older hub sends neither
    var hist: String?
    var id: String { provider + "/" + kind + "/" + profile }
}
/// A limit window as the hub draws it: `used` 0...100, `text` its words, `tone` ok | warn | bad | dim.
struct DAccBar: Decodable, Hashable { var name: String; var used: Double; var text: String; var tone: String; var window: String? = nil }
struct DAccProvider: Decodable, Identifiable { var provider: String; var title: String; var add: String; var accounts: [DAccRow]; var id: String { provider } }
struct DAccRow: Decodable, Identifiable { var id: String; var provider: String; var label: String; var email: String; var state: String; var line: String; var tone: String; var limits: String; var hold: String
    /// a bar a window, held (`out`), and whether it has a page (`open`); an older hub sends none of them
    var bars: [DAccBar]?; var out: Bool?; var open: Bool?; var hist: String? }
struct DAccReply: Decodable { var account: DAccount }
struct DAccount: Decodable {
    var id: String; var provider: String; var title: String; var label: String; var email: String; var plan: String; var state: String; var line: String; var tone: String
    var message: String; var limits: [String]; var hold: String; var bars: [DAccBar]?; var signin: DSignIn?; var actions: [DAccAction]; var remove: String; var loopback: Bool?
}
struct DSignIn: Decodable { var attempt: String; var state: String; var url: String; var code: String; var paste: Bool; var text: String; var error: String; var busy: Bool; var done: Bool }
struct DAccAction: Decodable, Hashable { var label: String; var action: String; var danger: Bool }

func dTone(_ t: String) -> Color { t == "ok" ? Kit.good : t == "bad" ? Kit.bad : t == "warn" ? Kit.warn : Kit.tertiary }

private func dAccountStatus(_ tone: String, out: Bool = false) -> KitStatus {
    if out || tone == "bad" { return .failed }
    switch tone {
    case "ok": return .done
    case "warn": return .waiting
    default: return .idle
    }
}

/// A page of this screen: an account by id, `start` when an alert's tap opened it to sign in again.
struct DAccountRoute: Hashable { var id: String; var start = false }

struct DataAccountsView: View {
    @Bindable var client: DataClient
    @State private var page: DAccountsPage?
    @State private var errors = AccountErrors()
    private var failure: String { errors.message }
    @State private var adding: DAccProvider?
    @State private var name = ""
    @State private var opened: DAccountRoute?
    @State private var showUsageError = false
    @State private var expandedErrors: Set<String> = []
    @State private var usage = UsageState()
    @Environment(\.dynamicTypeSize) private var typeSize

    private func isUsageError(_ text: String) -> Bool {
        let lower = text.lowercased()
        return lower.contains("failed") || lower.contains("did not report") || lower.contains("exit ") || lower.contains("error") || lower.contains("unavailable")
    }

    private func load() async {
        do { page = try await client.call("accounts.page"); errors.read = "" } catch { errors.read = error.localizedDescription }
    }

    @ViewBuilder private func addGroup(_ providers: [DAccProvider]) -> some View {
        let addable = providers.filter { !$0.add.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if !addable.isEmpty {
            VStack(spacing: 0) {
                ForEach(Array(addable.enumerated()), id: \.element.id) { i, pv in
                    if i > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, 52) }
                    Button {
                        if pv.provider == "google" { Task { await add(pv, "") } } else { name = ""; adding = pv }
                    } label: {
                        HStack(spacing: Kit.Space.medium) {
                            if ProviderMarks.spec(pv.provider) != nil {
                                ProviderMark(provider: pv.provider, size: 18).frame(width: 24, height: 24)
                            } else {
                                Image(systemName: "plus.circle.fill").font(.body).foregroundStyle(Kit.accent).frame(width: 24, height: 24)
                            }
                            Text(Tr.t(pv.add)).font(Kit.TypeRole.row).foregroundStyle(Kit.ink)
                            Spacer(minLength: Kit.Space.small)
                            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
                        }
                        .padding(.horizontal, Kit.Space.gutter)
                        .frame(minHeight: 48)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(KitRowPress())
                    .accessibilityIdentifier("accounts.add." + pv.provider)
                }
            }
            .kitCard(padding: 0)
        }
    }

    @ViewBuilder private func usageErrorRow(_ text: String) -> some View {
        if !text.isEmpty {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                Button { showUsageError.toggle() } label: {
                    HStack(spacing: Kit.Space.small) {
                        Image(systemName: "exclamationmark.triangle.fill").font(.subheadline).foregroundStyle(Kit.warn)
                        Text(Tr.t("Usage unavailable")).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.secondary)
                        Spacer(minLength: Kit.Space.tight)
                        Image(systemName: showUsageError ? "chevron.up" : "chevron.down").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary)
                    }
                    .frame(minHeight: Kit.touch)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                if showUsageError {
                    Text(Tr.t(text)).font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
                }
            }
            .kitCard(padding: Kit.Space.medium)
            .kitAnimation(Kit.Motion.quick, value: showUsageError)
            .kitHaptic(.pick, trigger: showUsageError)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.gutter) {
                if page != nil { UsageChartCard(usage: usage) }
                if page != nil, !failure.isEmpty {
                    HStack(alignment: .top, spacing: Kit.Space.small) {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Kit.bad)
                        Text(Tr.t(failure)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
                    }
                    .kitCard(padding: Kit.Space.medium)
                }
                if let p = page, let people = p.people {
                    ForEach(people) { person($0) }
                    let googleAccounts = p.providers.filter { $0.provider == "google" && !$0.accounts.isEmpty }
                    ForEach(googleAccounts) { pv in
                        VStack(alignment: .leading, spacing: Kit.Space.small) {
                            KitSectionHeader(title: Tr.t(pv.title)).padding(.horizontal, Kit.Space.tight)
                            VStack(spacing: 0) {
                                ForEach(Array(pv.accounts.enumerated()), id: \.element.id) { idx, a in
                                    if idx > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, Kit.Space.gutter) }
                                    Button { opened = DAccountRoute(id: a.id) } label: { row(a) }
                                        .buttonStyle(KitRowPress())
                                        .accessibilityIdentifier("accounts.row." + a.id)
                                }
                            }
                            .kitCard(padding: 0)
                        }
                    }
                    addGroup(p.providers)
                    usageErrorRow(p.error)
                    if !p.note.isEmpty {
                        Text(Tr.t(p.note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true).padding(.horizontal, Kit.Space.tight)
                    }
                } else if let p = page {
                    if let own = p.own, !own.isEmpty {
                        VStack(spacing: 0) {
                            ForEach(Array(own.enumerated()), id: \.element.id) { idx, a in
                                if idx > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, Kit.Space.gutter) }
                                row(a, chevron: false).accessibilityIdentifier("accounts.own")
                            }
                        }
                        .kitCard(padding: 0)
                    }
                    ForEach(p.providers.filter { !$0.accounts.isEmpty || $0.provider != "google" }) { pv in
                        if !pv.accounts.isEmpty {
                            VStack(alignment: .leading, spacing: Kit.Space.small) {
                                HStack(spacing: Kit.Space.small) {
                                    if ProviderMarks.spec(pv.provider) != nil { ProviderMark(provider: pv.provider, size: 15) }
                                    KitSectionHeader(title: Tr.t(pv.title))
                                }
                                .padding(.horizontal, Kit.Space.tight)
                                VStack(spacing: 0) {
                                    ForEach(Array(pv.accounts.enumerated()), id: \.element.id) { idx, a in
                                        if idx > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, Kit.Space.gutter) }
                                        if a.open == false {
                                            row(a, chevron: false).accessibilityIdentifier("accounts.row." + a.id)
                                        } else {
                                            Button { opened = DAccountRoute(id: a.id) } label: { row(a) }
                                                .buttonStyle(KitRowPress())
                                                .accessibilityIdentifier("accounts.row." + a.id)
                                        }
                                    }
                                }
                                .kitCard(padding: 0)
                            }
                        }
                    }
                    addGroup(p.providers)
                    usageErrorRow(p.error)
                    if !p.note.isEmpty {
                        Text(Tr.t(p.note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true).padding(.horizontal, Kit.Space.tight)
                    }
                } else if !failure.isEmpty {
                    HStack(alignment: .top, spacing: Kit.Space.small) {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Kit.bad)
                        Text(Tr.t(failure)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
                    }
                    .kitCard(padding: Kit.Space.gutter)
                } else {
                    DLoading(text: Tr.t("Asking the hub…"))
                }
            }
            .padding(Kit.Space.gutter)
        }
        .background(Kit.ground)
        .dataBar(Tr.t(SettingsSectionId.accounts.pageHeader))
        .refreshable { await load() }
        .task(id: client.conn) { await load() }
        .task(id: [String(describing: client.conn), usage.frame]) { await usage.follow(client) }
        .navigationDestination(item: $opened) { r in DataAccountView(client: client, route: r, moved: { opened = DAccountRoute(id: $0) }).id(r.id) }
        .onChange(of: opened) { _, o in if o == nil { Task { await load() } } }
        .alert(Tr.t(adding.map { $0.add } ?? ""), isPresented: Binding(get: { adding != nil }, set: { if !$0 { adding = nil } })) {
            TextField(Tr.t("Name (Work, Personal)"), text: $name)
            Button(Tr.t("Add and sign in")) {
                guard let pv = adding else { return }
                Task { await add(pv, name) }
            }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
    }

    /// An account added: Google's with its loopback listener up first and its address sent as `redirect` (no listener: none sent, the paste path works as is).
    private func add(_ pv: DAccProvider, _ label: String) async {
        var p: [String: Any] = ["action": "add", "provider": pv.provider, "label": label]
        let google = pv.provider == "google"
        let port = google ? await GoogleLoop.shared.listen() : nil
        if let port { p["redirect"] = GoogleLoopLogic.redirect(port) }
        do {
            let r: DAccReply = try await client.call("account.act", p)
            if port != nil { GoogleLoop.shared.profile = r.account.id }
            opened = DAccountRoute(id: r.account.id)
            errors.action = ""
        } catch { GoogleLoop.shared.stop(); errors.action = error.localizedDescription }
        await load()
    }

    /// A person's card: the email, then each login (what it is, used for new threads, its state or hold, its bars); a login with an account page opens it.
    private func person(_ e: DPerson) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: e.title)
                .font(Kit.TypeRole.title)
                .foregroundStyle(Kit.ink)
                .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.top, Kit.Space.gutter)
                .padding(.bottom, Kit.Space.small)
                .accessibilityIdentifier("accounts.person." + e.key)
            ForEach(Array(e.logins.enumerated()), id: \.element.id) { i, l in
                if i > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, Kit.Space.gutter) }
                if l.profile.isEmpty {
                    login(l, e, chevron: false)
                } else {
                    Button { opened = DAccountRoute(id: l.profile) } label: { login(l, e, chevron: true) }
                        .buttonStyle(KitRowPress())
                        .accessibilityIdentifier("accounts.login." + l.profile)
                }
            }
        }
        .kitCard(padding: 0)
    }

    private func login(_ l: DLogin, _ e: DPerson, chevron: Bool) -> some View {
        let what = [Tr.t(l.title), l.plan, l.kind == "cli" ? Tr.t("CLI login") : "", l.label.caseInsensitiveCompare(e.title) == .orderedSame ? "" : l.label].filter { !$0.isEmpty }.joined(separator: " · ")
        let hasErr = !l.note.isEmpty && isUsageError(l.note)
        let errOpen = expandedErrors.contains(l.id)
        let lineText = Tr.t(l.line)
        let stackStatus = lineText.count > 22 || typeSize.isAccessibilitySize
        return VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .center, spacing: Kit.Space.small) {
                if ProviderMarks.spec(l.provider) != nil { ProviderMark(provider: l.provider, size: 15) }
                Text(verbatim: what).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).lineLimit(typeSize.isAccessibilitySize ? nil : 2).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: Kit.Space.tight)
                if !l.out && !hasErr && !stackStatus && !lineText.isEmpty {
                    KitStatusLabel(status: dAccountStatus(l.tone), word: lineText)
                }
                if chevron {
                    Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
                }
            }
            if !l.out && !hasErr && stackStatus && !lineText.isEmpty {
                KitStatusLabel(status: dAccountStatus(l.tone), word: lineText)
            }
            if l.default {
                Text(Tr.t("Used for new threads"))
                    .font(Kit.TypeRole.meta.weight(.medium))
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Kit.Space.small)
                    .padding(.vertical, 3)
                    .background(Kit.well, in: Capsule())
            }
            if l.out {
                KitStatusLabel(status: .failed, word: "\(Tr.t(l.hold)) · \(Tr.t(l.line))")
            }
            ForEach(l.bars, id: \.self) { bar($0, l.hist) }
            if hasErr {
                Button {
                    if errOpen { expandedErrors.remove(l.id) } else { expandedErrors.insert(l.id) }
                } label: {
                    HStack(spacing: Kit.Space.tight) {
                        Image(systemName: "exclamationmark.triangle.fill").font(.footnote).foregroundStyle(Kit.warn)
                        Text(Tr.t("Usage unavailable")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                        Image(systemName: errOpen ? "chevron.up" : "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary)
                    }
                    .frame(minHeight: Kit.touch)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                if errOpen { Text(verbatim: l.note).dmono(12).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true) }
            } else if !l.note.isEmpty {
                Text(Tr.t(l.note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if !l.also.isEmpty {
                Text(Tr.ios_acct_also(names: l.also.joined(separator: ", "))).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary)
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.medium)
        .frame(maxWidth: .infinity, minHeight: chevron ? Kit.touch : 0, alignment: .leading)
        .contentShape(Rectangle())
    }

    /// A limit window: its line in the usage charts, or a bar filled to its share when the hub draws none.
    private func bar(_ b: DAccBar, _ hist: String?) -> some View {
        var line: (UGroup, USeries)?
        if let hist, !hist.isEmpty, let w = b.window, !w.isEmpty { line = usage.chart?.line("\(hist)/\(w)").flatMap { $0.1.segs.isEmpty ? nil : $0 } }
        return DUsageBar(bar: b, line: line)
    }

    private func row(_ a: DAccRow, chevron: Bool = true) -> some View {
        let rawErr = isUsageError(a.limits) ? a.limits : (isUsageError(a.line) ? a.line : "")
        let errOpen = expandedErrors.contains(a.id)
        let lineText = Tr.t(a.line)
        let stackStatus = lineText.count > 22 || typeSize.isAccessibilitySize
        return VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .center, spacing: Kit.Space.medium) {
                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(verbatim: a.label).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).lineLimit(typeSize.isAccessibilitySize ? nil : 1).fixedSize(horizontal: false, vertical: true)
                    if !a.email.isEmpty { Text(verbatim: a.email).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(typeSize.isAccessibilitySize ? nil : 1).fixedSize(horizontal: false, vertical: true) }
                }
                Spacer(minLength: Kit.Space.small)
                if rawErr.isEmpty && !stackStatus && !lineText.isEmpty {
                    KitStatusLabel(status: dAccountStatus(a.tone, out: a.out == true), word: lineText)
                }
                if chevron {
                    Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
                }
            }
            if rawErr.isEmpty && stackStatus && !lineText.isEmpty {
                KitStatusLabel(status: dAccountStatus(a.tone, out: a.out == true), word: lineText)
            }
            if !rawErr.isEmpty {
                Button {
                    if errOpen { expandedErrors.remove(a.id) } else { expandedErrors.insert(a.id) }
                } label: {
                    HStack(spacing: Kit.Space.tight) {
                        Image(systemName: "exclamationmark.triangle.fill").font(.footnote).foregroundStyle(Kit.warn)
                        Text(Tr.t("Usage unavailable")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                        Image(systemName: errOpen ? "chevron.up" : "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary)
                    }
                    .frame(minHeight: Kit.touch)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            if let bars = a.bars, !bars.isEmpty {
                ForEach(bars, id: \.self) { bar($0, a.hist) }.padding(.top, Kit.Space.hair)
            } else if !a.limits.isEmpty && rawErr.isEmpty {
                Text(Tr.t(a.limits)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(2)
            }
            if errOpen && !rawErr.isEmpty { Text(verbatim: rawErr).dmono(12).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true) }
            if !a.hold.isEmpty {
                KitStatusLabel(status: a.out == true ? .failed : .waiting, word: Tr.t(a.hold))
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.medium)
        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
        .contentShape(Rectangle())
    }
}

struct DataAccountView: View {
    @Bindable var client: DataClient
    let route: DAccountRoute
    /// A signed-in Google account is google:<id>: its own screen replaces google:new.
    var moved: (String) -> Void = { _ in }
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var a: DAccount?
    @State private var errors = AccountErrors()
    private var failure: String { errors.message }
    @State private var code = ""
    @State private var confirmRemove = false
    @State private var started = false

    private func load() async {
        do {
            let r: DAccReply = try await client.call("account.view", ["profile": route.id])
            errors.refreshed(from: a?.state, url: a?.signin?.url, to: r.account.state, url: r.account.signin?.url)
            a = r.account
        } catch { errors.read = error.localizedDescription }
    }

    private func act(_ action: String, _ extra: [String: Any] = [:]) async {
        var p: [String: Any] = ["profile": route.id, "action": action]; for (k, v) in extra { p[k] = v }
        if action == "remove" {
            do { let _: DAccountsPage = try await client.call("account.act", p); GoogleLoop.shared.stop(); dismiss() } catch { errors.action = error.localizedDescription }
            return
        }
        let port = action == "signin" && GoogleLoopLogic.wants(route.id, loopback: a?.loopback == true) ? await GoogleLoop.shared.listen() : nil
        if let port { p["redirect"] = GoogleLoopLogic.redirect(port) }
        do {
            let r: DAccReply = try await client.call("account.act", p); a = r.account; errors = AccountErrors(); if action == "code" { code = "" }
            if port != nil { GoogleLoop.shared.profile = r.account.id.isEmpty ? route.id : r.account.id }
        } catch { if port != nil { GoogleLoop.shared.stop() }; errors.action = error.localizedDescription; await load() }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.gutter) {
                if let a {
                    statusCard(a)
                    if hasLimits(a) { limitsCard(a) }
                    if let s = a.signin { signinCard(s) }
                    if !a.actions.isEmpty { actionsCard(a) }
                    if !failure.isEmpty {
                        HStack(alignment: .top, spacing: Kit.Space.small) {
                            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Kit.bad)
                            Text(Tr.t(failure)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
                        }
                        .kitCard(padding: Kit.Space.medium)
                        .accessibilityIdentifier("account.error")
                    }
                } else if !failure.isEmpty {
                    HStack(alignment: .top, spacing: Kit.Space.small) {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Kit.bad)
                        Text(Tr.t(failure)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
                    }
                    .kitCard(padding: Kit.Space.gutter)
                } else {
                    DLoading(text: Tr.t("Asking the hub…"))
                }
            }
            .padding(Kit.Space.gutter)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(Kit.ground)
        .dataBar(a.map { "\($0.title) · \($0.label)" } ?? Tr.t("Account"))
        .task(id: client.conn) {
            await load()
            // opened from the alert: the sign-in starts at once, unless one is already under way or it works again
            if route.start, !started, let x = a, x.signin?.busy != true, x.state != "connected" { started = true; await act("signin") }
        }
        // Google's sign-in comes back here: the browser opens once with the hub's link; the caught address is sent and the view read again
        .task(id: a?.signin?.url ?? "") { if let u = a?.signin?.url, !u.isEmpty { GoogleLoop.shared.open(u) } }
        .onAppear {
            GoogleLoop.shared.onCatch = { who, address in
                Task {
                    do {
                        let r: DAccReply = try await client.call("account.act", ["profile": who, "provider": "google", "action": "code", "code": address])
                        errors.action = ""
                        if r.account.id.hasPrefix("google:"), r.account.id != route.id { moved(r.account.id); return }
                    } catch { errors.action = error.localizedDescription }
                    await load()
                }
            }
        }
        // a sign-in under way: the hub is asked again until it is over (the only polling here, and only then)
        .task(id: a?.signin?.busy == true || a?.state == "connecting") {
            while a?.signin?.busy == true || a?.state == "connecting" { try? await Task.sleep(for: .seconds(1.5)); if Task.isCancelled { return }; await load() }
        }
        .confirmationDialog(Tr.t(a?.remove ?? ""), isPresented: $confirmRemove, titleVisibility: .visible) {
            Button(Tr.t("Remove"), role: .destructive) { Task { await act("remove") } }
        }
    }

    private func hasLimits(_ a: DAccount) -> Bool {
        !(a.bars ?? []).isEmpty || !a.limits.isEmpty || !a.hold.isEmpty
    }

    private func statusCard(_ a: DAccount) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            KitStatusLabel(status: dAccountStatus(a.tone), word: Tr.t(a.line))
                .accessibilityIdentifier("account.state")
            if !a.email.isEmpty {
                Text(verbatim: a.plan.isEmpty ? a.email : "\(a.email) · \(a.plan)")
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
            }
            if !a.message.isEmpty {
                Text(Tr.t(a.message))
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    private func limitsCard(_ a: DAccount) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if let bars = a.bars, !bars.isEmpty {
                ForEach(a.limits.filter { l in !bars.contains { l.hasPrefix($0.name + "  ") } }, id: \.self) {
                    Text(Tr.t($0)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                }
                ForEach(bars, id: \.self) { DUsageBar(bar: $0) }
            } else {
                ForEach(a.limits, id: \.self) {
                    Text(Tr.t($0)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                }
            }
            if !a.hold.isEmpty {
                KitStatusLabel(status: .waiting, word: Tr.t(a.hold))
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    private func signinCard(_ s: DSignIn) -> some View {
        let fieldShape = RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            Text(Tr.t(s.text))
                .font(Kit.TypeRole.row)
                .foregroundStyle(s.done ? Kit.good : Kit.ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("account.signin.text")
            if !s.url.isEmpty, let u = URL(string: s.url) {
                McpFlow(spacing: Kit.Space.small, align: .leading) {
                    // a device code goes to the clipboard with the press that opens the provider's page, ready to paste there
                    Button(streamed(Tr.t(s.code.isEmpty ? "Open sign-in page" : "Open & copy code"))) {
                        if !s.code.isEmpty { UIPasteboard.general.string = s.code }
                        openURL(u)
                    }
                    .buttonStyle(KitButton(kind: .filled))
                    .accessibilityIdentifier("account.signin.open")
                    DCopyButton(text: s.url, label: Tr.t("Copy link"))
                        .frame(minHeight: Kit.touch)
                        .padding(.horizontal, Kit.Space.small)
                        .background(Kit.well, in: Capsule())
                }
            }
            if !s.code.isEmpty {
                let codeText = StreamerCover(code: true) {
                    Text(verbatim: s.code)
                        .font(.system(size: 28, weight: .bold, design: .monospaced))
                        .foregroundStyle(Kit.ink)
                        .textSelection(.enabled)
                        .accessibilityIdentifier("account.signin.code")
                }
                let copyBtn = DCopyButton(text: s.code, label: Tr.t("Copy code"))
                    .frame(minHeight: Kit.touch)
                    .padding(.horizontal, Kit.Space.small)
                    .background(Kit.card, in: Capsule())
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Kit.Space.medium) {
                        codeText
                        Spacer(minLength: Kit.Space.small)
                        copyBtn
                    }
                    VStack(alignment: .leading, spacing: Kit.Space.small) {
                        codeText
                        copyBtn
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Kit.Space.medium)
                .padding(.vertical, Kit.Space.small)
                .background(Kit.well, in: fieldShape)
            }
            if s.paste {
                TextField(Tr.t("Paste the code here"), text: $code)
                    .dmono(14)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(.horizontal, Kit.Space.medium)
                    .frame(minHeight: Kit.touch)
                    .background(Kit.well, in: fieldShape)
                    .overlay { if contrast == .increased { fieldShape.strokeBorder(Kit.hairline, lineWidth: 1) } }
                    .accessibilityIdentifier("account.signin.field")
                McpFlow(spacing: Kit.Space.small, align: .leading) {
                    Button(Tr.t("Paste")) { code = UIPasteboard.general.string ?? code }
                        .buttonStyle(KitButton(kind: .tinted))
                    Button(Tr.t("Send code")) { Task { await act("code", ["code": code.trimmingCharacters(in: .whitespacesAndNewlines)]) } }
                        .buttonStyle(KitButton(kind: .filled))
                        .disabled(code.trimmingCharacters(in: .whitespaces).isEmpty)
                        .accessibilityIdentifier("account.signin.send")
                }
            }
            if !s.error.isEmpty {
                Text(Tr.t(s.error)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    private func actionsCard(_ a: DAccount) -> some View {
        VStack(spacing: Kit.Space.small) {
            ForEach(a.actions, id: \.self) { b in
                let isPrimary = b.action == "signin" && a.state == "expired" && a.signin == nil
                Button {
                    if b.action == "remove" { confirmRemove = true } else { Task { await act(b.action) } }
                } label: {
                    Text(streamed(Tr.t(b.label))).frame(maxWidth: .infinity)
                }
                .buttonStyle(KitButton(kind: isPrimary ? .filled : .tinted, destructive: b.danger, wide: true))
                .accessibilityIdentifier("account.act." + b.action)
            }
        }
        .kitCard(padding: Kit.Space.medium)
    }
}
