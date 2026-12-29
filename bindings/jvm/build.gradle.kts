// Build configuration for the `optikos-jvm` Java library bindings (`com.baremetalsystems:0.1.0`).
//
// Targets Java 22 (for the Foreign Function & Memory API) and configures JUnit 5 tests with
// `--enable-native-access=ALL-UNNAMED` so native FFI calls into `optikos-ffi` are permitted.

plugins {
    `java-library`
}

group = "com.baremetalsystems"
version = "0.1.0"

repositories {
    mavenCentral()
}

java {
    toolchain {
        languageVersion.set(JavaLanguageVersion.of(22))
    }
}

dependencies {
    testImplementation("org.junit.jupiter:junit-jupiter:5.11.4")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

tasks.test {
    useJUnitPlatform()
    jvmArgs("--enable-native-access=ALL-UNNAMED")
}