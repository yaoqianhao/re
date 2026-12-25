package com.r3e.app;

import android.app.NativeActivity;
import android.content.pm.PackageInfo;
import android.os.Bundle;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * 唯一的一个 Java 类：把 APK 内 assets 解压到应用私有目录，再把路径交给 Rust。
 *
 * <p>为什么解压放在 Java：{@code AssetManager} 只有 Java 侧用起来最省事。解压之后
 * Rust 侧拿到的就是一个普通的目录树，{@code std::fs} 全链路不用改（与桌面同一条代码）。
 *
 * <p>为什么继承 {@code NativeActivity}：winit 0.30 的 Android 后端通过
 * {@code android.app.lib_name} 找到 {@code libr3e_app.so} 并调用 Rust 的
 * {@code android_main}。子类只是多了一个 {@code onCreate} 钩子，不改变加载方式。
 */
public class MainActivity extends NativeActivity {
    private static final String TAG = "r3e";
    private static volatile String sProjectRoot = "";

    /** Rust 侧（{@code r3e_runtime::mobile::android_main}）通过 JNI 取这个路径。 */
    public static String projectRoot() {
        return sProjectRoot;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // 必须先解压再 super.onCreate：super 会加载 .so 并进入 android_main，
        // 那时 Rust 已经在读 mobile.toml 与场景文件了。
        sProjectRoot = installAssets();
        R3eStore.init(this);
        Log.i(TAG, "项目根: " + sProjectRoot);
        super.onCreate(savedInstanceState);
    }

    /**
     * 幂等解压：{@code filesDir/r3e/.asset_version} 与 APK 的 versionCode 一致就跳过。
     *
     * <p>结构保持 APK 内的相对路径，例如 {@code assets/scene.json}、
     * {@code scripts/main.rhai}、{@code mobile.toml} 都落在 {@code filesDir/r3e} 下，
     * 正好对上 {@code MobileConfig} 的「项目根」假设。
     */
    private String installAssets() {
        File root = new File(getFilesDir(), "r3e");
        long version = currentVersionCode();
        File stamp = new File(root, ".asset_version");
        if (stamp.isFile() && readLong(stamp) == version) {
            return root.getAbsolutePath();
        }
        try {
            deleteTree(root);
            if (!root.mkdirs() && !root.isDirectory()) {
                Log.e(TAG, "无法创建项目根: " + root);
                return root.getAbsolutePath();
            }
            copyTree("", root);
            writeLong(stamp, version);
            Log.i(TAG, "资产已解压到 " + root);
        } catch (IOException e) {
            Log.e(TAG, "资产解压失败", e);
        }
        return root.getAbsolutePath();
    }

    private long currentVersionCode() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            return info.versionCode;
        } catch (Exception e) {
            return 0L;
        }
    }

    /** 递归拷贝 APK assets；空列表既可能是空目录也可能是文件，按「能打开就是文件」处理。 */
    private void copyTree(String assetPath, File dst) throws IOException {
        String[] children = getAssets().list(assetPath);
        if (children != null && children.length > 0) {
            if (!dst.isDirectory() && !dst.mkdirs()) {
                throw new IOException("无法创建目录 " + dst);
            }
            for (String child : children) {
                String next = assetPath.isEmpty() ? child : assetPath + "/" + child;
                copyTree(next, new File(dst, child));
            }
            return;
        }
        try (InputStream in = getAssets().open(assetPath)) {
            File parent = dst.getParentFile();
            if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
                throw new IOException("无法创建目录 " + parent);
            }
            try (OutputStream out = new FileOutputStream(dst)) {
                byte[] buf = new byte[64 * 1024];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                }
            }
        } catch (IOException e) {
            // 打不开 = 空目录，跳过（aapt 会把空目录也列出来）。
            if (!dst.isDirectory() && !dst.mkdirs() && !dst.isDirectory()) {
                throw e;
            }
        }
    }

    private static void deleteTree(File file) {
        File[] children = file.listFiles();
        if (children != null) {
            for (File child : children) {
                deleteTree(child);
            }
        }
        //noinspection ResultOfMethodCallIgnored
        file.delete();
    }

    private static long readLong(File file) {
        try (InputStream in = new java.io.FileInputStream(file)) {
            byte[] buf = new byte[32];
            int n = in.read(buf);
            return n <= 0 ? -1L : Long.parseLong(new String(buf, 0, n).trim());
        } catch (Exception e) {
            return -1L;
        }
    }

    private static void writeLong(File file, long value) {
        try (OutputStream out = new FileOutputStream(file)) {
            out.write(Long.toString(value).getBytes("UTF-8"));
        } catch (IOException e) {
            Log.w(TAG, "写版本戳失败: " + file, e);
        }
    }

    // ------------------------------------------------------------------
    // 手柄桥接：gilrs 没有 Android 后端，摇杆（MotionEvent.AXIS_*）与按钮
    // （KeyEvent.KEYCODE_BUTTON_*）在这里拦截，经 JNI 转给 Rust 的全局快照。
    // 事件在 super.onCreate 加载 .so 之后才会派发，native 方法届时可用。
    // ------------------------------------------------------------------

    private static native void nativeGamepadButton(int keycode, boolean down);
    private static native void nativeGamepadAxis(int axis, float value);
    private static native void nativeGamepadConnected(boolean connected, String name);

    private static boolean isPadButton(int code) {
        switch (code) {
            case 96: case 97: case 99: case 100:      // A B X Y
            case 102: case 103:                        // L1 R1
            case 106: case 107:                        // THUMBL THUMBR
            case 108: case 109: case 110:              // START SELECT MODE
            case 19: case 20: case 21: case 22:        // DPAD
                return true;
            default:
                return false;
        }
    }

    private static String deviceName(android.view.InputEvent event) {
        android.view.InputDevice device = event.getDevice();
        return device != null ? device.getName() : "";
    }

    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        int code = event.getKeyCode();
        if (isPadButton(code)) {
            nativeGamepadConnected(true, deviceName(event));
            int action = event.getAction();
            if (action == android.view.KeyEvent.ACTION_DOWN) {
                nativeGamepadButton(code, true);
            } else if (action == android.view.KeyEvent.ACTION_UP) {
                nativeGamepadButton(code, false);
            }
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        if ((event.getSource() & android.view.InputDevice.SOURCE_JOYSTICK)
                == android.view.InputDevice.SOURCE_JOYSTICK) {
            nativeGamepadConnected(true, deviceName(event));
            nativeGamepadAxis(0, event.getAxisValue(android.view.MotionEvent.AXIS_X));
            nativeGamepadAxis(1, event.getAxisValue(android.view.MotionEvent.AXIS_Y));
            nativeGamepadAxis(11, event.getAxisValue(android.view.MotionEvent.AXIS_Z));
            nativeGamepadAxis(14, event.getAxisValue(android.view.MotionEvent.AXIS_RZ));
            nativeGamepadAxis(17, event.getAxisValue(android.view.MotionEvent.AXIS_LTRIGGER));
            nativeGamepadAxis(18, event.getAxisValue(android.view.MotionEvent.AXIS_RTRIGGER));
            return true;
        }
        return super.dispatchGenericMotionEvent(event);
    }
}
