import com.sun.jna.Platform
import org.gradle.internal.os.OperatingSystem

val group: String = providers.gradleProperty("group").get()
val version: String = providers.gradleProperty("version").get()

plugins {
  `java-library`
  kotlin("jvm") version "2.4.21"
  id("com.gradleup.shadow") version "8.3.11"
  id("com.vanniktech.maven.publish") version "0.37.0"
}

repositories { mavenCentral() }

dependencies {
  implementation("net.java.dev.jna:jna:5.19.1")
  testImplementation(kotlin("test"))
}

buildscript { dependencies { classpath("net.java.dev.jna:jna:5.19.1") } }

mavenPublishing {
  publishToMavenCentral(automaticRelease = true)
  signAllPublications()

  coordinates(group, rootProject.name, version)

  pom {
    name.set(rootProject.name)
    description.set("A d-DNNF reasoner.")
    inceptionYear.set("2024")
    url.set("https://github.com/practical-kc/ddnnife")
    licenses {
      license {
        name.set("The GNU Lesser General Public License, Version 3.0 or later")
        url.set("https://www.gnu.org/licenses/lgpl-3.0.html")
        distribution.set("https://www.gnu.org/licenses/lgpl-3.0.txt")
      }
    }
    developers {
      developer {
        id.set("SundermannC")
        name.set("Chico Sundermann")
        url.set("https://github.com/SundermannC")
      }
      developer {
        id.set("uulm-janbaudisch")
        name.set("Jan Baudisch")
        url.set("https://github.com/uulm-janbaudisch")
      }
    }
    scm {
      url.set("https://github.com/practical-kc/ddnnife")
      connection.set("scm:git:git://github.com/practical-kc/ddnnife.git")
      developerConnection.set("scm:git:ssh://git@github.com/practical-kc/ddnnife.git")
    }
  }
}

val resourcePrefix: String =
    if (hasProperty("generatePrefix")) {
      property("generatePrefix").toString()
    } else {
      Platform.RESOURCE_PREFIX
    }

val libraryName: String =
    if (hasProperty("generateLib")) {
      property("generateLib").toString()
    } else {
      OperatingSystem.current().getSharedLibraryName("ddnnife")
    }

val singleLibrary = hasProperty("library")
val multipleLibraries = hasProperty("libraries")

// When no library oder library folder is passed, we only target the current system
// and directly use Rust to build the library.
val onlyCurrent = !singleLibrary && !multipleLibraries

// Directory structure for generated files.
val nativeDir = layout.buildDirectory.dir("generated/native").get()
val bindingsDir = layout.buildDirectory.dir("generated/bindings").get()

val libraryDest = "${nativeDir}/${resourcePrefix}"

var librariesPath = ""

if (onlyCurrent) {
  librariesPath = "../../target/release/${libraryName}"
}

if (singleLibrary) {
  librariesPath = property("library").toString()
}

if (multipleLibraries) {
  librariesPath = property("libraries").toString()
}

// The bindgen tool can be passed via the `bindgen` property, otherwise we invoke it via cargo.
val bindgen =
    if (hasProperty("bindgen")) {
      listOf(property("bindgen").toString())
    } else {
      listOf("cargo", "run", "--bin", "uniffi-bindgen")
    }

// Build the Rust library in case no path to libraries was given.
if (onlyCurrent) {
  tasks.register<Exec>("buildRust") {
    group = "Build"
    description = "Compiles the Rust library."
    commandLine("cargo", "build", "--release", "--package", "ddnnife_ffi")
  }
}

tasks.register<Copy>("nativeLibrary") {
  group = "Build"
  description = "Copies the native library."

  if (onlyCurrent || singleLibrary) {
    from(librariesPath)
    into(libraryDest)
  }

  if (multipleLibraries) {
    from(librariesPath)
    into(nativeDir)
  }

  outputs.dir(nativeDir)

  if (onlyCurrent) {
    dependsOn("buildRust")
  }
}

tasks.register<Exec>("generateBindings") {
  group = "Build"
  description = "Generates the Kotlin uniffi bindings for the Rust crate."
  commandLine(bindgen)
  args(
      "generate",
      "--language",
      "kotlin",
      "--out-dir",
      "$bindingsDir",
      "--library",
      "${libraryDest}/${libraryName}",
      "--metadata-no-deps",
      "--no-format",
  )

  outputs.dir(bindingsDir)
  dependsOn("nativeLibrary")
}

tasks.processResources {
  from(nativeDir)
  dependsOn("nativeLibrary")
}

tasks.compileKotlin { dependsOn("generateBindings") }

tasks.matching { it.name == "sourcesJar" }.configureEach { dependsOn("generateBindings") }

sourceSets.main { kotlin.srcDir(bindingsDir) }

tasks.test {
  useJUnitPlatform()

  testLogging {
    events("passed", "skipped", "failed")
    showStandardStreams = true
  }
}
