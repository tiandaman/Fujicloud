; Installer hooks (see bundle.windows.nsis.installerHooks in tauri.conf.json).

; An update is started by Fujicloud itself, which then closes. Closing can
; take a while (a network drive slow to let go of a file it was reading),
; and the installer's own check gives up at once if the old Fujicloud is
; still there. So wait for it first: up to 90 seconds, until its program
; file can be opened for writing, which Windows refuses while it runs.
!macro NSIS_HOOK_PREINSTALL
  StrCpy $R9 0
  fujicloud_wait:
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 fujicloud_ready
    ClearErrors
    FileOpen $R8 "$INSTDIR\${MAINBINARYNAME}.exe" a
    IfErrors fujicloud_busy
    FileClose $R8
    Goto fujicloud_ready
  fujicloud_busy:
    IntOp $R9 $R9 + 1
    IntCmp $R9 180 fujicloud_ready 0 fujicloud_ready
    DetailPrint "Waiting for Fujicloud to close..."
    Sleep 500
    Goto fujicloud_wait
  fujicloud_ready:
!macroend
