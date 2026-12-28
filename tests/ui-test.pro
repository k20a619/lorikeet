TARGET = ui-test
QT += dbus quick quickcontrols2 network pdf webenginequick testlib
CONFIG += c++20 release
INCLUDEPATH += ../ui
SOURCES += ui_test.cpp ../ui/backend.cpp ../ui/editor.cpp ../ui/pdf.cpp
HEADERS += desktop.h ../ui/backend.h ../ui/editor.h ../ui/pdf.h
RESOURCES += ../ui/ui.qrc
