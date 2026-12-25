package com.r3e.app;

import android.app.Activity;
import android.util.Log;

import java.util.ArrayList;
import java.util.List;

/**
 * 内购门面：Rust 只认这里的静态方法（JNI），具体实现可替换。
 *
 * <p>默认实现是 {@link NoopImpl}：一切购买请求明确失败——**绝不假装成功**，
 * 否则「没付钱也解锁」会变成线上事故。接真实商店时，把 {@link #init} 里的
 * {@code new NoopImpl()} 换成 Billing / TapPay 的实现即可，Rust 侧一行不用改。
 *
 * <p>跨 JNI 的数据用字符串数组：{@code "kind|sku|token"}，kind ∈
 * {@code purchased / pending / cancelled / failed / restored}。这样 Rust 侧不需要
 * 认识任何 Java 类型，桥接代码最小。
 */
public final class R3eStore {
    private static final String TAG = "r3e";

    /** 平台商店的最小实现。 */
    public interface Impl {
        String[] skus();

        boolean purchase(String sku);

        boolean restore();

        /** 取走自上次调用以来的事件（主循环每帧调一次）。 */
        String[] drain();
    }

    /** 没有商店时的实现：全部明确拒绝。 */
    static final class NoopImpl implements Impl {
        @Override
        public String[] skus() {
            return new String[0];
        }

        @Override
        public boolean purchase(String sku) {
            Log.w(TAG, "内购未接入，拒绝购买 " + sku);
            return false;
        }

        @Override
        public boolean restore() {
            return false;
        }

        @Override
        public String[] drain() {
            return new String[0];
        }
    }

    private static Impl sImpl = new NoopImpl();

    private R3eStore() {
    }

    /** 由 MainActivity 在 onCreate 里调用。接真实商店时在这里替换实现。 */
    public static void init(Activity activity) {
        sImpl = new NoopImpl();
        Log.i(TAG, "内购实现: Noop（未接入商店）");
    }

    public static String[] skus() {
        return sImpl.skus();
    }

    public static boolean purchase(String sku) {
        return sImpl.purchase(sku);
    }

    public static boolean restore() {
        return sImpl.restore();
    }

    public static String[] drain() {
        return sImpl.drain();
    }

    /** 供实现方使用：把事件拼成跨 JNI 的字符串。 */
    static String[] append(List<String> events, String kind, String sku, String token) {
        List<String> out = new ArrayList<>(events);
        out.add(kind + "|" + sku + "|" + (token == null ? "" : token));
        return out.toArray(new String[0]);
    }
}
