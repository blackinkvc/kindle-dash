; Windows 安装包：装到当前用户目录，建桌面与开始菜单快捷方式，带卸载信息。
; 用 NSIS 而不是 MSI：产物小、不需要管理员权限、在 mac 上也能交叉构建。
Unicode true
!include "MUI2.nsh"

!ifndef VER
  !define VER "0.2.0"
!endif

!define APPNAME "Kindle 看板"
!define APPID "KindleDashboard"

Name "${APPNAME}"
OutFile "..\dist\Kindle看板-Setup-${VER}.exe"
InstallDir "$LOCALAPPDATA\${APPID}"
InstallDirRegKey HKCU "Software\${APPID}" "Path"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "..\build\icon.ico"
!define MUI_UNICON "..\build\icon.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

Section "主程序" SEC_MAIN
  SetOutPath "$INSTDIR"
  File "..\target\x86_64-pc-windows-gnu\release\kindle-dash.exe"
  File "..\build\icon.ico"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; 快捷方式：图标显式指向装进来的 ico（exe 本体没内嵌图标资源）
  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortcut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\kindle-dash.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\kindle-dash.exe" "" "$INSTDIR\icon.ico" 0

  WriteRegStr HKCU "Software\${APPID}" "Path" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayVersion" "${VER}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}" "Publisher" "Kindle 看板"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\kindle-dash.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPID}"
  DeleteRegKey HKCU "Software\${APPID}"
SectionEnd
