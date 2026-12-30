import Foundation

var saved = Mgmt.BomValues(mpn: "A", dnp: false)
saved.accepted("mpn", value: "B")
saved.accepted("dnp", value: "yes")
precondition(saved.mpn == "B" && saved.dnp, "next save can restore A and next toggle clears DNP")
saved.accepted("dnp", value: "no")
saved.accepted("mpn", value: "A")
precondition(saved.mpn == "A" && !saved.dnp, "undo updates the same baseline")
