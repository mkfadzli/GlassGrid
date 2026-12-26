<#
.SYNOPSIS
  Measures GlassGrid startup time, idle CPU, memory and network activity.
.EXAMPLE
  .\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -Seconds 60 -HostMode bottom -Containers 8
#>
param(
    [Parameter(Mandatory)] [string]$Exe,
    [int]$Seconds = 60,
    [ValidateSet('bottom', 'attached')] [string]$HostMode = 'bottom',
    [int]$Containers = 8
)
$ErrorActionPreference = 'Stop'
$log = Join-Path $env:LOCALAPPDATA 'GlassGrid\logs\glassgrid.log'

Get-Process glassgrid -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Remove-Item $log -ErrorAction SilentlyContinue

$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Exe -ArgumentList "--host=$HostMode", "--containers=$Containers" -PassThru
$deadline = (Get-Date).AddSeconds(15)
$inProc = $null
while ((Get-Date) -lt $deadline -and -not $inProc) {
    Start-Sleep -Milliseconds 20
    if (Test-Path $log) {
        $m = Select-String -Path $log -Pattern 'startup_ms=(\d+)' | Select-Object -First 1
        if ($m) { $inProc = [int]$m.Matches[0].Groups[1].Value }
    }
}
$wall = $sw.ElapsedMilliseconds
if (-not $inProc) { throw "GlassGrid did not report startup within 15 s (see $log)" }

Start-Sleep -Seconds 3   # let startup settle before idle sampling
$p.Refresh()
$cpu0 = $p.TotalProcessorTime
$t0 = Get-Date
Start-Sleep -Seconds $Seconds
$p.Refresh()
$cpuMs = ($p.TotalProcessorTime - $cpu0).TotalMilliseconds
$elapsedMs = ((Get-Date) - $t0).TotalMilliseconds
$cores = [Environment]::ProcessorCount
$tcp = @(Get-NetTCPConnection -OwningProcess $p.Id -ErrorAction SilentlyContinue).Count
$udp = @(Get-NetUDPEndpoint -OwningProcess $p.Id -ErrorAction SilentlyContinue).Count

[pscustomobject]@{
    HostMode            = $HostMode
    Containers          = $Containers
    StartupInProcessMs  = $inProc
    StartupWallMs       = $wall
    IdleSeconds         = $Seconds
    IdleCpuPercentTotal = [math]::Round(100 * $cpuMs / ($elapsedMs * $cores), 3)
    IdleCpuPercentOneCore = [math]::Round(100 * $cpuMs / $elapsedMs, 3)
    CpuMsDuringIdle     = [math]::Round($cpuMs, 1)
    WorkingSetMB        = [math]::Round($p.WorkingSet64 / 1MB, 1)
    PrivateMB           = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
    Threads             = $p.Threads.Count
    TcpConnections      = $tcp
    UdpEndpoints        = $udp
}
