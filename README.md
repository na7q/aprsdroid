# 📡 NA7Q APRSdroid
### *The Ultimate APRS Companion for Android - Enhanced by NA7Q*

> 🌟 **This is the NA7Q enhanced build** of the [original APRSdroid](https://aprsdroid.org/) developed by NA7Q with extensive additional features and improvements specifically designed for advanced amateur radio operators. This is a **work in progress** with active development and regular updates.

---

<div align="center">

[![Android](https://img.shields.io/badge/Platform-Android-3DDC84?style=for-the-badge&logo=android&logoColor=white)](https://na7q.com/aprsdroid-osm/)
[![License](https://img.shields.io/badge/License-GPLv2-blue?style=for-the-badge)](https://www.gnu.org/licenses/gpl-2.0.html)
[![Kotlin](https://img.shields.io/badge/Built_with-Kotlin-7F52FF?style=for-the-badge&logo=kotlin&logoColor=white)](https://kotlinlang.org/)
[![Open Source](https://img.shields.io/badge/Open-Source-FF6B6B?style=for-the-badge)](https://github.com/na7q/aprsdroid)
[![Work in Progress](https://img.shields.io/badge/Status-Work_in_Progress-orange?style=for-the-badge)](https://na7q.com/aprsdroid-changelog/)

**[🌐 NA7Q APRSdroid](https://na7q.com/aprsdroid-osm/)** • **[📋 Changelog](https://na7q.com/aprsdroid-changelog/)** • **[🗺️ Original APRSdroid](https://aprsdroid.org/)**

</div>

---

## ✨ **What is NA7Q APRSdroid?**

NA7Q APRSdroid is a powerful, extensively enhanced Android application developed by **NA7Q** based on the original APRSdroid. This version adds numerous professional-grade features while maintaining seamless integration with the [**APRS (Automatic Packet Reporting System)**](http://aprs.org/) network. This build is a work in progress, and some features may be incomplete or broken at the time of download as development actively continues.

### 🎯 **Core Features**
- 📍 **Real-time Position Reporting** - Share your location with the APRS network
- 🗺️ **Interactive Station Map** - Visualize nearby amateur radio stations with offline mapping
- 💬 **APRS Messaging** - Send and receive messages through the network
- 🔄 **Network Integration** - Full compatibility with APRS infrastructure
- 🎨 **Modern Android UI** - Clean, intuitive interface designed for mobile use

### 🚀 **NA7Q Enhanced Features (Not in Official APRSdroid)**

Based on the official feature list from NA7Q:

#### 📡 **RF & Networking**
- 🔄 **Digipeater** - Direct or full digipeating capabilities
- 🌐 **2-Way IGating** - Full Internet Gateway functionality
- 📶 **Flexible Packet Routing** - Send packets via RF and APRS-IS, or RF only while IGating
- 🎚️ **Radio Control** - Support for Vero, BTech, Radioddity, and other radios
- 📻 **DigiRig Support** - Seamless integration with DigiRig interfaces
- 🔵 **Bluetooth Low Energy** - Stable BLE support (now stable and near completion!)

#### 🗺️ **Advanced Offline Mapping**
- 🗺️ **Offline Maps with MBTiles** - Complete offline operation capability
- 🆕 **MapsForge V3 Support** - NEW! Enhanced offline mapping with MapsForge
- 🌍 **OpenStreetMap Integration** - Full OSM compatibility for mapping
- ⚠️ **Note**: This version does not include the Google Maps API for enhanced privacy and reduced dependencies

#### 📊 **Data & Compression**
- 🗜️ **Mic-E Compression** - Efficient position encoding
- 🚨 **Mic-E Emergency Status** - Including EMERGENCY status support
- 📈 **Standard Compression** - Multiple compression formats supported

#### ⚙️ **User Experience Enhancements**
- 📏 **Unit Options** - Choose between Metric or Imperial units
- 🔧 **Hardware Control** - Option to disable hardware acceleration
- 📊 **Enhanced Station Viewer** - Added speed and course information
- 💬 **Advanced Messaging Tweaks** - Features for power users
- 🆔 **Message ID Control** - Option to disable Message ID
- 📋 **Smart Hub Log** - Sort by distance or newest stations
- 🔍 **Under-the-Hood Improvements** - Numerous performance and stability enhancements

---

### 🔮 **Development Roadmap**

NA7Q is actively developing additional features, including:

- 🌤️ **Improved APRS Parser** - Enhanced data parsing capabilities
- ☁️ **Weather Readability** - Better weather data display
- 📏 **Altitude in Hub Log** - Show altitude information
- 🖥️ **Full Screen Mode** - Immersive display option
- 📱 **Mobile HUD Integration** - Enhanced heads-up display
- 🆔 **Device Identifier in Hub** - Better station identification
- 🔧 **BLE Bug Fixes** - Crash fixes for BLE device selection
- 📟 **APRS Message Query Commands** - Support for ?APRSM and similar
- 🐭 **MICE Code Cleanup** - Improved Mic-E implementation
- 📋 **Enhanced Beacon Types** - List menu for beacon selection
- 🚨 **MICE Emergency Alerts** - Alert system for emergency status
- 📡 **Station Path Display** - Show direct vs digipeated stations
- ➕ **And Much More!**

## 🚀 **Quick Start**

### 📲 **Installation**

> ⚠️ **Important**: Uninstall any previous OFFICIAL version of APRSdroid before installing NA7Q's version

1. **Download the latest APK** from release page
2. **Optional**: Download the Mobile HUD APK from [**https://na7q.com/aprsdroid-osm/**](https://na7q.com/aprsdroid-osm/) (experimental, landscape mode recommended)
3. **Install** both APKs on your Android device

### 🗺️ **Setting Up Offline Maps**

For Android 11+ devices, manual storage permissions are required for offline mapping files:

1. In APRSdroid settings, go to **OSM Maps** category
2. Tap **"Grant Storage Permissions"**
3. Grant **ALL file permissions** for device storage access
4. Set map viewer to **OpenStreetMap.org** to use offline maps
5. Configure offline maps in the **OSM Maps** preferences section

#### 🗺️ **Getting Maps**

NA7Q provides several tools for downloading offline maps:

- 🌍 [**World Map**](https://na7q.com/wp-content/uploads/2024/12/map.mbtiles) - Ready-to-use world map
- 🖥️ [**OSM Map Maker (Windows)**](https://downloads.aprs.wiki/APRSdroid/gui7-concurrency.exe) - Windows GUI tool
- 🐍 [**Python Map Maker**](https://na7q.com/wp-content/uploads/2025/01/gui7-concurrency.py) - Python script version
- 🗺️ [**Multi-Map Maker**](https://na7q.com/wp-content/uploads/2025/02/mapmaker-0.2.exe) - Advanced mapping tool
- 👁️ [**Map Viewer**](https://na7q.com/wp-content/uploads/2025/02/mapviewer.exe) - Preview downloaded maps
- 🌐 [**BBBike MapsForge**](https://extract.bbbike.org/) - Alternative map source

**Map Requirements**: 
- Use **MBTiles format** (PNG or JPG, NOT Vector/PBF)
- Specify precise locations like "Portland, Oregon" or "Texas USA"
- Zoom levels 1-18 (recommend 13-14 for states)
- Note: Large areas at high zoom can be 2-5GB+

### 📚 **Documentation & Support**
- 🌐 [**NA7Q APRSdroid Homepage**](https://na7q.com/aprsdroid-osm/)
- 📋 [**Changelog**](https://na7q.com/aprsdroid-changelog/)
- 📖 [**Original APRSdroid FAQ**](https://github.com/ge0rg/aprsdroid/wiki/Frequently-Asked-Questions)
- ⚙️ [**Original APRSdroid Configuration Guide**](https://github.com/ge0rg/aprsdroid/wiki/Settings)
- 📧 **Contact NA7Q** - Check QRZ for contact information

---

## 💖 **Support NA7Q's Development**

NA7Q APRSdroid has had over 1851 downloads and the Mobile HUD has had 400 downloads, making it a valuable resource for the amateur radio community. This project is developed and maintained by **NA7Q** as a labor of love for fellow amateur radio enthusiasts.

<div align="center">

[![Support on Patreon](https://img.shields.io/badge/Support-Patreon-FF424D?style=for-the-badge&logo=patreon&logoColor=white)](https://www.patreon.com/c/NA7Q/home)

**Your support helps fund continued development, new features, and keeps NA7Q APRSdroid free for the amateur radio community! 🙏**

*If you like the work NA7Q has put into this enhanced APRSdroid, please consider supporting on Patreon!*

</div>

---

## 🛠️ **Development & Compilation**

### 🏗️ **Build Environment**
The Android application is built with Kotlin and Gradle. The build also packages the Java libraries and native modem and map components.
Use a clean release build when preparing an APK for distribution.

### 📋 **Prerequisites**

- JDK 17 or 21, Git, and the Android SDK command-line tools.
- Rust with Android targets for ARM and x86, in both 32- and 64-bit variants.
- Optional Google Maps API key. Put `mapsApiKey=YOUR_KEY` in `local.properties` to use your own key.

### 🚀 **Build from source**

With `ANDROID_HOME` pointing to your SDK and `sdkmanager` on your path:

```bash
sdkmanager --licenses
sdkmanager "platform-tools" "platforms;android-36" "build-tools;35.0.0" "ndk;27.3.13750724"
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
export VARA_ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.3.13750724"

git clone --recurse-submodules https://github.com/na7q/aprsdroid.git
cd aprsdroid
./gradlew assembleDebug
```

The Gradle wrapper selects Gradle 8.13. The build compiles the VARA HF and MapLibre APRS native libraries for all four Android ABIs. Use `./gradlew clean assembleRelease` for a release APK. To sign it through Gradle, set `RELEASE_STORE_FILE`, `RELEASE_STORE_PASSWORD`, `RELEASE_KEY_ALIAS`, and `RELEASE_KEY_PASSWORD` in your **user Gradle properties**. Installing over an existing APK requires that APK’s signing key and a compatible version code.

---

## 📜 **License**

This project is licensed under the **GNU General Public License v2.0** - see the [LICENSE](LICENSE) file for details.

---

## 🤝 **Contributing**

We welcome contributions from the amateur radio community! Whether you're fixing bugs, adding features, or improving documentation, your help makes APRSdroid better for everyone.

---

<div align="center">

**Made with ❤️ by Amateur Radio operators, for Amateur Radio operators**

*73 and happy APRSing!* 📡

</div>
