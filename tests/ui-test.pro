TARGET = ui-test
QT += dbus quick quickcontrols2 network webenginequick testlib
CONFIG += c++20 release
INCLUDEPATH += ../ui
SOURCES += ui_test.cpp ../ui/backend.cpp ../ui/editor.cpp
HEADERS += desktop.h ../ui/backend.h ../ui/editor.h
RESOURCES += ../ui/ui.qrc
