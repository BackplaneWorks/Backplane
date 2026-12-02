import SwiftUI
import UIKit

struct PairActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .dui(16, weight: .semibold)
            .frame(maxWidth: .infinity, minHeight: 48)
            .foregroundStyle(enabled ? BackplaneDesign.onAccent : BackplaneDesign.faint)
            .background(enabled ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(enabled ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
            .opacity(configuration.isPressed ? 0.7 : 1)
            .contentShape(RoundedRectangle(cornerRadius: DRadius.control))
    }
}

struct PairView: View {
    @State var link: String
    let done: (String) -> Void
    var status: String = ""
    var repair = false
    var adding = false
    var onDemo: (() -> Void)? = nil
    /// Opens the Backplane Enterprise account (sign in, Cloud Hubs): another way to a hub than a pairing link.
    var onEnterprise: (() -> Void)? = nil
    @State private var code = ""
    @State private var hubAddress = ""
    @State private var scanning = false
    @State private var invalid = false
    @FocusState private var linkFocused: Bool
    @FocusState private var codeFocused: Bool

    init(link: String, status: String = "", repair: Bool = false, adding: Bool = false, onDemo: (() -> Void)? = nil, onEnterprise: (() -> Void)? = nil, done: @escaping (String) -> Void) {
        self._link = State(initialValue: link);self.status = status;self.repair = repair;self.adding = adding;self.onDemo = onDemo;self.onEnterprise = onEnterprise;self.done = done
    }

    private var canConnectLink: Bool { Pairing.key(link) != nil }
    private var canConnectCode: Bool { Pairing.codeLink(address: hubAddress, code: code) != nil }
    private var canConnect: Bool { canConnectLink || canConnectCode }

    private func connect(_ text: String) {
        guard Pairing.key(text) != nil else { invalid = true; return }
        invalid = false
        link = ""
        done(text)
    }

    /// Connect with code, from its button and from the code field's Go key.
    private func connectCode() {
        guard let value = Pairing.codeLink(address: hubAddress, code: code) else { invalid = true; return }
        connect(value)
    }

    private func connectAny() {
        if canConnectLink { connect(link) }
        else if canConnectCode { connectCode() }
        else { invalid = true }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                VStack(alignment: .leading, spacing: 10) {
                    BrandMark(size: 48)
                    Text(verbatim: "BACKPLANE")
                        .font(.mono(.caption, weight: .bold))
                        .tracking(2).foregroundStyle(BackplaneDesign.accent)
                    Text(Tr.t(repair ? "Re-pair this device" : adding ? "Add a hub" : "Connect to your Backplane hub")).font(.largeTitle.weight(.bold))
                    Text(Tr.t("On your paired computer, open Settings → Devices → Add a device.")).dui(15).foregroundStyle(BackplaneDesign.dim)
                    if !status.isEmpty { Text(Tr.t(status)).dui(14).foregroundStyle(PhaseColor.warn).accessibilityIdentifier("pair.status") }
                }
                Button { scanning = true } label: {
                    Label(Tr.k("native.pair.scan"), systemImage: "qrcode.viewfinder")
                }
                .buttonStyle(PairActionStyle())
                .accessibilityIdentifier("pair.scan")

                if let onEnterprise {
                    Button(action: onEnterprise) {
                        Label(Tr.k("mobile.enterprise.signin"), systemImage: "cloud")
                            .dui(15, weight: .semibold)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .foregroundStyle(BackplaneDesign.text)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("pair.enterprise")
                }

                if let onDemo, !adding {
                    Button(action: onDemo) {
                        Label(Tr.k("native.demo.try"), systemImage: "cpu")
                            .dui(15, weight: .semibold)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .foregroundStyle(BackplaneDesign.text)
                            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("pair.demo")
                }

                VStack(alignment: .leading, spacing: 8) {
                    Text(Tr.t("Enter link or code")).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                    HStack(spacing: 8) {
                        TextField(Tr.t("Enter link or code"), text: $link, prompt: Text(verbatim: "http://host:3787/pair#invite=…"))
                            .dui(15)
                            .focused($linkFocused)
                            .privacySensitive()
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .submitLabel(.go)
                            .onSubmit { connect(link) }
                            .accessibilityIdentifier("pair.address")
                        Button(Tr.t("Paste")) {
                            if let s = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty {
                                link = s; invalid = false
                            }
                        }
                        .dui(14, weight: .semibold)
                        .foregroundStyle(BackplaneDesign.accent)
                        .padding(.horizontal, 10).frame(minHeight: 34)
                        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                        .accessibilityIdentifier("pair.paste")
                    }
                    .padding(.leading, 12).padding(.trailing, 6).frame(minHeight: 48)
                    .dbox(invalid ? PhaseColor.bad : BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                    if invalid {
                        Text(Tr.t("Enter a valid hub address or pairing link."))
                            .dui(13).foregroundStyle(PhaseColor.bad)
                            .accessibilityIdentifier("pair.address.error")
                    }
                }

                if !linkFocused {
                    DisclosureGroup {
                        VStack(alignment: .leading, spacing: 10) {
                            TextField(Tr.t("Hub address"), text: $hubAddress).dui(15)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                                .submitLabel(.next).onSubmit { codeFocused = true }
                                .padding(.horizontal, 12).frame(minHeight: 44)
                                .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                            TextField(Tr.t("8-character code"), text: $code).dmono(15)
                                .textInputAutocapitalization(.characters).autocorrectionDisabled().privacySensitive()
                                .focused($codeFocused).submitLabel(.go).onSubmit { connectCode() }
                                .padding(.horizontal, 12).frame(minHeight: 44)
                                .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.control)
                        }.padding(.top, 10)
                    } label: {
                        Text(Tr.t("Type a short code")).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    }
                }
            }
            .frame(maxWidth: 520, alignment: .leading)
            .padding(24)
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom) {
            VStack(spacing: 0) {
                DLine()
                Button(Tr.k("native.pair.connect")) { connectAny() }
                    .buttonStyle(PairActionStyle())
                    .disabled(!canConnect)
                    .accessibilityIdentifier("pair.connect")
                    .padding(.horizontal, 24).padding(.vertical, 12)
                    .frame(maxWidth: 568)
            }
            .frame(maxWidth: .infinity)
            .background(BackplaneDesign.background)
        }
        .background(BackplaneDesign.background)
        .navigationBarTitleDisplayMode(.inline)
        .fullScreenCover(isPresented: $scanning) { ScanView { connect($0) } }
    }
}

