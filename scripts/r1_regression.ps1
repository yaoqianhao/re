# r1_regression.ps1 - PowerShell wrapper for r1_regression.sh
#
# Run R1 per-variant regression from PowerShell without manually locating bash.
#
# Usage (any cwd; script cds to repo root automatically):
#   .\scripts\r1_regression.ps1
#   .\scripts\r1_regression.ps1 -Model AnimatedColorsCube
#   .\scripts\r1_regression.ps1 -Pilot 5
#   .\scripts\r1_regression.ps1 -Views front,iso     # 只拍部分视图（缺省 5 个全拍）
#

param(
    [string]$Model,
    [int]$Pilot = 0,
    [string]$Views = "",
    [switch]$Help
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptDir
$sh = Join-Path $scriptDir "r1_regression.sh"

if ($Help) {
    Get-Content $sh | Select-Object -First 40
    exit 0
}

if (-not (Test-Path $sh)) {
    Write-Error "r1_regression.sh not found: $sh"
    exit 1
}

# Locate bash: PATH first, then common install locations
$bash = $null
$cmd = Get-Command bash -ErrorAction SilentlyContinue
if ($cmd) { $bash = $cmd.Source }
if (-not $bash) {
    $candidates = @(
        "$env:ProgramFiles\Git\bin\bash.exe",
        "${env:ProgramFiles(x86)}\Git\bin\bash.exe",
        "D:\Git\bin\bash.exe",
        "$env:USERPROFILE\.workbuddy\binaries\PortableGit\versions\1.3.0\bin\bash.exe"
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { $bash = $c; break }
    }
}
if (-not $bash) {
    Write-Error "bash.exe not found. Install Git for Windows or add Git\bin to PATH."
    exit 1
}
Write-Host "bash: $bash"

# Child bash emits UTF-8; make PowerShell decode it correctly (avoid garbled CJK).
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

# Build the bash -c command string. Convert Windows path to POSIX form.
$repoPosix = $repoRoot -replace '\\', '/' -replace '^([A-Za-z]):', '/$1'
$shPosix = $sh -replace '\\', '/'
$inner = "cd '$repoPosix'; bash '$shPosix'"
if ($Model) { $inner = $inner + " -m '$Model'" }
if ($Pilot -gt 0) { $inner = $inner + " -p $Pilot" }
if ($Views) { $inner = $inner + " --views '$Views'" }

# Native commands write warnings to stderr; do not let ErrorActionPreference
# turn those into terminating errors.
$ErrorActionPreference = "Continue"
& $bash -c $inner
exit $LASTEXITCODE
