import Photos
import SwiftUI

// A picture in a thread (one the person sent, one a reply names, a Markdown image) can be kept: a long press offers Save to Photos and
// Share image, and its full view has both as buttons. Saving asks only to add to the library (NSPhotoLibraryAddUsageDescription), never to read it.

enum DImageSave {
    /// Saves the picture's own bytes when they are a picture (a PNG stays a PNG), else a PNG of what is drawn. Returns the note to show.
    @MainActor static func save(_ image: UIImage, data: Data?) async -> String {
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else { return "Photos access is off: allow it in Settings to save pictures." }
        guard let bytes = data.flatMap({ UIImage(data: $0) != nil ? $0 : nil }) ?? image.pngData() else { return "Could not save the picture." }
        do {
            try await PHPhotoLibrary.shared().performChanges { PHAssetCreationRequest.forAsset().addResource(with: .photo, data: bytes, options: nil) }
            return "Saved to Photos"
        } catch { return "Could not save the picture." }
    }
}

/// Save to Photos and Share image, for a context menu or the full view's bar.
struct DImageActions: View {
    let image: UIImage
    var data: Data? = nil
    /// where the note goes: the thread's note over the screen unless the full view shows its own
    var note: (String) -> Void = { DataClient.shared.say($0) }
    var body: some View {
        Button(Tr.t("Save to Photos"), systemImage: "square.and.arrow.down") { Task { note(await DImageSave.save(image, data: data)) } }
            .accessibilityIdentifier("image.save")
        Button(Tr.k("image.copy"), systemImage: "doc.on.doc") {
            UIPasteboard.general.image = image
            note(Tr.k("ios.copied"))
        }.accessibilityIdentifier("image.copy")
        ShareLink(item: Image(uiImage: image), preview: SharePreview(Tr.t("Share image"), image: Image(uiImage: image))) {
            Label(Tr.t("Share image"), systemImage: "square.and.arrow.up")
        }.accessibilityIdentifier("image.share")
    }
}

extension View {
    /// a long press on a picture in a thread: Save to Photos, Share image
    func dImageMenu(_ image: UIImage?, data: Data? = nil) -> some View {
        contextMenu { if let image { DImageActions(image: image, data: data) } }
    }
}

/// A picture at full size over everything: pinch or double-tap to zoom, drag to pan when zoomed, Close, Save to Photos and Share image.
struct DImageFull: View {
    let image: UIImage
    var data: Data? = nil
    var animated: AnimatedImage? = nil
    var reserveControls = false
    let close: () -> Void
    @State private var note = ""
    @State private var decodedAnim: AnimatedImage?
    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            // the same zooming view as a reply's pictures: pinch, pan when zoomed, double tap in and out
            DZoom(decoded: DDecodedImage(image: image, animated: animated ?? decodedAnim), active: true)
                .dImageMenu(image, data: data)
                .accessibilityIdentifier("image.full")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .clipped()
                .padding(.vertical, reserveControls ? 60 : 0)
        }
        .task(id: data) {
            if animated == nil, let d = data, AnimatedImage.isGIF(d) {
                decodedAnim = await Task.detached(priority: .userInitiated, operation: { AnimatedImage.decode(d) }).value
            }
        }
        .overlay(alignment: .topTrailing) {
            Button(action: close) { Image(systemName: "xmark.circle.fill").font(.title).foregroundStyle(.white) }.padding()
                .accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("image.full.close")
        }
        .overlay(alignment: .bottom) {
            VStack(spacing: 10) {
                if !note.isEmpty { Text(Tr.t(note)).dmono(12).foregroundStyle(.white).padding(.horizontal, 12).padding(.vertical, 8).background(.black.opacity(0.7)).accessibilityIdentifier("image.full.note") }
                HStack(spacing: 28) {
                    DImageActions(image: image, data: data, note: { say($0) })
                }.labelStyle(.iconOnly).font(.title2).foregroundStyle(.white).padding(.bottom, 8)
            }
        }
    }
    private func say(_ s: String) {
        note = s
        Task { try? await Task.sleep(for: .seconds(3)); if note == s { note = "" } }
    }
}
