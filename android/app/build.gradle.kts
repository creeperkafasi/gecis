plugins {
    id("com.android.application")
}

android {
    namespace = "dev.denizt.gecis"
    compileSdk = 37

    defaultConfig {
        applicationId = "dev.denizt.gecis"
        minSdk = 30
        targetSdk = 37
        versionCode = 1
        versionName = "0.1"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}
