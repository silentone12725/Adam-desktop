; The native app's Windows installer (per user). It takes the place of the Electron installer's install: the same folder
; and program name, so shortcuts, link associations and launch at login keep working.
;
; The old version's own uninstaller is deliberately not run: depending on its version a silent run of it deletes the
; user's settings and sign-in. Its files and its entry in "Apps" are removed here instead. Nothing under
; %APPDATA%\adam or %LOCALAPPDATA%\adam is touched.
;
; makensis -DVERSION=x -DSTAGE=dir -DOUT=file -DREPO=dir -DUNLIST=files.nsh scripts/native-installer.nsi
Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!define APP_EXECUTABLE_FILENAME "Adam.exe"
!include "${REPO}/electron/nsis/installer.nsh"

!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Adam"
OutFile "${OUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Adam"
SetCompressor /SOLID lzma
!define MUI_ICON "${REPO}/electron/icon.ico"
!define MUI_UNICON "${REPO}/electron/icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Adam.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Removes an Electron install found under the "Apps" list of HIVE, and installs into its folder.
!macro TakeOver HIVE
  StrCpy $0 0
  ${Do}
    EnumRegKey $1 ${HIVE} "${UNKEY}" $0
    ${If} $1 == ""
      ${ExitDo}
    ${EndIf}
    IntOp $0 $0 + 1
    ReadRegStr $2 ${HIVE} "${UNKEY}\$1" "DisplayName"
    ReadRegStr $3 ${HIVE} "${UNKEY}\$1" "UninstallString"
    StrCpy $4 $2 5
    ${If} $4 == "Adam "
      ; "C:\...\Uninstall Adam.exe" /currentuser  ->  C:\...
      StrCpy $5 $3 "" 1
      StrLen $6 $5
      StrCpy $7 0
      ${Do}
        StrCpy $8 $5 1 $7
        ${If} $8 == '"'
          ${ExitDo}
        ${EndIf}
        IntOp $7 $7 + 1
      ${LoopUntil} $7 >= $6
      StrCpy $5 $5 $7
      ${If} ${FileExists} "$5"
        ${GetParent} "$5" $9
        ; Only a folder that is plainly the Electron app is emptied.
        ${If} ${FileExists} "$9\resources\app.asar"
        ${AndIf} ${FileExists} "$9\Adam.exe"
          DetailPrint "Removing the earlier version in $9"
          ClearErrors
          RMDir /r "$9\resources"
          RMDir /r "$9\locales"
          Delete "$9\*.pak"
          Delete "$9\*.dll"
          Delete "$9\*.bin"
          Delete "$9\*.dat"
          Delete "$9\*.json"
          Delete "$9\LICENSE*"
          Delete "$9\Adam.exe"
          Delete "$9\Uninstall Adam.exe"
          RMDir "$9"
          DeleteRegKey ${HIVE} "${UNKEY}\$1"
          DeleteRegKey ${HIVE} "Software\$1"
          IntOp $0 $0 - 1
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${Loop}
!macroend

; Launch at login under the Electron app's name becomes ours, with its "start in the tray" choice.
!macro TakeRunEntry NAME
  ReadRegStr $1 HKCU "${RUNKEY}" "${NAME}"
  ${If} $1 != ""
    StrCpy $2 $1 "" -8
    ${If} $2 == "--hidden"
      WriteRegStr HKCU "${RUNKEY}" "Adam" '"$INSTDIR\Adam.exe" --hidden'
    ${Else}
      WriteRegStr HKCU "${RUNKEY}" "Adam" '"$INSTDIR\Adam.exe"'
    ${EndIf}
    DeleteRegValue HKCU "${RUNKEY}" "${NAME}"
  ${EndIf}
!macroend

!macro StopAdam
  ; Asked first, then ended: files in use could not be replaced.
  nsExec::Exec 'taskkill /IM Adam.exe'
  Sleep 1500
  nsExec::Exec 'taskkill /F /T /IM Adam.exe'
  Sleep 500
!macroend

!include FileFunc.nsh

; Adam is offered in "Open with" for the files it plays. No extension's default is written: only Adam's own keys
; (Applications\Adam.exe, the AdamMedia type) and, under each extension, the one value naming that type.
!macro AdamMediaTypes DO
  !insertmacro ${DO} "flac"
  !insertmacro ${DO} "mp3"
  !insertmacro ${DO} "m4a"
  !insertmacro ${DO} "m4b"
  !insertmacro ${DO} "aac"
  !insertmacro ${DO} "ogg"
  !insertmacro ${DO} "oga"
  !insertmacro ${DO} "opus"
  !insertmacro ${DO} "wav"
  !insertmacro ${DO} "aif"
  !insertmacro ${DO} "aiff"
  !insertmacro ${DO} "caf"
  !insertmacro ${DO} "wma"
  !insertmacro ${DO} "wv"
  !insertmacro ${DO} "ape"
  !insertmacro ${DO} "tta"
  !insertmacro ${DO} "ac3"
  !insertmacro ${DO} "mp4"
  !insertmacro ${DO} "m4v"
  !insertmacro ${DO} "mkv"
  !insertmacro ${DO} "webm"
  !insertmacro ${DO} "mov"
  !insertmacro ${DO} "avi"
  !insertmacro ${DO} "wmv"
  !insertmacro ${DO} "mpg"
  !insertmacro ${DO} "mpeg"
  !insertmacro ${DO} "ts"
  !insertmacro ${DO} "m2ts"
  !insertmacro ${DO} "ogv"
!macroend

!macro AdamOpenWith EXT
  WriteRegStr HKCU "Software\Classes\.${EXT}\OpenWithProgids" "AdamMedia" ""
  WriteRegStr HKCU "Software\Classes\Applications\Adam.exe\SupportedTypes" ".${EXT}" ""
  WriteRegStr HKCU "Software\Adam\Capabilities\FileAssociations" ".${EXT}" "AdamMedia"
!macroend

!macro AdamOpenWithRemove EXT
  DeleteRegValue HKCU "Software\Classes\.${EXT}\OpenWithProgids" "AdamMedia"
!macroend

Section
  !insertmacro StopAdam
  !insertmacro TakeOver HKCU
  SetOutPath "$INSTDIR"
  File /r "${STAGE}/*.*"
  WriteUninstaller "$INSTDIR\Uninstall Adam.exe"
  CreateShortcut "$SMPROGRAMS\Adam.lnk" "$INSTDIR\Adam.exe"
  ; An update (the app passes /UPDATE) does not bring back a desktop shortcut the user removed.
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${If} ${Errors}
    CreateShortcut "$DESKTOP\Adam.lnk" "$INSTDIR\Adam.exe"
  ${EndIf}
  WriteRegStr HKCU "${UNKEY}\AdamNative" "DisplayName" "Adam ${VERSION}"
  WriteRegStr HKCU "${UNKEY}\AdamNative" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNKEY}\AdamNative" "DisplayIcon" "$INSTDIR\Adam.exe"
  WriteRegStr HKCU "${UNKEY}\AdamNative" "Publisher" "Silent One"
  WriteRegStr HKCU "${UNKEY}\AdamNative" "UninstallString" '"$INSTDIR\Uninstall Adam.exe"'
  WriteRegStr HKCU "${UNKEY}\AdamNative" "QuietUninstallString" '"$INSTDIR\Uninstall Adam.exe" /S'
  WriteRegDWORD HKCU "${UNKEY}\AdamNative" "NoModify" 1
  WriteRegDWORD HKCU "${UNKEY}\AdamNative" "NoRepair" 1
  !insertmacro TakeRunEntry "io.github.silentone12725.Adam"
  !insertmacro TakeRunEntry "electron.app.Adam"
  WriteRegStr HKCU "Software\Classes\AdamMedia" "" "Media file"
  WriteRegStr HKCU "Software\Classes\AdamMedia\DefaultIcon" "" "$INSTDIR\Adam.exe,0"
  WriteRegStr HKCU "Software\Classes\AdamMedia\shell\open\command" "" '"$INSTDIR\Adam.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\Applications\Adam.exe" "FriendlyAppName" "Adam"
  WriteRegStr HKCU "Software\Classes\Applications\Adam.exe\shell\open\command" "" '"$INSTDIR\Adam.exe" "%1"'
  !insertmacro AdamMediaTypes AdamOpenWith
  !insertmacro customInstall
SectionEnd

Section "Uninstall"
  !insertmacro StopAdam
  ; Settings and sign-in are kept unless asked otherwise; a silent uninstall keeps them.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Also delete your Adam settings, Apple Music sign-in and caches?" /SD IDNO IDNO keep
    RMDir /r "$APPDATA\adam"
    RMDir /r "$LOCALAPPDATA\adam"
    RMDir /r "$APPDATA\adam-native"
  keep:
  ; Only what was installed (the list is written by package-native-windows.sh): the folder may hold the user's own files.
  !include "${UNLIST}"
  Delete "$INSTDIR\Uninstall Adam.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Adam.lnk"
  Delete "$DESKTOP\Adam.lnk"
  DeleteRegValue HKCU "${RUNKEY}" "Adam"
  DeleteRegKey HKCU "${UNKEY}\AdamNative"
  ; The schemes electron/nsis/installer.nsh registered.
  !insertmacro AdamSchemeRemove "adam"
  !insertmacro AdamSchemeRemove "music"
  !insertmacro AdamSchemeRemove "musics"
  !insertmacro AdamSchemeRemove "itms"
  !insertmacro AdamSchemeRemove "itmss"
  !insertmacro AdamSchemeRemove "itunes"
  !insertmacro AdamSchemeRemove "itals"
  !insertmacro AdamSchemeRemove "italss"
  !insertmacro AdamSchemeRemove "itvls"
  !insertmacro AdamSchemeRemove "itvlss"
  !insertmacro AdamSchemeRemove "itsradio"
  !insertmacro AdamSchemeRemove "itunesradio"
  !insertmacro AdamSchemeRemove "daap"
  !insertmacro AdamSchemeRemove "itpc"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.daap"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itals"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.italss"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itls"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itlss"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itms"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itmss"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itpc"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itsradio"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itvls"
  !insertmacro AdamSchemeRemove "itunes.assocprotocol.itvlss"
  DeleteRegValue HKCU "Software\RegisteredApplications" "Adam"
  DeleteRegKey HKCU "Software\Adam"
  DeleteRegKey HKCU "Software\Classes\AdamURL"
  !insertmacro AdamMediaTypes AdamOpenWithRemove
  DeleteRegKey HKCU "Software\Classes\AdamMedia"
  DeleteRegKey HKCU "Software\Classes\Applications\Adam.exe"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
