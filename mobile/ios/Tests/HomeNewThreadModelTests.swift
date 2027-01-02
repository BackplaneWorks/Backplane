import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") {
    if cond { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

typealias M = HomeNewThreadModel

// Destination list preserves hub order and appends no-project chat once.
let p1 = HomeNewThreadOption(id: "p1", title: "Power module", isChat: false, machineLine: "runs on desktop", icon: "bolt", css: "#1c8550")
let p2 = HomeNewThreadOption(id: "p2", title: "Display housing", isChat: false, machineLine: "", icon: "cube", css: "#1f6fd1")
let chatDup = HomeNewThreadOption(id: "chats", title: "Old chats", isChat: true, machineLine: "", icon: "", css: "")
let opts = M.options(projects: [p1, chatDup, p2], chatTitle: "New chat")
check(opts.map(\.id) == ["p1", "p2", "chats"], "options order and dedupe", opts.map(\.id))
check(opts.last?.isChat == true && opts.last?.title == "New chat", "trailing chat option", opts.last as Any)
check(M.canSwitchDestination(projectCount: 1), "switchable with 1 project")
check(!M.canSwitchDestination(projectCount: 0), "not switchable with 0 projects")

// Attachment capacity across images and videos.
check(M.remainingAttachmentSlots(images: 0, videos: 0) == 4, "4 slots empty")
check(M.remainingAttachmentSlots(images: 2, videos: 1) == 1, "1 slot left")
check(M.remainingAttachmentSlots(images: 3, videos: 2) == 0, "clamped at 0")
check(M.canAttach(canSendImages: true, images: 3, videos: 0), "can attach at 3")
check(!M.canAttach(canSendImages: true, images: 2, videos: 2), "cannot attach at 4")
check(!M.canAttach(canSendImages: false, images: 0, videos: 0), "cannot attach when unsupported")
check(M.attachmentCount(images: 2, videos: 1) == 3, "count 3")
check(M.attachmentCount(images: 4, videos: 2) == 4, "count clamped 4")

// Draft transfer when switching project mid-composition.
let carry = M.planDraftSwitch(currentText: "Check buck thermal margin", targetDraft: "")
check(carry.nextText == "Check buck thermal margin" && carry.carryDraftToTarget && carry.clearSourceDraft, "carry typed text to empty target", carry)
let keepTarget = M.planDraftSwitch(currentText: "Draft A", targetDraft: "Existing draft B")
check(keepTarget.nextText == "Existing draft B" && !keepTarget.carryDraftToTarget && !keepTarget.clearSourceDraft, "preserve non-empty target draft", keepTarget)
let emptySwitch = M.planDraftSwitch(currentText: "   \n", targetDraft: "Saved")
check(emptySwitch.nextText == "Saved" && !emptySwitch.carryDraftToTarget && !emptySwitch.clearSourceDraft, "whitespace current loads target", emptySwitch)

// Compact model chip avoids clipping effort level when provider mark is present.
check(M.compactModelLabel(chip: "claude / claude-opus-5-6 / high", hasProviderMark: true) == "claude-opus-5-6 · high", "strip provider with mark")
check(M.compactModelLabel(chip: "claude / claude-opus-5-6 / high", hasProviderMark: false) == "claude · claude-opus-5-6 · high", "keep provider without mark")
check(M.compactModelLabel(chip: "gpt-5", hasProviderMark: true) == "gpt-5", "single token unchanged")
check(M.compactModelLabel(chip: "   ", hasProviderMark: true) == "", "blank chip")

// Start button states.
check(M.startAction(starting: false, goesByItself: false) == .start, "ready start")
check(M.startAction(starting: true, goesByItself: false) == .starting, "starting")
check(M.startAction(starting: false, goesByItself: true) == .editQueued, "queued edit")
check(M.startAction(starting: true, goesByItself: true) == .starting, "starting overrides queued")

print("home new thread model: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
