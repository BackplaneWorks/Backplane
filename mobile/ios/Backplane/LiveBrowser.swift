import SwiftUI

private struct BrowserWatch: Decodable {
    let sub: Int
    let owner: String?
    let tabs, drive: String
}

private struct BrowserTabs: Decodable {
    struct Tab: Decodable { let url: String; let title: String?; let active: Bool }
    let tabs: [Tab]
}

// Each visible thread watches metadata only. The full browser also leases frames.
// One outstanding GET and one buffered wakeup prevent out-of-order paints over a slow link.
@MainActor @Observable
final class BrowserPane {
    var owner = ""
    var drive = ""
    var url = ""
    var title = ""
    var ready = false
    var frame: UIImage?
    var unavailable = false
    var error = ""
    var switching = false
    /// The person may work on the page. Their first input takes it over; while a task is being taught it is not this phone's.
    var open: Bool { ready && !switching && drive != "teach" }
    var driving: Bool { ready && drive == "takeover" }
    @ObservationIgnored private var claim = BrowserClaim()
    @ObservationIgnored private var frames: AsyncStream<Void>.Continuation?
    @ObservationIgnored private var token = UUID()
    @ObservationIgnored private var queue: [(String, [String: Any])] = []
    @ObservationIgnored private var sending = false

    func refresh() { frames?.yield(()) }

    private func tabs(_ raw: String) {
        let active = (try? JSONDecoder().decode(BrowserTabs.self, from: Data(raw.utf8)))?.tabs.first { $0.active }
        url = active?.url ?? ""
        title = active?.title ?? ""
    }

    func receive(_ info: [String: Any]) {
        if let raw = info["browser.tabs." + owner] as? String { tabs(raw) }
        if let mode = info["drive." + owner] as? String { drive = mode }
    }

    func watch(_ client: DataClient, thread: String, show: Bool) async {
        let key = UUID(), generation = client.browserGeneration
        token = key
        ready = false; frame = nil; drive = ""; unavailable = false; error = ""
        queue.removeAll(); sending = false; switching = false; claim.settled()
        guard client.conn == .online else { return }
        var sub = 0
        defer {
            client.browserPanes[key] = nil
            if token == key { ready = false; frames = nil }
            if sub != 0 {
                Task { @MainActor in
                    if generation == client.browserGeneration, client.conn == .online {
                        _ = try? await client.call("unsubscribe", ["sub": sub], as: DEmpty.self)
                    }
                }
            }
        }
        owner = thread
        if client.has("browserTabs") {
            while !Task.isCancelled, token == key, generation == client.browserGeneration {
                if let r: BrowserWatch = try? await client.call("subscribe", ["topic": "browser", "thread": thread]) {
                    sub = r.sub
                    guard !Task.isCancelled, token == key, generation == client.browserGeneration else { return }
                    owner = r.owner ?? thread; drive = r.drive; tabs(r.tabs)
                    break
                }
                unavailable = true
                try? await Task.sleep(for: .seconds(2))
            }
        }
        guard !Task.isCancelled, token == key, generation == client.browserGeneration else { return }
        client.browserPanes[key] = self
        ready = true; unavailable = false
        let (events, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        if show { frames = signal; refresh() }
        // The lease expires after 2.5 s. A heartbeat also recovers a missed shot or a helper restart.
        let beat = Task {
            while show && !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(1400))
                signal.yield(())
            }
        }
        defer { beat.cancel(); signal.finish() }
        for await _ in events {
            guard let link = client.link, let auth = Pairing.token(link),
                  let address = Pairing.http(link, path: "/bots/\(owner)/screen.jpg", token: false) else { break }
            var request = URLRequest(url: address, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 6)
            request.setValue("Bearer " + auth, forHTTPHeaderField: "Authorization")
            let image = await Self.load(request)
            guard !Task.isCancelled, token == key, generation == client.browserGeneration else { return }
            unavailable = image == nil
            if let image { frame = image }
        }
    }

    nonisolated private static func load(_ request: URLRequest) async -> UIImage? {
        guard let (data, response) = try? await URLSession.shared.data(for: request),
              (response as? HTTPURLResponse)?.statusCode == 200, let image = UIImage(data: data) else { return nil }
        return await image.byPreparingForDisplay() ?? image
    }

    func send(_ client: DataClient, _ thread: String, _ op: String, _ args: [String: Any] = [:]) {
        guard open, client.conn == .online else { return }
        let generation = client.browserGeneration, key = token
        switch op {
        case "answer": switching = true
        case "viewport": guard driving else { return } // the page's size is not input
        default: if claim.due(driving: driving, now: Int(ProcessInfo.processInfo.systemUptime * 1000)) { queue.append(("takeover", [:])) }
        }
        // Fold only consecutive motion. Taps, text and control transitions are ordering barriers.
        if op == "scroll", let last = queue.last, last.0 == op {
            var combined = args
            for axis in ["dx", "dy"] { combined[axis] = (last.1[axis] as? CGFloat ?? 0) + (args[axis] as? CGFloat ?? 0) }
            queue.removeLast(); queue.append((op, combined))
        } else {
            if op == "mouse", args["type"] as? String == "move", queue.last?.1["type"] as? String == "move" { queue.removeLast() }
            queue.append((op, args))
        }
        guard !sending else { return }
        sending = true; error = ""
        Task {
            defer { if token == key { sending = false; switching = false } }
            while !queue.isEmpty, token == key, generation == client.browserGeneration, client.conn == .online {
                let (action, fields) = queue.removeFirst()
                do {
                    if action == "answer" {
                        var answer = fields
                        answer["thread"] = thread
                        _ = try await client.call("ask.answer", answer, as: DEmpty.self)
                        continue
                    }
                    try await client.browser(thread, action, fields)
                    guard token == key else { return }
                    if action == "takeover" { claim.settled(); if drive != "teach" { drive = "takeover" } }
                } catch {
                    if token == key { self.error = error.localizedDescription; queue.removeAll(); claim.settled() }
                    return
                }
            }
        }
    }
}

struct BrowserEntry: View {
    let client: DataClient
    let thread: DThread
    @State private var page = BrowserPane()
    @State private var opened = false
    @Environment(\.dynamicTypeSize) private var typeSize
    var body: some View {
        let ask = client.entries[thread.id]?.last { $0.ask?.kind == "browser" && $0.ask?.isOpen == true }?.ask
        VStack(spacing: 0) {
            if ask != nil || !page.drive.isEmpty || !page.url.isEmpty {
                Button { opened = true } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "globe")
                        Text(Tr.t("Browser")).dui(14, weight: .semibold)
                        // no scroll view in here: it would take the taps of the row
                        Text(ask != nil ? Tr.k("state.needsyou") : page.driving ? Tr.t("You have the browser") : streamed(page.title.isEmpty ? page.url : page.title))
                            .foregroundStyle(.secondary).multilineTextAlignment(.leading).lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(.caption.bold())
                    }.padding(.horizontal, 16).frame(minHeight: 44).background(BackplaneDesign.accent.opacity(0.09))
                }.accessibilityIdentifier("data.browser.open")
            }
        }
        .task(id: client.conn) { await page.watch(client, thread: thread.id, show: false) }
        .fullScreenCover(isPresented: $opened) {
            DataBrowserTab(client: client, thread: thread, close: { opened = false })
        }
    }
}

struct DataBrowserTab: View {
    let client: DataClient
    let thread: DThread
    var close: (() -> Void)? = nil
    @State private var page = BrowserPane()
    @State private var address = ""
    @State private var typing = false
    @State private var retry = 0
    @FocusState private var editing: Bool
    @Environment(\.scenePhase) private var scene
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var review = false
    private var control: Bool { page.open && client.conn == .online }
    private var ask: DAsk? { client.entries[thread.id]?.last { $0.ask?.isOpen == true && $0.ask?.kind == "browser" }?.ask }
    private func send(_ op: String, _ args: [String: Any] = [:]) { page.send(client, thread.id, op, args) }
    private func press(_ key: String) { send("press", ["key": key]) }

    var body: some View {
        GeometryReader { bounds in
            // Keep one address field mounted across resizing and keyboard changes.
            let inline = bounds.size.width >= 600 && control && !typing && !typeSize.isAccessibilitySize
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    header
                    if inline { controls.fixedSize(horizontal: true, vertical: false) }
                }
                if ask != nil || !page.error.isEmpty {
                    ViewThatFits(in: .vertical) {
                        notices.fixedSize(horizontal: false, vertical: true)
                        ScrollView { notices }
                    }.frame(maxHeight: bounds.size.height * 0.2)
                }
                GeometryReader { geo in
                    ZStack {
                        BackplaneDesign.view
                        if let frame = page.frame, !page.unavailable {
                            BrowserSurface(frame: frame, enabled: control, send: send)
                        } else if client.conn != .online || page.unavailable {
                            VStack(spacing: 12) {
                                Image(systemName: "wifi.exclamationmark").font(.title)
                                Text(Tr.k(client.conn == .online ? "web.browser.unavailable" : "web.browser.interrupted")).multilineTextAlignment(.center)
                                if client.conn == .online { Button { retry += 1 } label: { Text(Tr.t("Retry")).frame(minWidth: 44, minHeight: 44) } }
                            }.foregroundStyle(.secondary).padding()
                        } else { ProgressView(Tr.k("web.browser.loading")) }
                    // The hub gives the page its own size back with the hand-back: each takeover fits it to this phone again.
                    }.task(id: "\(control && page.driving)-\(geo.size)") {
                        guard control, page.driving, geo.size.width >= 64, geo.size.height >= 64 else { return }
                        try? await Task.sleep(for: .milliseconds(180))
                        if !Task.isCancelled { send("viewport", ["width": Int(geo.size.width), "height": Int(geo.size.height), "mobile": true]) }
                    }
                }
                if !inline { controls }
            }
        }
        .background(Kit.card)
        .task(id: "\(thread.id)|\(client.usingKey)|\(client.conn)|\(scene == .background)|\(retry)") {
            if scene != .background { await page.watch(client, thread: thread.id, show: true) }
        }
        .alert(Tr.t("Browser"), isPresented: $review, presenting: ask) { question in
            ForEach(question.options) { choice in
                Button(pauseLabel(choice)) { send("answer", ["ask": question.id, "answer": choice.id]) }
            }
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { question in Text(streamed(question.question)) }
        .onChange(of: ask?.id) { _, _ in review = false }
        .onChange(of: page.url) { _, value in if !editing { address = value } }
        .onChange(of: control) { _, enabled in if !enabled { typing = false; editing = false; review = false } }
        .onChange(of: editing) { _, active in if active { typing = false } else { address = page.url } }
    }

    private var notices: some View {
        VStack(spacing: 4) {
            if let ask {
                Label(streamed(ask.question), systemImage: "person.crop.circle.badge.clock")
                    .font(.footnote)
            }
            if !page.error.isEmpty {
                Text(Tr.t(page.error)).font(.caption).foregroundStyle(Kit.bad)
            }
        }.padding(.horizontal, 12).padding(.bottom, 6)
    }

    private var header: some View {
        HStack(spacing: 8) {
            if let close { icon("xmark", "Close", "close", close) }
            if control && !client.streamer {
                TextField(Tr.t("Address"), text: $address)
                    .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.go)
                    .focused($editing).onSubmit(navigate).accessibilityIdentifier("data.browser.url")
                    .font(.subheadline).padding(.horizontal, 12).frame(minHeight: 44)
                    .background(Kit.well, in: Capsule())
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    Text(streamed(page.url.isEmpty ? Tr.t("Browser") : page.url))
                        .font(.subheadline).textSelection(.enabled)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 12).frame(minHeight: Kit.touch).background(Kit.well, in: Capsule())
            }
            if editing {
                Button(action: navigate) { Text(Tr.t("Go")).frame(minWidth: 44, minHeight: 44) }.accessibilityIdentifier("data.browser.go")
            } else if page.drive == "teach" {
                Text(Tr.t("Recording")).font(.caption)
            } else if ask != nil {
                Button {
                    typing = false; review = true
                } label: {
                    Text(Tr.k("teach.choice.continue"))
                        .font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
                }
                .buttonStyle(.plain).foregroundStyle(Kit.accent)
                .disabled(!control)
                .accessibilityIdentifier("data.browser.answer")
            } else if page.ready {
                Text(Tr.k(page.driving ? "secret.you" : "model.col.agent")).font(.footnote).foregroundStyle(.secondary)
                    .padding(.horizontal, 6).accessibilityIdentifier("data.browser.driver")
            }
        }.padding(.horizontal, 8).frame(minHeight: 48)
    }

    private func pauseLabel(_ choice: DOption) -> String {
        switch choice.id {
        case "continue": Tr.k("teach.choice.continue")
        case "confirm": Tr.k("teach.choice.confirm")
        case "skip": Tr.k("teach.choice.skip")
        case "stop": Tr.k("teach.choice.stop")
        default: streamed(choice.label)
        }
    }

    private func navigate() {
        guard !address.trimmingCharacters(in: .whitespaces).isEmpty else { return }
        send("navigate", ["url": pageUrl(address)]); editing = false
    }

    private func icon(_ symbol: String, _ label: String, _ id: String, _ action: @escaping () -> Void) -> some View {
        KitIconButton(symbol: symbol, label: Tr.t(label), tint: Kit.accent, action: action)
            .accessibilityIdentifier("data.browser." + id)
    }

    private func keyName(_ key: String) -> String {
        switch key {
        case "Tab": Tr.k("native.key.tab")
        case "ArrowLeft": Tr.k("native.key.left")
        case "ArrowRight": Tr.k("native.key.right")
        case "ArrowUp": Tr.k("native.key.up")
        case "ArrowDown": Tr.k("native.key.down")
        case "Backspace": Tr.t("Delete")
        case "Enter": Tr.k("native.key.enter")
        default: key
        }
    }

    @ViewBuilder private var controls: some View {
        if typing {
            HStack(spacing: 0) {
                BrowserKeys(send: { send("type", ["text": $0]) }, press: press).frame(width: 44, height: 44)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 0) {
                        ForEach(BrowserInput.keyButtons.indices, id: \.self) { i in
                            let b = BrowserInput.keyButtons[i]
                            Button { press(b.1) } label: {
                                Text(b.0).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                            }
                            .accessibilityLabel(keyName(b.1)).accessibilityIdentifier("data.browser.key." + b.1)
                        }
                    }
                }
                icon("keyboard.chevron.compact.down", "Done", "hide") { typing = false }
            }.padding(.horizontal, 6)
        } else if control {
            HStack(spacing: 2) {
                icon("chevron.left", "Back", "back") { send("toolbar", ["command": "back"]) }
                icon("chevron.right", "Forward", "forward") { send("toolbar", ["command": "forward"]) }
                icon("arrow.clockwise", "Reload", "reload") { send("toolbar", ["command": "reload"]) }
                Spacer(minLength: 4)
                PasteButton(payloadType: String.self) { if let text = $0.first { send("type", ["text": text]) } }
                    .labelStyle(.iconOnly).controlSize(.large).frame(minWidth: 44, minHeight: 44).accessibilityIdentifier("data.browser.paste")
                icon("keyboard", "Keyboard", "keyboard") { editing = false; typing = true }
            }.padding(.horizontal, 8).frame(maxWidth: 560, minHeight: 44)
        } else {
            Label(Tr.k(page.drive == "teach" ? "gpui.browser.recording" : "web.browser.agent"), systemImage: "globe")
                .font(.footnote).foregroundStyle(.secondary).padding(12)
        }
    }
}

// Keep marked text local until the IME commits. Never echo login text in a second field.
private struct BrowserKeys: UIViewRepresentable {
    let send: (String) -> Void
    let press: (String) -> Void
    func makeUIView(context: Context) -> UITextField {
        let field = KeyField()
        field.press = press
        field.autocorrectionType = .no; field.autocapitalizationType = .none
        field.smartQuotesType = .no; field.smartDashesType = .no; field.spellCheckingType = .no
        field.textColor = .clear; field.text = BrowserInput.sentinel
        field.accessibilityIdentifier = "data.browser.keys"
        field.accessibilityLabel = Tr.t("Keyboard")
        field.delegate = context.coordinator
        field.addTarget(context.coordinator, action: #selector(Coordinator.changed(_:)), for: .editingChanged)
        DispatchQueue.main.async { field.becomeFirstResponder() }
        return field
    }
    func updateUIView(_ field: UITextField, context: Context) {}
    private final class KeyField: UITextField {
        var press: ((String) -> Void)?
        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            let arrows: [UIKeyboardHIDUsage: String] = [
                .keyboardLeftArrow: "ArrowLeft", .keyboardRightArrow: "ArrowRight",
                .keyboardUpArrow: "ArrowUp", .keyboardDownArrow: "ArrowDown", .keyboardTab: "Tab"
            ]
            var rest = presses
            for p in presses where markedTextRange == nil {
                if let code = p.key?.keyCode, let key = arrows[code] {
                    press?(key)
                    rest.remove(p)
                }
            }
            if !rest.isEmpty { super.pressesBegan(rest, with: event) }
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    final class Coordinator: NSObject, UITextFieldDelegate {
        let keys: BrowserKeys
        init(_ keys: BrowserKeys) { self.keys = keys }
        @objc func changed(_ field: UITextField) {
            guard field.markedTextRange == nil else { return }
            let value = field.text ?? ""
            if value.isEmpty { keys.press("Backspace") }
            else if value != BrowserInput.sentinel { keys.send(value.replacingOccurrences(of: BrowserInput.sentinel, with: "")) }
            field.text = BrowserInput.sentinel
        }
        func textFieldShouldReturn(_ textField: UITextField) -> Bool {
            guard textField.markedTextRange == nil else { return true }
            keys.press("Enter"); return false
        }
    }
}

private struct BrowserSurface: View {
    let frame: UIImage
    let enabled: Bool
    let send: (String, [String: Any]) -> Void
    @State private var origin: Date?
    @State private var drag = false
    @State private var mouse = false
    @State private var sent = CGSize.zero
    @State private var last: (Date, CGPoint)?
    @State private var feedback: CGPoint?
    @State private var fling: Task<Void, Never>?

    var body: some View {
        GeometryReader { geo in
            let scale = min(geo.size.width / frame.size.width, geo.size.height / frame.size.height)
            let size = CGSize(width: frame.size.width * scale, height: frame.size.height * scale)
            Image(uiImage: frame).resizable().frame(width: size.width, height: size.height)
                .overlay(alignment: .topLeading) {
                    if let feedback {
                        Circle().fill(.blue.opacity(0.3)).overlay(Circle().stroke(.white, lineWidth: 2))
                            .frame(width: 32, height: 32).position(feedback).allowsHitTesting(false)
                            .task(id: feedback) { try? await Task.sleep(for: .milliseconds(230)); if !Task.isCancelled { self.feedback = nil } }
                    }
                }
                .contentShape(Rectangle()).gesture(gesture(size)).allowsHitTesting(enabled)
                .accessibilityElement(children: .ignore).accessibilityLabel(Tr.t("Browser"))
                .accessibilityIdentifier("data.browser.frame")
                .position(x: geo.size.width / 2, y: geo.size.height / 2)
        }
        .onDisappear { fling?.cancel() }
        .onChange(of: enabled) { _, _ in fling?.cancel(); last = nil; reset() }
    }

    private func reset() { origin = nil; drag = false; mouse = false; sent = .zero }
    private func gesture(_ size: CGSize) -> some Gesture {
        func point(_ p: CGPoint) -> [String: Any] {
            let (x, y) = BrowserInput.point(p.x, p.y, width: size.width, height: size.height)
            return ["x": x, "y": y]
        }
        func pointer(_ p: CGPoint, _ type: String) { var data = point(p); data["type"] = type; send("mouse", data) }
        func wheel(_ p: CGPoint, _ x: CGFloat, _ y: CGFloat) {
            var data = point(p); data["shown"] = size.width; data["dx"] = -x; data["dy"] = -y; send("scroll", data)
        }
        return DragGesture(minimumDistance: 0).onChanged { g in
            guard enabled else { return }
            if origin == nil { fling?.cancel(); origin = g.time }
            let t = g.translation
            if !drag {
                guard hypot(t.width, t.height) >= BrowserInput.slop else { return }
                drag = true; last = nil
                mouse = g.time.timeIntervalSince(origin ?? g.time) > 0.42
                if mouse { pointer(g.startLocation, "down") }
            }
            if mouse { pointer(g.location, "move") }
            else { wheel(g.startLocation, t.width - sent.width, t.height - sent.height); sent = t }
        }.onEnded { g in
            defer { reset() }
            guard enabled else { return }
            if mouse { pointer(g.location, "up"); return }
            if drag {
                let t = g.translation
                wheel(g.startLocation, t.width - sent.width, t.height - sent.height)
                let dx = g.predictedEndTranslation.width - t.width, dy = g.predictedEndTranslation.height - t.height
                fling = Task { @MainActor in
                    var factor = min(0.18, size.height * 0.22 / max(1, hypot(dx, dy)))
                    while !Task.isCancelled && hypot(dx, dy) * factor > 1 {
                        wheel(g.startLocation, dx * factor, dy * factor); factor *= 0.8
                        try? await Task.sleep(for: .milliseconds(24))
                    }
                }
            } else {
                let p = g.location
                var data = point(p)
                if let prev = last, g.time.timeIntervalSince(prev.0) < 0.32, hypot(p.x - prev.1.x, p.y - prev.1.y) < 22 {
                    data["secondTap"] = true; last = nil
                } else { last = (g.time, p) }
                feedback = p; send("click", data)
            }
        }
    }
}
