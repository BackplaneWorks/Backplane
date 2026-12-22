import Foundation
for tab in ["Board", "3D", "Split", "Schematic", "Files"] {
    let path = RenderBoard.path(tab: tab, explicit: "one", selected: "two", fallback: "three")
    precondition(path == (tab == "Board" ? "one" : ["3D", "Split"].contains(tab) ? "two" : nil))
}
precondition(RenderBoard.path(tab: "Board", explicit: "", selected: nil, fallback: "three") == "three")
let samples = try JSONDecoder().decode(RenderState.self, from: Data(#"{"phase":"samples","step":8,"total":32}"#.utf8))
precondition(samples.running && samples.fraction == 0.25)
precondition(!RenderState(phase: "done").running && !RenderState(phase: "unknown").running)
precondition(RenderState(phase: "render", step: 1, total: 0).fraction == nil)
print("RenderBoard passed")
