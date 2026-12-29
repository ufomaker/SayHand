package com.ufomaker.sayhand

/**
 * JNI bridge to the Rust SayHand core (`libsayhand.so`, arm64-v8a).
 */
object SayHandCore {
    val loadError: Throwable? = try {
        System.loadLibrary("c++_shared")
        System.loadLibrary("sayhand")
        null
    } catch (t: Throwable) {
        t
    }

    val isLoaded: Boolean
        get() = loadError == null

    external fun nativeCoreInfo(): String
    external fun nativeInit(filesDir: String): String
    external fun nativeSelfCheck(): String
}
