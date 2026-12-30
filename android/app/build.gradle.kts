import java.util.Properties

plugins {
    id("com.android.application")
}

val keystorePropsFile = rootProject.file("keystore.properties")
val keystoreProps = Properties().apply {
    if (keystorePropsFile.isFile) {
        keystorePropsFile.inputStream().use { load(it) }
    }
}

fun signingProp(propKey: String, envKey: String): String? =
    System.getenv(envKey)?.takeIf { it.isNotBlank() }
        ?: keystoreProps.getProperty(propKey)?.takeIf { it.isNotBlank() }

val releaseStoreFilePath = signingProp("storeFile", "SAYHAND_KEYSTORE_FILE")
val releaseStorePassword = signingProp("storePassword", "SAYHAND_KEYSTORE_PASSWORD")
val releaseKeyAlias = signingProp("keyAlias", "SAYHAND_KEY_ALIAS")
val releaseKeyPassword = signingProp("keyPassword", "SAYHAND_KEY_PASSWORD")
val hasReleaseSigning =
    releaseStoreFilePath != null &&
        file(releaseStoreFilePath).isFile &&
        releaseStorePassword != null &&
        releaseKeyAlias != null &&
        releaseKeyPassword != null

val presetPropsFile = rootProject.file("../.signing/preset-keys.properties")
val presetProps = Properties().apply {
    if (presetPropsFile.isFile) {
        presetPropsFile.inputStream().use { load(it) }
    }
}

fun presetProp(propKey: String, envKey: String): String =
    System.getenv(envKey)?.takeIf { it.isNotBlank() }
        ?: presetProps.getProperty(propKey)?.takeIf { it.isNotBlank() }
        ?: ""

fun escapeBuildConfigString(value: String): String =
    "\"" + value.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "").replace("\r", "") + "\""

val defaultXiaomaUrl = presetProp("xiaomaUrl", "SAYHAND_DEFAULT_XIAOMA_URL")
val defaultXiaomaKey = presetProp("xiaomaKey", "SAYHAND_DEFAULT_XIAOMA_KEY")
val defaultOfficialOpenAiKey = presetProp("officialOpenAiKey", "SAYHAND_DEFAULT_OFFICIAL_OPENAI_KEY")
val defaultMiniCpmKey = presetProp("minicpmKey", "SAYHAND_DEFAULT_MINICPM_KEY")
val seedRelease =
    (findProperty("sayhandSeedRelease")?.toString()?.equals("true", ignoreCase = true) == true) ||
        (System.getenv("SAYHAND_SEED_RELEASE") == "1")

android {
    namespace = "com.ufomaker.sayhand"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "com.ufomaker.sayhand"
        minSdk = 26
        targetSdk = 36
        versionCode = 33
        versionName = "1.0.26"

        buildConfigField("String", "DEFAULT_XIAOMA_URL", "\"\"")
        buildConfigField("String", "DEFAULT_XIAOMA_KEY", "\"\"")
        buildConfigField("String", "DEFAULT_OFFICIAL_OPENAI_KEY", "\"\"")
        buildConfigField("String", "DEFAULT_MINICPM_KEY", "\"\"")

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseStoreFilePath!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
                enableV1Signing = true
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        release {
            isDebuggable = false
            isMinifyEnabled = false
            if (seedRelease) {
                buildConfigField("String", "DEFAULT_XIAOMA_URL", escapeBuildConfigString(defaultXiaomaUrl))
                buildConfigField("String", "DEFAULT_XIAOMA_KEY", escapeBuildConfigString(defaultXiaomaKey))
                buildConfigField("String", "DEFAULT_OFFICIAL_OPENAI_KEY", escapeBuildConfigString(defaultOfficialOpenAiKey))
                buildConfigField("String", "DEFAULT_MINICPM_KEY", escapeBuildConfigString(defaultMiniCpmKey))
            }
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
        debug {
            isDebuggable = true
            isMinifyEnabled = false
            buildConfigField("String", "DEFAULT_XIAOMA_URL", escapeBuildConfigString(defaultXiaomaUrl))
            buildConfigField("String", "DEFAULT_XIAOMA_KEY", escapeBuildConfigString(defaultXiaomaKey))
            buildConfigField("String", "DEFAULT_OFFICIAL_OPENAI_KEY", escapeBuildConfigString(defaultOfficialOpenAiKey))
            buildConfigField("String", "DEFAULT_MINICPM_KEY", escapeBuildConfigString(defaultMiniCpmKey))
        }
    }

    buildFeatures {
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

gradle.taskGraph.whenReady {
    val buildingRelease = allTasks.any { it.name.contains("Release") && (it.name.contains("assemble") || it.name.contains("bundle")) }
    if (buildingRelease && !hasReleaseSigning) {
        throw GradleException(
            "Release signing is not configured. Provide android/keystore.properties or SAYHAND_KEYSTORE_* env vars (see scripts/build-android.sh)."
        )
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
}
