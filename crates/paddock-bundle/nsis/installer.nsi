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
; "$INSTDIR" is this until somebody chose a folder.
!define NO_FOLDER "?"

Var UpdateMode
Var PassiveMode
Var MenuFolder
Var DesktopFolder
!include "paddock-per-machine.nsh"

Name "${PRODUCTNAME}"
OutFile "${PACKAGE_FILE}"
InstallDir "${NO_FOLDER}"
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
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.NotWhenPassive
!insertmacro MUI_UNPAGE_CONFIRM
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
  !ifdef PADDOCK_TEST_HARNESS
    ReadEnvStr $MenuFolder PADDOCK_STUB_MENU
    ReadEnvStr $DesktopFolder PADDOCK_STUB_DESKTOP
  !endif
  !insertmacro READ_OPTION "/P" $PassiveMode
!macroend

Function .onInit
  !insertmacro BEGIN
  !insertmacro READ_OPTION "/UPDATE" $UpdateMode
  ${If} $INSTDIR == "${NO_FOLDER}"
    ReadRegStr $INSTDIR ${PADDOCK_HIVE} "${UNINSTKEY}" "InstallLocation"
    ${If} $INSTDIR == ""
      StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro BEGIN
  ; Only a new installer updates, never the old uninstaller.
  StrCpy $UpdateMode 0
FunctionEnd

Function NotWhenPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

Function un.NotWhenPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

; ---- Parts of the app ----
; Windows shows a notification only for a program whose shortcut carries its id.
!macro SHORTCUT _FILE
  CreateShortcut "${_FILE}" "$INSTDIR\${MAINBINARYNAME}.exe"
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

; ---- Install ----
Section Install
  !insertmacro PADDOCK_INSTALLING
  !insertmacro PADDOCK_CHECK_DIR
  !insertmacro PADDOCK_NOT_OLDER "${VERSION}"
  !insertmacro PADDOCK_GUARD_PER_USER
  !insertmacro PADDOCK_STOP_ALL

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

  WriteUninstaller "$INSTDIR\uninstall.exe"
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

  ; Behind the entry in Settings > Apps: when Windows Security takes the tool away, the app can still be uninstalled.
  !insertmacro PADDOCK_INSTALL_SETUP
  !insertmacro PADDOCK_CLEAN_RUN_VALUES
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
  !insertmacro PADDOCK_STOP_ALL

  !insertmacro APP_ENTRIES_GONE
  !insertmacro TYPES_CHANGED
  Delete "$MenuFolder\${PRODUCTNAME}.lnk"
  Delete "$DesktopFolder\${PRODUCTNAME}.lnk"
  !insertmacro PADDOCK_CLEAN_RUN_VALUES
  !insertmacro PADDOCK_REMOVE_PROGRAM_FILES
  !insertmacro APP_FILES_GONE
  DeleteRegKey ${PADDOCK_HIVE} "${UNINSTKEY}"
  Delete "$INSTDIR\uninstall.exe"
  SetOutPath "$TEMP"
  RMDir "$INSTDIR"
  !insertmacro PADDOCK_FINISH_UNINSTALL
SectionEnd
