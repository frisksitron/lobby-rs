import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.jetbrains.kotlin.gradle.tasks.KotlinCompilationTask
import java.io.File
import java.util.Properties

plugins {
    alias(libs.plugins.kotlinMultiplatform)
    alias(libs.plugins.androidKmpLibrary)
    alias(libs.plugins.composeMultiplatform)
    alias(libs.plugins.composeCompiler)
    alias(libs.plugins.kotlinAtomicfu)
}

val repoRoot: File = layout.projectDirectory.dir("../..").asFile
val ffiCrateDir: File = repoRoot.resolve("crates/lobby-ffi")
val rustLibOut: File = repoRoot.resolve("target/aarch64-linux-android/debug/liblobby_ffi.so")
val generatedUniFfiDir = layout.buildDirectory.dir("generated/uniffi")
val pinnedNdkVersion = "28.2.13676358"

fun resolveAndroidNdkDir(): File {
    val envNdk = System.getenv("ANDROID_NDK_HOME") ?: System.getenv("ANDROID_NDK_ROOT")
    if (!envNdk.isNullOrBlank()) {
        val dir = File(envNdk)
        if (dir.isDirectory) return dir
    }
    val localPropsFile = rootProject.file("local.properties")
    val sdkFromProps = if (localPropsFile.isFile) {
        Properties().apply { localPropsFile.inputStream().use(::load) }.getProperty("sdk.dir")
    } else {
        null
    }
    val sdkRoot = sdkFromProps ?: System.getenv("ANDROID_HOME") ?: System.getenv("ANDROID_SDK_ROOT")
        ?: error("Android SDK path not found in local.properties or ANDROID_HOME")
    val pinned = File(sdkRoot, "ndk/$pinnedNdkVersion")
    if (pinned.isDirectory) return pinned
    error("Android NDK $pinnedNdkVersion not found under $sdkRoot/ndk")
}

kotlin {
    android {
        namespace = "io.github.frisksitron.lobby.shared"
        compileSdk {
            version = release(37) {
                minorApiLevel = 2
            }
        }
        minSdk = 28

        androidResources {
            enable = true
        }

        compilerOptions {
            jvmTarget.set(JvmTarget.JVM_17)
        }
    }

    sourceSets {
        commonMain {
            kotlin.srcDir(generatedUniFfiDir.map { it.dir("commonMain/kotlin") })
            dependencies {
                implementation(libs.compose.runtime)
                implementation(libs.compose.foundation)
                implementation(libs.compose.material3)
                implementation(libs.compose.ui)
                implementation(libs.kotlinx.coroutines.core)
                implementation(libs.kotlinx.atomicfu)
                implementation(libs.kotlinx.collections.immutable)
                implementation(libs.coil.compose)
                implementation(libs.icons.lucide)
                implementation(libs.androidx.lifecycle.viewmodel.compose)
                implementation(libs.androidx.lifecycle.runtime.compose)
            }
        }
        androidMain {
            kotlin.srcDir(generatedUniFfiDir.map { it.dir("androidMain/kotlin") })
            dependencies {
                implementation(libs.kotlinx.coroutines.android)
                implementation(libs.androidx.activity.compose)
                implementation(libs.coil.gif)
                implementation(libs.telephoto.zoomable.coil3)
                implementation(libs.androidx.core.telecom)
                implementation("${libs.jna.android.get().module}:${libs.jna.android.get().version}@aar")
            }
        }
    }
}

val buildRustAndroidArm64 = tasks.register<Exec>("buildRustAndroidArm64") {
    workingDir = repoRoot
    doFirst {
        val ndkDir = resolveAndroidNdkDir()
        val isWindows = System.getProperty("os.name").lowercase().contains("win")
        val hostTag = when {
            isWindows -> "windows-x86_64"
            System.getProperty("os.name").lowercase().contains("mac") -> "darwin-x86_64"
            else -> "linux-x86_64"
        }
        val llvmBin = ndkDir.resolve("toolchains/llvm/prebuilt/$hostTag/bin")
        val ext = if (isWindows) ".cmd" else ""
        val arExt = if (isWindows) ".exe" else ""
        val cc = llvmBin.resolve("aarch64-linux-android28-clang$ext").absolutePath
        val cxx = llvmBin.resolve("aarch64-linux-android28-clang++$ext").absolutePath
        val ar = llvmBin.resolve("llvm-ar$arExt").absolutePath
        val toolchain = ndkDir.resolve("build/cmake/android.toolchain.cmake").absolutePath

        environment("ANDROID_NDK_HOME", ndkDir.absolutePath)
        environment("ANDROID_NDK_ROOT", ndkDir.absolutePath)
        environment("CC_aarch64_linux_android", cc)
        environment("CXX_aarch64_linux_android", cxx)
        environment("AR_aarch64_linux_android", ar)
        environment("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", cc)
        environment("CMAKE_TOOLCHAIN_FILE", toolchain)
        environment("ANDROID_ABI", "arm64-v8a")
        environment("ANDROID_PLATFORM", "android-28")
    }
    commandLine("cargo", "build", "-p", "lobby-ffi", "--target", "aarch64-linux-android")
}

val generateUniFfiBindings = tasks.register<Exec>("generateUniFfiBindings") {
    dependsOn(buildRustAndroidArm64)
    workingDir = repoRoot
    inputs.file(rustLibOut)
    inputs.file(ffiCrateDir.resolve("uniffi.toml"))
    outputs.dir(generatedUniFfiDir)
    commandLine(
        "gobley-uniffi-bindgen",
        "--library",
        rustLibOut.absolutePath,
        "--crate",
        "lobby_ffi",
        "--config",
        ffiCrateDir.resolve("uniffi.toml").absolutePath,
        "--out-dir",
        generatedUniFfiDir.get().asFile.absolutePath,
    )
}

tasks.withType<KotlinCompilationTask<*>>().configureEach {
    dependsOn(generateUniFfiBindings)
}
