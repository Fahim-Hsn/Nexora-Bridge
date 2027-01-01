; What the installer does besides copying files: the daemon's logon task and its firewall
; rule. docs/ARCHITECTURE.md, "Packaging and autostart".

!define NB_TASK "Nexora Bridge"
!define NB_RULE "Nexora Bridge"
!define NB_DAEMON "nexora-bridge-daemon.exe"

; Ask the daemon to stop, so that it releases held keys and its files can be replaced. The
; second command is for one that does not answer.
!macro NB_STOP_DAEMON
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    nsExec::ExecToLog '"$INSTDIR\${MAINBINARYNAME}.exe" --stop-daemon'
    Pop $0
    nsExec::ExecToLog '"$SYSDIR\taskkill.exe" /F /IM ${NB_DAEMON}'
    Pop $0
    Sleep 1000
  ${EndIf}
!macroend

!macro NB_LINE TEXT
  FileWriteUTF16LE $1 '${TEXT}$\r$\n'
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NB_STOP_DAEMON
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Administrator rights let the daemon control windows that have them too. Only from Program
  ; Files: anywhere else other programs could replace the file that gets those rights.
  StrCpy $2 "LeastPrivilege"
  StrLen $3 "$PROGRAMFILES64\"
  StrCpy $4 "$INSTDIR" $3
  ${If} $4 == "$PROGRAMFILES64\"
    StrCpy $2 "HighestAvailable"
  ${EndIf}

  FileOpen $1 "$INSTDIR\task.xml" w
  FileWriteUTF16LE /BOM $1 '<?xml version="1.0" encoding="UTF-16"?>$\r$\n'
  !insertmacro NB_LINE '<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">'
  ; Administrators may change the task, users may only see and start it (the window does).
  !insertmacro NB_LINE '<RegistrationInfo><Description>Shares one keyboard and mouse with the other computer.</Description><SecurityDescriptor>D:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)</SecurityDescriptor></RegistrationInfo>'
  !insertmacro NB_LINE '<Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>'
  ; For whoever signs in, in their own session.
  !insertmacro NB_LINE '<Principals><Principal id="Users"><GroupId>S-1-5-32-545</GroupId><RunLevel>$2</RunLevel></Principal></Principals>'
  !insertmacro NB_LINE '<Settings><MultipleInstancesPolicy>Queue</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>false</AllowHardTerminate><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority><RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure></Settings>'
  !insertmacro NB_LINE '<Actions Context="Users"><Exec><Command>"$INSTDIR\${MAINBINARYNAME}.exe"</Command><Arguments>--daemon</Arguments></Exec></Actions>'
  !insertmacro NB_LINE '</Task>'
  FileClose $1

  DetailPrint "Starting the bridge when you sign in"
  nsExec::ExecToLog '"$SYSDIR\schtasks.exe" /create /f /tn "${NB_TASK}" /xml "$INSTDIR\task.xml"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_OK|MB_ICONEXCLAMATION "The bridge will not start by itself when you sign in ($0). Open the Nexora Bridge window to start it." /SD IDOK
  ${EndIf}
  Delete "$INSTDIR\task.xml"

  DetailPrint "Allowing the other computer through the firewall on private networks"
  nsExec::ExecToLog '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${NB_RULE}"'
  Pop $0
  nsExec::ExecToLog '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="${NB_RULE}" dir=in action=allow protocol=UDP profile=private program="$INSTDIR\${NB_DAEMON}"'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_OK|MB_ICONEXCLAMATION "The firewall rule could not be added ($0). Windows will ask when the bridge starts." /SD IDOK
  ${EndIf}

  ; One that did not come from this installer may still hold the port.
  !insertmacro NB_STOP_DAEMON
  nsExec::ExecToLog '"$SYSDIR\schtasks.exe" /run /tn "${NB_TASK}"'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog '"$SYSDIR\schtasks.exe" /delete /f /tn "${NB_TASK}"'
  Pop $0
  !insertmacro NB_STOP_DAEMON
  nsExec::ExecToLog '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${NB_RULE}"'
  Pop $0
!macroend
