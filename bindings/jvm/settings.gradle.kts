// Gradle settings for the `optikos-jvm` Java/JVM bindings project.
// Enables the Foojay toolchain resolver plugin so Gradle can auto-provision the required JDK.

plugins {
    id("org.gradle.toolchains.foojay-resolver-convention") version "1.0.0"
}

rootProject.name = "optikos-jvm"