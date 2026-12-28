#pragma once
#include <QObject>
#include <QStringList>
#include <QUrl>

// Stands in for the desktop, so nothing is really opened.
class Desktop : public QObject {
    Q_OBJECT
public:
    QStringList opened;
public slots:
    void open(const QUrl &url) { opened << (url.isLocalFile() ? url.toLocalFile() : url.toString()); }
};
