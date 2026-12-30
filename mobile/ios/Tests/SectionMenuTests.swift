// SectionMenu (Backplane/SectionMenu.swift) against the hub's project row menu (native/host/src/present/sections.rs `project_menu`). Compiled with
// SectionMenu.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh. 11 Nov: the long press had lost Remove, Rename and Archive.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

let json = """
[{"id":"pin","label":"Pin project","action":"project-pin","value":"k1"},{"id":"swarm","label":"New swarm","action":"swarm-new","value":"p1"},
 {"id":"rename","label":"Rename","action":"proj-rename","value":"p1"},{"id":"badge","label":"Badge","action":"look","value":"p1"},
 {"id":"open","label":"Open folder","action":"open-folder","value":"/w/p1"},
 {"id":"move","label":"Move to group","action":"","value":"","sub":[{"id":"group","label":"Nordic","action":"group-move","value":"k1\\u001ffolder:/w/n"},{"id":"new-group","label":"New group…","action":"group-new-start","value":"k1"}]},
 {"id":"archive","label":"Archive","action":"project-archive","value":"k1"},{"id":"remove","label":"Remove project","action":"proj-remove","value":"p1","confirm":true}]
"""
let menu = (try? JSONDecoder().decode([DMenuItem].self, from: Data(json.utf8))) ?? []
check(DMenuItem.phone(menu, swarms: true).map(\.id) == ["pin", "swarm", "rename", "badge", "move", "archive", "remove"], "the hub's menu without Open folder", DMenuItem.phone(menu, swarms: true).map(\.id))
check(DMenuItem.phone(menu, swarms: false).map(\.id) == ["pin", "rename", "badge", "move", "archive", "remove"], "no New swarm with swarms off")
check(menu.last?.confirm == true && menu.last?.value == "p1" && menu.first?.confirm == false, "Remove asks first")
let sub = menu.first { $0.id == "move" }?.sub ?? []
check(sub.map(\.label) == ["Nordic", "New group…"], "Move to group: the other groups, then New group…", sub.map(\.label))
check(sub.first?.value == "k1\u{1f}folder:/w/n", "a group's value is the project key and the group", sub.first?.value ?? "")
check(((try? JSONDecoder().decode([DMenuItem].self, from: Data("[{\"id\":\"pin\"}]".utf8))) ?? []).first?.label == "", "missing fields are empty")

// a chat in no project: its row's menu has Move to project…, a second list of the hub's projects (each a `row-move-project`)
let chatJson = """
[{"id":"pin","label":"Pin","action":"row-pin","value":"c1"},{"id":"settle","label":"Settle","action":"row-settle","value":"c1"},
 {"id":"move","label":"Move to project…","action":"","value":"","sub":[{"id":"project","label":"amp","action":"row-move-project","value":"c1\\u001fp1"}]}]
"""
let chatMenu = DMenuItem.thread(try! JSONDecoder().decode([DMenuItem].self, from: Data(chatJson.utf8)))
check(chatMenu.map(\.id) == ["pin", "settle", "move"], "a chat's menu: pin, settle, move", chatMenu.map(\.id))
check(chatMenu[2].isMove && !chatMenu[0].isMove && chatMenu[2].sub[0].action == DMenuItem.moveProject && chatMenu[2].sub[0].value == "c1\u{1f}p1", "Move to project lists the projects", chatMenu[2].sub)
check(DMenuItem.thread([DMenuItem(id: "move", label: "Move to project…")]).isEmpty, "no project to move to: no item")

// a paired machine move submenu (`move_machine` with `row-move-machine` items)
let machJson = """
[{"id":"pin","label":"Pin","action":"row-pin","value":"t1"},
 {"id":"move_machine","label":"Move to machine…","action":"","value":"","sub":[{"id":"machine","label":"laptop-b","action":"row-move-machine","value":"t1\\u001flaptop-b"}]}]
"""
let machMenu = DMenuItem.thread(try! JSONDecoder().decode([DMenuItem].self, from: Data(machJson.utf8)))
check(machMenu.map(\.id) == ["pin", "move_machine"], "thread menu preserves move_machine", machMenu.map(\.id))
check(machMenu[1].isMove && !machMenu[0].isMove && machMenu[1].sub[0].action == DMenuItem.moveMachine && machMenu[1].sub[0].value == "t1\u{1f}laptop-b", "Move to machine lists paired targets", machMenu[1].sub)
check(DMenuItem.thread([DMenuItem(id: "move_machine", label: "Move to machine…")]).isEmpty, "no paired machine target: item omitted")

// Move to folder…: the project's folders, then New folder… (its name is asked on the phone); Remove from folder
let folderJson = """
[{"id":"pin","label":"Pin","action":"row-pin","value":"h|t1"},
 {"id":"file","label":"Move to folder…","action":"","value":"","sub":[{"id":"folder","label":"Bring-up","action":"thread-file","value":"h|t1\\u001ff1"},{"id":"new-folder","label":"New folder…","action":"folder-new-start","value":"k1\\u001ft1"}]},
 {"id":"unfile","label":"Remove from folder","action":"thread-file","value":"h|t1\\u001f"}]
"""
let folderMenu = DMenuItem.thread(try! JSONDecoder().decode([DMenuItem].self, from: Data(folderJson.utf8)))
check(folderMenu.map(\.id) == ["pin", "file", "unfile"] && folderMenu[1].isMove, "Move to folder… lists its folders", folderMenu.map(\.id))
check(folderMenu[1].sub[0].action == DMenuItem.threadFile && folderMenu[1].sub[0].value == "h|t1\u{1f}f1" && !folderMenu[1].sub[0].isNewFolder, "a folder sends thread-file", folderMenu[1].sub[0])
check(folderMenu[2].isUnfile && folderMenu[2].value == "h|t1\u{1f}" && !folderMenu[0].isUnfile, "Remove from folder sends thread-file with no folder", folderMenu[2])
let newFolder = folderMenu[1].sub[1]
check(newFolder.isNewFolder && newFolder.folderNamed("  Rev B ") == "k1\u{1f}Rev B\u{1f}t1", "New folder…: project, name, thread", newFolder.folderNamed("  Rev B ") ?? "nil")
check(DMenuItem(id: "new-folder", label: "New folder…", value: "k1").folderNamed("Rev\u{1f}B") == "k1\u{1f}RevB", "a project's New folder… has no thread, and a name cannot add one")
check(DMenuItem.phone([DMenuItem(id: "new-folder", label: "New folder…", value: "k1")], swarms: false).first?.folderNamed("Rev B") == "k1\u{1f}Rev B", "a project's long press has New folder…")
check(newFolder.folderNamed("  ") == nil, "no name, no folder")
check(DMenuItem.thread([DMenuItem(id: "file", label: "Move to folder…")]).isEmpty, "no folder list: no item")

var request = ProjectPageRead<String>()
let initial = request.begin()
request.finish(initial, nil)
check(request.failed && request.page == nil, "initial failure offers retry")
let late = request.begin()
let newest = request.begin()
request.finish(newest, "Done open")
request.finish(late, "Done closed")
check(!request.failed && request.page == "Done open", "late answer cannot fold Done again")
let refresh = request.begin()
request.fail(refresh)
check(request.failed && request.page == "Done open", "failed refresh keeps the list")
let retry = request.begin()
request.finish(retry, "new")
request.fail(refresh)
check(!request.failed && request.page == "new", "late failure after retry is ignored")
let gone = request.begin()
request.finish(gone, nil)
check(request.page == nil && request.failed, "missing project removes its old rows")

check(ProjectNoteRead.failed("offline").needsRead, "retry failed goal lookup")
check(!ProjectNoteRead.ready("").needsRead && !ProjectNoteRead.ready("goal").needsRead, "cache even a genuinely empty goal")

print("section-menu: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
