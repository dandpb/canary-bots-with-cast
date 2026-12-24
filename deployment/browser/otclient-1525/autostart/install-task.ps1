# Run from the trusted Canary checkout after creating the Compose container.
[CmdletBinding(SupportsShouldProcess)]
param()
$ErrorActionPreference = 'Stop'
$taskName = 'Canary WSL - iniciar OTClient Web'
$folder = Join-Path $env:LOCALAPPDATA 'Canary\autostart'
$scriptPath = Join-Path $folder 'start-otclient-web.ps1'
$winps = "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe"
$source = Join-Path $PSScriptRoot 'start-otclient-web.ps1'
$status = & $winps -NoProfile -NonInteractive -File $source -CheckOnly
if ($LASTEXITCODE -ne 0 -or $status -notin @('StartClient','WaitForPort','WaitForCanary','WaitForHealth','Ready','StoppedByOperator')) {
    throw "Check Docker Desktop, the Canary services and the staged Compose file first ($status)."
}
if (!$PSCmdlet.ShouldProcess($taskName, "Install logon task and start the helper ($status)")) { return }
if ((Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue) -or (Test-Path -LiteralPath $scriptPath)) {
    throw 'The task or its launcher already exists. See README.md before updating.'
}
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$action = New-ScheduledTaskAction -Execute $winps -Argument ('-NoProfile -NonInteractive -WindowStyle Hidden -File "' + $scriptPath + '"')
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew -RestartInterval (New-TimeSpan -Minutes 2) -RestartCount 3
New-Item -ItemType Directory -Force -Path $folder | Out-Null
Copy-Item -LiteralPath $source -Destination $scriptPath
try {
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'Start only the local OTClient Web service alongside Canary.' | Out-Null
} catch {
    Remove-Item -LiteralPath $scriptPath
    throw
}
Start-ScheduledTask -TaskName $taskName
