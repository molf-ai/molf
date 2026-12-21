plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.roborazzi)
}

// The Rust workspace this module lives in. The core is built from here on
// every build, so the APK never carries a library older than the sources.
val rustWorkspace: File = rootDir.parentFile
val cargoTarget: File = System.getenv("CARGO_TARGET_DIR")?.let { File(it) }?.let {
    if (it.isAbsolute) it else rustWorkspace.resolve(it)
} ?: rustWorkspace.resolve("target")

// The core per build type, where AGP asks for it. cargo-ndk finds the NDK
// through ANDROID_NDK_HOME, which the dev shell sets.
abstract class CargoNdk @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal
    abstract val workspace: DirectoryProperty

    @get:Input
    abstract val abis: ListProperty<String>

    @get:Input
    abstract val release: Property<Boolean>

    @get:OutputDirectory
    abstract val libraries: DirectoryProperty

    @TaskAction
    fun build() {
        exec.exec {
            workingDir(workspace)
            commandLine(
                listOf("cargo", "ndk", "--platform", "28") +
                    abis.get().flatMap { listOf("-t", it) } +
                    listOf("-o", libraries.get().asFile.path, "build", "-p", "molf-mobile") +
                    (if (release.get()) listOf("--release") else emptyList()),
            )
        }
    }
}

// Debug carries both ABIs — the phone (arm64-v8a) and the emulator
// (x86_64) — and the debug profile; release is what goes onto a phone:
// arm64-v8a only, the release profile.
val releaseAbis = listOf("arm64-v8a")
fun cargoNdk(buildType: String, isRelease: Boolean, targets: List<String>) =
    tasks.register<CargoNdk>("cargoNdk$buildType") {
        group = "rust"
        description = "Builds libmolf_mobile.so ($buildType) for Android with cargo-ndk"
        workspace = rustWorkspace
        abis = targets
        release = isRelease
        // cargo decides what is fresh; Gradle must not cache over it.
        outputs.upToDateWhen { false }
    }

val cargoNdkDebug = cargoNdk("Debug", isRelease = false, targets = listOf("arm64-v8a", "x86_64"))
val cargoNdkRelease = cargoNdk("Release", isRelease = true, targets = releaseAbis)

// The same core for the machine that runs the JVM tests (layer 2), and the
// library the bindings generator reads the interface from.
val cargoHost = tasks.register<Exec>("cargoHost") {
    group = "rust"
    description = "Builds libmolf_mobile.so for the host"
    workingDir = rustWorkspace
    outputs.upToDateWhen { false }
    commandLine("cargo", "build", "-p", "molf-mobile")
}

// Kotlin generated from the host library: what the .so exports is what
// Kotlin sees, declared once, in Rust.
abstract class UniffiBindings @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal
    abstract val workspace: DirectoryProperty

    @get:Internal
    abstract val library: RegularFileProperty

    @get:OutputDirectory
    abstract val sources: DirectoryProperty

    @TaskAction
    fun generate() {
        exec.exec {
            workingDir(workspace)
            commandLine(
                "cargo", "run", "-q", "-p", "molf-mobile", "--features", "cli", "--bin", "uniffi-bindgen", "--",
                "generate", "--library", library.get().asFile.path,
                "--language", "kotlin", "--no-format", "--out-dir", sources.get().asFile.path,
            )
        }
    }
}

val uniffiBindings = tasks.register<UniffiBindings>("uniffiBindings") {
    group = "rust"
    description = "Generates the Kotlin bindings of the core with uniffi-bindgen"
    dependsOn(cargoHost)
    workspace = rustWorkspace
    library = cargoTarget.resolve("debug/libmolf_mobile.so")
    outputs.upToDateWhen { false }
}

androidComponents {
    onVariants { variant ->
        variant.sources.kotlin?.addGeneratedSourceDirectory(uniffiBindings, UniffiBindings::sources)
        val core = if (variant.buildType == "release") cargoNdkRelease else cargoNdkDebug
        variant.sources.jniLibs?.addGeneratedSourceDirectory(core, CargoNdk::libraries)
    }
}

android {
    namespace = "molf.app"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    // What the flake composes (nix/shell.nix, `android`): the SDK directory is
    // read-only, so AGP must not want another.
    buildToolsVersion = "37.0.0"
    // The NDK the flake composes (nix/shell.nix). AGP strips the debug
    // information out of the .so only when it knows the NDK; without it the
    // release core carried it into the APK ("Unable to strip").
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "molf.app"
        minSdk = 28
        // Not 37: Android 17 then keeps the app off the local network, where
        // the computer is, until the person allows it, and the app does not
        // ask yet.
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
            // The machine's debug key until the release has its own:
            // it installs over the debug build already on the phone, but
            // another machine signs with another key.
            signingConfig = signingConfigs.getByName("debug")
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

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }

    lint {
        // The catalogue gate of the phone: a literal at the point of display, a
        // string nothing shows, a translation with no source — each is an
        // error.
        error += listOf("HardcodedText", "UnusedResources", "MissingTranslation", "ExtraTranslation")
        abortOnError = true
        warningsAsErrors = false
    }
}

// The one JDK of the dev shell (nix/shell.nix); Gradle is not allowed to look
// for or download another.
kotlin {
    jvmToolchain(21)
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
    // The camera for the pairing code: CameraX and ZXing, neither of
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
