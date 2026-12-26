<#
.SYNOPSIS
  Builds the Apps-box benchmark fixture: the phase2-8x25 layout plus an Apps box (folder box) over a
  folder of 40 shortcuts to System32 programs. Writes only inside -OutDir.
.EXAMPLE
  .\benchmarks\make-apps-fixture.ps1 -OutDir $env:TEMP\gg-apps40
  .\benchmarks\measure.ps1 -Exe .\target\release\glassgrid.exe -ConfigFixture $env:TEMP\gg-apps40\apps-40.json -DataDir $env:TEMP\gg-apps40\data
#>
param([Parameter(Mandatory)] [string]$OutDir, [int]$Shortcuts = 40)
$ErrorActionPreference = 'Stop'
$apps = Join-Path $OutDir 'Apps Shortcuts'
New-Item -ItemType Directory -Force $apps | Out-Null
$targets = Get-ChildItem "$env:WINDIR\System32\*.exe" | Sort-Object Name | Select-Object -First $Shortcuts
$shell = New-Object -ComObject WScript.Shell
foreach ($t in $targets) {
    $lnk = $shell.CreateShortcut((Join-Path $apps ($t.BaseName + '.lnk')))
    $lnk.TargetPath = $t.FullName
    $lnk.Save()
}
$fixture = Get-Content (Join-Path $PSScriptRoot 'fixtures\phase2-8x25.json') -Raw | ConvertFrom-Json
$fixture.containers += [pscustomobject]@{
    id = 9000; title = 'Apps'; rect = @{ x = 20; y = 20; w = 806; h = 521 }; items = @()
    kind = 'folder'; folder = $apps; icon_dip = 33.6
}
$fixture | Add-Member -NotePropertyName apps_box_made -NotePropertyValue $true -Force
$out = Join-Path $OutDir 'apps-40.json'
$fixture | ConvertTo-Json -Depth 8 | Set-Content $out -Encoding utf8
"fixture: $out ($(@($targets).Count) shortcuts in $apps)"
