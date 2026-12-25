# 一键出 APK：预检 → 复制资源 → cargo-ndk 编 .so → Gradle 打包。
#
# 用法：
#   .\scripts\build-apk.ps1                       # debug 包，arm64-v8a
#   .\scripts\build-apk.ps1 -Release              # release 包（当前用 debug 签名，见 android/app/build.gradle.kts）
#   .\scripts\build-apk.ps1 -SkipAssets           # 资源没变，跳过复制（assets/ 很大时省时间）
#
# 前置：cargo xtask android-preflight 全绿。
#
# 注意：本文件必须保存为 **UTF-8 with BOM**。PowerShell 5 会按 ANSI 解析无 BOM 的
# UTF-8 脚本，中文注释的字节会被误读，报「Unexpected token '}'」这种与真实原因
# 无关的语法错误。

param(
    # 逗号分隔。默认两个：arm64-v8a 给真机，x86_64 给模拟器（Pixel 系 AVD 是 x86_64，
    # 只带 arm64 会走 libndk_translation 转译，GPU 路径不可靠）。只出真机包时传
    # -Abi "arm64-v8a" 可省一半编译时间。
    [string]$Abi = "arm64-v8a,x86_64",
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

# 原生命令（cargo / gradle）的正常进度信息写 stderr。`$ErrorActionPreference = "Stop"`
# 会把任何 stderr 输出升级成终止错误，于是「编译成功但正在打印 Compiling…」也会失败。
# 这里临时切成 Continue，只按退出码判定成败。
function Invoke-Native {
    param(
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][scriptblock]$Body
    )
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & $Body 2>&1 | Out-Host
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($LASTEXITCODE -ne 0) {
        throw "$Label 失败（exit $LASTEXITCODE）"
    }
}

if (-not $SkipPreflight) {
    Push-Location $repo
    try {
        Invoke-Native "android-preflight" { & cargo xtask android-preflight }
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
    $abiList = @($Abi -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    if ($abiList.Count -eq 0) { throw "-Abi 不能为空" }
    # `--platform 26` 必须与 minSdk 对齐：cpal 的 Android 后端链 `-laaudio`，而
    # AAudio 只有 API 26+ 的 sysroot 分层目录里才有 libaaudio.so；cargo-ndk 默认
    # 按 API 21 找，会报 "unable to find library -laaudio"。
    $buildArgs = @("ndk")
    foreach ($one in $abiList) { $buildArgs += @("-t", $one) }
    $buildArgs += @("--platform", "26", "-o", $jniDst, "build", "--lib", "-p", "r3e-app")
    if ($Release) { $buildArgs += "--release" }
    Invoke-Native "cargo ndk" { & cargo @buildArgs }
} finally {
    Pop-Location
}

# 3) Gradle：优先仓库自带 wrapper，否则用系统 gradle。
$task = if ($Release) { "assembleRelease" } else { "assembleDebug" }
Push-Location $android
try {
    $gradleArgs = @($task, "-Pr3eVersionCode=$VersionCode", "-Pr3eVersionName=$VersionName")
    if (Test-Path (Join-Path $android "gradlew.bat")) {
        Invoke-Native "Gradle" { & (Join-Path $android "gradlew.bat") @gradleArgs }
    } else {
        Invoke-Native "Gradle" { & gradle @gradleArgs }
    }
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
