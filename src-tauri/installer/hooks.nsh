; Hooks into Tauri's NSIS template (bundle.windows.nsis.installerHooks).
;
; Tauri includes this file right after the standard headers and before any page
; is declared. That is the only point where GUI callbacks can still be
; registered - its NSIS_HOOK_* macros all run later, inside the install and
; uninstall sections. It also means Tauri's own defines (PRODUCTNAME,
; MAINBINARYNAME, INSTALLERICON, ...) do not exist yet for the functions in this
; file, only for the NSIS_HOOK_* macros, which is why .onGUIEnd below reads its
; paths from variables NSIS_HOOK_POSTINSTALL fills in at run time.

; ---------------------------------------------------------------------------
; No logo in the page header
;
; The header bitmap used to sit beside the page title. The title already names
; the page, and the same icon is what the app's title bar no longer draws.
; `headerImage` is unset in tauri.conf.json, so this only matters if a build
; puts the bitmap back on the left.
!define MUI_HEADERIMAGE_RIGHT

; ---------------------------------------------------------------------------
; Welcome and finish pages: words as window text, the logo at 1:1
;
; The sidebar bitmap is logo only. The name is in the page titles ("Welcome to
; OpenPrompt Setup", "Completing OpenPrompt Setup") and the tagline goes here,
; as real text, which stays sharp at any display scale where text drawn into a
; bitmap blurs. The rest is MUI's stock welcome text.
!define MUI_WELCOMEPAGE_TEXT "Capture prompts from your AI IDEs into local projects.$\r$\n$\r$\n$(MUI_TEXT_WELCOME_INFO_TEXT)"

; MUI stretches the sidebar bitmap to fill its control, which grows with the
; display scale (the installer is per-monitor DPI aware), so on anything but
; 100% the logo was resampled - soft, and slightly squashed, since the control
; does not grow evenly in both directions. Instead: load it at its own size
; (NOSTRETCH), and give the control SS_CENTERIMAGE (0x200) so it neither shrinks
; to the bitmap nor pins it top-left, but centres it and fills the rest with the
; bitmap's corner pixel - the same white. OpenPromptGUIInit below swaps in the
; sidebar drawn for the monitor's scale. The only nsDialogs bitmap control in
; Tauri's template is this sidebar, on the welcome and finish pages.
;
; nsDialogs bakes the style into NSD_CreateBitmap when it is included, so the
; style alone is not enough: NSD_CreateBitmap is rebuilt from it with nsDialogs'
; own macro. MUI expands it later, when Tauri's template declares the pages.
!define MUI_WELCOMEFINISHPAGE_BITMAP_NOSTRETCH
!ifmacrodef __NSD_DefineControl
  !define /redef __NSD_Bitmap_STYLE "${__NSD_Bitmap_STYLE}|0x00000200"
  !undef NSD_CreateBitmap
  !insertmacro __NSD_DefineControl Bitmap
!else
  !warning "nsDialogs changed: the installer sidebar logo will sit top-left, not centred"
!endif

; ---------------------------------------------------------------------------
; No icon in the installer's and uninstaller's title bars
;
; Both windows name the app in their title, and the icon beside it only ever
; rendered at 16px, too small to make out - the same reason the app's own title
; bar has none (see hide_title_bar_icon in src/platform/windows/mod.rs). The
; taskbar keeps the icon either way: with nothing set on the window, it takes it
; from the setup.exe itself.
!define MUI_CUSTOMFUNCTION_GUIINIT OpenPromptGUIInit
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.OpenPromptHideCaptionIcon

!macro OPENPROMPT_HIDE_CAPTION_ICON
  Push $0
  ; Clear both window icon slots, and the icons on the dialog class as well -
  ; NSIS sets its icon on the class, and either is enough for Windows to draw one.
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
  ; WTA_NONCLIENT = 1, WTNCA_NODRAWICON = 2. The frame keeps drawing the
  ; executable's icon after WM_SETICON(0) on current Windows 11.
  System::Call "*(i 2, i 2) p .r0"
  System::Call "uxtheme::SetWindowThemeAttribute(p $HWNDPARENT, i 1, p r0, i 8)"
  System::Free $0
  Pop $0
!macroend

Function OpenPromptGUIInit
  !insertmacro OPENPROMPT_HIDE_CAPTION_ICON
  ; MUI's own GUI init, which runs just before this, extracted sidebar.bmp
  ; (100%) to modern-wizard.bmp. Overwrite it with the sidebar drawn for this
  ; monitor's scale, the largest not above it (110% gets the 100% one).
  ; ponytail: chosen once, for the monitor the window opens on; dragging it
  ; to a monitor at another scale keeps this logo, still sharp, just sized for
  ; the first. 200% is the largest drawn; above that the logo is crisp but
  ; smaller than the page around it.
  Push $0
  System::Call "user32::GetDpiForWindow(p $HWNDPARENT) i .r0"
  ${If} $0 >= 192
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${__FILEDIR__}\sidebar-200.bmp"
  ${ElseIf} $0 >= 168
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${__FILEDIR__}\sidebar-175.bmp"
  ${ElseIf} $0 >= 144
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${__FILEDIR__}\sidebar-150.bmp"
  ${ElseIf} $0 >= 120
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${__FILEDIR__}\sidebar-125.bmp"
  ${EndIf}
  Pop $0
FunctionEnd

Function un.OpenPromptHideCaptionIcon
  !insertmacro OPENPROMPT_HIDE_CAPTION_ICON
FunctionEnd

; ---------------------------------------------------------------------------
; Shortcut icons that cannot go stale
;
; Windows caches icons by file path and never notices the file changing
; underneath it. Install a new build over an old one and every shortcut that
; takes its icon from openprompt.exe keeps showing the previous build's icon -
; through reinstalls, Explorer restarts, SHUpdateImage, SHChangeNotify and
; ie4uinit alike; the same bytes copied to any other path show the new one. So
; the shortcuts do not take their icon from the exe. They point at a copy of
; icon.ico named after the build time, a path the cache has never seen, and
; every build moves them on to a new one.
!define /date OPENPROMPT_ICON_STAMP "%Y%m%d%H%M%S"
Var OpenPromptExe
Var OpenPromptIcon
Var OpenPromptDesktopLnk

; Point `lnk` at $OpenPromptIcon - only if it exists and targets our exe, the
; same guard Tauri applies before touching a shortcut. Editing it in place
; keeps everything else on it, the AppUserModelID included.
!macro OPENPROMPT_RESTAMP_SHORTCUT lnk
  Push $0
  Push $1
  Push $2
  ${If} ${FileExists} "${lnk}"
    !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
    ${If} $0 P<> 0
      ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
      ${If} $1 P<> 0
        ${IPersistFile::Load} $1 '("${lnk}",${STGM_READWRITE})'
        System::Call "$0->3(w .r2, i ${NSIS_MAX_STRLEN}, p 0, i 0)" ; IShellLinkW::GetPath
        ${If} $2 == $OpenPromptExe
          ${IShellLink::SetIconLocation} $0 '("$OpenPromptIcon",0)'
          ${IPersistFile::Save} $1 '("${lnk}",1)'
          System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x5, w "${lnk}", p 0)' ; SHCNE_UPDATEITEM, SHCNF_PATHW
        ${EndIf}
        ${IUnknown::Release} $1 ""
      ${EndIf}
      ${IUnknown::Release} $0 ""
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTINSTALL
  StrCpy $OpenPromptExe "$INSTDIR\${MAINBINARYNAME}.exe"
  StrCpy $OpenPromptIcon "$INSTDIR\${MAINBINARYNAME}-icon-${OPENPROMPT_ICON_STAMP}.ico"
  StrCpy $OpenPromptDesktopLnk "$DESKTOP\${PRODUCTNAME}.lnk"
  ; The previous build's copy goes; the shortcuts on it move on just below.
  ; INSTALLERICON is bundle.windows.nsis.installerIcon - the same icon.ico.
  Delete "$INSTDIR\${MAINBINARYNAME}-icon-*.ico"
  File "/oname=$OpenPromptIcon" "${INSTALLERICON}"
  !insertmacro OPENPROMPT_RESTAMP_SHORTCUT "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  ; Silent, passive and update installs have the desktop shortcut by now; an
  ; interactive one only creates it on the Finish page, for .onGUIEnd.
  !insertmacro OPENPROMPT_RESTAMP_SHORTCUT "$OpenPromptDesktopLnk"
!macroend

Function .onGUIEnd
  ${If} $OpenPromptIcon != ""
    !insertmacro OPENPROMPT_RESTAMP_SHORTCUT "$OpenPromptDesktopLnk"
  ${EndIf}
FunctionEnd

; Tauri's uninstaller deletes the files it knows about and then the folder,
; which only goes if nothing else is left in it.
!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\${MAINBINARYNAME}-icon-*.ico"
!macroend
