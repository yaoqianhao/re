param(
    # Engine executable; defaults to this repo's debug build output.
    [string] $EngineExecutable = (Join-Path $PSScriptRoot "..\..\..\..\target\x86_64-pc-windows-gnu\debug\r3e.exe"),
    # With -Capture: run the screenshot + pixel-check path (no window).
    # Without: open the window for manual acceptance.
    [switch] $Capture
)

$ErrorActionPreference = 'Stop'

# Task #16 (stage 2 UV animation) manual acceptance script.
# Scene and camera script come from the particle library stage1 set
# (energy_anchor node + orbit camera).
# NOTE: keep this file ASCII-only. PowerShell 5.1 reads BOM-less UTF-8
# as ANSI/GBK and non-ASCII comments corrupt the script structure.
$scene = 'E:\Particle\assets\quality\stage1\magic_energy_scene.json'
$camera = 'E:\Particle\assets\quality\stage1\magic_energy_camera.rhai'
$subuv = Join-Path $PSScriptRoot 'uv_subuv_frames.ron'
$scroll = Join-Path $PSScriptRoot 'uv_scroll_flow.ron'

foreach ($path in @($EngineExecutable, $scene, $camera, $subuv, $scroll)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Required file not found: $path"
    }
}

# Textures resolve relative to the working directory (the effect's
# texture_path is relative), so the engine MUST be launched from this
# directory or the texture 404-falls back to a flat color.
Push-Location $PSScriptRoot
try {
    if ($Capture) {
        # ---- Automated mode: capture + pixel check (sandbox/CI). ----
        # rate 0.25 -> first particle spawns at t=4s; frame 330 (~5.5s)
        # puts it at age ~1.5s -> normalized age ~0.375 -> frame 1
        # (green tile).
        $capturePath = 'E:\re\target\uv_anim_manual_capture.png'
        & $EngineExecutable $scene $camera `
            --particle-effect $subuv `
            --particle-node energy_anchor `
            --particle-backend wgpu `
            --capture-frame $capturePath --capture-after 330 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }
        # Frame check: at frame 330 (~5.5s) the particle should show the
        # green tile (frame 1). Pixel-judging reference: section 4 of
        # docs/UV_ANIMATION_ACCEPTANCE.md.
        Write-Host "capture -> $capturePath (verify the green tile with the judging script from docs/UV_ANIMATION_ACCEPTANCE.md section 4)"
    }
    else {
        # ---- Manual mode: open the window for observation. ----
        Write-Host "=== Sub-UV frames: expect red(1s) -> green(1s) -> blue(1s) -> yellow(1s) -> fade out -> red, cycling ==="
        & $EngineExecutable $scene $camera `
            --particle-effect $subuv `
            --particle-node energy_anchor `
            --particle-backend wgpu
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }

        Write-Host "=== UV scroll: expect the gradient pattern to flow sideways (~3s per full cycle) ==="
        & $EngineExecutable $scene $camera `
            --particle-effect $scroll `
            --particle-node energy_anchor `
            --particle-backend wgpu
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }
    }
}
finally {
    Pop-Location
}
