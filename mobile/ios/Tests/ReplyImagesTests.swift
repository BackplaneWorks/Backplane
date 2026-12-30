import Foundation

let paths = (1...3).map { "/workspace/bots/b1/reports/0\($0)_growth.png" }
let text = "Report\n" + paths.joined(separator: "\n")
let layout = ReplyImages.layout(text, images: paths)
precondition(layout.slots == [paths] && layout.loose.isEmpty)
precondition(layout.text.contains("Report") && !layout.text.contains(".png"))
precondition(ReplyImages.slot("\u{FFFC}0", count: layout.slots.count) == 0)
precondition(ReplyImages.layout(text, images: []).text == text)
for file in paths + ["/workspace/bots/b1/reports/a + b#1%.png"] {
    for blobs in [true, false] {
        let params = ReplyImages.request(entry: "tell:123", path: file, blobs: blobs)
        precondition(params["entry"] as? String == "tell:123")
        precondition(params["path"] as? String == file)
        precondition(params["metaOnly"] as? Bool == (blobs ? true : nil))
    }
}
print("Reply image layout and requests passed")
