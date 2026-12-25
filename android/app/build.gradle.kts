// r3e 的 Android 壳：不含任何业务 Java 代码，只有「解压资产 + 内购入口」两件事。
//
// .so 由 `scripts/build-apk.ps1` 调 cargo-ndk 输出到 src/main/jniLibs/<abi>/，
// 脚本同时把仓库的 assets/ 与 scripts/ 复制到 src/main/assets/（保持相对路径，
// Java 侧按同样结构解压到 filesDir/r3e，Rust 侧就能继续用 std::fs）。
plugins {
    id("com.android.application")
}

android {
    namespace = "com.r3e.app"
    compileSdk = 35
    // AGP 8.5 的默认 build-tools 是 34.0.0；本机只装了 35.0.0，显式钉住避免
    // 「Failed to find Build Tools revision 34.0.0」。
    buildToolsVersion = "35.0.0"
    // 与 cargo-ndk 的 `--platform 26` / ANDROID_NDK_HOME 保持一致：
    // 明确 ndkVersion 后 AGP 才能用 NDK 的 llvm-strip 剥符号，否则会把
    // 未 strip 的 libr3e_app.so 原样打进包（debug 包曾有 600MB）。
    ndkVersion = "27.2.12479018"

    defaultConfig {
        applicationId = "com.r3e.app"
        minSdk = 26
        targetSdk = 35
        // 由打包脚本注入：-Pr3eVersionCode=… -Pr3eVersionName=…
        versionCode = (project.findProperty("r3eVersionCode") as String?)?.toInt() ?: 1
        versionName = (project.findProperty("r3eVersionName") as String?) ?: "0.1.0"
        ndk {
            // arm64-v8a：真机；x86_64：模拟器（Pixel 系 AVD 主 ABI）。
            // 只带 arm64 时模拟器靠 libndk_translation 转译，能起进程但 GPU 路径不可靠，
            // 所以模拟器验证必须用原生 x86_64。
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildTypes {
        release {
            // 没有 Java 业务代码，暂时不混淆；接 SDK 后如需混淆再加规则。
            isMinifyEnabled = false
            // P0：先用 debug 签名把链路跑通。正式发版必须在 CI 注入 release keystore。
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets["main"].assets.srcDirs("src/main/assets")
    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}
