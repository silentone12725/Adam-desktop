; Windows: make Adam a handler for adam:// and every Apple Music scheme it can open (the list matches
; APPLE_SCHEMES in deeplink.mjs; a test keeps them in sync).
;  - Each scheme gets a protocol key (so Settings -> Apps -> Default apps -> Adam lists it) and a capability entry
;    (so Adam is selectable under "Choose defaults by link type").
;  - A scheme that another app already owns is not touched: its protocol key is left alone and Adam is only offered
;    as a choice. Windows decides the final default; pick Adam there if it is not already used.
;  - Uninstall removes only the protocol keys that still point at this install.

; Uninstall: a page with a check box decides whether the per-user data (settings, DRM session, web sign-in, caches)
; goes with the app. It is checked by default, as before. It is not shown for a silent uninstall, an update
; (--updated) or /KEEPDATA; a silent uninstall deletes unless /KEEPDATA is given.
!include nsDialogs.nsh
!include LogicLib.nsh
; The variables and un.* functions exist only in the pass that builds the uninstaller: in the installer pass NSIS
; warns about unused variables and uninstaller code, and electron-builder treats warnings as errors.
!ifdef BUILD_UNINSTALLER
Var AdamDeleteData
Var AdamDataCheck
!endif

!macro customUnWelcomePage
  !insertmacro MUI_UNPAGE_WELCOME
  UninstPage custom un.AdamDataPage un.AdamDataPageLeave
!macroend

!macro customUnInit
  ; Expanded inside un.onInit, after the StdUtils plugin is loaded, so ${isUpdated} is usable here (not in the
  ; functions below, which are compiled while this file is included).
  StrCpy $AdamDeleteData 1
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/KEEPDATA" $R1
  ${IfNot} ${Errors}
    StrCpy $AdamDeleteData 0
  ${EndIf}
  ${If} ${isUpdated}
    StrCpy $AdamDeleteData 0
  ${EndIf}
!macroend

!ifdef BUILD_UNINSTALLER
Function un.AdamDataPage
  ${If} ${Silent}
  ${OrIf} $AdamDeleteData == 0
    Abort
  ${EndIf}
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Abort
  ${EndIf}
  ${NSD_CreateLabel} 0 0 100% 24u "Adam is about to be removed from this computer."
  Pop $0
  ${NSD_CreateCheckbox} 0 32u 100% 12u "Also delete my settings, Apple Music sign-in and caches"
  Pop $AdamDataCheck
  ${NSD_Check} $AdamDataCheck
  ${NSD_CreateLabel} 12u 48u 95% 36u "Leave this unchecked to keep them for a later reinstall. They are per-user folders in %APPDATA%\adam and %LOCALAPPDATA%\adam; you can delete them by hand at any time."
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.AdamDataPageLeave
  ${NSD_GetState} $AdamDataCheck $0
  ${If} $0 == ${BST_CHECKED}
    StrCpy $AdamDeleteData 1
  ${Else}
    StrCpy $AdamDeleteData 0
  ${EndIf}
FunctionEnd
!endif

!macro AdamScheme SCHEME
  Push $0
  ClearErrors
  ReadRegStr $0 HKCR "${SCHEME}" "URL Protocol"
  ${If} ${Errors}
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "" "URL:${SCHEME}"
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\DefaultIcon" "" "$INSTDIR\${APP_EXECUTABLE_FILENAME},0"
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\shell\open\command" "" '"$INSTDIR\${APP_EXECUTABLE_FILENAME}" "%1"'
  ${EndIf}
  WriteRegStr SHCTX "Software\Adam\Capabilities\URLAssociations" "${SCHEME}" "AdamURL"
  Pop $0
!macroend

!macro AdamSchemeRemove SCHEME
  Push $0
  ReadRegStr $0 SHCTX "Software\Classes\${SCHEME}\shell\open\command" ""
  ${If} $0 == '"$INSTDIR\${APP_EXECUTABLE_FILENAME}" "%1"'
    DeleteRegKey SHCTX "Software\Classes\${SCHEME}"
  ${EndIf}
  Pop $0
!macroend

!macro customInstall
  WriteRegStr SHCTX "Software\Classes\AdamURL" "" "Adam link"
  WriteRegStr SHCTX "Software\Classes\AdamURL" "URL Protocol" ""
  WriteRegStr SHCTX "Software\Classes\AdamURL\DefaultIcon" "" "$INSTDIR\${APP_EXECUTABLE_FILENAME},0"
  WriteRegStr SHCTX "Software\Classes\AdamURL\shell\open\command" "" '"$INSTDIR\${APP_EXECUTABLE_FILENAME}" "%1"'
  WriteRegStr SHCTX "Software\Adam\Capabilities" "ApplicationName" "Adam"
  WriteRegStr SHCTX "Software\Adam\Capabilities" "ApplicationDescription" "Apple Music desktop client"
  !insertmacro AdamScheme "adam"
  !insertmacro AdamScheme "music"
  !insertmacro AdamScheme "musics"
  !insertmacro AdamScheme "itms"
  !insertmacro AdamScheme "itmss"
  !insertmacro AdamScheme "itunes"
  !insertmacro AdamScheme "itals"
  !insertmacro AdamScheme "italss"
  !insertmacro AdamScheme "itvls"
  !insertmacro AdamScheme "itvlss"
  !insertmacro AdamScheme "itsradio"
  !insertmacro AdamScheme "itunesradio"
  !insertmacro AdamScheme "daap"
  !insertmacro AdamScheme "itpc"
  !insertmacro AdamScheme "itunes.assocprotocol.daap"
  !insertmacro AdamScheme "itunes.assocprotocol.itals"
  !insertmacro AdamScheme "itunes.assocprotocol.italss"
  !insertmacro AdamScheme "itunes.assocprotocol.itls"
  !insertmacro AdamScheme "itunes.assocprotocol.itlss"
  !insertmacro AdamScheme "itunes.assocprotocol.itms"
  !insertmacro AdamScheme "itunes.assocprotocol.itmss"
  !insertmacro AdamScheme "itunes.assocprotocol.itpc"
  !insertmacro AdamScheme "itunes.assocprotocol.itsradio"
  !insertmacro AdamScheme "itunes.assocprotocol.itvls"
  !insertmacro AdamScheme "itunes.assocprotocol.itvlss"
  WriteRegStr SHCTX "Software\RegisteredApplications" "Adam" "Software\Adam\Capabilities"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro customUnInstall
  ; Settings, the DRM session and its token, the web sign-in and the caches are per-user folders, even for an
  ; all-users install. They are removed unless the user unchecked the box on the uninstall page, or started the
  ; uninstaller with /KEEPDATA. An update (--updated) always keeps them.
  ${If} $AdamDeleteData == 1
  ${AndIfNot} ${isUpdated}
    ${If} $installMode == "all"
      SetShellVarContext current
    ${EndIf}
    RMDir /r "$APPDATA\adam"
    RMDir /r "$LOCALAPPDATA\adam"
    RMDir /r "$LOCALAPPDATA\adam-updater"
    ${If} $installMode == "all"
      SetShellVarContext all
    ${EndIf}
  ${EndIf}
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
  DeleteRegValue SHCTX "Software\RegisteredApplications" "Adam"
  DeleteRegKey SHCTX "Software\Adam"
  DeleteRegKey SHCTX "Software\Classes\AdamURL"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
