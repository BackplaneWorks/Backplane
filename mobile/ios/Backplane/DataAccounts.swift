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

func dTone(_ t: String) -> Color { t == "ok" ? BackplaneDesign.ok : t == "bad" ? BackplaneDesign.bad : t == "warn" ? BackplaneDesign.warn : BackplaneDesign.faint }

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
                    Button {
                        if pv.provider == "google" { Task { await add(pv, "") } } else { name = ""; adding = pv }
                    } label: {
                        HStack(spacing: 12) {
                            if ProviderMarks.spec(pv.provider) != nil {
                                ProviderMark(provider: pv.provider, size: 16).frame(width: 24, height: 24)
                            } else {
                                Image(systemName: "plus.circle").font(.system(size: 16)).foregroundStyle(BackplaneDesign.accent).frame(width: 24, height: 24)
                            }
                            Text(Tr.t(pv.add)).dui(15).foregroundStyle(BackplaneDesign.text)
                            Spacer(minLength: 6)
                            Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint)
                        }
                        .padding(.horizontal, 12).frame(minHeight: 48).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("accounts.add." + pv.provider)
                    if i < addable.count - 1 { DLine().padding(.leading, 48) }
                }
            }.dbox(radius: DRadius.card)
        }
    }
    @ViewBuilder private func usageErrorRow(_ text: String) -> some View {
        if !text.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Button { showUsageError.toggle() } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "exclamationmark.triangle").font(.system(size: 13)).foregroundStyle(BackplaneDesign.warn)
                        Text(Tr.t("Usage unavailable")).dui(13, weight: .medium).foregroundStyle(BackplaneDesign.dim)
                        Spacer(minLength: 4)
                        Image(systemName: showUsageError ? "chevron.up" : "chevron.down").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint)
                    }.frame(minHeight: 44).contentShape(Rectangle())
                }.buttonStyle(.plain)
                if showUsageError {
                    Text(Tr.t(text)).dui(12).foregroundStyle(BackplaneDesign.bad).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if page != nil { UsageChartCard(usage: usage) }
                if page != nil, !failure.isEmpty { Text(Tr.t(failure)).dui(14).foregroundStyle(BackplaneDesign.bad) }
                if let p = page, let people = p.people {
                    ForEach(people) { person($0) }
                    let googleAccounts = p.providers.filter { $0.provider == "google" && !$0.accounts.isEmpty }
                    ForEach(googleAccounts) { pv in
                        DHeading(text: pv.title)
                        ForEach(pv.accounts) { a in Button { opened = DAccountRoute(id: a.id) } label: { row(a) }.buttonStyle(.plain).accessibilityIdentifier("accounts.row." + a.id) }
                    }
                    addGroup(p.providers)
                    usageErrorRow(p.error)
                    if !p.note.isEmpty { Text(Tr.t(p.note)).dui(13).foregroundStyle(BackplaneDesign.dim) }
                } else if let p = page {
                    if let own = p.own, !own.isEmpty {
                        ForEach(own) { a in row(a, chevron: false).accessibilityIdentifier("accounts.own") }
                        DLine()
                    }
                    ForEach(p.providers.filter { !$0.accounts.isEmpty || $0.provider != "google" }) { pv in
                        if !pv.accounts.isEmpty {
                            HStack(spacing: 6) {
                                if ProviderMarks.spec(pv.provider) != nil { ProviderMark(provider: pv.provider, size: 13) }
                                DHeading(text: pv.title)
                            }
                            ForEach(pv.accounts) { a in
                                if a.open == false { row(a, chevron: false).accessibilityIdentifier("accounts.row." + a.id) }
                                else { Button { opened = DAccountRoute(id: a.id) } label: { row(a) }.buttonStyle(.plain).accessibilityIdentifier("accounts.row." + a.id) }
                            }
                        }
                    }
                    addGroup(p.providers)
                    usageErrorRow(p.error)
                    if !p.note.isEmpty { Text(Tr.t(p.note)).dui(13).foregroundStyle(BackplaneDesign.dim) }
                } else if !failure.isEmpty { Text(Tr.t(failure)).dui(14).foregroundStyle(BackplaneDesign.bad) }
                else { DLoading(text: Tr.t("Asking the hub…")) }
            }.padding(16)
        }
        .background(BackplaneDesign.background)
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
        VStack(alignment: .leading, spacing: 10) {
            Text(e.title).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).accessibilityIdentifier("accounts.person." + e.key)
            ForEach(Array(e.logins.enumerated()), id: \.element.id) { i, l in
                if i > 0 { DLine() }
                if l.profile.isEmpty { login(l, e, chevron: false) }
                else { Button { opened = DAccountRoute(id: l.profile) } label: { login(l, e, chevron: true) }.buttonStyle(.plain).accessibilityIdentifier("accounts.login." + l.profile) }
            }
        }.padding(12).frame(maxWidth: .infinity, alignment: .leading).dbox(radius: DRadius.card)
    }
    private func login(_ l: DLogin, _ e: DPerson, chevron: Bool) -> some View {
        let what = [Tr.t(l.title), l.plan, l.kind == "cli" ? Tr.t("CLI login") : "", l.label.caseInsensitiveCompare(e.title) == .orderedSame ? "" : l.label].filter { !$0.isEmpty }.joined(separator: " · ")
        let hasErr = !l.note.isEmpty && isUsageError(l.note)
        let errOpen = expandedErrors.contains(l.id)
        let lineText = Tr.t(l.line)
        let longLine = lineText.count > 24
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                if ProviderMarks.spec(l.provider) != nil { ProviderMark(provider: l.provider, size: 13) }
                Text(what).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(2)
                Spacer(minLength: 4)
                if !l.out && !hasErr && !longLine && !lineText.isEmpty { Text(lineText).dui(12).foregroundStyle(dTone(l.tone)).lineLimit(1).fixedSize() }
                if chevron { Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint) }
            }
            if !l.out && !hasErr && longLine { Text(lineText).dui(12).foregroundStyle(dTone(l.tone)).fixedSize(horizontal: false, vertical: true) }
            if l.default { Text(Tr.t("Used for new threads")).dui(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).padding(.horizontal, 6).padding(.vertical, 2).background(BackplaneDesign.raised, in: Capsule()) }
            // out: the hold on a line of its own (its end time is the point), the state word beside it
            if l.out { Text("\(Tr.t(l.hold)) · \(Tr.t(l.line))").dui(12).foregroundStyle(BackplaneDesign.bad).fixedSize(horizontal: false, vertical: true) }
            ForEach(l.bars, id: \.self) { bar($0, l.hist) }
            if hasErr {
                Button {
                    if errOpen { expandedErrors.remove(l.id) } else { expandedErrors.insert(l.id) }
                } label: {
                    HStack(spacing: 4) {
                        Text(Tr.t("Usage unavailable")).dui(12).foregroundStyle(BackplaneDesign.faint)
                        Image(systemName: errOpen ? "chevron.up" : "chevron.down").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                    }.frame(minHeight: 36).contentShape(Rectangle())
                }.buttonStyle(.plain)
                if errOpen { Text(l.note).dmono(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true) }
            } else if !l.note.isEmpty {
                Text(Tr.t(l.note)).dui(12).foregroundStyle(BackplaneDesign.faint)
            }
            if !l.also.isEmpty { Text(Tr.ios_acct_also(names: l.also.joined(separator: ", "))).dui(12).foregroundStyle(BackplaneDesign.faint) }
        }.padding(.vertical, 4).frame(minHeight: chevron ? 44 : 0, alignment: .leading).contentShape(Rectangle())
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
        let longLine = lineText.count > 24
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 10) {
                DDot(color: dTone(a.tone), size: 8)
                VStack(alignment: .leading, spacing: 2) {
                    Text(a.label).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                    if !a.email.isEmpty { Text(a.email).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
                }
                Spacer(minLength: 6)
                if rawErr.isEmpty && !longLine && !lineText.isEmpty {
                    Text(lineText).dui(13).foregroundStyle(dTone(a.tone)).lineLimit(1).fixedSize()
                }
                if chevron { Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint) }
            }
            if rawErr.isEmpty && longLine {
                Text(lineText).dui(13).foregroundStyle(dTone(a.tone)).fixedSize(horizontal: false, vertical: true)
            }
            if !rawErr.isEmpty {
                Button {
                    if errOpen { expandedErrors.remove(a.id) } else { expandedErrors.insert(a.id) }
                } label: {
                    HStack(spacing: 4) {
                        Text(Tr.t("Usage unavailable")).dui(13).foregroundStyle(BackplaneDesign.faint)
                        Image(systemName: errOpen ? "chevron.up" : "chevron.down").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                    }.frame(minHeight: 36).contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
            if let bars = a.bars, !bars.isEmpty { ForEach(bars, id: \.self) { bar($0, a.hist) }.padding(.top, 2) }
            else if !a.limits.isEmpty && rawErr.isEmpty { Text(Tr.t(a.limits)).dui(13).foregroundStyle(BackplaneDesign.faint).lineLimit(2) }
            if errOpen && !rawErr.isEmpty { Text(rawErr).dmono(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true) }
            if !a.hold.isEmpty { Text(Tr.t(a.hold)).dui(12).foregroundStyle(a.out == true ? BackplaneDesign.bad : BackplaneDesign.warn) }
        }.padding(12).frame(maxWidth: .infinity, alignment: .leading).dbox(radius: DRadius.card).contentShape(Rectangle())
    }
}

struct DataAccountView: View {
    @Bindable var client: DataClient
    let route: DAccountRoute
    /// A signed-in Google account is google:<id>: its own screen replaces google:new.
    var moved: (String) -> Void = { _ in }
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss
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
            VStack(alignment: .leading, spacing: 12) {
                if let a {
                    HStack(spacing: 8) { DDot(color: dTone(a.tone), size: 8); Text(Tr.t(a.line)).dmono(13, bold: true).foregroundStyle(dTone(a.tone)) }.accessibilityIdentifier("account.state")
                    if !a.email.isEmpty { Text(a.plan.isEmpty ? a.email : "\(a.email) · \(a.plan)").dmono(12).foregroundStyle(BackplaneDesign.dim) }
                    if !a.message.isEmpty { Text(Tr.t(a.message)).dmono(12).foregroundStyle(BackplaneDesign.dim) }
                    // the bars stand for the windows; the lines the hub sends besides them (a sync token's end) stay as words
                    if let bars = a.bars, !bars.isEmpty {
                        ForEach(a.limits.filter { l in !bars.contains { l.hasPrefix($0.name + "  ") } }, id: \.self) { Text(Tr.t($0)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                        ForEach(bars, id: \.self) { DUsageBar(bar: $0) }
                    } else { ForEach(a.limits, id: \.self) { Text(Tr.t($0)).dmono(12).foregroundStyle(BackplaneDesign.faint) } }
                    if !a.hold.isEmpty { Text(Tr.t(a.hold)).dmono(12).foregroundStyle(BackplaneDesign.warn) }
                    if let s = a.signin { DLine(); signin(s) }
                    DLine()
                    ForEach(a.actions, id: \.self) { b in
                        Button { if b.action == "remove" { confirmRemove = true } else { Task { await act(b.action) } } } label: {
                            Text(streamed(Tr.t(b.label))).frame(maxWidth: .infinity)
                        }
                            .buttonStyle(DButton(primary: b.action == "signin" && a.state == "expired", danger: b.danger)).accessibilityIdentifier("account.act." + b.action)
                    }
                    if !failure.isEmpty { Text(Tr.t(failure)).dmono(12).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("account.error") }
                } else if !failure.isEmpty { Text(Tr.t(failure)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
                else { DLoading(text: Tr.t("Asking the hub…")) }
            }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(BackplaneDesign.background)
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
    @ViewBuilder private func signin(_ s: DSignIn) -> some View {
        Text(Tr.t(s.text)).dmono(13).foregroundStyle(s.done ? BackplaneDesign.ok : BackplaneDesign.text).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("account.signin.text")
        if !s.url.isEmpty, let u = URL(string: s.url) {
            McpFlow(spacing: 8, align: .leading) {
                // a device code goes to the clipboard with the press that opens the provider's page, ready to paste there
                Button(streamed(Tr.t(s.code.isEmpty ? "Open sign-in page" : "Open & copy code"))) { if !s.code.isEmpty { UIPasteboard.general.string = s.code }; openURL(u) }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("account.signin.open")
                DCopyButton(text: s.url, label: Tr.t("Copy link")).frame(minHeight: 44).dbox()
            }
        }
        if !s.code.isEmpty {
            StreamerCover(code: true) { Text(verbatim: s.code).font(.system(size: 28, weight: .bold, design: .monospaced)).foregroundStyle(BackplaneDesign.text).textSelection(.enabled).accessibilityIdentifier("account.signin.code") }
            DCopyButton(text: s.code, label: Tr.t("Copy code")).frame(minHeight: 44).dbox()
        }
        if s.paste {
            TextField(Tr.t("Paste the code here"), text: $code).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                .padding(.horizontal, 10).frame(minHeight: 44).dbox().accessibilityIdentifier("account.signin.field")
            McpFlow(spacing: 8, align: .leading) {
                Button(Tr.t("Paste")) { code = UIPasteboard.general.string ?? code }.buttonStyle(DButton())
                Button(Tr.t("Send code")) { Task { await act("code", ["code": code.trimmingCharacters(in: .whitespacesAndNewlines)]) } }
                    .buttonStyle(DButton(primary: true)).disabled(code.trimmingCharacters(in: .whitespaces).isEmpty).accessibilityIdentifier("account.signin.send")
            }
        }
        if !s.error.isEmpty { Text(Tr.t(s.error)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
    }
}
