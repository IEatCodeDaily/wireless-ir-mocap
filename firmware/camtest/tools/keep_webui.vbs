' Keepalive for the camtest web UI. Safe to run repeatedly, so it can be
' scheduled (Task Scheduler, every few minutes).
'
' Probes the HTTP port rather than counting processes, which also catches a
' hung server that is still technically alive. Windowless, so it never pops a
' console.
Set fso = CreateObject("Scripting.FileSystemObject")
Set sh = CreateObject("WScript.Shell")
Set http = CreateObject("MSXML2.ServerXMLHTTP.6.0")

toolsDir = fso.GetParentFolderName(WScript.ScriptFullName)
logPath = fso.BuildPath(toolsDir, "webui.log")

alive = False
On Error Resume Next
http.SetTimeouts 2000, 2000, 5000, 5000
http.Open "GET", "http://127.0.0.1:8080/status", False
http.Send
' Capture Err.Number IMMEDIATELY. Reading Err inside a later condition sees a
' value already reset by the intervening statement, which made an earlier
' version report alive=True while the connection was being refused.
sendErr = Err.Number
If sendErr = 0 Then
    code = http.Status
Else
    code = 0
End If
Err.Clear
On Error GoTo 0

If sendErr = 0 And code = 200 Then alive = True

If Not alive Then
    sh.CurrentDirectory = toolsDir
    sh.Run "cmd /c py -3.11 -u webui.py > """ & logPath & """ 2>&1", 0, False
End If
