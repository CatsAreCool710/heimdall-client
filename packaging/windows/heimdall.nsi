; Heimdall installer for Windows: installs for the current user only, with
; no administrator rights, into %LOCALAPPDATA%\Programs\Heimdall.
;
; Built by scripts\package-windows.ps1, which passes:
;   /DVERSION=0.1.0           the app's version (numbers only)
;   /DSOURCE=<folder>         where heimdall.exe and its DLLs are
;   /DLICENSES=<folder>       where the DLLs' licences are
;                             (crates\heimdall-gui\windows)
;   /DOUTFILE=<file>          the installer to write
;
; Settings, keys and logs live in %APPDATA%\Heimdall and are kept on
; uninstall, as is a saved login in the Windows Credential Manager.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !error "Pass /DVERSION=x.y.z"
!endif
!ifndef SOURCE
  !error "Pass /DSOURCE=<folder with heimdall.exe>"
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

Name "${APP}"
OutFile "${OUTFILE}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "${APP_KEY}" "InstallDir"
BrandingText "${APP} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} push-to-talk installer"
VIAddVersionKey "LegalCopyright" "Heimdall contributors"

!include MUI2.nsh
!include LogicLib.nsh

!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP} now"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "${APP} will be removed from this computer. Your settings, encryption keys and logs in $APPDATA\${APP} are kept, so reinstalling picks up where you left off; delete that folder to remove them too."

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Waits until Heimdall is closed: its program cannot be replaced while it
; runs. Silent installs give up instead of waiting.
!macro WAIT_FOR_CLOSE un
Function ${un}WaitForClose
  ${If} ${FileExists} "$INSTDIR\${EXE}"
    ${Do}
      ClearErrors
      FileOpen $0 "$INSTDIR\${EXE}" a
      ${IfNot} ${Errors}
        FileClose $0
        ${Break}
      ${EndIf}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${APP} is running. Close it (File, Quit), then choose Retry." /SD IDCANCEL IDRETRY retry
      Abort
      retry:
    ${Loop}
  ${EndIf}
FunctionEnd
!macroend
!insertmacro WAIT_FOR_CLOSE ""
!insertmacro WAIT_FOR_CLOSE "un."

Function .onInit
  SetShellVarContext current
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "${APP} (required)" SecMain
  SectionIn RO
  Call WaitForClose
  SetOutPath "$INSTDIR"
  File "${SOURCE}\${EXE}"
  ; Speech through NVDA and other screen readers.
  File "${SOURCE}\nvdaControllerClient64.dll"
  File "${SOURCE}\SAAPI64.dll"
  ; Their licences: NVDA's controller client is LGPL 2.1, Tolk LGPL 3.
  SetOutPath "$INSTDIR\licenses"
  File "${LICENSES}\LICENSE-NVDA.txt"
  File "${LICENSES}\LICENSE-Tolk.txt"
  SetOutPath "$INSTDIR"
  ; An installed copy is never portable: an empty data folder (or the old
  ; marker file) here would make it so. A data folder with something in it
  ; is someone's, so it is left alone.
  RMDir "$INSTDIR\data"
  Delete "$INSTDIR\portable.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0 SW_SHOWNORMAL "" "Push-to-talk"

  WriteRegStr HKCU "${APP_KEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Heimdall contributors"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section /o "Desktop shortcut" SecDesktop
  CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0 SW_SHOWNORMAL "" "Push-to-talk"
SectionEnd

Section "Uninstall"
  Call un.WaitForClose
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\nvdaControllerClient64.dll"
  Delete "$INSTDIR\SAAPI64.dll"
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

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
