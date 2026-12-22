Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

Name "Gear 3D Tiler"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Gear3DTiler"
RequestExecutionLevel user
SetCompressor zlib
VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "Gear 3D Tiler"
VIAddVersionKey "FileDescription" "Gear 3D Tiler Setup"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "LegalCopyright" "Gear"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "Gear 3D Tiler"
    SetShellVarContext current
    ReadRegStr $0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${If} $0 == ""
    ${OrIf} $0 == "0.0.0.0"
        ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
    ${EndIf}
    ${If} $0 == ""
    ${OrIf} $0 == "0.0.0.0"
        InitPluginsDir
        File /oname=$PLUGINSDIR\webview2.exe "${WEBVIEW}"
        DetailPrint "安装 Microsoft Edge WebView2"
        ExecWait '"$PLUGINSDIR\webview2.exe" /silent /install' $1
        ${If} $1 != 0
            MessageBox MB_ICONSTOP "WebView2 安装失败，错误代码 $1。"
            Abort
        ${EndIf}
    ${EndIf}
    SetOutPath "$INSTDIR"
    File "${APP_ROOT}\gear-3dtiler.exe"
    File "${APP_ROOT}\gear-tiler-worker.exe"
    File "${APP_ROOT}\*.dll"
    File "${APP_ROOT}\README.md"
    SetOutPath "$INSTDIR\gdal"
    File /r "${APP_ROOT}\gdal\*"
    SetOutPath "$INSTDIR\engines"
    File /r "${APP_ROOT}\engines\*"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    CreateDirectory "$SMPROGRAMS\Gear 3D Tiler"
    CreateShortcut "$SMPROGRAMS\Gear 3D Tiler\Gear 3D Tiler.lnk" "$INSTDIR\gear-3dtiler.exe"
    CreateShortcut "$SMPROGRAMS\Gear 3D Tiler\卸载.lnk" "$INSTDIR\uninstall.exe"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gear3DTiler" "DisplayName" "Gear 3D Tiler"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gear3DTiler" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gear3DTiler" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gear3DTiler" "InstallLocation" "$INSTDIR"
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    Delete "$SMPROGRAMS\Gear 3D Tiler\Gear 3D Tiler.lnk"
    Delete "$SMPROGRAMS\Gear 3D Tiler\卸载.lnk"
    RMDir "$SMPROGRAMS\Gear 3D Tiler"
    Delete "$INSTDIR\gear-3dtiler.exe"
    Delete "$INSTDIR\gear-tiler-worker.exe"
    Delete "$INSTDIR\concrt140.dll"
    Delete "$INSTDIR\msvcp140.dll"
    Delete "$INSTDIR\msvcp140_1.dll"
    Delete "$INSTDIR\msvcp140_2.dll"
    Delete "$INSTDIR\msvcp140_atomic_wait.dll"
    Delete "$INSTDIR\msvcp140_codecvt_ids.dll"
    Delete "$INSTDIR\vcruntime140.dll"
    Delete "$INSTDIR\vcruntime140_1.dll"
    Delete "$INSTDIR\README.md"
    RMDir /r "$INSTDIR\gdal"
    RMDir /r "$INSTDIR\engines"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Gear3DTiler"
SectionEnd
