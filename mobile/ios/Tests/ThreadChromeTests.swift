import Foundation

func chrome(side: Bool = true, typing: Bool = true, history: Bool = false,
            ax: Bool = false, project: Bool = false, status: Bool = false) -> ThreadChrome {
    ThreadChrome(side: side, typing: typing, readingHistory: history, accessibility: ax,
                 hasProject: project, needsStatus: status)
}
precondition(chrome().titleHeight == 30)
precondition(chrome(project: true).titleHeight == 30)
precondition(chrome(project: true).projectInMenu)
precondition(!chrome().projectInMenu)
let reading = chrome(typing: false, history: true, project: true)
precondition(reading.titleHeight == 44 && !reading.projectInMenu)
precondition(!chrome(ax: true, project: true).projectInMenu)
precondition(!chrome(side: false, project: true).projectInMenu)
precondition(!chrome(side: false).singleLine)
precondition(!chrome(typing: false).singleLine)
precondition(chrome(typing: false, history: true).singleLine)
precondition(!chrome(status: true).singleLine)
precondition(!chrome(ax: true).singleLine)
precondition(!ThreadChrome.floatingLatest(accessibility: true, typing: false))
precondition(!ThreadChrome.floatingLatest(accessibility: false, typing: false))
precondition(!ThreadChrome.floatingLatest(accessibility: true, typing: true))
precondition(ThreadChrome.floatingLatest(accessibility: false, typing: true))
for project in [false, true] {
    // Folded cover, prediction strip up. Include the 24 pt safe area,
    // 36 pt activity line and a 51 pt one-line dock with padding.
    let remaining = 374 - 24 - chrome(project: project).titleHeight - 36 - 51
    precondition(remaining / 374 >= 0.60)
}
print("ThreadChrome passed")
