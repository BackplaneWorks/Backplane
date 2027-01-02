import SwiftUI

// Backplane Enterprise on the phone's screens: the sign-in form (in the browser, or with an account token), the signed-in account, and its Cloud Hubs
// with Wake and Connect. Drawn in Settings → Hubs, in Settings → Notifications (the account only: it is also where this phone's alerts register) and
// as a sheet from the pairing screen, so a phone with no hub yet can start from its account.
struct EnterpriseAccountView: View {
    @Bindable var client: DataClient
    /// Whether the Cloud Hubs are listed under the account.
    var showHubs = true
    /// Called once a Cloud Hub was connected to (the pairing screen's sheet closes).
    var connected: (() -> Void)? = nil
    private let ep = EnterprisePush.shared
    @State private var url = EnterpriseLogic.defaultServer
    @State private var org = ""
    @State private var token = ""
    @State private var tokenShown = false
    @State private var err = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            DHeading(text: Tr.k("mobile.enterprise.title"))
            if ep.signedIn { account } else { form }
            let shown = err.isEmpty ? ep.lastError : err
            if !shown.isEmpty { Text(shown).dmono(11).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("enterprise.error") }
            if ep.signedIn, showHubs { EnterpriseHubsView(client: client, connected: connected) }
        }
        .padding(.top, 8)
        .onAppear { if !ep.org.isEmpty, org.isEmpty { org = ep.org } }
    }

    private var urlEmpty: Bool { url.trimmingCharacters(in: .whitespaces).isEmpty }
    private var orgEmpty: Bool { org.trimmingCharacters(in: .whitespaces).isEmpty }

    @ViewBuilder private var form: some View {
        if showHubs { Text(Tr.k("mobile.enterprise.blurb")).dui(13).foregroundStyle(BackplaneDesign.dim) }
        TextField(Tr.k("mobile.enterprise.server"), text: $url, prompt: Text(verbatim: streamed(EnterpriseLogic.defaultServer))).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
            .padding(.horizontal, 10).frame(minHeight: 44).dbox().accessibilityIdentifier("enterprise.url")
        TextField(Tr.k("mobile.enterprise.org"), text: $org).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
            .padding(.horizontal, 10).frame(minHeight: 44).dbox().accessibilityIdentifier("enterprise.org")
        if ep.busy {
            HStack(spacing: 8) { ProgressView(); Text(Tr.k("mobile.enterprise.signing")).dui(13).foregroundStyle(BackplaneDesign.dim) }.accessibilityIdentifier("enterprise.signing")
        } else if orgEmpty {
            Text(Tr.k("mobile.enterprise.org.hint")).dui(12).foregroundStyle(BackplaneDesign.faint)
            Button { browser("google") } label: { Text(Tr.k("mobile.enterprise.google")).frame(maxWidth: .infinity) }
                .buttonStyle(DButton(primary: true)).disabled(urlEmpty).accessibilityIdentifier("enterprise.signin.google")
            Button { browser("github") } label: { Text(Tr.k("mobile.enterprise.github")).frame(maxWidth: .infinity) }
                .buttonStyle(DButton()).disabled(urlEmpty).accessibilityIdentifier("enterprise.signin.github")
        } else {
            Button { browser("") } label: { Text(Tr.k("mobile.enterprise.sso")).frame(maxWidth: .infinity) }
                .buttonStyle(DButton(primary: true)).disabled(urlEmpty).accessibilityIdentifier("enterprise.signin.sso")
        }
        Button { tokenShown.toggle() } label: {
            Text(streamed(Tr.k(tokenShown ? "mobile.enterprise.token.hide" : "mobile.enterprise.token.use")))
                .dui(13).foregroundStyle(BackplaneDesign.accent)
                .frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityIdentifier("enterprise.token.toggle")
        if tokenShown {
            SecureField(Tr.t("Enter your account token"), text: $token, prompt: Text(verbatim: "bpe_u_…")).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                .padding(.horizontal, 10).frame(minHeight: 44).dbox().accessibilityIdentifier("enterprise.token")
            Button(Tr.k("mobile.enterprise.token.signin")) { withToken() }.buttonStyle(DButton())
                .disabled(ep.busy || urlEmpty || token.trimmingCharacters(in: .whitespaces).isEmpty)
                .accessibilityIdentifier("enterprise.signin.token")
        }
    }

    @ViewBuilder private var account: some View {
        VStack(alignment: .leading, spacing: 4) {
            if !ep.accountEmail.isEmpty { Text(ep.accountEmail).dmono(13).foregroundStyle(BackplaneDesign.text).accessibilityIdentifier("enterprise.email") }
            if !ep.org.isEmpty { Text(ep.org).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail).accessibilityIdentifier("enterprise.account.org") }
            Text(ep.baseURL).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.middle).accessibilityIdentifier("enterprise.server")
            if ep.expired { Text(Tr.k("mobile.enterprise.expired")).dmono(11).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("enterprise.expired") }
            else if !ep.lastStatus.isEmpty { Text(ep.lastStatus).dmono(11).foregroundStyle(BackplaneDesign.faint).accessibilityIdentifier("enterprise.status") }
            if !showHubs { Text(Tr.k("mobile.enterprise.push.note")).dui(12).foregroundStyle(BackplaneDesign.faint) }
        }
        HStack(spacing: 6) {
            if ep.expired {
                Button(Tr.k("mobile.enterprise.signin")) { again() }.buttonStyle(DButton(primary: true)).disabled(ep.busy).accessibilityIdentifier("enterprise.signin.again")
            }
            Button(Tr.k("mobile.enterprise.signout")) { Task { err = ""; client.forgetCloudHubs(); await ep.signOut(apnsToken: client.apnsToken) } }.buttonStyle(DButton())
                .disabled(ep.busy).accessibilityIdentifier("enterprise.signout")
        }
    }

    private func browser(_ provider: String) {
        Task { await finish(await ep.signInWithBrowser(urlString: url, org: org, provider: provider)) }
    }
    private func withToken() {
        Task { await finish(await ep.signIn(urlString: url, token: token, org: org)) }
    }
    /// The same account again, after its sign-in expired: the org it was made with, else Google.
    private func again() {
        Task { await finish(await ep.signInWithBrowser(urlString: ep.baseURL, org: ep.org, provider: ep.org.isEmpty ? "google" : "")) }
    }
    /// After either way in: this phone's alerts register with the account, its Cloud Hubs load, and links made with an older token take the new one.
    private func finish(_ problem: String?) async {
        err = problem ?? ""
        guard problem == nil else { return }
        token = ""; tokenShown = false
        client.refreshCloudLinks()
        await ep.refreshHubs()
        if client.apnsToken != nil { await client.registerEnterprise() } else { await client.enablePush(ask: true) }
    }
}

/// The account's Cloud Hubs: each with what it is doing, Wake when it is stopped and Connect once it is online.
struct EnterpriseHubsView: View {
    @Bindable var client: DataClient
    var connected: (() -> Void)? = nil
    private let ep = EnterprisePush.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                DHeading(text: Tr.k("mobile.enterprise.hubs"))
                Spacer()
                Button(Tr.k("mobile.enterprise.refresh")) { Task { await ep.refreshHubs() } }.buttonStyle(DButton()).accessibilityIdentifier("enterprise.hubs.refresh")
            }
            if !ep.hubsLoaded, ep.hubsError.isEmpty { ProgressView().accessibilityIdentifier("enterprise.hubs.loading") }
            else if ep.hubs.isEmpty, ep.hubsError.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(Tr.k("mobile.enterprise.hubs.none")).dui(13).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("enterprise.hubs.none")
                    if ep.mayCreate {
                        Button(ep.creating ? Tr.k("cloud.onboard.creating") : Tr.k("cloud.onboard.create")) {
                            Task { await ep.createHub() }
                        }
                        .buttonStyle(DButton(primary: true))
                        .disabled(ep.creating)
                        .accessibilityIdentifier("enterprise.hubs.create")
                    } else {
                        Text(Tr.k("cloud.onboard.err.admin")).dui(12).foregroundStyle(BackplaneDesign.faint).accessibilityIdentifier("enterprise.hubs.adminonly")
                    }
                }
            }
            ForEach(ep.hubs) { h in row(h) }
            if !ep.hubsError.isEmpty { Text(ep.hubsError).dmono(11).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("enterprise.hubs.error") }
        }
        .padding(.top, 6)
        .task(id: ep.baseURL) { await ep.refreshHubs() }
        .onChange(of: ep.hubs) { _, newHubs in
            guard let target = ep.autoConnectHubId else { return }
            if let ready = newHubs.first(where: { $0.id == target && EnterpriseLogic.canConnect($0) }) {
                ep.autoConnectHubId = nil
                client.connectCloud(ready.id)
                connected?()
            }
        }
    }

    @ViewBuilder private func row(_ h: EnterpriseLogic.CloudHub) -> some View {
        let status = EnterpriseLogic.status(h)
        let inUse = client.usingKey.hasSuffix("~" + h.id)
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(h.name).dmono(13).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                HStack(spacing: 6) {
                    Text(words(status)).dmono(11)
                        .foregroundStyle(status == .online ? BackplaneDesign.ok : BackplaneDesign.dim).accessibilityIdentifier("enterprise.hub.state.\(h.id)")
                    if !h.region.isEmpty { Text(h.region).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                }
            }
            Spacer()
            if inUse { Text(Tr.k("mobile.enterprise.hub.inuse")).dmono(11).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("enterprise.hub.inuse.\(h.id)") }
            else if EnterpriseLogic.canConnect(h) {
                Button(Tr.k("mobile.enterprise.hub.connect")) { client.connectCloud(h.id); connected?() }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("enterprise.hub.connect.\(h.id)")
            } else if ep.waking.contains(h.id) || status == .starting { ProgressView().accessibilityIdentifier("enterprise.hub.waking.\(h.id)") }
            else if EnterpriseLogic.canWake(h) {
                Button(Tr.k("cloud.onboard.wake.open")) { Task { await ep.wakeAndOpen(h.id) } }.buttonStyle(DButton()).accessibilityIdentifier("enterprise.hub.wake.\(h.id)")
            }
        }
        .accessibilityElement(children: .contain)
    }
}

private func words(_ s: EnterpriseLogic.Status) -> String {
    switch s {
    case .online: Tr.k("mobile.enterprise.hub.online")
    case .starting: Tr.k("mobile.enterprise.hub.starting")
    case .stopping: Tr.k("mobile.enterprise.hub.stopping")
    case .stopped: Tr.k("cloud.onboard.sleeping")
    }
}

/// The account as a sheet, from the pairing screen: sign in, pick a Cloud Hub, and the sheet closes on Connect.
struct EnterpriseSheet: View {
    @Bindable var client: DataClient
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            ScrollView { EnterpriseAccountView(client: client, connected: { dismiss() }).padding(16) }
                .background(BackplaneDesign.view)
                .navigationTitle(Tr.k("mobile.enterprise.title")).navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button(Tr.k("common.cancel")) { dismiss() }.accessibilityIdentifier("enterprise.close") } }
        }
    }
}
