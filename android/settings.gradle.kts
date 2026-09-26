// The phone (plan/mobile.md): one Gradle project, one module. Gradle itself
// comes from the dev shell (flake.nix), not from a wrapper: the wrapper's
// download is a binary NixOS cannot run.
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "molf"
include(":app")
