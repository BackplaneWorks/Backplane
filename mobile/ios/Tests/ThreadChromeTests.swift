import Foundation

func chrome(side: Bool = true, typing: Bool = true, history: Bool = false,
            ax: Bool = false, project: Bool = false, status: Bool = false) -> ThreadChrome {
    ThreadChrome(side: side, typing: typing, readingHistory: history, accessibility: ax,
                 hasProject: project, needsStatus: status)
}
precondition(chrome().titleHeight == 30)
precondition(chrome(project: true).titleHeight == 44)
precondition(!chrome(side: false).singleLine)
precondition(!chrome(typing: false).singleLine)
precondition(chrome(typing: false, history: true).singleLine)
precondition(!chrome(status: true).singleLine)
precondition(!chrome(ax: true).singleLine)
precondition(!ThreadChrome.floatingLatest(accessibility: true, typing: false))
precondition(ThreadChrome.floatingLatest(accessibility: false, typing: false))
for project in [false, true] {
    let remaining = 374 - chrome(project: project).titleHeight - 44 - 44
    precondition(remaining / 374 >= 0.60)
}
print("ThreadChrome passed")
