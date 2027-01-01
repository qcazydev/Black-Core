; Run scripts\package.ps1 to prepare the fixed file inventory and invoke NSIS.
Unicode true
RequestExecutionLevel user
ManifestDPIAware true
ManifestSupportedOS win10
SetCompressor /FINAL zlib
SetDatablockOptimize on
CRCCheck force
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "..\.local\package\manifest.nsh"
!define REG "Software\Microsoft\Windows\CurrentVersion\Uninstall\BlackCore"
!define WVKEY "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define DESKTOP_LINK "$DESKTOP\Black Core.lnk"
!define MENU_LINK "$SMPROGRAMS\Black Core.lnk"

Name "Black Core"
BrandingText "Black Core ${BC_VERSION}  /  x64"
InstallDir "$LOCALAPPDATA\Programs\Black Core"
InstallDirRegKey HKCU "${REG}" "InstallLocation"
!ifdef BC_CHECK
  OutFile "..\.local\package\syntax-only.bin"
!else
  OutFile "..\.local\package\BlackCore-Setup-x64.exe"
!endif
VIProductVersion "${BC_VERSION}.0"
VIAddVersionKey /LANG=1049 "ProductName" "Black Core"
VIAddVersionKey /LANG=1049 "FileDescription" "Установка Black Core для Windows x64"
VIAddVersionKey /LANG=1049 "FileVersion" "${BC_VERSION}"
VIAddVersionKey /LANG=1049 "ProductVersion" "${BC_VERSION}"
VIAddVersionKey /LANG=1049 "LegalCopyright" "Black Core"

!define MUI_ICON "..\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\src-tauri\icons\icon.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Установка Black Core"
!define MUI_WELCOMEPAGE_TEXT "Black Core будет установлен для текущего пользователя. Ярлыки появятся на рабочем столе и в меню «Пуск».$\r$\n$\r$\nЗакройте приложение перед обновлением. Ваши модели, диалоги и настройки сохранятся.$\r$\n$\r$\nВ комплект входят локальный движок и библиотеки CPU и CUDA. Файлы моделей выбираются отдельно.$\r$\n$\r$\nWebView2 включает Microsoft Defender SmartScreen. Эта служба собирает и отправляет сведения в Microsoft в соответствии с политикой конфиденциальности Microsoft."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\black-core.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Запустить Black Core"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Закройте Black Core. Удалятся только файлы программы и ярлыки. Диалоги, настройки, ключи и загруженные модели останутся на компьютере."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"

Var stage
Var backup
Var previous
Var mutex
Var verifyOnly
Var failure

!include "WorkFolders.nsh"

!macro StopWith text code
  SetErrorLevel ${code}
  MessageBox MB_OK|MB_ICONSTOP "${text}" /SD IDOK
  Abort
!macroend

!macro BeginInstall prefix
Function ${prefix}.onInit
  !ifdef BC_CHECK
    Quit
  !endif
  SetShellVarContext current
  SetRegView 64
  ${Unless} ${IsNativeAMD64}
    !insertmacro StopWith "Требуется Windows 11 для процессоров x64." 2
  ${EndUnless}
  ${Unless} ${AtLeastWin11}
    !insertmacro StopWith "Требуется Windows 11 или более новая версия." 2
  ${EndUnless}
  System::Call 'kernel32::CreateMutexW(p0,i0,w "Local\dev.qcazy.blackcore.setup")p.r0 ?e'
  Pop $1
  StrCpy $mutex $0
  ${If} $1 == 183
  ${OrIf} $mutex == 0
    !insertmacro StopWith "Установка или удаление уже выполняется." 3
  ${EndIf}
FunctionEnd
!macroend
!insertmacro BeginInstall ""
!insertmacro BeginInstall "un"

Function WebViewPresent
  ReadRegStr $0 HKLM32 "${WVKEY}" "pv"
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    ReadRegStr $0 HKCU "${WVKEY}" "pv"
  ${EndIf}
  ${If} $0 == "0.0.0.0"
    StrCpy $0 ""
  ${EndIf}
FunctionEnd

Function EnsureWebView
  Call WebViewPresent
  ${If} $0 == ""
    DetailPrint "Установка Microsoft Edge WebView2 Runtime"
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    ClearErrors
    !ifndef BC_CHECK
      SetCompress off
      File "/oname=WebView2-x64.exe" "..\.local\tools\WebView2-x64.exe"
      SetCompress auto
    !endif
    IfErrors failed
    ExecWait '"$PLUGINSDIR\WebView2-x64.exe" /silent /install' $1
    IfErrors failed
    Call WebViewPresent
    StrCmp $0 "" failed
  ${EndIf}
  Return
failed:
  !insertmacro StopWith "Не удалось установить Microsoft Edge WebView2. Проверьте свободное место и повторите установку." 4
FunctionEnd

; Reject redirected destinations and locked files before any changes. Each included
; subdirectory is checked as well as the complete existing chain to the drive.
!macro CheckDirectory rel
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${rel}")i.r0'
  ${If} $0 != -1
    IntOp $1 $0 & 0x410
    IntCmp $1 16 +1 unsafe unsafe
  ${EndIf}
!macroend

!macro CheckFile source rel dir leaf bytes
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${rel}")i.r0'
  ${If} $0 != -1
    IntOp $1 $0 & 0x410
    IntCmp $1 0 +1 unsafe unsafe
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${rel}",i 0x80000000,i 0,p0,i 3,i 0,p0)p.r1'
    StrCmp $1 -1 locked
    System::Call 'kernel32::CloseHandle(p r1)'
  ${EndIf}
!macroend

!macro Preflight prefix
Function ${prefix}Preflight
  ; Resolve a new directory without requiring the final path to exist.
  System::Call 'kernel32::GetFullPathNameW(w "$INSTDIR",i ${NSIS_MAX_STRLEN},w .r0,p0)i.r2'
  IntCmp $2 0 unsafe unsafe +1
  IntCmp $2 190 +1 +1 unsafe
  StrCmp $0 "$INSTDIR" +2
  Goto unsafe
  ${GetRoot} "$INSTDIR" $1
  StrLen $2 $1
  IntCmp $2 2 +1 unsafe unsafe
  StrCmp "$INSTDIR" "$1\" unsafe
  StrCmp "$INSTDIR" "$1" unsafe
  System::Call 'kernel32::GetDriveTypeW(w "$1\")i.r2'
  IntCmp $2 3 +1 unsafe unsafe
  StrCpy $3 "$INSTDIR"
walk:
  System::Call 'kernel32::GetFileAttributesW(w "$3")i.r0'
  ${If} $0 != -1
    IntOp $2 $0 & 0x410
    IntCmp $2 16 +1 unsafe unsafe
  ${EndIf}
  ${GetParent} "$3" $3
  StrCmp $3 "$1" checked
  StrCmp $3 "" unsafe
  Goto walk
checked:
  !insertmacro Directories CheckDirectory
  !insertmacro Managed CheckFile
  ClearErrors
  Return
unsafe:
  !insertmacro StopWith "Выберите обычную папку на локальном диске без ссылок и перенаправлений." 5
locked:
  !insertmacro StopWith "Не удаётся получить доступ к файлам. Закройте Black Core и повторите попытку." 6
FunctionEnd
!macroend
!insertmacro Preflight ""
!insertmacro Preflight "un."

; Only a new empty directory or this user's registered copy may be updated.
Function CheckInstallLocation
  ReadRegStr $previous HKCU "${REG}" "InstallLocation"
  ${If} $previous != ""
    StrCmp "$previous" "$INSTDIR" done
    !insertmacro StopWith "Black Core уже установлен в другой папке. Обновите существующую копию или сначала удалите её." 7
  ${EndIf}
  IfFileExists "${DESKTOP_LINK}" conflict
  IfFileExists "${MENU_LINK}" conflict
  FindFirst $0 $1 "$INSTDIR\*.*"
scan:
  StrCmp $1 "" empty
  StrCmp $1 "." next
  StrCmp $1 ".." next
  FindClose $0
  !insertmacro StopWith "Для новой установки выберите пустую папку." 7
next:
  FindNext $0 $1
  Goto scan
empty:
  FindClose $0
done:
  ClearErrors
  Return
conflict:
  !insertmacro StopWith "Ярлык Black Core уже существует. Переместите его перед установкой." 7
FunctionEnd

!macro MakeDirectory rel
  StrCpy $failure "Не удалось создать временные каталоги для ${rel}."
  CreateDirectory "$stage\${rel}"
  CreateDirectory "$backup\${rel}"
  IfErrors stage_failed
!macroend
!macro PrepareFile source rel dir leaf bytes
  StrCpy $failure "Не удалось распаковать $stage\${rel}. Проверьте свободное место и доступ к файлу."
  SetOutPath "$stage${dir}"
  IfErrors stage_failed
  !ifndef BC_CHECK
    File "/oname=${leaf}" "${source}"
    IfErrors stage_failed
  !endif
  StrCpy $failure "Не удалось прочитать распакованный файл $stage\${rel}."
  FileOpen $0 "$stage\${rel}" r
  IfErrors stage_failed
  FileSeek $0 0 END $1
  FileClose $0
  IfErrors stage_failed
  StrCpy $failure "Ошибка проверки ${rel}. Ожидалось ${bytes} байт, распаковано $1. Используйте исправленный установщик."
  IntCmp $1 ${bytes} +1 stage_failed stage_failed
!macroend
!macro InstallDirectory rel
  StrCpy $failure "Не удалось создать папку $INSTDIR\${rel}."
  CreateDirectory "$INSTDIR\${rel}"
  IfErrors restore
!macroend
!macro KeepOld source rel dir leaf bytes
  ${If} ${FileExists} "$INSTDIR\${rel}"
    StrCpy $failure "Не удалось сохранить прежний файл $INSTDIR\${rel}. Закройте Black Core и повторите установку."
    Rename "$INSTDIR\${rel}" "$backup\${rel}"
    IfErrors restore
  ${EndIf}
!macroend
!macro Publish source rel dir leaf bytes
  StrCpy $failure "Не удалось установить файл $INSTDIR\${rel}. Проверьте доступ к файлу."
  Rename "$stage\${rel}" "$INSTDIR\${rel}"
  IfErrors rollback
!macroend
!macro UndoPublish source rel dir leaf bytes
  ${Unless} ${FileExists} "$stage\${rel}"
    Delete "$INSTDIR\${rel}"
  ${EndUnless}
!macroend
!macro RestoreOld source rel dir leaf bytes
  ${If} ${FileExists} "$backup\${rel}"
    Rename "$backup\${rel}" "$INSTDIR\${rel}"
  ${EndIf}
!macroend
!macro CleanStage source rel dir leaf bytes
  Delete "$stage\${rel}"
!macroend
!macro CleanBackup source rel dir leaf bytes
  Delete "$backup\${rel}"
!macroend
!macro UninstallFile source rel dir leaf bytes
  ${If} ${FileExists} "$INSTDIR\${rel}"
    Delete "$INSTDIR\${rel}"
    IfErrors uninstall_failed
  ${EndIf}
!macroend

Section "Black Core"
  ; Exercise the same extraction and size checks as a real install, without
  ; touching the selected destination, WebView2, shortcuts or registry.
  StrCpy $verifyOnly 0
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/VERIFY" $R1
  IfErrors normal_install
  StrCpy $verifyOnly 1
  InitPluginsDir
  StrCmp $PLUGINSDIR "" cannot_create_root
  StrCpy $INSTDIR "$PLUGINSDIR\Black Core"
  Goto prepare
normal_install:
  Call Preflight
  Call CheckInstallLocation
  Call EnsureWebView
prepare:
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors cannot_create_root
  Call ReserveWorkFolders
  IfErrors cannot_start
  SetOverwrite try
  !insertmacro Directories MakeDirectory
  !insertmacro Payload PrepareFile
  StrCpy $failure "Не удалось записать $stage\Uninstall.exe."
  WriteUninstaller "$stage\Uninstall.exe"
  IfErrors stage_failed
  StrCpy $failure "Не удалось открыть папку $INSTDIR."
  SetOutPath "$INSTDIR"
  IfErrors stage_failed
  ${If} $verifyOnly == 1
    SetOutPath "$TEMP"
    SetErrorLevel 0
    Goto finish
  ${EndIf}

  DetailPrint "Обновление файлов Black Core"
  !insertmacro Directories InstallDirectory
  !insertmacro Managed KeepOld
  !insertmacro Managed Publish
  StrCpy $failure "Не удалось создать ярлыки Black Core."
  CreateShortcut "${DESKTOP_LINK}" "$INSTDIR\black-core.exe" "" "$INSTDIR\icon.ico"
  CreateShortcut "${MENU_LINK}" "$INSTDIR\black-core.exe" "" "$INSTDIR\icon.ico"
  IfErrors rollback
  StrCpy $failure "Не удалось зарегистрировать Black Core для текущего пользователя."
  WriteRegStr HKCU "${REG}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REG}" "DisplayName" "Black Core"
  WriteRegStr HKCU "${REG}" "DisplayVersion" "${BC_VERSION}"
  WriteRegStr HKCU "${REG}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${REG}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${REG}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${REG}" "EstimatedSize" ${BC_SIZE_KB}
  WriteRegDWORD HKCU "${REG}" "NoModify" 1
  WriteRegDWORD HKCU "${REG}" "NoRepair" 1
  IfErrors rollback
  !insertmacro Managed CleanBackup
  !insertmacro RemoveEmptyDirectories "$backup"
  !insertmacro RemoveEmptyDirectories "$stage"
  RMDir "$backup"
  RMDir "$stage"
  SetErrorLevel 0
  Goto finish

rollback:
  ${If} $previous == ""
    Delete "${DESKTOP_LINK}"
    Delete "${MENU_LINK}"
    DeleteRegKey HKCU "${REG}"
  ${EndIf}
  !insertmacro Managed UndoPublish
restore:
  ; A failed restore leaves the backup intact for recovery.
  !insertmacro Managed RestoreOld
stage_failed:
  SetOutPath "$TEMP"
  !insertmacro Managed CleanStage
  !insertmacro RemoveEmptyDirectories "$stage"
  !insertmacro RemoveEmptyDirectories "$backup"
  RMDir "$stage"
  RMDir "$backup"
  ${If} $previous == ""
    !insertmacro RemoveEmptyDirectories "$INSTDIR"
    RMDir "$INSTDIR"
  ${EndIf}
  DetailPrint "$failure"
  !insertmacro StopWith "$failure" 8
cannot_create_root:
  !insertmacro StopWith "Не удалось создать папку $INSTDIR. Проверьте права на запись и свободное место." 8
cannot_start:
  ${If} $1 == 183
  ${OrIf} $1 == 80
    !insertmacro StopWith "Все временные папки заняты. Сохраните резервные копии из $INSTDIR в другом месте и повторите установку." 8
  ${EndIf}
  !insertmacro StopWith "Не удалось создать папку $2. Код ошибки Windows — $1. Проверьте права на запись и свободное место." 8
finish:
SectionEnd

Section "Uninstall"
  ReadRegStr $previous HKCU "${REG}" "InstallLocation"
  ${If} $previous != "$INSTDIR"
    !insertmacro StopWith "Не удалось подтвердить папку установленной копии Black Core." 7
  ${EndIf}
  Call un.Preflight
  SetOutPath "$TEMP"
  ClearErrors
  !insertmacro Payload UninstallFile
  ${If} ${FileExists} "${DESKTOP_LINK}"
    Delete "${DESKTOP_LINK}"
  ${EndIf}
  ${If} ${FileExists} "${MENU_LINK}"
    Delete "${MENU_LINK}"
  ${EndIf}
  IfErrors uninstall_failed
  Delete "$INSTDIR\Uninstall.exe"
  IfErrors uninstall_failed
  DeleteRegKey HKCU "${REG}"
  !insertmacro RemoveEmptyDirectories "$INSTDIR"
  RMDir "$INSTDIR"
  SetErrorLevel 0
  Goto done
uninstall_failed:
  !insertmacro StopWith "Не удалось удалить один из файлов. Закройте программу и повторите попытку." 9
done:
SectionEnd
