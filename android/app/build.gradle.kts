plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// versionCode = 400000 + the CI run number, so every build installs over the last one.
val runNumber = (System.getenv("GITHUB_RUN_NUMBER") ?: "0").toInt()
val lemonVersion = (findProperty("lemonVersion") as String?)?.takeIf { it.isNotBlank() } ?: "0.4.1"
val keystoreFile = System.getenv("LEMON_KEYSTORE_FILE")

android {
    namespace = "com.mohasan.lemon"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.mohasan.lemon"
        minSdk = 26
        targetSdk = 35
        versionCode = 400000 + runNumber
        versionName = lemonVersion
        buildConfigField("String", "UPDATE_REPO", "\"MoHasan7/lemon\"")
        resourceConfigurations += listOf("en", "fa")
    }

    signingConfigs {
        create("release") {
            if (keystoreFile != null) {
                storeFile = file(keystoreFile)
                storePassword = System.getenv("LEMON_KEYSTORE_PASSWORD") ?: "lemonlemon"
                keyAlias = System.getenv("LEMON_KEY_ALIAS") ?: "lemon"
                keyPassword = System.getenv("LEMON_KEY_PASSWORD") ?: "lemonlemon"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = if (keystoreFile != null) signingConfigs.getByName("release") else signingConfigs.getByName("debug")
        }
    }

    // Native code: the ad-block engine (native/, built by CI with cargo-ndk into src/main/jniLibs).
    // The arm64 APK is what the updater picks on arm64 phones; the universal one also carries the
    // armeabi-v7a and x86_64 (emulator) libraries.
    splits {
        abi {
            isEnable = true
            reset()
            include("arm64-v8a")
            isUniversalApk = true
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
    kotlinOptions {
        jvmTarget = "17"
    }
    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
    packaging {
        // compressed in the APK (smaller download); Android unpacks the library once at install
        jniLibs.useLegacyPackaging = true
        resources.excludes += listOf("/META-INF/{AL2.0,LGPL2.1}", "DebugProbesKt.bin", "/META-INF/*.version", "kotlin/**")
    }
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }
}

dependencies {
    val bom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(bom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
}
