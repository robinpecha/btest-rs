# Build image for the BTest Android app (Tauri 2): Ubuntu 22.04, JDK 17, Android SDK (platforms 37 + 36,
# build-tools 36.0.0), NDK r27d, Node 22, Rust stable with the aarch64/x86_64 Android targets.
# Caches (cargo, Gradle, npm, target) are not baked in; scripts/build-apk.sh mounts them from the host.
#   docker build -t btest-android-build:1 - < android/docker/Dockerfile
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      openjdk-17-jdk-headless build-essential curl unzip ca-certificates git \
 && curl -fsSL https://deb.nodesource.com/setup_22.x | bash - && apt-get install -y nodejs \
 && rm -rf /var/lib/apt/lists/*
ARG CMDLINE=16111833
ARG NDK=27.3.13750724
ARG NDK_REL=r27d
# compileSdk of the generated Gradle project (Tauri 2.12: 37) and the AGP default build-tools
ARG PLATFORM=37.0
ARG BUILD_TOOLS=36.0.0
ENV JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64 \
    ANDROID_HOME=/opt/android-sdk \
    ANDROID_SDK_ROOT=/opt/android-sdk \
    NDK_HOME=/opt/android-sdk/ndk/${NDK}
ENV PATH=/opt/android-sdk/cmdline-tools/latest/bin:/opt/android-sdk/platform-tools:/opt/android-sdk/build-tools/${BUILD_TOOLS}:$PATH
RUN mkdir -p $ANDROID_HOME/cmdline-tools \
 && curl -fsSL -o /tmp/ct.zip https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE}_latest.zip \
 && unzip -q /tmp/ct.zip -d $ANDROID_HOME/cmdline-tools \
 && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest \
 && rm /tmp/ct.zip \
 && yes | sdkmanager --licenses >/dev/null \
 && sdkmanager "platform-tools" "platforms;android-${PLATFORM}" "build-tools;${BUILD_TOOLS}" >/dev/null \
 && chmod -R a+rX $ANDROID_HOME
RUN curl -fsSL -o /tmp/ndk.zip https://dl.google.com/android/repository/android-ndk-${NDK_REL}-linux.zip \
 && unzip -q /tmp/ndk.zip -d /tmp/ndk && mkdir -p $ANDROID_HOME/ndk && mv /tmp/ndk/android-ndk-${NDK_REL} $NDK_HOME \
 && rm -rf /tmp/ndk.zip /tmp/ndk && chmod -R a+rX $NDK_HOME
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
      --target aarch64-linux-android --target x86_64-linux-android \
 && chmod -R a+rX /usr/local/rustup /usr/local/cargo
# Android platform used by the Tauri Android library (compileSdk 36)
ARG LIB_PLATFORM=36
RUN sdkmanager "platforms;android-${LIB_PLATFORM}" >/dev/null && chmod -R a+rX $ANDROID_HOME/platforms
ENV npm_config_cache=/cache/npm CARGO_TARGET_DIR=/cache/target GRADLE_USER_HOME=/cache/gradle
WORKDIR /work
