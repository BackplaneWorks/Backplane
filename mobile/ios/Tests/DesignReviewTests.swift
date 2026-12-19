import Foundation
import CoreGraphics

let camera = DesignViewport(size: CGSize(width: 400, height: 300), offset: SIMD2(-50, 75), scale: 0.01)
let p = camera.mm(CGPoint(x: 200, y: 150))
precondition(p == [25, 7.5])
precondition(camera.screen(p) == CGPoint(x: 200, y: 150))
precondition(camera.mm(.zero) == [5, -7.5])
precondition(camera.fields["scale"] as? Float == 10)
let zone = DesignMark(tool: .zone, points: [p, [12, 2], [31, 1]])
precondition(zone.fields["intent"] as? String == "Keepout")
precondition(JSONSerialization.isValidJSONObject(zone.fields))
precondition(DesignFocus.relative("C:\\root\\a\\b", root: "C:\\root") == "a/b")
precondition(DesignFocus.relative("/rooted/x", root: "/root") == "/rooted/x")
precondition(DesignFocus(name: "net", value: "GND", source: "0|root|").probeValue == "0|root|\u{1}GND")
let sample = #"{"total":1,"findings":[{"id":"dr1","anchors":[{"doc":"pcb","x":0,"y":-2.7},{"doc":"sch","reference":"U1"},{"doc":"file"}]}]}"#
let anchors = try JSONDecoder().decode(DesignFindings.self, from: Data(sample.utf8)).findings[0].anchors
precondition(anchors[0].focus?.point == [0, -2.7])
precondition(anchors[1].focus?.value == "U1")
precondition(anchors[2].focus == nil)
print("Design review geometry, anchors and probes passed")
let tree = DSheet.rows("0\t0\tTop\tt\n1\t0\tLeft\tl\n2\t0\tDeep\td\n1\t0\tRight\tr\n2\t1\tLoop\tt",
                       boxes: "t\t1 2 3 4\t5 6 7 8\nl\t5 6 9 9", refs: "r\tU17\tC1")
precondition(DSheet.children(tree, of: "t").map(\.box) == ["1 2 3 4", "5 6 7 8"])
precondition(DSheet.children(tree, of: "r").isEmpty)
precondition(tree[3].refs.contains("C1"))

let diagonal = DesignMark(tool: .zone, points: [[0, 1], [2, 3], [4, 5]])
precondition(diagonal.completed()?.points == [[0, 1], [4, 1], [4, 5], [0, 5]])
precondition(zone.completed()?.points == zone.points)
precondition(DesignMark(tool: .arrow, points: [p]).completed() == nil)
let repeated = DSheet.rows("0\t0\tTop\tt\n1\t0\tLeft\tl\n1\t0\tRight\tl")
precondition(repeated[1].id != repeated[2].id)

var board = DesignViewport(size: CGSize(width: 390, height: 600), offset: .zero, scale: 1)
board.focus(SIMD4(10000, 45000, 130000, 120000), minimum: 0.001)
let start = board.screen([10, 45]), end = board.screen([130, 120])
precondition(start.x >= 0 && start.y >= 52 && end.x <= 390 && end.y <= 339)
