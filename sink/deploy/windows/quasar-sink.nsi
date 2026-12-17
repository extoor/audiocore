; quasar-sink's installer for Windows (NSIS 3, Unicode): for the user who runs it, no
; administrator — the program in %LOCALAPPDATA%\Programs\Quasar Sink, started at sign-in
; (HKCU Run), a Start menu shortcut, the browser's way to it (native messaging, HKCU), the
; extension as a folder beside it (added by hand, as an unpacked one: not in the stores yet),
; and an uninstaller in Settings → Apps. Silent: /S (installs or updates, the icon started
; again; /D=<folder> elsewhere). Built by sink/deploy/windows/build.sh (makensis on Linux):
;   makensis -DVERSION=<x.y.z> -DSTAGE=<folder with the files> -DOUT=<setup.exe> quasar-sink.nsi

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "-DVERSION=<x.y.z>"
!endif

!define NAME "Quasar Sink"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\quasar-sink"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "quasar-sink ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${NAME}"
VIAddVersionKey /LANG=0 "FileDescription" "quasar-sink ${VERSION} setup"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "LegalCopyright" "GNU GPL v3 (Windows program), MIT"

!define MUI_ICON "${STAGE}\quasar-sink.ico"
!define MUI_UNICON "${STAGE}\quasar-sink.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "${STAGE}\side.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "${STAGE}\side.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "${STAGE}\header.bmp"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\extension.html"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(ShowExtension)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION ShowExtension

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\NOTICE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; the language of Windows when it is one of these, else English
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Ukrainian"
!insertmacro MUI_LANGUAGE "Russian"

LangString ShowExtension ${LANG_ENGLISH} "Show how to add the browser extension"
LangString ShowExtension ${LANG_UKRAINIAN} "Показати, як додати розширення браузера"
LangString ShowExtension ${LANG_RUSSIAN} "Показать, как добавить расширение браузера"

; the running icon closed (its own window told to, then whatever is left of the program),
; so that its files can be replaced or removed
!macro StopRunning
  IfFileExists "$INSTDIR\quasar-sink-tray.exe" 0 +2
    ExecWait '"$INSTDIR\quasar-sink-tray.exe" --quit'
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM quasar-sink.exe'
  Pop $0
  Sleep 300
!macroend

Section
  SetShellVarContext current
  !insertmacro StopRunning
  SetOutPath "$INSTDIR"
  File "${STAGE}\quasar-sink.exe"
  File "${STAGE}\quasar-sink-tray.exe"
  File "${STAGE}\quasar-sink.ico"
  File "${STAGE}\extension.html"
  File "${STAGE}\LICENSE"
  File "${STAGE}\LICENSE-GPL-3.0"
  File "${STAGE}\NOTICE.txt"
  File "${STAGE}\README.md"
  File "${STAGE}\README.uk.md"
  File "${STAGE}\README.ru.md"
  ; the extension as it is in this version (nothing of an older one left)
  RMDir /r "$INSTDIR\extension"
  SetOutPath "$INSTDIR\extension"
  File /r "${STAGE}\extension\*"
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "extoor"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/extoor/audiocore/tree/main/sink"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\quasar-sink.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0

  ; at sign-in, the Start menu, the browser's way to it (the icon writes that too, each start)
  WriteRegStr HKCU "${RUN_KEY}" "quasar-sink" '"$INSTDIR\quasar-sink-tray.exe"'
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\quasar-sink-tray.exe" "" "$INSTDIR\quasar-sink.ico"
  nsExec::Exec '"$INSTDIR\quasar-sink.exe" browser install'
  Pop $0

  ; running now, silent too (an update leaves it as it was: running)
  Exec '"$INSTDIR\quasar-sink-tray.exe"'
SectionEnd

; the help page, and the folder it names
Function ShowExtension
  ExecShell "open" "$INSTDIR\extension.html"
  ExecShell "open" "$INSTDIR\extension"
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro StopRunning
  nsExec::Exec '"$INSTDIR\quasar-sink.exe" browser remove'
  Pop $0
  DeleteRegValue HKCU "${RUN_KEY}" "quasar-sink"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  RMDir /r "$INSTDIR\extension"
  Delete "$INSTDIR\quasar-sink.exe"
  Delete "$INSTDIR\quasar-sink-tray.exe"
  Delete "$INSTDIR\quasar-sink.ico"
  Delete "$INSTDIR\extension.html"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\LICENSE-GPL-3.0"
  Delete "$INSTDIR\NOTICE.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\README.uk.md"
  Delete "$INSTDIR\README.ru.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ; the token and the log (%LOCALAPPDATA%\quasar-sink) stay: a new install pairs as before
SectionEnd
