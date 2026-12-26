# Publish a GlassGrid release that installed copies pick up through the tray's "Update GlassGrid".
#
#   1. Set `version` in Cargo.toml (e.g. 1.0.1) and commit.
#   2. .\scripts\release.ps1 [-Notes "What changed"]
#
# Builds, writes latest.json ({version, sha256 of glassgrid.exe}), tags vX.Y.Z, pushes, and creates the
# GitHub release with both files. Requires git and the GitHub CLI (gh), signed in.
param([string]$Notes = "")
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
if (-not $version) { throw "no version in Cargo.toml" }
$tag = "v$version"
if (git status --porcelain) { throw "commit your changes first (the release is built from HEAD)" }
if (git tag --list $tag) { throw "$tag already exists: bump version in Cargo.toml" }

cargo test --workspace
if ($LASTEXITCODE) { throw "tests failed" }
cargo build --release -p gg-win
if ($LASTEXITCODE) { throw "build failed" }

$out = Join-Path 'target' "release-$version"
New-Item -ItemType Directory -Force $out | Out-Null
$exe = Join-Path $out 'glassgrid.exe'
Copy-Item 'target\release\glassgrid.exe' $exe -Force
$sha = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
$manifest = Join-Path $out 'latest.json'
# No BOM: GlassGrid parses this file strictly.
[IO.File]::WriteAllText((Resolve-Path $out).Path + '\latest.json', (@{ version = $version; sha256 = $sha } | ConvertTo-Json -Compress))

if (-not $Notes) { $Notes = "GlassGrid $version. Installed copies: right-click the tray icon > Update GlassGrid." }
git tag -a $tag -m "GlassGrid $version"
git push origin HEAD
git push origin $tag
gh release create $tag $exe $manifest --title "GlassGrid $version" --notes $Notes
if ($LASTEXITCODE) { throw "gh release create failed" }
"Published $tag (sha256 $sha)"
