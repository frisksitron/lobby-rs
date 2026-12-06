import org.gradle.api.DefaultTask
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.tasks.InputFile
import org.gradle.api.tasks.OutputDirectory
import org.gradle.api.tasks.TaskAction
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.androidApplication)
    alias(libs.plugins.composeCompiler)
}

abstract class CopyRustJniLibsTask : DefaultTask() {
    @get:InputFile
    abstract val inputSo: RegularFileProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun copySo() {
        val target = outputDir.file("arm64-v8a/liblobby_ffi.so").get().asFile
        target.parentFile.mkdirs()
        inputSo.get().asFile.copyTo(target, overwrite = true)
    }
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
        versionCode = 1
        versionName = "0.2.4"

        ndk {
            abiFilters += listOf("arm64-v8a")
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
        val copyTask = tasks.register<CopyRustJniLibsTask>("copyRustJniLibs$capName") {
            dependsOn(":shared:buildRustAndroidArm64")
            inputSo.set(
                rootProject.layout.projectDirectory.file(
                    "../target/aarch64-linux-android/debug/liblobby_ffi.so",
                ),
            )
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
    implementation(libs.compose.ui)
}
