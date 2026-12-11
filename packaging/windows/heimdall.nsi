; Heimdall installer for Windows: installs for the current user only, with
; no administrator rights, into %LOCALAPPDATA%\Programs\Heimdall.
;
; Built by scripts\package-windows.ps1, which passes:
;   /DVERSION=0.1.1-dev.57    the app's version, as it names itself
;   /DNUMBER=0.1.1.57         the same as four numbers: the version, then
;                             the build number; what versions compare by
;   /DSOURCE=<folder>         where heimdall.exe and its DLLs are
;   /DLICENSE=<file>          Heimdall's own licence (LICENSE)
;   /DLICENSES=<folder>       where the DLLs' licences are
;                             (crates\heimdall-gui\windows)
;   /DOUTFILE=<file>          the installer to write
;
; Settings, keys, history and logs live in %APPDATA%\Heimdall and are kept
; on uninstall, as is a saved login in the Windows Credential Manager.
;
; Updating: run a newer installer over an installed Heimdall. It says
; which version it updates from and to, installs to the same folder
; without asking, closes a running Heimdall after asking, replaces the
; program files, leaves the data folder and the saved login alone, and
; leaves the shortcuts as they are: none that was removed comes back. An
; older installer over a newer Heimdall warns first. Nothing checks for
; updates or downloads them: the person runs the installer themselves.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !error "Pass /DVERSION=x.y.z or x.y.z-dev.N"
!endif
!ifndef NUMBER
  !error "Pass /DNUMBER=x.y.z.N"
!endif
!ifndef SOURCE
  !error "Pass /DSOURCE=<folder with heimdall.exe>"
!endif
!ifndef LICENSE
  !error "Pass /DLICENSE=<Heimdall's LICENSE file>"
!endif
!ifndef LICENSES
  !error "Pass /DLICENSES=<folder with LICENSE-NVDA.txt and LICENSE-Tolk.txt>"
!endif
!ifndef OUTFILE
  !define OUTFILE "heimdall-${VERSION}-windows-setup.exe"
!endif

!define APP "Heimdall"
!define EXE "heimdall.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Heimdall"
!define APP_KEY "Software\Heimdall"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define STARTUP_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

Name "${APP}"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
BrandingText "${APP} ${VERSION}"

VIProductVersion "${NUMBER}"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${NUMBER}"
VIAddVersionKey "FileDescription" "${APP} push-to-talk installer"
VIAddVersionKey "LegalCopyright" "Heimdall contributors"

!include MUI2.nsh
!include LogicLib.nsh
!include WordFunc.nsh

; The version installed already, if any: empty for a first install.
; InstalledNumber is the same as four numbers, to compare.
Var Installed
Var InstalledNumber
; What the first page says: an install, or an update from one version to
; another.
Var WelcomeTitle
Var WelcomeText

!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_WELCOMEPAGE_TITLE "$WelcomeTitle"
!define MUI_WELCOMEPAGE_TEXT "$WelcomeText"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP} now"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "${APP} will be removed from this computer. Your settings, encryption keys and logs in $APPDATA\${APP} are kept, so reinstalling picks up where you left off; delete that folder to remove them too."

!insertmacro MUI_PAGE_WELCOME
; An update goes where Heimdall is, with the shortcuts it has: neither is
; asked again.
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipWhenUpdating
!insertmacro MUI_PAGE_DIRECTORY
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipWhenUpdating
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Whether Heimdall runs from the install folder: its program file cannot
; be opened for writing while it does. Sets $0 to 1 if so, else 0.
!macro IS_RUNNING un
Function ${un}IsRunning
  StrCpy $0 0
  ${If} ${FileExists} "$INSTDIR\${EXE}"
    ClearErrors
    FileOpen $1 "$INSTDIR\${EXE}" a
    ${If} ${Errors}
      StrCpy $0 1
    ${Else}
      FileClose $1
    ${EndIf}
  ${EndIf}
FunctionEnd

; Closes a running Heimdall, after asking: its program cannot be replaced
; while it runs. Heimdall is asked to close itself (heimdall.exe --quit),
; as File, Quit does, so a talk turn ends properly and nothing is lost;
; if it has not closed after a while, the person is asked to close it.
; Silent installs give up instead of asking.
Function ${un}CloseRunning
  Call ${un}IsRunning
  ${If} $0 == 0
    Return
  ${EndIf}
  MessageBox MB_OKCANCEL|MB_ICONQUESTION "${APP} is running and has to close before it can be $2. If you are talking, the turn ends. Your login, settings, keys and history are kept.$\r$\n$\r$\nChoose OK to close ${APP} now, or Cancel to leave it running and stop Setup." /SD IDCANCEL IDOK close
  Abort
  close:
  DetailPrint "Closing ${APP}..."
  ; The running copy closes itself; this one only tells it to.
  ExecWait '"$INSTDIR\${EXE}" --quit'
  ; Up to 15 seconds for it to go.
  StrCpy $3 0
  ${Do}
    Call ${un}IsRunning
    ${If} $0 == 0
      Return
    ${EndIf}
    ${If} $3 >= 60
      ${Break}
    ${EndIf}
    Sleep 250
    IntOp $3 $3 + 1
  ${Loop}
  ; It did not close by itself (a dialog may be open in it).
  ${Do}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${APP} is still running. Close it (File, Quit), then choose Retry." /SD IDCANCEL IDRETRY retry
    Abort
    retry:
    Call ${un}IsRunning
    ${If} $0 == 0
      Return
    ${EndIf}
  ${Loop}
FunctionEnd
!macroend
!insertmacro IS_RUNNING ""
!insertmacro IS_RUNNING "un."

Function SkipWhenUpdating
  ${If} $Installed != ""
    Abort
  ${EndIf}
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "${APP} (required)" SecMain
  SectionIn RO
  ${If} $Installed == ""
    StrCpy $2 "installed"
  ${Else}
    StrCpy $2 "updated"
    DetailPrint "Updating ${APP} from $Installed to ${VERSION}"
  ${EndIf}
  Call CloseRunning
  SetOutPath "$INSTDIR"
  File "${SOURCE}\${EXE}"
  ; Speech through NVDA and other screen readers.
  File "${SOURCE}\nvdaControllerClient64.dll"
  File "${SOURCE}\SAAPI64.dll"
  ; Their licences: NVDA's controller client is LGPL 2.1, Tolk LGPL 3.
  SetOutPath "$INSTDIR\licenses"
  ; Heimdall's own licence, AGPL-3.0-only.
  File /oname=LICENSE-Heimdall.txt "${LICENSE}"
  File "${LICENSES}\LICENSE-NVDA.txt"
  File "${LICENSES}\LICENSE-Tolk.txt"
  SetOutPath "$INSTDIR"
  ; An installed copy is never portable: an empty data folder (or the old
  ; marker file) here would make it so. A data folder with something in it
  ; is someone's, so it is left alone.
  RMDir "$INSTDIR\data"
  Delete "$INSTDIR\portable.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; On an update the shortcuts are left as they are: one that was
  ; removed stays removed, and one that was changed keeps its changes.
  ; They point at the same program file, which is replaced in place.
  ${If} $Installed == ""
    CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0 SW_SHOWNORMAL "" "Push-to-talk"
  ${EndIf}

  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "VersionNumber" "${NUMBER}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Heimdall contributors"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

; Chosen on a first install. An update skips the choice and leaves the
; desktop as it is.
Section /o "Desktop shortcut" SecDesktop
  ${If} $Installed == ""
    CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0 SW_SHOWNORMAL "" "Push-to-talk"
  ${EndIf}
SectionEnd

; Chosen on a first install, and in the app's settings (Window) after.
; The same entry the app makes: Settings, Apps, Startup lists it.
Section /o "Start ${APP} when I log in to Windows" SecStartup
  ${If} $Installed == ""
    WriteRegStr HKCU "${RUN_KEY}" "${APP}" '"$INSTDIR\${EXE}"'
    WriteRegBin HKCU "${STARTUP_APPROVED_KEY}" "${APP}" 020000000000000000000000
  ${EndIf}
SectionEnd

Function .onInit
  SetShellVarContext current
  StrCpy $WelcomeTitle "Set up ${APP} ${VERSION}"
  StrCpy $WelcomeText "Setup installs ${APP} ${VERSION} for you on this computer. It needs no administrator rights.$\r$\n$\r$\nChoose Next to go on."

  ; Is Heimdall installed already, and which version? The folder comes
  ; from the registry (InstallDirRegKey); the program has to be there.
  ReadRegStr $Installed HKCU "${UNINST_KEY}" "DisplayVersion"
  ReadRegStr $InstalledNumber HKCU "${UNINST_KEY}" "VersionNumber"
  ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
    StrCpy $Installed ""
  ${EndIf}
  ${If} $Installed == ""
    Return
  ${EndIf}

  ; 0: the same version, 1: the installed one is newer, 2: it is older.
  ${VersionCompare} "$InstalledNumber" "${NUMBER}" $0
  ${If} $0 == 1
    MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "${APP} $Installed is installed, which is newer than this Setup's version ${VERSION}.$\r$\n$\r$\nGoing back to an older version is not supported: it may not open the settings, keys and history the newer one has saved.$\r$\n$\r$\nReplace ${APP} $Installed with the older ${VERSION} anyway?" /SD IDNO IDYES older
    Abort
    older:
    StrCpy $WelcomeTitle "Go back from ${APP} $Installed to ${VERSION}"
    StrCpy $WelcomeText "Setup replaces ${APP} $Installed with the older version ${VERSION}, in $INSTDIR.$\r$\n$\r$\nYour login, settings, encryption keys and history are left as they are; the older version may not be able to open them. Your shortcuts stay as they are.$\r$\n$\r$\nIf ${APP} is running, Setup asks before closing it.$\r$\n$\r$\nChoose Next to go on."
  ${ElseIf} $0 == 2
    StrCpy $WelcomeTitle "Update ${APP} from $Installed to ${VERSION}"
    StrCpy $WelcomeText "Setup updates ${APP} from version $Installed to version ${VERSION}, in $INSTDIR.$\r$\n$\r$\nYour login, settings, encryption keys and history are kept, and your shortcuts stay as they are.$\r$\n$\r$\nIf ${APP} is running, Setup asks before closing it.$\r$\n$\r$\nChoose Next to go on."
  ${Else}
    StrCpy $WelcomeTitle "Install ${APP} ${VERSION} again"
    StrCpy $WelcomeText "${APP} ${VERSION} is installed already, in $INSTDIR. Setup installs the same version again, which repairs its program files.$\r$\n$\r$\nYour login, settings, encryption keys and history are kept, and your shortcuts stay as they are.$\r$\n$\r$\nIf ${APP} is running, Setup asks before closing it.$\r$\n$\r$\nChoose Next to go on."
  ${EndIf}
FunctionEnd

Section "Uninstall"
  StrCpy $2 "removed"
  Call un.CloseRunning
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\nvdaControllerClient64.dll"
  Delete "$INSTDIR\SAAPI64.dll"
  Delete "$INSTDIR\licenses\LICENSE-Heimdall.txt"
  Delete "$INSTDIR\licenses\LICENSE-NVDA.txt"
  Delete "$INSTDIR\licenses\LICENSE-Tolk.txt"
  RMDir "$INSTDIR\licenses"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$DESKTOP\${APP}.lnk"

  ; The app made heimdall:// links open it: undo that, if it is
  ; still this copy that they open.
  ReadRegStr $0 HKCU "Software\Classes\heimdall\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\${EXE}" "%1"'
    DeleteRegKey HKCU "Software\Classes\heimdall"
  ${EndIf}

  ; Starting at login, if it is still this copy that starts.
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP}"
  ${If} $0 == '"$INSTDIR\${EXE}"'
    DeleteRegValue HKCU "${RUN_KEY}" "${APP}"
    DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "${APP}"
  ${EndIf}

  ; Its name for notifications.
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\Heimdall.PushToTalk"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
