#!/bin/sh
# The tests that need no device: the reader's parts against made-up screens. Needs a JDK (17 or
# later), nothing of Android. More made-up chats: CHATS=300 ./test.sh
set -e
cd "$(dirname "$0")"
rm -rf build/test && mkdir -p build/test
JAVAC="java -m jdk.compiler/com.sun.tools.javac.Main"
S=src/app/glacier/linebackuper
$JAVAC -nowarn -d build/test $S/Node.java $S/Item.java $S/Piece.java $S/Parse.java $S/Phone.java \
    $S/Strip.java $S/Json.java $S/Transcript.java $S/Reader.java $S/ChatList.java $S/Known.java $S/Viewer.java $S/Done.java $S/Mark.java \
    $(find test -name '*.java')
java -Dchats="${CHATS:-40}" -cp build/test app.glacier.linebackuper.SelfTest
