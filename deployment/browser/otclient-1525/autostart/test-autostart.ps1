# Offline checks. No Docker, Task Scheduler, process termination or real network calls.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\start-otclient-web.ps1"
$directory = '/home/test/canary-bots-wsl/deployment/browser/otclient-1525'
$fixtures = foreach ($service in 'otclient-web', 'game', 'web') {
    [PSCustomObject]@{
        Labels = @{
            'com.docker.compose.project' = 'canary-bots-wsl'
            'com.docker.compose.service' = $service
            'com.docker.compose.project.config_files' = "$directory/compose.yaml"
        }
        Ports = @{ '18725/tcp' = @(@{HostIp='127.0.0.1'; HostPort='18725'}) }
        Status = 'running'
        Health = 'healthy'
        StartError = $false
    }
}
function Test-WebPort { return $script:busy }
function Invoke-WebRequest { return @{StatusCode=200; Content=$script:page} }
function Assert-WebAction([string]$expected) {
    $actual = Get-WebDecision $fixtures $directory
    if ($actual -ne $expected) { throw "Expected $expected, got $actual" }
}
$client = $fixtures[0]
$script:page = 'Welcome to Canary'
Assert-WebAction 'Ready'
$script:page = 'Wrong service'
Assert-WebAction 'WaitForHealth'
$client.Status = 'created'
$script:busy = $true
Assert-WebAction 'WaitForPort'
$script:busy = $false
$fixtures[1].Status = 'exited'
Assert-WebAction 'WaitForCanary'
$fixtures[1].Status = 'running'
Assert-WebAction 'StartClient'
$client.Status = 'exited'
Assert-WebAction 'StoppedByOperator'
$client.StartError = $true
Assert-WebAction 'StartClient'
$client.Ports.'18725/tcp'[0].HostIp = '0.0.0.0'
Assert-WebAction 'UnexpectedService'
$client.Ports.'18725/tcp'[0].HostIp = '127.0.0.1'
$client.Labels.'com.docker.compose.project.config_files' = '/wrong/compose.yaml'
Assert-WebAction 'UnexpectedService'
$client.Labels.'com.docker.compose.project.config_files' = "$directory/compose.yaml"
$fixtures[2].Labels.'com.docker.compose.project' = 'other'
Assert-WebAction 'UnexpectedService'
Write-Output 'OTClient Web startup: 10 decisions verified'
