; Tauri only stops the main program. A running agent would keep winflow-agent.exe locked and make the update fail.
; By path, not by name: an agent from another folder is left alone. The durable queue resumes what this interrupts.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\winflow-agent.exe" "${PRODUCTNAME} (agent)"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\winflow-agent.exe" "${PRODUCTNAME} (agent)"
!macroend
