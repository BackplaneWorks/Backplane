; Backplane-Setup.exe: one file to double-click. It unpacks the release, has the app lay itself out (backplane-gpui.exe --install, native/gpui/src/install.rs:
; the same layout, Start-menu entry and updates as an install from the zip), adds an entry to Windows' installed apps, and opens Backplane.
; Nothing to choose, no administrator. /S installs without a window and does not open the app.
; Built by scripts/windows-setup.sh: -DAPP (the release as a .7z), -DUNPACKER (7zr.exe), -DVERSION, -DVERSION4 (a.b.c.d), -DICON, -DOUT.
Unicode true
ManifestDPIAware true
ManifestSupportedOS all
RequestExecutionLevel user
; the release comes compressed (APP); not solid, so that it can go in as it is
SetCompressor lzma
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh
!include LogicLib.nsh

!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\Backplane"
; Windows' own 64-bit PowerShell: this program is 32-bit, and the one it would find by name cannot see where 64-bit programs run from
!define PS "$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
Name "Backplane"
Caption "Backplane"
OutFile "${OUT}"
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow
AutoCloseWindow true
VIProductVersion "${VERSION4}"
VIAddVersionKey ProductName "Backplane"
VIAddVersionKey FileDescription "Backplane Setup"
VIAddVersionKey CompanyName "Backplane Works"
VIAddVersionKey LegalCopyright "Backplane Works"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "Backplane is installed"
!define MUI_INSTFILESPAGE_FINISHHEADER_SUBTEXT "Opening it now."
!insertmacro MUI_PAGE_INSTFILES
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Backplane and the tools it installed for itself (KiCad, SolidCraft) will be removed, and any running agents will stop. Your projects, threads and settings are kept."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "Backplane needs 64-bit Windows 10 or later." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  ; a second double-click while the first is still unpacking
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "BackplaneSetup") p .r1 ?e'
  Pop $0
  ${If} $0 = 183
    SetErrorLevel 3
    Quit
  ${EndIf}
  StrCpy $INSTDIR "$LOCALAPPDATA\Backplane"
FunctionEnd

Section "Backplane"
  DetailPrint "Unpacking Backplane... (about a minute)"
  ; one very large file (libcef.dll) holds NSIS's own bar still for most of the time: a moving bar says it is working
  FindWindow $1 "#32770" "" $HWNDPARENT
  GetDlgItem $1 $1 1004
  System::Call 'user32::GetWindowLong(p r1, i -16) i .r2'
  IntOp $2 $2 | 0x08
  System::Call 'user32::SetWindowLong(p r1, i -16, i r2)'
  SendMessage $1 0x40A 1 30
  SetDetailsPrint none
  SetOutPath "$PLUGINSDIR"
  File "/oname=7zr.exe" "${UNPACKER}"
  SetCompress off
  File "/oname=app.7z" "${APP}"
  SetCompress auto
  nsExec::ExecToStack '"$PLUGINSDIR\7zr.exe" x -y -bso0 -bsp0 "-o$PLUGINSDIR\app" "$PLUGINSDIR\app.7z"'
  Pop $0
  Pop $1
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "Backplane could not be unpacked. It needs 3 GB of free disk space.$\r$\n$\r$\n$1" /SD IDOK
    SetErrorLevel 1
    SetOutPath "$TEMP"
    Quit
  ${EndIf}
  Delete "$PLUGINSDIR\app.7z"
  SetOutPath "$PLUGINSDIR\app"
  SetDetailsPrint both
  DetailPrint "Installing Backplane..."
  nsExec::ExecToStack '"$PLUGINSDIR\app\backplane-gpui.exe" --install'
  Pop $0
  Pop $1
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "Backplane could not be installed in $INSTDIR.$\r$\n$\r$\n$1" /SD IDOK
    SetErrorLevel 1
    SetOutPath "$TEMP"
    Quit
  ${EndIf}
  ; --install follows BACKPLANE_PREFIX (bp_plat win_prefix_in), so the uninstaller and Windows' entry go where it went
  ReadEnvStr $2 BACKPLANE_PREFIX
  ${If} $2 != ""
  ${AndIf} ${FileExists} "$2\backplane.exe"
    GetFullPathName $INSTDIR "$2"
  ${EndIf}
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  ; no DisplayVersion: Backplane updates itself, so a version written here would soon be wrong
  WriteRegStr HKCU "${UNINST}" "DisplayName" "Backplane"
  WriteRegStr HKCU "${UNINST}" "Publisher" "Backplane Works"
  WriteRegStr HKCU "${UNINST}" "DisplayIcon" "$INSTDIR\backplane.exe,0"
  WriteRegStr HKCU "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST}" "URLInfoAbout" "https://backplaneworks.com"
  WriteRegStr HKCU "${UNINST}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST}" "NoRepair" 1
  SetOutPath "$TEMP" ; or the unpacked copy, the working folder until now, could not be deleted
  ${IfNot} ${Silent}
    ExecShell "" "$SMPROGRAMS\Backplane.lnk"
  ${EndIf}
SectionEnd

Function un.onInit
  ; the folder this uninstaller is in, which BACKPLANE_PREFIX may have chosen; never one without a Backplane in it
  ${IfNot} ${FileExists} "$INSTDIR\backplane.exe"
    StrCpy $INSTDIR "$LOCALAPPDATA\Backplane"
  ${EndIf}
FunctionEnd

Section "Uninstall"
  System::Call 'kernel32::SetEnvironmentVariableW(w "BP_DIR", w "$INSTDIR")'
  tools:
  ; its KiCad or SolidCraft may hold unsaved work: never closed from here
  nsExec::Exec `"${PS}" -NoProfile -NonInteractive -Command "if (Get-Process | Where-Object { $$_.Path -and ($$_.Path.StartsWith($$env:BP_DIR + '\kicad\', 'OrdinalIgnoreCase') -or $$_.Path.StartsWith($$env:BP_DIR + '\solidcraft\', 'OrdinalIgnoreCase')) }) { exit 7 }"`
  Pop $0
  ${If} $0 == 7
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "KiCad or SolidCraft is open. Save your work and close it, then press Retry." /SD IDCANCEL IDRETRY tools
    SetErrorLevel 4
    Quit
  ${EndIf}
  DetailPrint "Stopping Backplane..."
  nsExec::Exec '"$INSTDIR\backplane.exe" hub stop --home "$APPDATA\Backplane\hub"'
  Pop $0
  ; `hub stop` answers before the hub has ended (agents, terminals): the window is closed, the rest gets 15 s, then what still runs from this
  ; install is ended. Never a program by its name alone.
  nsExec::Exec `"${PS}" -NoProfile -NonInteractive -Command "$$d = $$env:BP_DIR; function ours { Get-Process | ? { $$_.Path -and ($$_.Path.StartsWith($$d + '\builds\', 'OrdinalIgnoreCase') -or $$_.Path -ieq ($$d + '\backplane.exe')) } }; ours | ? Name -eq 'backplane-gpui' | Stop-Process -Force; for ($$i = 0; $$i -lt 30 -and (ours); $$i++) { sleep -m 500 }; ours | Stop-Process -Force; for ($$i = 0; $$i -lt 20 -and (ours); $$i++) { sleep -m 250 }; if (ours) { exit 8 }"`
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "Backplane is still running and could not be stopped. Restart Windows and uninstall again." /SD IDOK
    SetErrorLevel 5
    Quit
  ${EndIf}
  DetailPrint "Removing Backplane..."
  ; only what an install puts here: the folder may also hold 0.14's cygwin64 (with its projects) and Altium runs
  RMDir /r "$INSTDIR\builds"
  RMDir /r "$INSTDIR\app-update"
  RMDir /r "$INSTDIR\downloads"
  RMDir /r "$INSTDIR\kicad"
  RMDir /r "$INSTDIR\solidcraft"
  RMDir /r "$INSTDIR\tscircuit"
  RMDir /r "$INSTDIR\tools"
  RMDir /r "$INSTDIR\cache"
  RMDir /r "$INSTDIR\cef-gpui-profile"
  RMDir /r "$INSTDIR\cef-runtime"
  RMDir /r "$INSTDIR\chrome"
  Delete "$INSTDIR\backplane.exe"
  Delete "$INSTDIR\backplane.exe.old"
  Delete "$INSTDIR\.backplane-*"
  Delete "$INSTDIR\CURRENT"
  Delete "$INSTDIR\.CURRENT.tmp"
  Delete "$INSTDIR\BAD"
  Delete "$INSTDIR\.fresh-bad"
  RMDir /r "$INSTDIR\.pins"
  Delete "$INSTDIR\clients.lock"
  Delete "$INSTDIR\.guard.lock"
  Delete "$INSTDIR\toast-icon.png"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Backplane.lnk"
  DeleteRegKey HKCU "${UNINST}"
  ; the backplane: links and the notifications' name (native/gpui/src/screens/desk.rs)
  DeleteRegKey HKCU "Software\Classes\backplane"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\BackplaneWorks.Backplane"
SectionEnd
