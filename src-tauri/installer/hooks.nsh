; Hooks into Tauri's NSIS template (bundle.windows.nsis.installerHooks).
;
; Tauri includes this file before any page is declared, which is the only point
; where a GUI-init callback can still be registered - its NSIS_HOOK_* macros
; all run later, during install, long after the first page has been drawn.

; The installer and uninstaller windows name the app in their title, and the
; icon beside it only ever rendered at 16px, too small to make out - the same
; reason the app's own title bar has none (see hide_title_bar_icon in
; src/platform/windows/mod.rs). The taskbar keeps the icon either way: with
; nothing set on the window, it takes it from the setup.exe itself.
!define MUI_CUSTOMFUNCTION_GUIINIT OpenPromptHideCaptionIcon
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.OpenPromptHideCaptionIcon

!macro OPENPROMPT_HIDE_CAPTION_ICON
  Push $0
  ; Clear both window icon slots, and the icons on the dialog class as well -
  ; either is enough for Windows to draw one in the caption.
  System::Call "user32::SendMessageW(p $HWNDPARENT, i 0x80, p 0, p 0)" ; WM_SETICON, ICON_SMALL
  System::Call "user32::SendMessageW(p $HWNDPARENT, i 0x80, p 1, p 0)" ; WM_SETICON, ICON_BIG
  ; The stub is 32-bit, so the plain *ClassLongW calls are the right width here.
  System::Call "user32::SetClassLongW(p $HWNDPARENT, i -14, i 0)" ; GCL_HICON
  System::Call "user32::SetClassLongW(p $HWNDPARENT, i -34, i 0)" ; GCL_HICONSM
  ; WS_EX_DLGMODALFRAME, so the frame does not fall back to a generic icon.
  System::Call "user32::GetWindowLongW(p $HWNDPARENT, i -20) i .r0"
  IntOp $0 $0 | 0x1
  System::Call "user32::SetWindowLongW(p $HWNDPARENT, i -20, i r0)"
  ; NOSIZE|NOMOVE|NOZORDER|NOACTIVATE|FRAMECHANGED: re-lay the frame now.
  System::Call "user32::SetWindowPos(p $HWNDPARENT, p 0, i 0, i 0, i 0, i 0, i 0x37)"
  Pop $0
!macroend

Function OpenPromptHideCaptionIcon
  !insertmacro OPENPROMPT_HIDE_CAPTION_ICON
FunctionEnd

Function un.OpenPromptHideCaptionIcon
  !insertmacro OPENPROMPT_HIDE_CAPTION_ICON
FunctionEnd

; Explorer caches icons by file path, and an update lands on the same path as
; the version before it, so without a nudge it keeps drawing the old icon - on
; the desktop shortcut, and on the taskbar, which takes the icon from the exe
; because the window no longer carries one of its own.
!macro NSIS_HOOK_POSTINSTALL
  System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x5, w "$INSTDIR\${MAINBINARYNAME}.exe", p 0)' ; SHCNE_UPDATEITEM, SHCNF_PATHW
  System::Call 'shell32::SHChangeNotify(i 0x8000000, i 0x1000, p 0, p 0)' ; SHCNE_ASSOCCHANGED, SHCNF_FLUSH
  ; The notifications refresh what Explorer holds in memory; ie4uinit rebuilds
  ; this user's on-disk icon cache too. The installer is 32-bit, so step past
  ; file-system redirection to reach the real System32 copy.
  ${DisableX64FSRedirection}
  ExecWait '"$SYSDIR\ie4uinit.exe" -show'
  ${EnableX64FSRedirection}
!macroend
