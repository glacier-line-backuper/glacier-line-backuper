#!/bin/sh
# Builds helper.dex from the Java source next to this file. Needs a JDK (17 or later) and the
# D8 compiler of Android, which is `lib/r8.jar` of Android's command line tools or `d8.jar` of
# its build tools: R8_JAR=/path/to/r8.jar ./build.sh
#
# The files under stubs/ are the outlines of the few classes of Android the helper uses, so
# that it can be compiled without Android's SDK. They are not put into helper.dex: on the
# device the real ones are there.
set -e
cd "$(dirname "$0")"
: "${R8_JAR:?set R8_JAR to the r8.jar or d8.jar of Android}"
rm -rf build && mkdir -p build/stubs build/classes
JAVAC="java -m jdk.compiler/com.sun.tools.javac.Main"
$JAVAC -nowarn --release 8 -d build/stubs $(find stubs -name '*.java')
$JAVAC -nowarn --release 8 -cp build/stubs -d build/classes $(find src -name '*.java')
java -cp "$R8_JAR" com.android.tools.r8.D8 --min-api 26 --no-desugaring --output build \
    $(find build/classes -name '*.class')
mv build/classes.dex helper.dex
rm -rf build
ls -l helper.dex
