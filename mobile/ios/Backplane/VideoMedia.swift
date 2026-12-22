import AVFoundation
import AVKit
import CoreTransferable
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// Video attachment helpers shared across picker, share-sheet intake, composer chips, and playback.
enum VideoMedia {
    static let videoExtensions: Set<String> = VideoMediaCore.videoExtensions

    static func isVideo(name: String) -> Bool {
        VideoMediaCore.isVideo(name: name)
    }

    static func isVideo(url: URL) -> Bool {
        if isVideo(name: url.lastPathComponent) { return true }
        if let ut = UTType(filenameExtension: url.pathExtension) {
            return ut.conforms(to: .movie) || ut.conforms(to: .video)
        }
        return false
    }

    static func isVideoItem(_ item: PhotosPickerItem) -> Bool {
        item.supportedContentTypes.contains { $0.conforms(to: .movie) || $0.conforms(to: .video) }
    }

    static func formatDuration(_ seconds: Double) -> String {
        VideoMediaCore.formatDuration(seconds)
    }

    /// Streams an attached video from the hub's ranged `/file` endpoint (`inline=1`).
    static func streamURL(link: String, path: String, thread: String = "") -> URL? {
        guard !path.isEmpty else { return nil }
        return Pairing.http(link, path: "/file", query: FileFetch.fileQuery(path: path, thread: thread) + [
            URLQueryItem(name: "inline", value: "1"),
        ], token: true)
    }

    /// Copies a shared/picked video to a temporary file so uploads stream from disk without loading into memory.
    static func stageTemporaryCopy(from source: URL) throws -> URL {
        let ext = source.pathExtension.isEmpty ? "mov" : source.pathExtension
        let stem = source.deletingPathExtension().lastPathComponent
        let safeStem = stem.isEmpty ? "video" : stem
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("bp-video-stage", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let dest = dir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(safeStem).\(ext)")
        if FileManager.default.fileExists(atPath: dest.path) {
            try? FileManager.default.removeItem(at: dest)
        }
        try FileManager.default.copyItem(at: source, to: dest)
        return dest
    }

    /// Extracts a first-frame thumbnail and duration off the main thread.
    static func thumbnailAndDuration(for url: URL) async -> (UIImage?, String) {
        let asset = AVURLAsset(url: url)
        let durationSeconds: Double
        if let dur = try? await asset.load(.duration) {
            durationSeconds = CMTimeGetSeconds(dur)
        } else {
            durationSeconds = 0
        }
        let gen = AVAssetImageGenerator(asset: asset)
        gen.appliesPreferredTrackTransform = true
        gen.maximumSize = CGSize(width: 240, height: 240)
        let thumb: UIImage? = await withCheckedContinuation { cont in
            gen.generateCGImageAsynchronously(for: CMTime(seconds: 0.1, preferredTimescale: 600)) { cg, _, _ in
                cont.resume(returning: cg.map { UIImage(cgImage: $0) })
            }
        }
        return (thumb, formatDuration(durationSeconds))
    }
}

/// File-backed `Transferable` for `PhotosPickerItem` videos: streams via file copy instead of loading the whole movie into RAM.
struct PickedMovie: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(contentType: .movie) { movie in
            SentTransferredFile(movie.url)
        } importing: { received in
            let staged = try VideoMedia.stageTemporaryCopy(from: received.file)
            return Self(url: staged)
        }
    }
}

/// Full-screen native video player (`AVPlayerViewController`) for local or hub-streamed videos.
struct VideoPlayerSheet: UIViewControllerRepresentable {
    let url: URL
    var bearerToken: String? = nil

    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let vc = AVPlayerViewController()
        let asset: AVURLAsset
        if !url.isFileURL, let token = bearerToken, !token.isEmpty {
            asset = AVURLAsset(url: url, options: ["AVURLAssetHTTPHeaderFieldsKey": ["Authorization": "Bearer \(token)"]])
        } else {
            asset = AVURLAsset(url: url)
        }
        let player = AVPlayer(playerItem: AVPlayerItem(asset: asset))
        vc.player = player
        player.play()
        return vc
    }

    func updateUIViewController(_ uiViewController: AVPlayerViewController, context: Context) {}
}

/// Composer thumbnail for a pending local video URL (thumbnail + play glyph + duration pill + remove button).
struct DataPendingVideoThumb: View {
    let url: URL
    var onRemove: (() -> Void)? = nil
    @State private var thumb: UIImage?
    @State private var duration = ""
    @State private var playing = false

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Button { playing = true } label: {
                ZStack {
                    if let thumb {
                        Image(uiImage: thumb).resizable().scaledToFill()
                    } else {
                        BackplaneDesign.raised
                        Image(systemName: "video.fill").font(.system(size: 18)).foregroundStyle(BackplaneDesign.dim)
                    }
                    Image(systemName: "play.fill")
                        .font(.system(size: 12, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 24, height: 24)
                        .background(Color.black.opacity(0.62), in: Circle())
                    if !duration.isEmpty {
                        VStack {
                            Spacer()
                            HStack {
                                Spacer()
                                Text(verbatim: streamed(duration))
                                    .dmono(9, bold: true)
                                    .foregroundStyle(.white)
                                    .padding(.horizontal, 4).padding(.vertical, 1)
                                    .background(Color.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 3))
                                    .padding(3)
                            }
                        }
                    }
                }
                .frame(width: 64, height: 64)
                .clipShape(RoundedRectangle(cornerRadius: DRadius.control))
                .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
            }
            .buttonStyle(.plain)
            if let onRemove {
                Button(action: onRemove) {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 22, height: 22)
                        .background(Color.black.opacity(0.68), in: Circle())
                        .frame(width: 44, height: 44, alignment: .topTrailing)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .offset(x: 6, y: -6)
                .accessibilityLabel(Tr.t("Remove"))
            }
        }
        .padding(.top, 6).padding(.trailing, 6)
        .task(id: url) {
            let (img, dur) = await VideoMedia.thumbnailAndDuration(for: url)
            thumb = img
            duration = dur
        }
        .fullScreenCover(isPresented: $playing) {
            VideoPlayerSheet(url: url).ignoresSafeArea()
        }
    }
}

/// Interactive video attachment chip for message bubbles and composer strips: tap to play in `AVPlayerViewController`.
struct DataVideoChip: View {
    let client: DataClient
    let file: DAttachedFile
    var thread = ""
    var remove: (() -> Void)? = nil
    @State private var playing = false

    private var playURL: URL? {
        guard let link = client.link else { return nil }
        return VideoMedia.streamURL(link: link, path: file.path, thread: thread)
    }

    private var bearerToken: String? {
        guard let link = client.link, let w = Pairing.socket(link) else { return nil }
        return URLComponents(url: w, resolvingAgainstBaseURL: false)?.queryItems?.first(where: { $0.name == "token" })?.value
    }

    var body: some View {
        HStack(spacing: 6) {
            Button {
                if playURL != nil { playing = true }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "play.circle.fill").font(.system(size: 15)).foregroundStyle(BackplaneDesign.accent)
                    Text(verbatim: streamed(file.name)).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle).frame(maxWidth: 200, alignment: .leading)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if let remove {
                Button(action: remove) {
                    Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(BackplaneDesign.dim).frame(width: 28, height: 28)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Tr.t("Remove"))
            }
        }
        .padding(.leading, 8).padding(.trailing, remove == nil ? 10 : 2).frame(minHeight: 34)
        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .fullScreenCover(isPresented: $playing) {
            if let url = playURL {
                VideoPlayerSheet(url: url, bearerToken: bearerToken).ignoresSafeArea()
                    .safeAreaInset(edge: .bottom) { DFileActions(file: file, thread: thread).padding(8).background(.regularMaterial) }
            }
        }
        if remove == nil { DFileActions(file: file, thread: thread) }
    }
}
