TARGET = lorikeet
QT += dbus quick quickcontrols2 network pdf webenginequick
CONFIG += c++20 release
SOURCES += main.cpp backend.cpp editor.cpp pdf.cpp
HEADERS += backend.h editor.h pdf.h
RESOURCES += ui.qrc
# The engine's manifest is the only place the version is written.
KVER = $$cat(../engine/Cargo.toml, lines)
KVER = $$find(KVER, "^version = ")
KVER = $$replace(KVER, "version = ", "")
KVER = $$replace(KVER, "\"", "")
DEFINES += APP_VERSION=\\\"$$KVER\\\"
# Without this, a rebuild after an update keeps the old version.
version.target = main.o
version.depends = $$PWD/../engine/Cargo.toml
QMAKE_EXTRA_TARGETS += version
