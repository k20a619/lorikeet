#!/bin/sh
# Run after changing any text in the window. New phrases show up as unfinished in the .ts files;
# translate them there and run this again. The .qm files are committed, so building needs no extra tools.
set -eu
cd "$(dirname "$0")/.."
PATH="/usr/lib/qt6/bin:$PATH"
lupdate -locations none -no-obsolete ./*.qml ./*.cpp ./*.h -ts i18n/*.ts
for f in i18n/*.ts; do lrelease "$f" -qm "${f%.ts}.qm"; done
