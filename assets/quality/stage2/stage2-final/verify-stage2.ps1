param(
    # Engine executable; defaults to this repo's debug build output.
    [string] $EngineExecutable = (Join-Path $PSScriptRoot "..\..\..\..\target\x86_64-pc-windows-gnu\debug\r3e.exe"),
    # Output directory for captures (engine target dir is sandbox-writable).
    [string] $OutDir = "E:\re\target\stage2-final"
)

$ErrorActionPreference = 'Continue'

# Task #19: stage-2 final acceptance on the real engine window path.
# One scene (particle-quality-stage1: emissive particles via a magic
# effect + transparent_panel alpha 0.35), three captures:
#   1. baseline           - scene only (no particles): for diffing
#   2. emissive+bloom     - full HDR/exposure/ACES/Bloom chain on the
#                           emissive particle sprites
#   3. soft-particle      - same scene with a soft-particle effect:
#                           real scene depth drives the fade
# Missing-resource behavior is checked from the engine log (texture
# error visible, instance still renders, no crash).
# NOTE: keep this file ASCII-only. PowerShell 5.1 reads BOM-less UTF-8
# as ANSI/GBK and non-ASCII comments corrupt the script structure.
# NOTE: the engine writes its log to stderr; PowerShell 5.1 turns that
# into NativeCommandError records which would abort under Stop. Engine
# invocations below therefore go through "cmd /c" piped into Out-File.
# NOTE: $ErrorActionPreference is 'Continue' (not Stop) because the
# engine's stderr log lines surface as NativeCommandError records that
# would abort the script under Stop; real failures are caught by the
# $LASTEXITCODE checks and the final capture-presence check.
# NOTE: do not name local variables "capture" - it collides with the
# switch-parameter naming space (case-insensitive).
$scene = 'E:\Particle\assets\quality\stage1\magic_energy_scene.json'
$camera = 'E:\Particle\assets\quality\stage1\magic_energy_camera.rhai'
$emissive = 'E:\Particle\assets\effects\MagicEnergyBaseline.ron'
$soft = 'E:\re\assets\quality\stage2\soft-particle\soft_manual.ron'

if (-not (Test-Path -LiteralPath $EngineExecutable -PathType Leaf)) {
    throw "Engine executable not found: $EngineExecutable (build with: cargo build -p r3e-app)"
}
foreach ($path in @($scene, $camera, $emissive)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Required file not found: $path"
    }
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$log = Join-Path $OutDir 'engine_log.txt'

# Textures resolve relative to the working directory. Each effect ships
# its texture in its own directory, so run each capture from that
# directory (the script handles it; do not flatten the layout).
Push-Location "E:\re\assets\quality\stage2\soft-particle"
try {
    # ---- 1. baseline: no particles ----
    Write-Host "=== [1/3] baseline (no particles) ==="
    cmd /c "`"$EngineExecutable`" `"$scene`" `"$camera`" --capture-frame `"$OutDir\baseline.png`" --capture-after 330" 2>&1 | Out-File -FilePath $log -Append -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw "baseline capture failed ($LASTEXITCODE)" }

    # ---- 2. emissive + bloom (HDR/exposure/ACES chain) ----
    Write-Host "=== [2/3] emissive particles + bloom ==="
    cmd /c "`"$EngineExecutable`" `"$scene`" `"$camera`" --particle-effect `"$emissive`" --particle-node energy_anchor --particle-backend wgpu --capture-frame `"$OutDir\emissive_bloom.png`" --capture-after 330" 2>&1 | Out-File -FilePath $log -Append -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw "emissive capture failed ($LASTEXITCODE)" }

    # ---- 3. soft particles against real scene depth ----
    if (Test-Path -LiteralPath $soft -PathType Leaf) {
        Write-Host "=== [3/3] soft particles (real scene depth) ==="
        cmd /c "`"$EngineExecutable`" `"$scene`" `"$camera`" --particle-effect `"$soft`" --particle-node energy_anchor --particle-backend wgpu --capture-frame `"$OutDir\soft_particle.png`" --capture-after 330" 2>&1 | Out-File -FilePath $log -Append -Encoding utf8
        if ($LASTEXITCODE -ne 0) { throw "soft capture failed ($LASTEXITCODE)" }
    }
    else {
        Write-Warning "soft_manual.ron not found - soft-particle capture skipped"
    }

    # ---- missing-resource behavior: log review note ----
    # Run an effect whose texture path does not exist; the engine must
    # log the error once, keep rendering the instance (white texture),
    # and exit cleanly.
    Write-Host "=== [extra] missing-resource behavior ==="
    $missing = Join-Path $OutDir 'missing_texture_effect.ron'
    @'
(
    name: "Stage2 Missing Texture Probe",
    seed: 99,
    user_params: {},
    emitters: [
        (
            id: "missing-tex",
            name: "Missing tex",
            track: Gpu,
            capacity: 8,
            source: (
                kind: Point,
                mesh_path: None,
                sampling: Surface,
                radius: 1.0,
                box_extents: (1.0, 1.0, 1.0),
            ),
            modules: [
                (id: "spawn_rate", enabled: true, stage: EmitterUpdate,
                 parameters: {"rate": 2.0}),
                (id: "initialize_particle", enabled: true, stage: ParticleSpawn,
                 parameters: {"speed": 0.0, "life": 2.0}),
            ],
            renderers: [(
                id: "r", kind: "sprite", enabled: true,
                sprite_material: Some((
                    texture_path: Some("definitely/missing/file.png"),
                    tint: (1.0, 1.0, 1.0, 1.0),
                    blend_mode: "alpha",
                    emissive_intensity: 1.0,
                    sub_uv_tiles: (1, 1),
                    uv_scroll: (0.0, 0.0),
                    soft_particle: false,
                    soft_distance: 0.5,
                    dissolve_amount: 0.0,
                    dissolve_edge: 0.08,
                )),
            )],
            initial_color: (1.0, 1.0, 1.0, 1.0),
            initial_size: 0.5,
        ),
    ],
)
'@ | Out-File -FilePath $missing -Encoding ascii
    cmd /c "`"$EngineExecutable`" `"$scene`" `"$camera`" --particle-effect `"$missing`" --particle-node energy_anchor --particle-backend wgpu --run-seconds 3" 2>&1 | Out-File -FilePath $log -Append -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw "missing-resource run failed ($LASTEXITCODE)" }

    Write-Host ""
    Write-Host "Captures in $OutDir :"
    Get-ChildItem $OutDir -File | ForEach-Object { Write-Host ("  {0}  {1} bytes" -f $_.Name, $_.Length) }
    Write-Host "Engine log: $log"
    Write-Host ""
    Write-Host "Pixel judging: see docs/STAGE2_FINAL_ACCEPTANCE.md section 3"

    # Re-check: any capture missing means a step failed silently.
    foreach ($required in @('baseline.png', 'emissive_bloom.png', 'soft_particle.png')) {
        if (-not (Test-Path (Join-Path $OutDir $required))) {
            throw "required capture missing: $required"
        }
    }
    Write-Host "All required captures present."
}
finally {
    Pop-Location
}
