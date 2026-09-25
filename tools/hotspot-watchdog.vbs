' Hidden launcher for hotspot-watchdog.ps1 (no console window flashes every minute).
CreateObject("WScript.Shell").Run "powershell.exe -NoProfile -ExecutionPolicy Bypass -File """ & _
  Replace(WScript.ScriptFullName, ".vbs", ".ps1") & """", 0, False
