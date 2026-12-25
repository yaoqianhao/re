# 一键出 APK：预检 → 复制资源 → cargo-ndk 编 .so → Gradle 打包。
#
# 用法：
#   .\scripts\build-apk.ps1                       # debug 包，arm64-v8a
#   .\scripts\build-apk.ps1 -Release              # release 包（当前用 debug 签名，见 android/app/build.gradle.kts）
#   .\scripts\build-apk.ps1 -SkipAssets           # 资源没变，跳过复制（assets/ 很大时省时间）
#
# 前置：cargo xtask android-preflight 全绿。

param(
    [string]$Abi = "arm64-v8a",
    [switch]$Release,
    [string]$VersionCode = "1",
    [string]$VersionName = "0.1.0",
    [switch]$SkipPreflight,
    [switch]$SkipAssets
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$android = Join-Path $repo "android"
$assetsDst = Join-Path $android "app/src/main/assets"
$jniDst = Join-Path $android "app/src/main/jniLibs"

if (-not $SkipPreflight) {
    Push-Location $repo
    try {
        cargo xtask android-preflight
        if ($LASTEXITCODE -ne 0) {
            throw "android-preflight 未通过：先按上面提示补齐工具链"
        }
    } finally {
        Pop-Location
    }
}

# 1) 资源：保持相对路径（assets/ 与 scripts/ 各占一层），Java 侧原样解压。
if (-not $SkipAssets) {
    Write-Host "[build-apk] 复制资源到 $assetsDst"
    if (Test-Path $assetsDst) { Remove-Item -Recurse -Force $assetsDst }
    New-Item -ItemType Directory -Force -Path $assetsDst | Out-Null

    $assetsSrc = Join-Path $repo "assets"
    $scriptsSrc = Join-Path $repo "scripts"
    if (-not (Test-Path $assetsSrc)) { throw "缺少 $assetsSrc" }
    Copy-Item -Recurse -Force $assetsSrc (Join-Path $assetsDst "assets")
    if (Test-Path $scriptsSrc) {
        Copy-Item -Recurse -Force $scriptsSrc (Join-Path $assetsDst "scripts")
    }
    Copy-Item -Force (Join-Path $android "mobile.toml") (Join-Path $assetsDst "mobile.toml")
}

# 2) 原生库：cargo-ndk 会在 -o 下按 ABI 建子目录，正好是 jniLibs 的约定。
Write-Host "[build-apk] cargo ndk -t $Abi"
Push-Location $repo
try {
    $buildArgs = @("ndk", "-t", $Abi, "-o", $jniDst, "build", "--lib", "-p", "r3e-app")
    if ($Release) { $buildArgs += "--release" }
    cargo @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo ndk 失败" }
} finally {
    Pop-Location
}

# 3) Gradle：优先仓库自带 wrapper，否则用系统 gradle。
$task = if ($Release) { "assembleRelease" } else { "assembleDebug" }
Push-Location $android
try {
    $gradleArgs = @($task, "-Pr3eVersionCode=$VersionCode", "-Pr3eVersionName=$VersionName")
    if (Test-Path (Join-Path $android "gradlew.bat")) {
        & (Join-Path $android "gradlew.bat") @gradleArgs
    } else {
        gradle @gradleArgs
    }
    if ($LASTEXITCODE -ne 0) { throw "Gradle 打包失败" }
} finally {
    Pop-Location
}

$apk = Join-Path $android ("app/build/outputs/apk/" + $(if ($Release) { "release/app-release.apk" } else { "debug/app-debug.apk" }))
if (Test-Path $apk) {
    $size = [math]::Round((Get-Item $apk).Length / 1MB, 1)
    Write-Host "[build-apk] ok: $apk ($size MB)"
    Write-Host "[build-apk] 安装: adb install -r `"$apk`""
    Write-Host "[build-apk] 日志: adb logcat -s r3e"
} else {
    throw "未找到产物 $apk"
}
