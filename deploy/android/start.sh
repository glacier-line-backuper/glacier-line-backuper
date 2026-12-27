#!/bin/bash
# Starts the Android device of this container, its screen in a browser, and its debug bridge.
if [ ! -d /data/avd/glb.avd ]; then
  echo no | avdmanager create avd -n glb -k "system-images;android-34;google_apis;x86_64" -d pixel_6
fi
rm -f /tmp/.X0-lock /tmp/.X11-unix/X0
Xvfb :0 -screen 0 1000x1250x24 >/dev/null 2>&1 &
sleep 1
export DISPLAY=:0
openbox >/dev/null 2>&1 &
x11vnc -display :0 -forever -shared -nopw -quiet >/dev/null 2>&1 &
websockify --web /usr/share/novnc 6080 localhost:5900 >/dev/null 2>&1 &
# The device's debug bridge listens inside the container only; hand it on.
socat TCP-LISTEN:5556,fork,reuseaddr TCP:127.0.0.1:5555 &
# Should the device stop, it is started again; what a stop leaves behind would keep it from
# starting.
while true; do
  rm -f /data/avd/glb.avd/*.lock
  rm -rf /tmp/android-* /root/.android/breakpad /root/.android/emu-crash* 2>/dev/null
  emulator -avd glb -no-audio -no-boot-anim -gpu swiftshader_indirect \
    -memory "${GLB_ANDROID_MEMORY:-4096}" -cores "${GLB_ANDROID_CORES:-4}" -no-snapshot
  sleep 3
done
