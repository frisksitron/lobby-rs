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
val generatedUniFfiDir = layout.buildDirectory.dir("generated/uniffi")
val pinnedNdkVersion = "28.2.13676358"

data class AndroidRustTarget(
    val abi: String,
    val rustTriple: String,
    val clangPrefix: String,
    val cargoEnvSuffix: String,
    val cargoLinkerEnv: String,
    val taskName: String,
)

val supportedTargets = mapOf(
    "arm64-v8a" to AndroidRustTarget(
        abi = "arm64-v8a",
        rustTriple = "aarch64-linux-android",
        clangPrefix = "aarch64-linux-android28",
        cargoEnvSuffix = "aarch64_linux_android",
        cargoLinkerEnv = "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER",
        taskName = "buildRustAndroidArm64",
    ),
    "x86_64" to AndroidRustTarget(
        abi = "x86_64",
        rustTriple = "x86_64-linux-android",
        clangPrefix = "x86_64-linux-android28",
        cargoEnvSuffix = "x86_64_linux_android",
        cargoLinkerEnv = "CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER",
        taskName = "buildRustAndroidX86_64",
    ),
)

val requestedAbis: List<String> = (findProperty("lobbyAbis") as? String)
    ?.split(",")
    ?.map(String::trim)
    ?.filter(String::isNotEmpty)
    ?.ifEmpty { null }
    ?: listOf("arm64-v8a")

val activeTargets: List<AndroidRustTarget> = requestedAbis.map { abi ->
    supportedTargets[abi] ?: error("Unsupported Android ABI in -PlobbyAbis: $abi")
}

val primaryTarget: AndroidRustTarget = activeTargets.first()
val rustProfile: String = (findProperty("lobbyRustProfile") as? String)
    ?.trim()
    ?.lowercase()
    ?.takeIf { it == "debug" || it == "release" }
    ?: if (gradle.startParameter.taskNames.any { it.contains("Release", ignoreCase = true) }) {
        "release"
    } else {
        "debug"
    }
val rustLibOut: File = repoRoot.resolve("target/${primaryTarget.rustTriple}/$rustProfile/liblobby_ffi.so")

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
                implementation(libs.androidx.browser)
                implementation(libs.coil.gif)
                implementation(libs.telephoto.zoomable.coil3)
                implementation(libs.androidx.core.telecom)
                implementation("${libs.jna.android.get().module}:${libs.jna.android.get().version}@aar")
            }
        }
    }
}

fun registerRustAndroidBuildTask(target: AndroidRustTarget, release: Boolean) =
    tasks.register<Exec>(if (release) "${target.taskName}Release" else target.taskName) {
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
            val cc = llvmBin.resolve("${target.clangPrefix}-clang$ext").absolutePath
            val cxx = llvmBin.resolve("${target.clangPrefix}-clang++$ext").absolutePath
            val ar = llvmBin.resolve("llvm-ar$arExt").absolutePath
            val toolchain = ndkDir.resolve("build/cmake/android.toolchain.cmake").absolutePath

            environment("ANDROID_NDK_HOME", ndkDir.absolutePath)
            environment("ANDROID_NDK_ROOT", ndkDir.absolutePath)
            environment("CC_${target.cargoEnvSuffix}", cc)
            environment("CXX_${target.cargoEnvSuffix}", cxx)
            environment("AR_${target.cargoEnvSuffix}", ar)
            environment(target.cargoLinkerEnv, cc)
            environment("CMAKE_TOOLCHAIN_FILE", toolchain)
            environment("ANDROID_ABI", target.abi)
            environment("ANDROID_PLATFORM", "android-28")
        }
        val args = mutableListOf("cargo", "build", "-p", "lobby-ffi", "--target", target.rustTriple)
        if (release) {
            args += "--release"
        }
        commandLine(args)
    }

val rustBuildTasks = supportedTargets.values.associate {
    it.abi to registerRustAndroidBuildTask(it, release = false)
}
val rustReleaseBuildTasks = supportedTargets.values.associate {
    it.abi to registerRustAndroidBuildTask(it, release = true)
}

val generateUniFfiBindings = tasks.register<Exec>("generateUniFfiBindings") {
    val bindgenRustTask = if (rustProfile == "release") {
        rustReleaseBuildTasks.getValue(primaryTarget.abi)
    } else {
        rustBuildTasks.getValue(primaryTarget.abi)
    }
    dependsOn(bindgenRustTask)
    workingDir = repoRoot
    inputs.file(rustLibOut)
    inputs.file(ffiCrateDir.resolve("uniffi.toml"))
    outputs.dir(generatedUniFfiDir.map { it.dir("commonMain/kotlin") })
    outputs.dir(generatedUniFfiDir.map { it.dir("androidMain/kotlin") })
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
