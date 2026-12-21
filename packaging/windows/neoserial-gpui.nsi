; One per-user x64 installation, independent of NeoSerial (Tauri).
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"

!define PRODUCT "NeoSerial GPUI"
!define APP "neoserial-gpui.exe"
!define UNINSTALL "Uninstall-NeoSerial-GPUI.exe"
!ifdef TEST_ID
  ; Smoke tests use only a disposable key and a shortcut inside the test directory.
  !define KEY "Software\NeoSerial-GPUI-Test-${TEST_ID}"
  !define SHORTCUT "$INSTDIR\NeoSerial GPUI.lnk"
  !define MUTEX "Local\NeoSerial-GPUI-Test-${TEST_ID}"
!else
  !define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NeoSerial.GPUI"
  !define SHORTCUT "$SMPROGRAMS\NeoSerial GPUI.lnk"
  !define MUTEX "Local\NeoSerial-GPUI-Setup"
!endif

Name "${PRODUCT} ${VERSION}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\NeoSerial GPUI"
VIProductVersion "${NUMERIC_VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "NeoSerial GPUI Setup"
VIAddVersionKey "LegalCopyright" "NeoSerial"
!define MUI_ICON "..\..\crates\neoserial-gpui\resources\icon.ico"
!define MUI_UNICON "${MUI_ICON}"
!define MUI_ABORTWARNING
Var UpdatePid
Var PreviousDir
Var Stage
Var SetupMutex

!define MUI_PAGE_CUSTOMFUNCTION_PRE ChooseDirectory
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP}"
!define MUI_PAGE_CUSTOMFUNCTION_PRE FinishOrRestart
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

!macro Fail MESSAGE
  MessageBox MB_OK|MB_ICONSTOP "${MESSAGE}" /SD IDOK
  SetErrorLevel 2
  Abort
!macroend

!macro Initialize
  SetShellVarContext current
  SetRegView 64
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${MUTEX}") p.r0 ?e'
  Pop $1
  StrCpy $SetupMutex $0
  ${If} $0 == 0
  ${OrIf} $1 == 183
    !insertmacro Fail "另一个 NeoSerial GPUI 安装或卸载程序正在运行。"
  ${EndIf}
  ReadRegStr $PreviousDir HKCU "${KEY}" "InstallLocation"
!macroend

Function .onInit
  !insertmacro Initialize
  ${IfNot} ${RunningX64}
    !insertmacro Fail "NeoSerial GPUI 需要 64 位 Windows。"
  ${EndIf}
  !ifdef TEST_ID
    StrCpy $INSTDIR "${TEST_DIR}"
  !endif
  ${If} $PreviousDir != ""
    StrCpy $INSTDIR $PreviousDir
  ${EndIf}

  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATEPID=" $UpdatePid
  ${If} ${Errors}
    StrCpy $UpdatePid ""
    Return
  ${EndIf}
  ${If} $PreviousDir == ""
  ${OrIf} $UpdatePid <= 0
    !insertmacro Fail "找不到原有安装，请手动运行安装程序。"
  ${EndIf}
  ; The host starts us before releasing the tray, MCP and serial connections.
  System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i $UpdatePid) p.r0'
  ${If} $0 != 0
    System::Call 'kernel32::WaitForSingleObject(p r0, i 30000) i.r1'
    System::Call 'kernel32::CloseHandle(p r0)'
    ${If} $1 != 0
      !insertmacro Fail "等待旧版退出超时，请退出托盘中的 NeoSerial GPUI 后重试。"
    ${EndIf}
  ${EndIf}
FunctionEnd

Function ChooseDirectory
  ${If} $PreviousDir != ""
    Abort
  ${EndIf}
FunctionEnd

Function FinishOrRestart
  ${If} $UpdatePid != ""
    Abort
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${If} $UpdatePid != ""
    IfSilent +2
    Exec '"$INSTDIR\${APP}"'
  ${EndIf}
FunctionEnd

Section "NeoSerial GPUI"
  ${If} $PreviousDir == ""
    ${If} ${FileExists} "$INSTDIR\${APP}"
    ${OrIf} ${FileExists} "$INSTDIR\${UNINSTALL}"
      !insertmacro Fail "该目录已有同名文件，请选择其他安装目录。"
    ${EndIf}
  ${EndIf}
  SetOutPath "$INSTDIR"
  ; Extract into the destination volume. The live exe stays intact on failure.
  ClearErrors
  GetTempFileName $Stage "$INSTDIR"
  IfErrors failed
  File "/oname=$Stage" "${SOURCE}"
  IfErrors failed
  retry:
  System::Call 'kernel32::MoveFileExW(w "$Stage", w "$INSTDIR\${APP}", i 9) i.r0'
  ${If} $0 == 0
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请退出 NeoSerial GPUI（包括系统托盘），并确认目录可写后重试。" /SD IDCANCEL IDRETRY retry
    Goto failed
  ${EndIf}
  StrCpy $Stage ""
  ClearErrors
  WriteUninstaller "$INSTDIR\${UNINSTALL}"
  CreateShortcut "${SHORTCUT}" "$INSTDIR\${APP}" "" "$INSTDIR\${APP}"
  WriteRegStr HKCU "${KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${KEY}" "Publisher" "NeoSerial"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\${APP}"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\${UNINSTALL}"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\${UNINSTALL}" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
  IfErrors failed
  Goto done
  failed:
    Delete "$Stage"
    !insertmacro Fail "无法安装 NeoSerial GPUI，请检查目录权限及可用空间。"
  done:
SectionEnd

Function un.onInit
  !insertmacro Initialize
  ${If} $PreviousDir != $INSTDIR
    !insertmacro Fail "安装记录与当前目录不匹配，已取消卸载。"
  ${EndIf}
FunctionEnd

Section "Uninstall"
  retry:
  ClearErrors
  Delete "$INSTDIR\${APP}"
  ${If} ${Errors}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "请先退出 NeoSerial GPUI（包括系统托盘）。" /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Abort
  ${EndIf}
  Delete "${SHORTCUT}"
  Delete "$INSTDIR\${UNINSTALL}"
  DeleteRegKey HKCU "${KEY}"
  ; Only remove an empty installation directory. Keep user data and logs.
  RMDir "$INSTDIR"
SectionEnd
