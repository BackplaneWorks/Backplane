import Foundation

// Pure state and presentation rules for the redesigned New Thread sheet (HomeNewThreadSheet.swift).
// No SwiftUI or UIKit imports: HomeNewThreadModelTests compiles this file alone.

struct HomeNewThreadOption: Equatable, Identifiable {
    let id: String
    let title: String
    let isChat: Bool
    let machineLine: String
    let icon: String
    let css: String
}

enum HomeNewThreadStartAction: Equatable {
    case start
    case starting
    case editQueued
}

struct HomeNewThreadDraftPlan: Equatable {
    let nextText: String
    let carryDraftToTarget: Bool
    let clearSourceDraft: Bool
}

enum HomeNewThreadModel {
    static let maxAttachments = 4
    static let chatsId = "chats"

    /// Selectable destinations: real projects in the hub's order, followed by the no-project chat option.
    static func options(projects: [HomeNewThreadOption], chatTitle: String) -> [HomeNewThreadOption] {
        var out = projects.filter { $0.id != chatsId }
        out.append(HomeNewThreadOption(id: chatsId, title: chatTitle, isChat: true, machineLine: "", icon: "bubble.left", css: ""))
        return out
    }

    /// Whether the destination picker should be interactive (true whenever there is at least one project besides no-project chat).
    static func canSwitchDestination(projectCount: Int) -> Bool {
        projectCount > 0
    }

    /// Remaining attachment slots (photos + videos combined, capped at 4).
    static func remainingAttachmentSlots(images: Int, videos: Int) -> Int {
        max(0, maxAttachments - max(0, images) - max(0, videos))
    }

    static func canAttach(canSendImages: Bool, images: Int, videos: Int) -> Bool {
        canSendImages && remainingAttachmentSlots(images: images, videos: videos) > 0
    }

    /// Draft transfer when switching projects inside the sheet: if the person already typed a prompt and the newly chosen
    /// project has no draft of its own, carry the prompt over so they never lose what they wrote.
    static func planDraftSwitch(currentText: String, targetDraft: String) -> HomeNewThreadDraftPlan {
        let trimmedCurrent = currentText.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedTarget = targetDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedCurrent.isEmpty && trimmedTarget.isEmpty {
            return HomeNewThreadDraftPlan(nextText: currentText, carryDraftToTarget: true, clearSourceDraft: true)
        }
        return HomeNewThreadDraftPlan(nextText: targetDraft, carryDraftToTarget: false, clearSourceDraft: false)
    }

    /// Compact model pill label when a provider icon is already shown beside it.
    /// Converts `"claude / claude-opus-5-6 / high"` -> `"claude-opus-5-6 · high"` so effort isn't clipped on narrow screens.
    static func compactModelLabel(chip: String, hasProviderMark: Bool) -> String {
        let trimmed = chip.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let parts = trimmed.components(separatedBy: " / ").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if hasProviderMark && parts.count >= 2 {
            return parts.dropFirst().joined(separator: " · ")
        }
        return parts.joined(separator: " · ")
    }

    /// Start button state matching existing queued-start semantics.
    static func startAction(starting: Bool, goesByItself: Bool) -> HomeNewThreadStartAction {
        if goesByItself && !starting { return .editQueued }
        return starting ? .starting : .start
    }

    /// Accessibility summary for the attachment count ("2 of 4").
    static func attachmentCount(images: Int, videos: Int) -> Int {
        min(maxAttachments, max(0, images) + max(0, videos))
    }
}
