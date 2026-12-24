# Companion to the existing Canary start task. Never restart the game or take a port.
[CmdletBinding()]
param([switch]$CheckOnly)
$ErrorActionPreference = 'Stop'
$docker = Join-Path $env:ProgramFiles 'Docker\Docker\resources\bin\docker.exe'
function Get-WebDirectory {
    $linuxHome = & "$env:WINDIR\System32\wsl.exe" -d Ubuntu --exec /usr/bin/printenv HOME
    if ($LASTEXITCODE -ne 0 -or $linuxHome -notmatch '^/home/[A-Za-z0-9._-]+$') {
        throw 'Cannot resolve the Ubuntu home directory.'
    }
    return "$linuxHome/canary-bots-wsl/deployment/browser/otclient-1525"
}
$name = 'canary-bots-wsl-otclient-web-1'
$log = Join-Path $PSScriptRoot 'otclient-web.log'

function Write-WebStatus([string]$status) {
    if ($CheckOnly) { Write-Output $status; return }
    if ((Test-Path $log) -and (Get-Item $log).Length -gt 65536) {
        Move-Item -LiteralPath $log -Destination ($log + '.old') -Force
    }
    Add-Content -LiteralPath $log -Value "$(Get-Date -Format o) $status"
}
function Test-WebPort {
    $listeners = [Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners()
    return [bool]($listeners | Where-Object { $_.Port -eq 18725 })
}
function Get-WebAction([string]$directory) {
    # Request only the labels, port bindings and status needed for this decision.
    $template = '[{{json .Config.Labels}},{{json .HostConfig.PortBindings}},{{json .State.Status}},{{if .State.Error}}true{{else}}false{{end}},{{if .State.Health}}{{json .State.Health.Status}}{{else}}null{{end}}]'
    $items = & $docker --context desktop-linux inspect --type container --format $template $name canary-bots-wsl-game-1 canary-bots-wsl-web-1 2>$null
    if ($LASTEXITCODE -ne 0) { return 'WaitForDocker' }
    $containers = foreach ($item in $items) {
        $values = $item | ConvertFrom-Json
        [PSCustomObject]@{
            Labels = $values[0]
            Ports = $values[1]
            Status = $values[2]
            StartError = $values[3]
            Health = $values[4]
        }
    }
    return Get-WebDecision $containers $directory
}
function Get-WebDecision($containers, [string]$directory) {
    if ($containers.Count -ne 3) { return 'UnexpectedService' }
    $expected = @('otclient-web', 'game', 'web')
    for ($index = 0; $index -lt 3; $index++) {
        $labels = $containers[$index].Labels
        if ($labels.'com.docker.compose.project' -ne 'canary-bots-wsl' -or
            $labels.'com.docker.compose.service' -ne $expected[$index]) { return 'UnexpectedService' }
    }
    $client = $containers[0]
    $binding = $client.Ports.'18725/tcp'
    if ($binding.Count -ne 1 -or $binding[0].HostIp -ne '127.0.0.1' -or
        $binding[0].HostPort -ne '18725' -or
        $client.Labels.'com.docker.compose.project.config_files' -ne "$directory/compose.yaml") {
        return 'UnexpectedService'
    }
    if ($client.Status -eq 'running') {
        if ($client.Health -eq 'healthy') {
            try {
                $r = Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:18725/' -TimeoutSec 5
            } catch { return 'WaitForHealth' }
            if ($r.StatusCode -eq 200 -and $r.Content -match 'Welcome to Canary') { return 'Ready' }
        }
        return 'WaitForHealth'
    }
    if ($client.Status -eq 'exited' -and !$client.StartError) { return 'StoppedByOperator' }
    if ($client.Status -notin @('created','exited')) { return 'WaitForDocker' }
    if (Test-WebPort) { return 'WaitForPort' }
    if ($containers[1].Status -ne 'running' -or $containers[2].Status -ne 'running') { return 'WaitForCanary' }
    return 'StartClient'
}
# Dot sourcing loads the decision functions for the offline tests.
if ($MyInvocation.InvocationName -eq '.') { return }
$previous = ''
$attempts = 0
while ($attempts -lt 180) {
    try {
        $directory = Get-WebDirectory
        $action = Get-WebAction $directory
    } catch { $action = 'WaitForDocker' }
    if ($action -ne $previous) { Write-WebStatus $action; $previous = $action }
    if ($CheckOnly) { exit 0 }
    if ($action -in @('Ready','StoppedByOperator')) { exit 0 }
    if ($action -eq 'UnexpectedService') { exit 2 }
    if ($action -eq 'WaitForPort') {
        # An existing manual relay can still have an active player. Wait for it to close.
        for ($tick = 0; $tick -lt 60 -and (Test-WebPort); $tick++) { Start-Sleep -Seconds 5 }
        continue
    }
    if ($action -eq 'StartClient') {
        # Compose writes progress to stderr even on success in Windows PowerShell.
        $exitCode = 1
        try {
            $ErrorActionPreference = 'Continue'
            & "$env:WINDIR\System32\wsl.exe" -d Ubuntu --cd $directory --exec /usr/bin/docker compose up -d --no-deps --no-build --pull never --no-recreate otclient-web *> $null
            $exitCode = $LASTEXITCODE
        } finally { $ErrorActionPreference = 'Stop' }
        if ($exitCode -ne 0) { Write-WebStatus 'StartPending' }
    }
    $attempts++
    Start-Sleep -Seconds 10
}
Write-WebStatus 'Timeout'
exit 1
