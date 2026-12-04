param(
    # Engine executable; defaults to this repo's debug build output.
    [string] $EngineExecutable = (Join-Path $PSScriptRoot "..\..\..\..\target\x86_64-pc-windows-gnu\debug\r3e.exe"),
    # With -CaptureMode: run the screenshot path (no window).
    # Without: open the window for manual acceptance.
    [switch] $CaptureMode
)

$ErrorActionPreference = 'Stop'

# Task #17 (stage 2 dissolve) manual acceptance script.
# Scene and camera script come from the particle library stage1 set
# (energy_anchor node + orbit camera).
# NOTE: keep this file ASCII-only. PowerShell 5.1 reads BOM-less UTF-8
# as ANSI/GBK and non-ASCII comments corrupt the script structure.
# NOTE: do not name local variables "capture" - it collides with the
# -CaptureMode switch parameter (PowerShell variables are
# case-insensitive).
$scene = 'E:\Particle\assets\quality\stage1\magic_energy_scene.json'
$camera = 'E:\Particle\assets\quality\stage1\magic_energy_camera.rhai'
$effect = Join-Path $PSScriptRoot 'dissolve_manual.ron'

foreach ($path in @($EngineExecutable, $scene, $camera, $effect)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Required file not found: $path"
    }
}

# Textures resolve relative to the working directory (the effect's
# texture_path is relative), so the engine MUST be launched from this
# directory.
# The effect uses rate 0.25 -> the first particle spawns at t=4s.
# Frame 330 (~5.5s) puts it at age ~1.5s.
Push-Location $PSScriptRoot
try {
    if ($CaptureMode) {
        # ---- Automated mode: capture for pixel checking. ----
        $capturePath = 'E:\re\target\dissolve_manual_capture.png'
        & $EngineExecutable $scene $camera `
            --particle-effect $effect `
            --particle-node energy_anchor `
            --particle-backend wgpu `
            --capture-frame $capturePath --capture-after 330 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }
        Write-Host "capture -> $capturePath (pixel judging: diff against a no-particle baseline near the particle center; see docs/DISSOLVE_ACCEPTANCE.md section 4)"
    }
    else {
        # ---- Manual mode: open the window for observation. ----
        Write-Host "=== Dissolve (amount 0.25): expect a speckled blob with cheese-like holes and soft edges ==="
        & $EngineExecutable $scene $camera `
            --particle-effect $effect `
            --particle-node energy_anchor `
            --particle-backend wgpu
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }
        Write-Host "=== Controllability: edit dissolve_amount in dissolve_manual.ron (0.1 / 0.25 / 0.4) and rerun ==="
        Write-Host "    0.1 -> a few small holes; 0.25 -> heavy speckling; 0.4 -> a few bright specks only"
    }
}
finally {
    Pop-Location
}
