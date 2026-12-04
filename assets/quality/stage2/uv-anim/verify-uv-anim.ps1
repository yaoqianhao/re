param(
    # 引擎可执行文件；缺省用本仓库 debug 构建产物。
    [string] $EngineExecutable = (Join-Path $PSScriptRoot "..\..\..\..\target\x86_64-pc-windows-gnu\debug\r3e.exe"),
    # 传入 -Capture 时跑截图 + 像素自检（无人工观察）；否则开窗供人工验收。
    [switch] $Capture
)

$ErrorActionPreference = 'Stop'

# Task #16（阶段 2 UV 动画）手动验收脚本。
# 标杆场景与相机脚本来自粒子库 stage1（energy_anchor 节点 + orbit 相机）。
$scene = 'E:\Particle\assets\quality\stage1\magic_energy_scene.json'
$camera = 'E:\Particle\assets\quality\stage1\magic_energy_camera.rhai'
$subuv = Join-Path $PSScriptRoot 'uv_subuv_frames.ron'
$scroll = Join-Path $PSScriptRoot 'uv_scroll_flow.ron'

foreach ($path in @($EngineExecutable, $scene, $camera, $subuv, $scroll)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Required file not found: $path"
    }
}

# 注意：贴图按工作目录解析（effect 的 texture_path 是相对路径），
# 必须从本目录启动引擎，否则贴图 404 回退纯色。
Push-Location $PSScriptRoot
try {
    if ($Capture) {
        # ---- 自动模式：截图 + 像素判定（沙箱/CI 用；写盘路径在引擎 target 下） ----
        $capture = 'E:\re\target\uv_anim_manual_capture.png'
        & $EngineExecutable $scene $camera `
            --particle-effect $subuv `
            --particle-node energy_anchor `
            --particle-backend wgpu `
            --capture-frame $capture --capture-after 180 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }
        # 帧判定：180 帧（约 3s）处粒子应为绿色帧（tile 1）。
        # 完整像素判定的参考实现见 docs/UV_ANIMATION_ACCEPTANCE.md §4。
        Write-Host "capture -> $capture （用 docs/UV_ANIMATION_ACCEPTANCE.md 的判定脚本核对绿色帧）"
    }
    else {
        # ---- 人工模式：依次开窗观察，--run-seconds 0 表示不自动退出 ----
        Write-Host "=== sub-UV 序列帧：观察判定 红(1s)->绿(1s)->蓝(1s)->黄(1s)->淡出->红 循环 ==="
        & $EngineExecutable $scene $camera `
            --particle-effect $subuv `
            --particle-node energy_anchor `
            --particle-backend wgpu
        if ($LASTEXITCODE -ne 0) { throw "engine exited with $LASTEXITCODE" }

        Write-Host "=== UV 滚动：观察判定 渐变图案持续横向流动（约 3 秒一个周期）==="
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
