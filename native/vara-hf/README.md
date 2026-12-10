# VARA HF audio in APRSdroid

Select **VARA HF Audio** as the connection protocol on Android 5.0 or later.
Connect your radio's receive and transmit audio to Android and configure the
radio or interface for VOX. The mode uses the Android system input and media
output at 48 kHz. Check the audio level and VOX timing with another VARA HF
station before relying on beacons or messages.

The backend sends and receives AX.25 UI frames as unconnected VARA HF
broadcasts. These broadcasts use a 500 Hz waveform. This is a half-duplex
audio backend for APRS; VARA connected sessions and FM are outside its scope.

## Build

In addition to APRSdroid's existing Android build prerequisites, set
`VARA_ANDROID_NDK_HOME` to an installed Android NDK and install Rust with these targets:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
./gradlew assembleDebug
```

Gradle builds and packages the JNI library for all four ABIs. Test the modem
bridge on a development machine with
`cargo test --release --locked --manifest-path native/vara-hf/Cargo.toml`.

## Source

The vendored `vara-dsp` and `verityrf-modem` crates are from
[VerityRF 0.1.28](https://verityrf.com/downloads) and are GPL-3.0-or-later.
Their license is in `vendor/LICENSE`. APRSdroid's GPL-2.0-or-later notice
is in `res/values/strings.xml`. The combined VARA-enabled build is provided
under GPL-3.0-or-later.
