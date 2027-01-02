#!/bin/sh
# Builds the app without Android's SDK or Gradle, from what is next to this file, the built pages
# (`npm run build` in `web/`) and the server built for the phone (`server.sh`):
#
#     R8_JAR=/path/to/r8.jar KEY=/path/to/key.pem CERT=/path/to/cert.der \
#         ./build.sh x86_64=/path/to/glb-server arm64-v8a=/path/to/glb-server
#
# Needs a JDK (17 or later), Python 3 with the `cryptography` package, and the D8 compiler of
# Android, which is `lib/r8.jar` of Android's command line tools or `d8.jar` of its build tools.
# TEST=1 makes one whose folder can be looked into over adb (`run-as`): never for giving out.
# No key is made or kept here. Android takes an app over an earlier one only where both are signed
# with the same key. The files under stubs/ are outlines of the classes of Android the app uses,
# so that it can be compiled without the SDK; they are not put into the app.
set -e
cd "$(dirname "$0")"
: "${R8_JAR:?set R8_JAR to the r8.jar or d8.jar of Android}"
: "${KEY:?set KEY to the private key to sign with}"
: "${CERT:?set CERT to its certificate}"
WEB="${WEB:-../../web/dist}"
[ -f "$WEB/index.html" ] || { echo "no built pages in $WEB"; exit 1; }
[ $# -gt 0 ] || { echo "say which server goes in, as <abi>=<file>"; exit 1; }
rm -rf build/stubs build/classes build/dex && mkdir -p build/stubs build/classes build/dex
JAVAC="java -m jdk.compiler/com.sun.tools.javac.Main"
$JAVAC -nowarn -source 8 -target 8 -d build/stubs $(find stubs -name '*.java') 2>&1 | grep -av '^warning\|^[0-9]* warning' || true
$JAVAC -nowarn -source 8 -target 8 -cp build/stubs -d build/classes $(find src -name '*.java') 2>&1 | grep -av '^warning\|^[0-9]* warning' || true
for source in $(find src -name '*.java'); do
    [ -f "build/classes/$(echo "${source#src/}" | sed 's/java$/class/')" ] || { echo "not compiled: $source"; exit 1; }
done
java -cp "$R8_JAR" com.android.tools.r8.D8 --min-api 26 --no-desugaring --output build/dex \
    $(find build/classes -name '*.class')
SERVERS=""
for one in "$@"; do
    SERVERS="$SERVERS lib/${one%%=*}/libglbserver.so=${one#*=}"
done
cp AndroidManifest.xml build/AndroidManifest.xml
[ -z "$TEST" ] || sed -i.was 's/<application /<application android:debuggable="true" /' build/AndroidManifest.xml
python3 tools/mkapk.py build build/AndroidManifest.xml res build/dex/classes.dex "$KEY" "$CERT" \
    build/glacier-line-backuper.apk "assets/web=$WEB" $SERVERS
ls -l build/glacier-line-backuper.apk
