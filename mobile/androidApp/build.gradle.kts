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

val abiSpecs = mapOf(
    "arm64-v8a" to (":shared:buildRustAndroidArm64" to "../target/aarch64-linux-android/debug/liblobby_ffi.so"),
    "x86_64" to (":shared:buildRustAndroidX86_64" to "../target/x86_64-linux-android/debug/liblobby_ffi.so"),
)

val pushRelayUrl: String = (findProperty("lobbyPushRelayUrl") as? String)
    ?.trim()
    ?.ifEmpty { null }
    ?: "https://push.late.fm/fcm"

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
        versionCode = 1
        versionName = "0.3.2"

        ndk {
            abiFilters += requestedAbis
        }

        buildConfigField("String", "PUSH_RELAY_URL", "\"$pushRelayUrl\"")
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
        val copyTask = tasks.register<CopyRustJniLibsTask>("copyRustJniLibs$capName") {
            val mapping = linkedMapOf<String, String>()
            requestedAbis.forEach { abi ->
                val (taskPath, relSoPath) = abiSpecs[abi]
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
    implementation(libs.compose.ui)
    implementation(libs.firebase.messaging)
}

if (file("google-services.json").exists()) {
    apply(plugin = "com.google.gms.google-services")
}
