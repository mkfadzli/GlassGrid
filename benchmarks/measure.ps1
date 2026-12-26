<#
.SYNOPSIS
  Measures GlassGrid startup time, idle CPU, memory and network activity.
.EXAMPLE
  .\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -Seconds 60 -HostMode bottom -Containers 8
.EXAMPLE
  # Saved layout from a fixture, in a throwaway data folder. Run twice with the same -DataDir
  # for a cold then warm icon cache. Never touches the real %APPDATA%\GlassGrid layout.
  .\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -ConfigFixture .\benchmarks\fixtures\phase2-8x25.json -DataDir $env:TEMP\gg-bench
#>
param(
    [Parameter(Mandatory)] [string]$Exe,
    [int]$Seconds = 60,
    [ValidateSet('bottom', 'attached')] [string]$HostMode = 'bottom',
    [int]$Containers = 8,
    [string]$ConfigFixture,
    [string]$DataDir
)
$ErrorActionPreference = 'Stop'
$log = Join-Path $env:LOCALAPPDATA 'GlassGrid\logs\glassgrid.log'

# Never stop or touch the user's own GlassGrid, and never delete its log: a run with -DataDir has its
# own single-instance lock; demo mode needs the plain lock, so it refuses to run beside another copy.
if (-not $ConfigFixture -and (Get-Process glassgrid -ErrorAction SilentlyContinue)) {
    throw "GlassGrid is running. Close it first, or measure with -ConfigFixture/-DataDir."
}
# Read only the lines this run appends to the shared log.
$logSkip = if (Test-Path $log) { @(Get-Content $log).Count } else { 0 }
function Get-RunLog { if (Test-Path $log) { @(Get-Content $log | Select-Object -Skip $logSkip) } else { @() } }

$launchArgs = @("--host=$HostMode")
if ($ConfigFixture) {
    if (-not $DataDir) { $DataDir = Join-Path $env:TEMP ("gg-bench-" + [guid]::NewGuid().ToString('N')) }
    New-Item -ItemType Directory -Force $DataDir | Out-Null
    $cacheFiles = @(Get-ChildItem (Join-Path $DataDir 'cache\icons') -ErrorAction SilentlyContinue).Count
    Copy-Item $ConfigFixture (Join-Path $DataDir 'config.json') -Force
    $env:GG_DATA_DIR = $DataDir
    $Containers = @((Get-Content $ConfigFixture -Raw | ConvertFrom-Json).containers).Count
} else {
    $launchArgs += "--containers=$Containers"   # demo mode: reads and writes no layout
    Remove-Item Env:GG_DATA_DIR -ErrorAction SilentlyContinue
}
$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Exe -ArgumentList $launchArgs -PassThru
$deadline = (Get-Date).AddSeconds(15)
$inProc = $null
while ((Get-Date) -lt $deadline -and -not $inProc) {
    Start-Sleep -Milliseconds 20
    if (Test-Path $log) {
        $m = Get-RunLog | Select-String -Pattern 'startup_ms=(\d+)' | Select-Object -First 1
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
    Fixture             = if ($ConfigFixture) { Split-Path $ConfigFixture -Leaf } else { 'demo' }
    IconCacheFilesBefore = if ($ConfigFixture) { $cacheFiles } else { $null }
    IconLog             = (Get-RunLog | Select-String -Pattern 'icons: .*' | Select-Object -Last 1).Matches.Value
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

# Stop only the instance this run started.
Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
