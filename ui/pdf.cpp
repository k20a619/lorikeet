#include "pdf.h"
#include <QHash>
#include <QJsonArray>
#include <QMutex>
#include <QPainter>
#include <QPdfDocument>
#include <QQmlEngine>
#include <QQuickImageProvider>
#include <cmath>
#include <memory>

namespace {
using Document = std::shared_ptr<QPdfDocument>;
QMutex lock;
QHash<QString, Document> open_;

Document find(const QString &key) {
    QMutexLocker l(&lock);
    return open_.value(key);
}

class Pages : public QQuickImageProvider {
public:
    Pages() : QQuickImageProvider(Image, ForceAsynchronousImageLoading) {}
    // Runs on Qt's picture thread. Holding the document keeps it alive if the window closes it meanwhile.
    QImage requestImage(const QString &id, QSize *size, const QSize &wanted) override {
        const auto doc = find(id.section('/', 0, 0));
        const int page = id.section('/', 1, 1).toInt();
        if (!doc) { // closed while this page was still waiting its turn
            QImage none(1, 1, QImage::Format_RGB32);
            none.fill(Qt::white);
            return none;
        }
        if (page < 0 || page >= doc->pageCount()) return {};
        const auto points = doc->pagePointSize(page);
        if (points.width() <= 0 || points.height() <= 0) return {};
        double width = wanted.width() > 0 ? wanted.width() : points.width();
        // A very long page must not fill the memory.
        width = std::min(width, std::sqrt(32e6 * points.width() / points.height()));
        const QSize pixels(std::max(1, qRound(width)), std::max(1, qRound(width * points.height() / points.width())));
        const auto drawn = doc->render(page, pixels);
        QImage out(pixels, QImage::Format_RGB32);
        out.fill(Qt::white);
        QPainter(&out).drawImage(0, 0, drawn);
        if (size) *size = pixels;
        return out;
    }
};
}

QJsonObject Pdf::open(QQmlEngine *engine, const QString &path, const QString &password) {
    if (!engine->imageProvider("pdf")) engine->addImageProvider("pdf", new Pages);
    // The last user may be the picture thread, but the document belongs to this one.
    Document doc(new QPdfDocument, [](QPdfDocument *d) { d->deleteLater(); });
    doc->setPassword(password);
    const auto error = doc->load(path);
    if (error == QPdfDocument::Error::IncorrectPassword) return {{"error", "password"}};
    if (error != QPdfDocument::Error::None || doc->pageCount() < 1) return {{"error", "damaged"}};
    QJsonArray pages;
    for (int i = 0; i < doc->pageCount(); i++) {
        const auto s = doc->pagePointSize(i);
        pages.append(s.width() > 0 ? s.height() / s.width() : 1.0);
    }
    static int count = 0;
    const auto key = QString::number(++count);
    QMutexLocker l(&lock);
    open_.insert(key, doc);
    return {{"key", key}, {"pages", pages}};
}
void Pdf::close(const QString &key) {
    Document last; // let go of outside the lock
    QMutexLocker l(&lock);
    last = open_.take(key);
    l.unlock();
}
