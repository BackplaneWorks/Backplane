# R8 / ProGuard rules for Backplane Android (release builds).
# Keep source file names and line numbers so Google Play Console can deobfuscate stack traces
# once isMinifyEnabled is turned on and mapping.txt is uploaded.
-keepattributes SourceFile,LineNumberTable
-renamesourcefileattribute SourceFile

# OkHttp / Okio optional platform classes not present on Android
-dontwarn okhttp3.**
-dontwarn okio.**
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**

# CameraX & Jetpack Compose: library consumer rules are merged automatically by AGP,
# but keep Backplane's own Android components explicitly.
-keep class dev.backplane.mobile.BackplaneApp { *; }
-keep class dev.backplane.mobile.DataActivity { *; }
-keep class dev.backplane.mobile.LiveService { *; }
