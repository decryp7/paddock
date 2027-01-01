; The installer of an app for Windows: for the whole PC, into Program Files. `paddock_bundle::installer` writes app.nsh, which says what the
; app is, puts paddock-per-machine.nsh and paddock-setup.exe beside this file, and starts makensis here.
;
; paddock-per-machine.nsh has the steps that keep an install safe, and says why each is there. This file is what is left: windows, files,
; shortcuts, file types, links and the entry in Settings > Apps.
;
;   /S               without a window         /P       only the progress; the window closes by itself
;   /UPDATE          replaces a copy          /R       starts the app again afterwards (with /S or /P)
;   /D=<folder>      another folder directly in Program Files; NSIS wants it last of all
Unicode true
ManifestDPIAware true
ManifestSupportedOS all
SetCompressor /SOLID lzma
!include "app.nsh"
!include LogicLib.nsh
!include FileFunc.nsh
!include StrFunc.nsh
!include MUI2.nsh
!include nsDialogs.nsh
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
${StrLoc}

; A test installs into a folder and a part of the registry of its own and needs no administrator. The check of a finished installer refuses
; one that was built so: its version resource has no PaddockInclude.
!ifdef PADDOCK_TEST_HARNESS
  RequestExecutionLevel user
  !define PADDOCK_HIVE HKCU
  !define SOFTWARE "${PADDOCK_TEST_KEY}"
!else
  RequestExecutionLevel admin
  !define PADDOCK_HIVE HKLM
  !define SOFTWARE "Software"
!endif
!define UNINSTKEY "${SOFTWARE}\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define CLASSES "${SOFTWARE}\Classes"

Var UpdateMode
Var PassiveMode
Var MenuFolder
Var DesktopFolder
Var ProgramFolder
; Where the app is installed already, as the registry says.
Var InstalledIn
; 1: an installer from before this form put it there.
Var OlderForm
; 1: NSIS took no folder from the /D= of the command line.
Var FolderNotRead
; How often this run waited 100 ms for a file that is in use, for all files together.
Var Waited
; 1: the folder with the app's settings and data goes too.
Var DeleteData
; Why it stays, in a sentence for the user.
Var DataStays
Var DataBox
!include "paddock-per-machine.nsh"

Name "${PRODUCTNAME}"
OutFile "${PACKAGE_FILE}"
; Without InstallDir "$INSTDIR" is empty until .onInit, except for /D=. Any text there would lose the letters that no path has.
; A file that can't be replaced sets the error flag, and PUT looks at that. Otherwise a window offers "Ignore", which /S takes by itself.
SetOverwrite try
BrandingText "${PUBLISHER}"
ShowInstDetails nevershow
ShowUninstDetails nevershow
Icon "app.ico"
UninstallIcon "app.ico"
!define MUI_ICON "app.ico"
!define MUI_UNICON "app.ico"
VIProductVersion "${VERSION_NUMBERS}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME} installer"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "${PUBLISHER}"

; ---- The windows ----
!define MUI_PAGE_CUSTOMFUNCTION_PRE NotWhenPassive
!define MUI_WELCOMEPAGE_TITLE "Install ${PRODUCTNAME} ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "${SUMMARY}.$\r$\n$\r$\n${PRODUCTNAME} is installed for everybody who uses this PC. If it is running, it is closed first.$\r$\n$\r$\nClick Install to begin."
!define MUI_WELCOMEFINISHPAGE_BITMAP_NOSTRETCH
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE NotWhenPassive
!define MUI_FINISHPAGE_TITLE "${PRODUCTNAME} is installed"
!define MUI_FINISHPAGE_TEXT "You find it in the Start menu."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start ${PRODUCTNAME}"
!define MUI_FINISHPAGE_RUN_FUNCTION StartApp
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Put a shortcut on the desktop"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!insertmacro MUI_PAGE_FINISH
UninstPage custom un.Ask un.Asked
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; ---- The start ----
!macro READ_OPTION _NAME _VAR
  ClearErrors
  ${GetOptions} $CMDLINE "${_NAME}" $0
  ${If} ${Errors}
    StrCpy ${_VAR} 0
  ${Else}
    StrCpy ${_VAR} 1
  ${EndIf}
!macroend

!macro BEGIN
  SetShellVarContext all
  SetRegView 64
  StrCpy $MenuFolder "$SMPROGRAMS"
  StrCpy $DesktopFolder "$DESKTOP"
  StrCpy $ProgramFolder "$PROGRAMFILES64"
  StrCpy $Waited 0
  !ifdef PADDOCK_TEST_HARNESS
    ReadEnvStr $MenuFolder PADDOCK_STUB_MENU
    ReadEnvStr $DesktopFolder PADDOCK_STUB_DESKTOP
    ReadEnvStr $ProgramFolder PADDOCK_STUB_ROOT
  !endif
  !insertmacro READ_OPTION "/P" $PassiveMode
!macroend

Function .onInit
  !insertmacro BEGIN
  !insertmacro READ_OPTION "/UPDATE" $UpdateMode
  ReadRegStr $InstalledIn ${PADDOCK_HIVE} "${UNINSTKEY}" "InstallLocation"
  ; The installers from before this one wrote it between quotes.
  StrCpy $OlderForm 0
  StrCpy $0 $InstalledIn 1
  ${If} $0 == '"'
    StrCpy $OlderForm 1
    StrCpy $InstalledIn $InstalledIn -1 1
  ${EndIf}
  StrCpy $FolderNotRead 0
  ${If} $INSTDIR == ""
    ; NSIS takes only a folder like C:\one\two, and cuts any other off $CMDLINE without a word. Windows still has the whole line.
    System::Call 'kernel32::GetCommandLineW() w.r0'
    ${StrLoc} $1 $0 " /D=" ">"
    ; Some shells put the whole option between quotes.
    ${StrLoc} $2 $0 '"/D=' ">"
    ${If} "$1$2" != ""
      StrCpy $FolderNotRead 1
    ${EndIf}
    StrCpy $INSTDIR $InstalledIn
    ${If} $INSTDIR == ""
      StrCpy $INSTDIR "$ProgramFolder\${PRODUCTNAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro BEGIN
  ; Only a new installer updates, never the old uninstaller.
  StrCpy $UpdateMode 0
  ; Only a person who sees the box can say so.
  StrCpy $DeleteData 0
  StrCpy $DataStays ""
  !ifdef PADDOCK_TEST_HARNESS
    ReadEnvStr $DeleteData PADDOCK_STUB_DELETE_DATA
  !endif
FunctionEnd

Function NotWhenPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

Function un.Ask
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "Uninstall ${PRODUCTNAME}" "The app is removed for everybody who uses this PC."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 20u "If ${PRODUCTNAME} is running, it is closed first."
  Pop $0
  ${NSD_CreateCheckbox} 0 28u 100% 12u "&Delete my data too"
  Pop $DataBox
  ${NSD_CreateLabel} 12u 42u -12u 40u "Everything in AppData\Local\${PRODUCTNAME}: settings, what the app has saved, and its logs. It can't be brought back. Without the tick it stays for the next install. The data of other users of this PC always stays."
  Pop $0
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${WM_SETTEXT} 0 "STR:$(^UninstallBtn)"
  nsDialogs::Show
FunctionEnd

Function un.Asked
  ${NSD_GetState} $DataBox $DeleteData
FunctionEnd

; ---- Files ----
; Does a step until it works. A virus scanner, or Windows on Arm, may read a file for a moment.
!macro UNTIL_DONE _STEP _FILE _OTHERWISE
  ${Do}
    ClearErrors
    ${_STEP}
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    ${If} $Waited >= 50
      StrCpy $R0 "${_FILE}"
      Call ${_OTHERWISE}
    ${EndIf}
    IntOp $Waited $Waited + 1
    Sleep 100
  ${Loop}
!macroend

!macro PUT _FOLDER _NAME _FROM
  SetOutPath "${_FOLDER}"
  ; Otherwise a file with the read-only mark, for example from a backup, would count as in use for ever.
  SetFileAttributes "${_FOLDER}\${_NAME}" NORMAL
  !insertmacro UNTIL_DONE `File "/oname=${_NAME}" "${_FROM}"` "${_FOLDER}\${_NAME}" NotWhole
!macroend

!macro TAKE _FILE
  !insertmacro UNTIL_DONE `Delete "${_FILE}"` "${_FILE}" un.NotGone
!macroend

; $R0: the file.
Function NotWhole
  !insertmacro PADDOCK_ABORT "${PRODUCTNAME} is not installed completely: $R0 is in use or could not be written. Restart Windows and run this installer again." ${PADDOCK_LEVEL_NOT_WHOLE} ""
FunctionEnd

; What is left can be uninstalled again: the entry in Settings > Apps and uninstall.exe go last.
Function un.NotGone
  !insertmacro PADDOCK_ABORT "${PRODUCTNAME} is not uninstalled completely: $R0 is in use. Restart Windows and uninstall ${PRODUCTNAME} again." ${PADDOCK_LEVEL_NOT_WHOLE} ""
FunctionEnd

; Everything else that stops an install: the user, or a disk that is full while a file is written.
Function .onInstFailed
  ${If} $PaddockHaveSetup == 1
    !insertmacro _PADDOCK_NOTE "the installer stopped before its end. Make room on the disk if it is full, and run the installer again"
  ${EndIf}
FunctionEnd

; ---- Parts of the app ----
; Windows shows a notification only for a program whose shortcut carries its id.
!macro SHORTCUT _FILE
  ClearErrors
  CreateShortcut "${_FILE}" "$INSTDIR\${MAINBINARYNAME}.exe"
  ${If} ${Errors}
    ; The app is installed and works without it.
    !insertmacro _PADDOCK_NOTE "the shortcut ${_FILE} could not be made"
    !insertmacro _PADDOCK_TEST_LOG "NOTE no shortcut ${_FILE}"
    ${If} $PassiveMode != 1
      MessageBox MB_ICONEXCLAMATION|MB_OK "The shortcut ${_FILE} could not be made. ${PRODUCTNAME} is installed: start it from $INSTDIR, or run this installer again." /SD IDOK
    ${EndIf}
  ${EndIf}
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
  ${If} $0 P<> 0
    ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
    ${If} $1 P<> 0
      ${IPersistFile::Load} $1 '("${_FILE}", 2)' ; 2: to read and write
      ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}",.r2)'
      ${If} $2 P<> 0
        System::Call 'Oleaut32::SysAllocString(w "${BUNDLEID}") p.r3'
        System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r4'
        System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_BSTR},,&p${NSIS_PTR_SIZE} $3)p.r5'
        ${IPropertyStore::SetValue} $2 '($4,$5)'
        ${IPropertyStore::Commit} $2 ""
        System::Call 'Oleaut32::SysFreeString(p r3)'
        System::Free $4
        System::Free $5
        ${IUnknown::Release} $2 ""
        ${IPersistFile::Save} $1 '("${_FILE}",1)'
      ${EndIf}
      ${IUnknown::Release} $1 ""
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
!macroend

; `_KEY` opens what it is given with the app.
!macro OPENS _KEY
  WriteRegStr ${PADDOCK_HIVE} "${_KEY}\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
  WriteRegStr ${PADDOCK_HIVE} "${_KEY}\shell\open\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'
!macroend

; A kind of file. The app opens it when no other program did so before; otherwise it is in the list of "Open with".
!macro FILE_TYPE _EXTENSION _NAME
  WriteRegStr ${PADDOCK_HIVE} "${CLASSES}\${BUNDLEID}.${_EXTENSION}" "" "${_NAME}"
  !insertmacro OPENS "${CLASSES}\${BUNDLEID}.${_EXTENSION}"
  WriteRegStr ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}\OpenWithProgids" "${BUNDLEID}.${_EXTENSION}" ""
  ReadRegStr $0 ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}" ""
  ${If} $0 == ""
    WriteRegStr ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}" "" "${BUNDLEID}.${_EXTENSION}"
  ${EndIf}
!macroend

!macro FILE_TYPE_GONE _EXTENSION
  DeleteRegKey ${PADDOCK_HIVE} "${CLASSES}\${BUNDLEID}.${_EXTENSION}"
  DeleteRegValue ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}\OpenWithProgids" "${BUNDLEID}.${_EXTENSION}"
  ReadRegStr $0 ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}" ""
  ${If} $0 == "${BUNDLEID}.${_EXTENSION}"
    DeleteRegValue ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}" ""
  ${EndIf}
  DeleteRegKey /ifempty ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}\OpenWithProgids"
  DeleteRegKey /ifempty ${PADDOCK_HIVE} "${CLASSES}\.${_EXTENSION}"
!macroend

!macro LINK _SCHEME
  WriteRegStr ${PADDOCK_HIVE} "${CLASSES}\${_SCHEME}" "" "URL:${PRODUCTNAME}"
  WriteRegStr ${PADDOCK_HIVE} "${CLASSES}\${_SCHEME}" "URL Protocol" ""
  !insertmacro OPENS "${CLASSES}\${_SCHEME}"
!macroend

; Only while the links still open this app.
!macro LINK_GONE _SCHEME
  ReadRegStr $0 ${PADDOCK_HIVE} "${CLASSES}\${_SCHEME}\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'
    DeleteRegKey ${PADDOCK_HIVE} "${CLASSES}\${_SCHEME}"
  ${EndIf}
!macroend

; Explorer reads file types again.
!macro TYPES_CHANGED
  !ifndef PADDOCK_TEST_HARNESS
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  !endif
!macroend

Function DesktopShortcut
  !insertmacro SHORTCUT "$DesktopFolder\${PRODUCTNAME}.lnk"
FunctionEnd

; As the user at the desktop, not as the administrator who runs this.
Function StartApp
  !insertmacro _PADDOCK_START_AS_USER "$INSTDIR\${MAINBINARYNAME}.exe"
FunctionEnd

; ---- The services ----
; `[windows.helper]` in bundle.toml runs from a protected copy in a folder of its own, `[windows.service]` from the app's folder.
!ifdef HELPER | SERVICE_PROGRAM
!ifdef PADDOCK_TEST_HARNESS
  !define SERVICES "${SOFTWARE}\Services"
  !define SC "$INSTDIR\${MAINBINARYNAME}.exe"
!else
  !define SERVICES "SYSTEM\CurrentControlSet\Services"
  !define SC "$SYSDIR\sc.exe"
!endif
; 1: the programs of the folder may be started.
Var FolderIsSafe

!macro SERVICE_IN _VAR _SERVICE
  ReadRegStr ${_VAR} ${PADDOCK_HIVE} "${SERVICES}\${_SERVICE}" "ImagePath"
!macroend

; $0: how it ended, or "timeout" when it said nothing for two minutes and was ended.
!macro PROGRAM_CALL _PROGRAM _WORDS
  DetailPrint "${_PROGRAM} ${_WORDS}"
  nsExec::ExecToLog /TIMEOUT=120000 '"${_PROGRAM}" ${_WORDS}'
  Pop $0
  DetailPrint "exit code: $0"
!macroend

; Only one that is there: nobody but the user switches it on. The app runs with the older one too, and offers the update again.
!macro HELPER_REFRESHED
  !insertmacro SERVICE_IN $0 "${HELPER_SERVICE}"
  ${If} $0 != ""
    !insertmacro PROGRAM_CALL "$INSTDIR\${HELPER}" refresh
    ${If} $0 != 0
      !insertmacro _PADDOCK_NOTE "the helper with administrator rights was not updated (code $0). ${PRODUCTNAME} offers it in its settings"
    ${EndIf}
  ${EndIf}
!macroend

; How often Windows is asked, twice a second, whether the service has ended.
!ifdef PADDOCK_TEST_HARNESS
  !define SERVICE_ASKED 4
!else
  !define SERVICE_ASKED 240
!endif

; The last step before the files: until here a refusal has replaced nothing. While the service runs, Windows doesn't let its file be replaced.
; Windows' own tool stops it by its name, so nothing depends on what the installed version knows. It is asked until nothing runs any more.
; Compared as text: as a number, NSIS takes "error" and "timeout" for 0.
!macro SERVICE_STOPPED
  !insertmacro SERVICE_IN $0 "${SERVICE_NAME}"
  ${If} $0 != ""
    StrCpy $2 0
    ${Do}
      !insertmacro PROGRAM_CALL "${SC}" "stop ${SERVICE_NAME}"
      ${If} $0 == 1062 ; it doesn't run
      ${OrIf} $0 == 1060 ; there is none any more
        ${ExitDo}
      ${EndIf}
      IntOp $2 $2 + 1
      StrCpy $1 $0
      ${If} $0 == 0 ; it was told to stop
      ${OrIf} $0 == 1061 ; it is about to stop or to run
        ${If} $2 < ${SERVICE_ASKED}
          StrCpy $1 ""
        ${EndIf}
      ${EndIf}
      ${If} $1 != ""
        !insertmacro PADDOCK_ABORT "${PRODUCTNAME} is not installed: its service could not be stopped (code $1). No file was replaced. Restart Windows and run this installer again." ${PADDOCK_LEVEL_TOOL_FAILED} "$INSTDIR\${MAINBINARYNAME}.exe"
      ${EndIf}
      Sleep 500
    ${Loop}
  ${EndIf}
!macroend

; The person is told when the service could not be made or started. Windows answers as soon as it begins to start: one that ends right after
; that isn't seen here.
!macro SERVICE_STEP _PROGRAM _STEP _WORDS
  !insertmacro PROGRAM_CALL "${_PROGRAM}" "${_STEP}${_WORDS}"
  ${If} $0 != 0
  ${AndIf} $0 != 1056 ; it runs already
    StrCpy $2 "${_STEP} ended with code $0"
    ${If} $0 == 1060
      StrCpy $2 "Windows knows no service of this name"
    ${EndIf}
    !insertmacro _PADDOCK_NOTE "the service does not run: $2. Start ${PRODUCTNAME}, which can repair it"
    !insertmacro _PADDOCK_TEST_LOG "NOTE the service does not run: $2"
    ${If} $PassiveMode != 1
      MessageBox MB_ICONEXCLAMATION|MB_OK "${PRODUCTNAME} is installed, but its service does not run: $2. Start ${PRODUCTNAME}, which can repair it." /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend

; The first installation makes the service, with its program. An update starts it by its name when it starts with Windows, and makes none: a
; service that is missing is told.
!macro SERVICE_RUNS
  ${If} $InstalledIn == ""
    !insertmacro SERVICE_STEP "$INSTDIR\${SERVICE_PROGRAM}" "install" ""
  ${Else}
    ReadRegDWORD $2 ${PADDOCK_HIVE} "${SERVICES}\${SERVICE_NAME}" "Start"
    ${If} $2 <> 3 ; by hand
    ${AndIf} $2 <> 4 ; off
      !insertmacro SERVICE_STEP "${SC}" "start" " ${SERVICE_NAME}"
    ${EndIf}
  ${EndIf}
!macroend

; Before the first file goes. Afterwards nobody could remove the service. Its program is asked whether the service is there or not: it takes
; the service away first, so when it stopped after that, the next uninstall has the rest to do. _WHAT: "helper" or "service".
!macro SERVICE_GONE _WHAT _PROGRAM _SERVICE
  StrCpy $1 "error"
  ${If} $FolderIsSafe = 1
  ${AndIf} ${FileExists} "$INSTDIR\${_PROGRAM}"
    !insertmacro PROGRAM_CALL "$INSTDIR\${_PROGRAM}" uninstall
    StrCpy $1 $0
  ${EndIf}
  ; Nobody could ask it: nothing of the folder may run, or the program is gone, or Windows can't start it.
  ${If} $1 == "error"
    !insertmacro SERVICE_IN $0 "${_SERVICE}"
    StrCpy $1 0
    ${If} $0 != ""
      ; Windows' own tool can take the service away. A service that doesn't stop is gone after the next restart, so only the second
      ; answer counts.
      !insertmacro PROGRAM_CALL "${SC}" "stop ${_SERVICE}"
      !insertmacro PROGRAM_CALL "${SC}" "delete ${_SERVICE}"
      StrCpy $1 $0
    ${EndIf}
    ; Also without a program and without a service: an uninstall before this one may have stopped in between.
    ${If} $1 == 0
      DetailPrint "NOTE the ${_WHAT} could not be asked: its files may still be there"
      !insertmacro _PADDOCK_TEST_LOG "NOTE the ${_WHAT} could not be asked: its files may still be there"
      MessageBox MB_ICONEXCLAMATION|MB_OK "The ${_WHAT} of ${PRODUCTNAME} could not be asked to remove its own files, so some may be left. It is not registered with Windows any more and does nothing. After a restart of Windows you can delete what you find: the folders with ${PRODUCTNAME} in their names, in Program Files and in ProgramData." /SD IDOK
    ${EndIf}
  ${EndIf}
  ${If} $1 != 0
    ${If} $PaddockHaveSetup == 1
      !insertmacro _PADDOCK_NOTE "the ${_WHAT} could not be removed (code $1)"
    ${EndIf}
    !insertmacro PADDOCK_ABORT "${PRODUCTNAME} is not uninstalled: its ${_WHAT} could not be removed (code $1). Restart Windows and uninstall ${PRODUCTNAME} again. If that does not help, run the installer of ${PRODUCTNAME} once more and uninstall it then." ${PADDOCK_LEVEL_TOOL_FAILED} ""
  ${EndIf}
!macroend
!endif

; ---- Install ----
Section Install
  !insertmacro PADDOCK_INSTALLING
  ${If} $FolderNotRead = 1
    !insertmacro PADDOCK_ABORT "Install ${PRODUCTNAME} in Program Files. The folder behind /D= can't be used. Write it like $ProgramFolder\${PRODUCTNAME}, without quotes." ${PADDOCK_LEVEL_BAD_DIR} ""
  ${EndIf}
  ; Nothing is taken over from it, and only its own uninstaller knows what belongs to it.
  ${If} $OlderForm = 1
  ${AndIf} ${FileExists} "$InstalledIn\uninstall.exe"
    ; The reason is written beside that app, not into the folder behind /D=, which nobody has checked yet.
    StrCpy $INSTDIR $InstalledIn
    !insertmacro PADDOCK_ABORT "Uninstall the older ${PRODUCTNAME} first (Settings > Apps), then run this installer again." ${PADDOCK_LEVEL_OLDER_FORM} ""
  ${EndIf}
  ; A second copy would take the place of the first one in Settings > Apps, and nobody could remove the first one.
  ${If} $InstalledIn != ""
  ${AndIf} $InstalledIn != $INSTDIR
  ${AndIf} ${FileExists} "$InstalledIn\uninstall.exe"
    StrCpy $INSTDIR $InstalledIn
    !insertmacro PADDOCK_ABORT "${PRODUCTNAME} is already installed in $INSTDIR. Install it there, or uninstall it first." ${PADDOCK_LEVEL_ELSEWHERE} ""
  ${EndIf}
  !insertmacro PADDOCK_CHECK_DIR
  !insertmacro PADDOCK_NOT_OLDER "${VERSION}"
  !insertmacro PADDOCK_GUARD_PER_USER
  !insertmacro PADDOCK_STOP_ALL
  !ifdef SERVICE_PROGRAM
    !insertmacro SERVICE_STOPPED
  !endif

  ; First the names, then the files. When this install stops half way, the next one and the uninstall know what it had written.
  File "/oname=$PLUGINSDIR\${APP_LIST}" "${APP_LIST}"
  SetOutPath "$INSTDIR"
  ; The first call that finds the folder: it makes updates\ with the log in it.
  !insertmacro _PADDOCK_RUN 'add-files --dir "$R5" --list "$PLUGINSDIR\${APP_LIST}"' ANSWERED_BELOW
  ${If} $0 != 0
    StrCpy $R0 "$INSTDIR\${APP_LIST}"
    Call NotWhole
  ${EndIf}
  !insertmacro APP_FILES
  SetOutPath "$INSTDIR"
  !insertmacro APP_ENTRIES
  !insertmacro TYPES_CHANGED
  !insertmacro SHORTCUT "$MenuFolder\${PRODUCTNAME}.lnk"
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
    ReadRegStr $0 ${PADDOCK_HIVE} "${UNINSTKEY}" "UninstallString"
    ${If} $0 == ""
      Call DesktopShortcut
    ${EndIf}
  ${EndIf}

  SetFileAttributes "$INSTDIR\uninstall.exe" NORMAL
  !insertmacro UNTIL_DONE `WriteUninstaller "$INSTDIR\uninstall.exe"` "$INSTDIR\uninstall.exe" NotWhole
  ClearErrors
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\${MAINBINARYNAME}.exe"
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr ${PADDOCK_HIVE} "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD ${PADDOCK_HIVE} "${UNINSTKEY}" "EstimatedSize" ${SIZE_KIB}
  WriteRegDWORD ${PADDOCK_HIVE} "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD ${PADDOCK_HIVE} "${UNINSTKEY}" "NoRepair" 1
  ${If} ${Errors}
    StrCpy $R0 "The entry in Settings > Apps"
    Call NotWhole
  ${EndIf}

  ; Behind the entry in Settings > Apps: when Windows Security takes the tool away, the app can still be uninstalled.
  ; What an older version had and this one doesn't have goes.
  !insertmacro _PADDOCK_RUN 'clean-files --dir "$R5" --keep "$PLUGINSDIR\${APP_LIST}"' "files of an older version may be left. The next install tries again"
  SetOutPath "$INSTDIR"
  !insertmacro PADDOCK_INSTALL_SETUP
  !insertmacro PADDOCK_CLEAN_RUN_VALUES
  !ifdef HELPER
    !insertmacro HELPER_REFRESHED
  !endif
  !ifdef SERVICE_PROGRAM
    !insertmacro SERVICE_RUNS
  !endif
  !insertmacro PADDOCK_FINISH_INSTALL
SectionEnd

Function .onInstSuccess
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
    ClearErrors
    ${GetOptions} $CMDLINE "/R" $0
    ${IfNot} ${Errors}
      Call StartApp
    ${EndIf}
  ${EndIf}
FunctionEnd

; ---- Uninstall ----
Section Uninstall
  !insertmacro PADDOCK_INSTALLING
  !insertmacro PADDOCK_REFUSE_IN_PLACE
  ; For the steps of an app that start one of its programs: they do so only after 0.
  !insertmacro PADDOCK_DIR_ACCEPTED
  !ifdef HELPER | SERVICE_PROGRAM
    StrCpy $FolderIsSafe 0
    ${If} $0 == 0
      StrCpy $FolderIsSafe 1
    ${EndIf}
  !endif
  !insertmacro PADDOCK_STOP_ALL
  !ifdef SERVICE_PROGRAM
    !insertmacro SERVICE_GONE "service" "${SERVICE_PROGRAM}" "${SERVICE_NAME}"
  !endif
  !ifdef HELPER
    !insertmacro SERVICE_GONE "helper" "${HELPER}" "${HELPER_SERVICE}"
  !endif

  ; While the installed tool is there: the user at the desktop runs it.
  ${If} $DeleteData = 1
    !insertmacro _PADDOCK_RUN 'remove-data --dir "$R5" --folder "${PRODUCTNAME}"' ANSWERED_BELOW
    ${If} $0 == 5
      StrCpy $DataStays "but not all of your data could be deleted. Another program may have a file of it open."
    ${ElseIf} $0 != 0
      StrCpy $DataStays "but your data is still there: nobody could be asked to delete it in your name (code $0)."
    ${EndIf}
  ${EndIf}

  !insertmacro APP_FILES_GONE
  ; What stayed at an update, because a program held it. Without an answer from the tool the uninstall goes on, as everywhere.
  !insertmacro _PADDOCK_RUN 'clean-files --dir "$R5"' ANSWERED_BELOW
  ${If} $0 == 5
    StrCpy $R0 "a file of an older version"
    Call un.NotGone
  ${ElseIf} $0 != 0
    DetailPrint "NOTE files of an older version may be left (code $0)"
  ${EndIf}
  !insertmacro APP_ENTRIES_GONE
  !insertmacro TYPES_CHANGED
  !insertmacro TAKE "$MenuFolder\${PRODUCTNAME}.lnk"
  !insertmacro TAKE "$DesktopFolder\${PRODUCTNAME}.lnk"
  !insertmacro PADDOCK_CLEAN_RUN_VALUES
  ; The user at the desktop may have run it a moment ago, for the data.
  !insertmacro TAKE "$INSTDIR\paddock-setup.exe"
  !insertmacro TAKE "$INSTDIR\${APP_LIST}"
  !insertmacro PADDOCK_REMOVE_PROGRAM_FILES
  DeleteRegKey ${PADDOCK_HIVE} "${UNINSTKEY}"
  SetOutPath "$TEMP"
  ; It removes uninstall.exe and the folder, and says when they stay.
  !insertmacro PADDOCK_FINISH_UNINSTALL
  ${If} $DataStays != ""
    !insertmacro _PADDOCK_TEST_LOG "NOTE the data stays: $DataStays"
    MessageBox MB_ICONEXCLAMATION|MB_OK "${PRODUCTNAME} is uninstalled, $DataStays To delete it, press Windows+R, enter %LOCALAPPDATA% and delete the folder ${PRODUCTNAME} there." /SD IDOK
  ${EndIf}
SectionEnd
