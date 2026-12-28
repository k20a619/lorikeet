#pragma once
#include <QJsonObject>
#include <QString>
class QQmlEngine;

// The pages of a PDF as pictures, under image://pdf/<key>/<page>. Qt's own component crashes when a file is
// closed while a page is being drawn; here the file stays until the last page is done.
namespace Pdf {
// Gives {key, pages: [height / width, ...]} or {error: "password" | "damaged"}.
QJsonObject open(QQmlEngine *engine, const QString &path, const QString &password);
void close(const QString &key);
}
