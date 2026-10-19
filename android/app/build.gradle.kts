plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.roborazzi)
}

// The Rust workspace this module lives in. The core is built from here on
// every build, so the APK never carries a library older than the sources
// (spec/mobile.md, "Стек").
val workspace: File = rootDir.parentFile
val cargoTarget: File = System.getenv("CARGO_TARGET_DIR")?.let { File(it) }?.let {
    if (it.isAbsolute) it else workspace.resolve(it)
} ?: workspace.resolve("target")
val rustOut = layout.buildDirectory.dir("rust")

// The core per build type. Debug carries both ABIs — the phone
// (arm64-v8a) and the emulator (x86_64) — and the debug profile; release is
// what goes onto a phone: arm64-v8a only, the release profile. cargo-ndk finds
// the NDK through ANDROID_NDK_HOME, which the dev shell sets.
fun cargoNdk(buildType: String, release: Boolean, abis: List<String>) =
    tasks.register<Exec>("cargoNdk${buildType.replaceFirstChar { it.uppercase() }}") {
        group = "rust"
        description = "Builds libmolf_mobile.so ($buildType) for Android with cargo-ndk"
        workingDir = workspace
        val out = rustOut.map { it.dir("jniLibs/$buildType") }
        outputs.dir(out)
        // cargo decides what is fresh; Gradle must not cache over it.
        outputs.upToDateWhen { false }
        commandLine(
            listOf("cargo", "ndk", "--platform", "28") +
                abis.flatMap { listOf("-t", it) } +
                listOf("-o", out.get().asFile.path, "build", "-p", "molf-mobile") +
                (if (release) listOf("--release") else emptyList()),
        )
    }

val releaseAbis = listOf("arm64-v8a")
val cargoNdkDebug = cargoNdk("debug", release = false, abis = listOf("arm64-v8a", "x86_64"))
val cargoNdkRelease = cargoNdk("release", release = true, abis = releaseAbis)

// The same core for the machine that runs the JVM tests (layer 2), and the
// library the bindings generator reads the interface from.
val cargoHost by tasks.registering(Exec::class) {
    group = "rust"
    description = "Builds libmolf_mobile.so for the host"
    workingDir = workspace
    outputs.upToDateWhen { false }
    commandLine("cargo", "build", "-p", "molf-mobile")
}

// Kotlin generated from the host library: what the .so exports is what
// Kotlin sees, declared once, in Rust.
val uniffiBindings by tasks.registering(Exec::class) {
    group = "rust"
    description = "Generates the Kotlin bindings of the core with uniffi-bindgen"
    dependsOn(cargoHost)
    workingDir = workspace
    val out = rustOut.map { it.dir("kotlin") }
    outputs.dir(out)
    outputs.upToDateWhen { false }
    commandLine(
        "cargo", "run", "-q", "-p", "molf-mobile", "--features", "cli", "--bin", "uniffi-bindgen", "--",
        "generate", "--library", cargoTarget.resolve("debug/libmolf_mobile.so").path,
        "--language", "kotlin", "--no-format", "--out-dir", out.get().asFile.path,
    )
}

android {
    namespace = "molf.app"
    compileSdk = 36
    // What the flake composes (flake.nix, `android`): the SDK directory is
    // read-only, so AGP must not want another.
    buildToolsVersion = "36.0.0"
    // The NDK the flake composes (nix/shell.nix). AGP strips the debug
    // information out of the .so only when it knows the NDK; without it the
    // release core carried it into the APK ("Unable to strip").
    ndkVersion = "29.0.14206865"

    // The release key is the owner's and never enters the repository: its
    // path and passwords come from the environment. Without them the release
    // APK is built unsigned, which Android will not install.
    val keystore = System.getenv("MOLF_ANDROID_KEYSTORE")
    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("MOLF_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("MOLF_ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("MOLF_ANDROID_KEY_PASSWORD")
            }
        }
    }

    defaultConfig {
        applicationId = "molf.app"
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // JNA's AAR carries its native library for every ABI; the phone
            // needs one.
            ndk { abiFilters += releaseAbis }
            signingConfig = signingConfigs.findByName("release")
        }
    }

    buildFeatures {
        compose = true
        // `BuildConfig.DEBUG`: the recorder's fixture path is a debug thing.
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }

    sourceSets {
        getByName("main") {
            java.srcDir(rustOut.map { it.dir("kotlin") })
        }
        getByName("debug") {
            jniLibs.srcDir(rustOut.map { it.dir("jniLibs/debug") })
        }
        getByName("release") {
            jniLibs.srcDir(rustOut.map { it.dir("jniLibs/release") })
        }
    }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }

    lint {
        // The catalogue gate of the phone (spec/mobile.md, "Строки
        // интерфейса"): a literal at the point of display, a string nothing
        // shows, a translation with no source — each is an error.
        error += listOf("HardcodedText", "UnusedResources", "MissingTranslation", "ExtraTranslation")
        abortOnError = true
        warningsAsErrors = false
    }
}

// The one JDK of the dev shell (flake.nix); Gradle is not allowed to look
// for or download another.
kotlin {
    jvmToolchain(21)
}

tasks.named("preBuild") {
    dependsOn(uniffiBindings)
}
afterEvaluate {
    tasks.named("preDebugBuild") { dependsOn(cargoNdkDebug) }
    tasks.named("preReleaseBuild") { dependsOn(cargoNdkRelease) }
}

// The JVM tests load the host library through JNA (layer 2).
tasks.withType<Test>().configureEach {
    dependsOn(cargoHost)
    systemProperty("jna.library.path", cargoTarget.resolve("debug").path)
    systemProperty("robolectric.graphicsMode", "NATIVE")
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation(libs.lifecycle.runtime.compose)
    // The camera for the pairing code (MB4): CameraX and ZXing, neither of
    // which needs Google's services.
    implementation(libs.camerax.core)
    implementation(libs.camerax.camera2)
    implementation(libs.camerax.lifecycle)
    implementation(libs.camerax.view)
    implementation(libs.zxing)
    // The AAR carries JNA's native library per ABI; the tests use the plain
    // jar on the host.
    implementation("${libs.jna.get()}@aar")

    testImplementation(libs.junit)
    testImplementation(libs.androidx.test.ext.junit)
    testImplementation(libs.robolectric)
    testImplementation(libs.roborazzi)
    testImplementation(libs.roborazzi.compose)
    testImplementation(libs.roborazzi.junit.rule)
    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.ui.test.junit4)
    testImplementation(libs.jna)
    debugImplementation(libs.compose.ui.test.manifest)
}
