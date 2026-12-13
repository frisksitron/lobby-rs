import org.gradle.api.DefaultTask
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.provider.MapProperty
import org.gradle.api.tasks.Input
import org.gradle.api.tasks.InputFiles
import org.gradle.api.tasks.OutputDirectory
import org.gradle.api.tasks.TaskAction
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import java.io.File

plugins {
    alias(libs.plugins.androidApplication)
    alias(libs.plugins.composeCompiler)
}

abstract class CopyRustJniLibsTask : DefaultTask() {
    @get:Input
    abstract val abiToSoPath: MapProperty<String, String>

    @get:InputFiles
    val inputFiles
        get() = abiToSoPath.get().values.map(::File)

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun copySos() {
        val outRoot = outputDir.get().asFile
        outRoot.deleteRecursively()
        abiToSoPath.get().forEach { (abi, soPath) ->
            val target = File(outRoot, "$abi/liblobby_ffi.so")
            target.parentFile.mkdirs()
            File(soPath).copyTo(target, overwrite = true)
        }
    }
}

val requestedAbis: List<String> = (findProperty("lobbyAbis") as? String)
    ?.split(",")
    ?.map(String::trim)
    ?.filter(String::isNotEmpty)
    ?.ifEmpty { null }
    ?: listOf("arm64-v8a")

val workspaceCargoToml = rootProject.layout.projectDirectory.file("../Cargo.toml").asFile
val workspaceVersion: String = run {
    val lines = workspaceCargoToml.readLines()
    var inWorkspacePackage = false
    for (line in lines) {
        val trimmed = line.trim()
        if (trimmed.startsWith("[")) {
            inWorkspacePackage = trimmed == "[workspace.package]"
            continue
        }
        if (inWorkspacePackage) {
            val match = Regex("""^version\s*=\s*"([^"]+)"""").find(trimmed)
            if (match != null) return@run match.groupValues[1]
        }
    }
    error("Could not find [workspace.package] version in ${workspaceCargoToml.absolutePath}")
}

val workspaceVersionCode: Int = run {
    val core = workspaceVersion.substringBefore('-')
    val parts = core.split('.').mapNotNull { it.toIntOrNull() }
    val major = parts.getOrElse(0) { 0 }
    val minor = parts.getOrElse(1) { 0 }
    val patch = parts.getOrElse(2) { 0 }
    (major * 10000 + minor * 100 + patch).coerceAtLeast(1)
}

val abiDebugSpecs = mapOf(
    "arm64-v8a" to (":shared:buildRustAndroidArm64" to "../target/aarch64-linux-android/debug/liblobby_ffi.so"),
    "x86_64" to (":shared:buildRustAndroidX86_64" to "../target/x86_64-linux-android/debug/liblobby_ffi.so"),
)

val abiReleaseSpecs = mapOf(
    "arm64-v8a" to (":shared:buildRustAndroidArm64Release" to "../target/aarch64-linux-android/release/liblobby_ffi.so"),
    "x86_64" to (":shared:buildRustAndroidX86_64Release" to "../target/x86_64-linux-android/release/liblobby_ffi.so"),
)

val pushRelayUrl: String = (findProperty("lobbyPushRelayUrl") as? String)
    ?.trim()
    ?.ifEmpty { null }
    ?: "https://push.late.fm/fcm"

val releaseKeystorePath: String? = System.getenv("ANDROID_KEYSTORE_PATH")?.trim()?.ifEmpty { null }
val releaseKeystorePassword: String? = System.getenv("ANDROID_KEYSTORE_PASSWORD")?.ifEmpty { null }
val releaseKeyAlias: String? = System.getenv("ANDROID_KEY_ALIAS")?.trim()?.ifEmpty { null }
val releaseKeyPassword: String? = System.getenv("ANDROID_KEY_PASSWORD")?.ifEmpty { null }
val hasReleaseSigning: Boolean = releaseKeystorePath != null
if (hasReleaseSigning) {
    val ksFile = file(releaseKeystorePath!!)
    check(ksFile.isFile) { "ANDROID_KEYSTORE_PATH does not exist: ${ksFile.absolutePath}" }
    check(!releaseKeystorePassword.isNullOrEmpty()) { "ANDROID_KEYSTORE_PASSWORD is required when ANDROID_KEYSTORE_PATH is set" }
    check(!releaseKeyAlias.isNullOrEmpty()) { "ANDROID_KEY_ALIAS is required when ANDROID_KEYSTORE_PATH is set" }
    check(!releaseKeyPassword.isNullOrEmpty()) { "ANDROID_KEY_PASSWORD is required when ANDROID_KEYSTORE_PATH is set" }
}

android {
    namespace = "io.github.frisksitron.lobby.android"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "io.github.frisksitron.lobby"
        minSdk = 28
        targetSdk = 37
        versionCode = workspaceVersionCode
        versionName = workspaceVersion

        ndk {
            abiFilters += requestedAbis
        }

        buildConfigField("String", "PUSH_RELAY_URL", "\"$pushRelayUrl\"")
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        getByName("release") {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

androidComponents {
    onVariants { variant ->
        val capName = variant.name.replaceFirstChar(Char::uppercase)
        val specs = if (variant.buildType == "release") abiReleaseSpecs else abiDebugSpecs
        val copyTask = tasks.register<CopyRustJniLibsTask>("copyRustJniLibs$capName") {
            val mapping = linkedMapOf<String, String>()
            requestedAbis.forEach { abi ->
                val (taskPath, relSoPath) = specs[abi]
                    ?: error("Unsupported Android ABI in -PlobbyAbis: $abi")
                dependsOn(taskPath)
                mapping[abi] = rootProject.layout.projectDirectory.file(relSoPath).asFile.absolutePath
            }
            abiToSoPath.set(mapping)
        }
        variant.sources.jniLibs?.addGeneratedSourceDirectory(
            copyTask,
            CopyRustJniLibsTask::outputDir,
        )
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(projects.shared)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.core.splashscreen)
    implementation(libs.androidx.fragment)
    implementation(libs.compose.ui)
    implementation(libs.firebase.messaging)
}

if (file("google-services.json").exists()) {
    apply(plugin = "com.google.gms.google-services")
}
