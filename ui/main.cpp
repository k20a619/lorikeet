#include "backend.h"
#include "editor.h"
#include <QCommandLineParser>
#include <QGuiApplication>
#include <QIcon>
#include <QLocalServer>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QStandardPaths>
#include <QWebEngineUrlScheme>
#include <QtWebEngineQuick/qtwebenginequickglobal.h>

int main(int argc, char **argv) {
    QWebEngineUrlScheme scheme("lorikeet");
    scheme.setSyntax(QWebEngineUrlScheme::Syntax::Path);
    scheme.setFlags(QWebEngineUrlScheme::SecureScheme | QWebEngineUrlScheme::NoAccessAllowed);
    QWebEngineUrlScheme::registerScheme(scheme);
    QtWebEngineQuick::initialize();
    QGuiApplication app(argc, argv);
    app.setApplicationName("lorikeet");
    app.setApplicationDisplayName("Lorikeet");
    app.setApplicationVersion(APP_VERSION);
    app.setDesktopFileName("lorikeet");
    app.setWindowIcon(QIcon::fromTheme("lorikeet", QIcon(":/icon.svg")));
    if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE")) QQuickStyle::setStyle("org.kde.desktop");

    QCommandLineParser args;
    args.addHelpOption();
    args.addVersionOption();
    QCommandLineOption message("message", "Open one message.", "id");
    args.addOption(message);
    QCommandLineOption write("compose", "Start a new message.");
    args.addOption(write);
    args.addPositionalArgument("link", "Start a message from a mailto: link.", "[mailto:...]");
    args.process(app);
    const QString link = args.positionalArguments().value(0);
    const bool blank = args.isSet(write) && link.isEmpty();
    const QByteArray wanted = args.value(message).toUtf8();

    // One window: a second launch hands over to the first.
    QString name = qEnvironmentVariable("LORIKEET_SOCKET");
    name = (name.isEmpty() ? QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation) + "/lorikeet"
                           : name) + "-window";
    QLocalSocket other;
    other.connectToServer(name);
    if (other.waitForConnected(200)) {
        other.write(wanted + "|" + qgetenv("XDG_ACTIVATION_TOKEN") + "|" + link.toUtf8().toPercentEncoding() + (blank ? "|compose" : "") + "\n");
        other.waitForBytesWritten(500);
        return 0;
    }
    QLocalServer::removeServer(name);
    QLocalServer server;
    server.setSocketOptions(QLocalServer::UserAccessOption);
    server.listen(name);

    Backend backend;
    QQmlApplicationEngine engine;
    Editor::stayOffline(engine);
    engine.rootContext()->setContextProperty("Mail", &backend);
    engine.rootContext()->setContextProperty("StartMessage", wanted.isEmpty() ? -1.0 : wanted.toDouble());
    engine.load(QUrl("qrc:/Main.qml"));
    if (engine.rootObjects().isEmpty()) return 1;
    if (const auto draft = Backend::readMailto(link); blank || !draft.isEmpty()) emit backend.composeRequested(draft);
    QObject::connect(&server, &QLocalServer::newConnection, &app, [&] {
        auto *s = server.nextPendingConnection();
        QObject::connect(s, &QLocalSocket::readyRead, s, [&backend, s] {
            if (!s->canReadLine()) return;
            const auto parts = s->readLine().trimmed().split('|');
            if (parts.size() > 1 && !parts[1].isEmpty()) qputenv("XDG_ACTIVATION_TOKEN", parts[1]);
            const auto draft = parts.size() > 2 ? Backend::readMailto(QByteArray::fromPercentEncoding(parts[2])) : QJsonObject();
            if (draft.isEmpty() && parts.size() < 4) emit backend.openRequested(parts[0].isEmpty() ? -1 : parts[0].toDouble());
            else emit backend.composeRequested(draft);
            s->deleteLater();
        });
    });
    return app.exec();
}
