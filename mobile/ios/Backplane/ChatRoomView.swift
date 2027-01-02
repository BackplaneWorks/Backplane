import SwiftUI

/// A plain room: its posts (polled with RoomRefresh) and the shared single-row RoomComposer, styled with DesignKit (`Kit`).
/// On folded Duo (`barEdge != nil`), draws its own slim opaque header (30 pt while typing, 44 pt reading) so chat never bleeds through a 70 pt bar.
struct DataRoomView: View {
    let client: DataClient
    let room: DRoom
    @Environment(\.scenePhase) private var phase
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.barEdge) private var barEdge
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @State private var posts: [DPost] = []
    @State private var selecting: String?   // Select text, pressed on this post
    @State private var deleting: DPost?     // Delete post (feature `delete`), pressed: its confirm is up
    @State private var typing = false

    private var barAtSide: Bool { barEdge != nil }
    private var ownTitle: Bool { barAtSide && !(typing && deck?.landscape == true) }
    private var titleHeight: CGFloat { typing && !dynamicTypeSize.isAccessibilitySize ? 30 : Kit.touch }

    private func selects(_ id: String) -> Binding<Bool> {
        Binding(
            get: { selecting == id },
            set: { if $0 { selecting = id } else if selecting == id { selecting = nil } }
        )
    }

    private var refresh: RoomRefresh? {
        RoomRefresh.token(
            room: room.id,
            active: phase == .active,
            online: client.conn == .online,
            connection: client.connection,
            revision: client.roomPostsMoved
        )
    }

    private var content: some View {
        VStack(spacing: 0) {
            if ownTitle {
                HStack(spacing: Kit.Space.small) {
                    Text("#" + room.name)
                        .font(Kit.TypeRole.section)
                        .foregroundStyle(Kit.ink)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if client.streamer { StreamerBadge(compact: true) }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .frame(minHeight: titleHeight)
                .background(Kit.ground.ignoresSafeArea(edges: .top))
                .overlay(alignment: .bottom) { Rectangle().fill(Kit.hairline).frame(height: 0.5) }
                .dChromeCap()
            }

            ChatFeed(items: posts, tag: "room") {
                LazyVStack(alignment: .leading, spacing: Kit.Space.medium) {
                    ForEach(posts) { p in
                        postRow(p)
                            .contentShape(Rectangle())
                            // long-press: Copy, Select text, and Delete on the person's and the bots' posts of this hub's rooms
                            .contextMenu {
                                if selecting != p.id {
                                    if !p.text.isEmpty {
                                        Button(Tr.t("Copy"), systemImage: "doc.on.doc") { UIPasteboard.general.string = p.text }
                                        DSelectButton(on: selects(p.id))
                                    }
                                    if client.has("delete"), MessageDelete.post(room: room.id, id: p.id, from: p.from) {
                                        Button(Tr.t("Delete"), systemImage: "trash", role: .destructive) { deleting = p }
                                            .accessibilityIdentifier("data.room.post.delete")
                                    }
                                }
                            }
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("data.room.post")
                    }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.medium)
            }
            .id(room.id)

            RoomComposer(client: client, room: room.id, hint: Tr.ios_room_post_to(room: room.name), tag: "room") { post in
                try await client.roomPost(room.id, post)
            }
            .id(room.id)
        }
        .background(Kit.ground)
    }

    var body: some View {
        Group {
            if barAtSide {
                content
                    .navigationBarTitleDisplayMode(.inline)
                    .navigationBarBackButtonHidden(BarLeading.first(deck))
                    .toolbarBackground(Kit.ground, for: .navigationBar)
                    .toolbarBackground(.visible, for: .navigationBar)
                    .toolbar {
                        BarLeading(deck: deck)
                        ToolbarItem(placement: .topBarTrailing) {
                            DChatTermButton(client: client, chat: ChatTerm.key(room: room.id), title: "#" + room.name)
                        }
                    }
            } else {
                content
                    .dataBar("#" + room.name)
                    .toolbar {
                        ToolbarItem(placement: .topBarTrailing) {
                            DChatTermButton(client: client, chat: ChatTerm.key(room: room.id), title: "#" + room.name)
                        }.dflat()
                    }
            }
        }
        // the room's own shell (`room:<id>`: home, or a swarm's project folder), for Run in terminal and the bar's Terminal
        .environment(\.runInTerminal, dRunIn(client, chat: ChatTerm.key(room: room.id), title: "#" + room.name))
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification)) { n in
            guard let frame = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            let up = ComposerShape.typing(keyboard: frame, screen: (n.object as? UIScreen ?? .main).bounds)
            if typing != up { typing = up }
        }
        // Resume immediately on foreground, reconnect, send or delete. Keep the last page
        // while offline and never let an older response overwrite a more recent refresh.
        .task(id: refresh) { [refresh] in
            guard let refresh else { return }
            while !Task.isCancelled {
                let outcome = await client.roomPosts(refresh.room)
                guard !Task.isCancelled, refresh == self.refresh else { return }
                posts = RoomRefresh.apply(existing: posts, outcome: outcome, started: refresh, current: self.refresh)
                if case .posts(let page) = outcome { client.roomPosting(refresh.room).seen(page.map(\.id)) }
                if case .deleted = outcome { return }
                try? await Task.sleep(for: .seconds(2.5))
            }
        }
        .onChange(of: room.id) { _, _ in posts = []; deleting = nil }
        .confirmationDialog(
            Tr.t("Delete this post?"),
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible,
            presenting: deleting
        ) { p in
            Button(Tr.t("Delete"), role: .destructive) { Task { await client.roomPostDelete(room.id, p.id) } }
                .accessibilityIdentifier("data.room.post.delete.yes")
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { _ in
            Text(Tr.t("It is removed from this conversation on every device. An agent that already read it still remembers it."))
        }
    }

    @ViewBuilder
    private func postRow(_ p: DPost) -> some View {
        if Swarm.isRoomPostMine(p.from) {
            let bubbleShape = RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)
            HStack {
                Spacer(minLength: 36)
                VStack(alignment: .trailing, spacing: Kit.Space.tight) {
                    DataMarkdown(
                        text: p.text,
                        entry: p.id,
                        images: p.images,
                        copy: Copyable.list(p.copy, hubHasCopy: client.has("copy")),
                        allowRelativePaths: false,
                        fillWidth: false,
                        links: p.links,
                        selecting: selects(p.id)
                    )
                    .padding(.horizontal, 13)
                    .padding(.vertical, 9)
                    .background(Kit.card, in: bubbleShape)
                    .clipShape(bubbleShape)
                    .overlay { if contrast == .increased { bubbleShape.strokeBorder(Kit.secondary, lineWidth: 1) } }
                    .contentShape(.contextMenuPreview, bubbleShape)
                    if p.at > 0 {
                        Text(dAgo(Swarm.ms(p.at)))
                            .font(Kit.TypeRole.meta)
                            .monospacedDigit()
                            .foregroundStyle(Kit.tertiary)
                            .dChromeCap()
                    }
                }
            }
        } else {
            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    Text(p.from)
                        .font(Kit.TypeRole.detail.weight(.semibold))
                        .foregroundStyle(Kit.accent)
                    Spacer(minLength: 0)
                    if p.at > 0 {
                        Text(dAgo(Swarm.ms(p.at)))
                            .font(Kit.TypeRole.meta)
                            .monospacedDigit()
                            .foregroundStyle(Kit.tertiary)
                    }
                }
                DataMarkdown(
                    text: p.text,
                    entry: p.id,
                    images: p.images,
                    copy: Copyable.list(p.copy, hubHasCopy: client.has("copy")),
                    allowRelativePaths: false,
                    links: p.links,
                    selecting: selects(p.id)
                )
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
