# An Android device in a container, for backing up LINE on a Linux machine that has no
# screen and no phone attached. See docs/line-app.md.
#
#   docker build --build-arg ACCEPT_ANDROID_SDK_LICENSE=yes -t glb-android deploy/android
#   docker run -d --name glb-android --restart unless-stopped --device /dev/kvm \
#     -v glb-android-data:/data -p 127.0.0.1:5556:5556 -p 127.0.0.1:6080:6080 glb-android
#
# The machine needs hardware virtualization (/dev/kvm). The device's screen is at
# http://127.0.0.1:6080/vnc.html, its debug bridge at 127.0.0.1:5556. Both listen on this
# machine only: whoever reaches them controls the device and the LINE account signed in on it.
FROM ubuntu:24.04

# The Android SDK has a license of its own (https://developer.android.com/studio/terms).
# Building this image downloads the SDK, so it asks that you have read and accepted it.
ARG ACCEPT_ANDROID_SDK_LICENSE=no
RUN test "$ACCEPT_ANDROID_SDK_LICENSE" = "yes" || \
    (echo "Read the Android SDK license, then build with --build-arg ACCEPT_ANDROID_SDK_LICENSE=yes" && false)

ENV DEBIAN_FRONTEND=noninteractive ANDROID_HOME=/opt/android ANDROID_AVD_HOME=/data/avd
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip \
    openjdk-17-jre-headless socat xvfb x11vnc novnc websockify openbox \
    libpulse0 libnss3 libx11-6 libxcb1 libxcomposite1 libxcursor1 libxdamage1 libxext6 libxfixes3 \
    libxi6 libxrender1 libxtst6 libxkbfile1 libgl1 libdrm2 libgbm1 libasound2t64 libdbus-1-3 \
    libfontconfig1 libxcb-cursor0 libxkbcommon-x11-0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 \
    libxcb-render-util0 libxcb-xinerama0 libxcb-shape0 libxcb-xkb1 libxcb-randr0 libxcb-xfixes0 \
    libxcb-sync1 libxcb-shm0 libsm6 libice6 libegl1 libxkbcommon0 \
    && rm -rf /var/lib/apt/lists/*
RUN mkdir -p $ANDROID_HOME/cmdline-tools && cd /tmp && \
    curl -fsSL -o tools.zip https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip && \
    unzip -q tools.zip && mv cmdline-tools $ANDROID_HOME/cmdline-tools/latest && rm tools.zip
ENV PATH=$PATH:/opt/android/cmdline-tools/latest/bin:/opt/android/platform-tools:/opt/android/emulator
# Android 14 with Google's services but without the Play Store: this build lets the debug
# bridge read an app's own files, which is the quickest and most exact way to back up, and it
# runs apps built for ARM phones (LINE has no build for x86).
RUN yes | sdkmanager --licenses >/dev/null && \
    sdkmanager "platform-tools" "emulator" "system-images;android-34;google_apis;x86_64" >/dev/null
RUN mkdir -p /data/avd
COPY start.sh /start.sh
EXPOSE 5556 6080
CMD ["/bin/bash", "/start.sh"]
