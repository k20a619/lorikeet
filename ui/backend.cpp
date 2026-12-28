#include "backend.h"
#include "editor.h"
#include "pdf.h"
#include <QBuffer>
#include <QCoreApplication>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusArgument>
#include <QDBusConnectionInterface>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusUnixFileDescriptor>
#include <QDir>
#include <QDateTime>
#include <QDesktopServices>
#include <QFileInfo>
#include <QTimeZone>
#include <QUuid>
#include <QJsonDocument>
#include <QMimeDatabase>
#include <QLocale>
#include <QProcess>
#include <QQmlEngine>
#include <QRegularExpression>
#include <QStandardPaths>
#include <QUrlQuery>
#include <QWebEngineUrlRequestInfo>
#include <QWebEngineUrlRequestJob>
#include <QtWebEngineQuick/QQuickWebEngineProfile>

static qint64 idOf(const QJsonObject &o) { return qint64(o["id"].toDouble()); }
// A row stands for a conversation; its newest message can change.
static qint64 convOf(const QJsonObject &o) { return qint64(o["conv"].toDouble()); }
static const int kPage = 100;
// Pinned conversations come on top of a page's usual length.
static int unpinned(const QJsonArray &rows) {
    return int(std::count_if(rows.begin(), rows.end(), [](const QJsonValue &r) { return !r["pinned"].toBool(); }));
}

// ---- message list ---------------------------------------------------------------------

QHash<int, QByteArray> MessageModel::roleNames() const {
    return {{Qt::UserRole, "mail"}};
}
QVariant MessageModel::data(const QModelIndex &i, int role) const {
    if (role != Qt::UserRole || i.row() < 0 || i.row() >= m_rows.size()) return {};
    return m_rows[i.row()];
}
QJsonObject MessageModel::at(int row) const {
    return row >= 0 && row < m_rows.size() ? m_rows[row] : QJsonObject();
}
int MessageModel::indexOf(double conv) const {
    for (int i = 0; i < m_rows.size(); ++i)
        if (convOf(m_rows[i]) == qint64(conv)) return i;
    return -1;
}
void MessageModel::hide(const QSet<qint64> &convs) {
    for (int i = int(m_rows.size()) - 1; i >= 0; --i) {
        if (!convs.contains(convOf(m_rows[i]))) continue;
        beginRemoveRows({}, i, i);
        m_rows.removeAt(i);
        endRemoveRows();
    }
    emit countChanged();
}
void MessageModel::clear() {
    if (m_rows.isEmpty()) return;
    beginResetModel();
    m_rows.clear();
    endResetModel();
    emit countChanged();
}
void MessageModel::append(const QJsonArray &rows) {
    QList<QJsonObject> fresh;
    for (const auto &r : rows)
        if (indexOf(r.toObject()["conv"].toDouble()) < 0) fresh.append(r.toObject());
    if (fresh.isEmpty()) return;
    beginInsertRows({}, int(m_rows.size()), int(m_rows.size() + fresh.size()) - 1);
    m_rows.append(fresh);
    endInsertRows();
    emit countChanged();
}
void MessageModel::sync(const QJsonArray &fresh, bool complete) {
    QSet<qint64> keep;
    for (const auto &r : fresh) keep.insert(convOf(r.toObject()));
    // Rows below the fetched page stay as they are unless this is the whole list.
    int limit = int(m_rows.size());
    if (!complete && !fresh.isEmpty()) {
        const auto last = fresh.last().toObject();
        limit = 0;
        while (limit < m_rows.size()) {
            const auto &r = m_rows[limit];
            // Pinned rows sit above the rest, whatever their date.
            if (r["pinned"].toBool()) { ++limit; continue; }
            if (r["date"].toDouble() < last["date"].toDouble()
                || (r["date"].toDouble() == last["date"].toDouble() && idOf(r) < idOf(last))) break;
            ++limit;
        }
    }
    for (int i = limit - 1; i >= 0; --i) {
        if (!keep.contains(convOf(m_rows[i]))) {
            beginRemoveRows({}, i, i);
            m_rows.removeAt(i);
            endRemoveRows();
        }
    }
    for (int i = 0; i < fresh.size(); ++i) {
        const auto row = fresh[i].toObject();
        if (i >= m_rows.size() || convOf(m_rows[i]) != convOf(row)) {
            // The conversation may be further down and have just moved up.
            const int old = indexOf(double(convOf(row)));
            if (old > i) {
                beginMoveRows({}, old, old, {}, i);
                m_rows.move(old, i);
                endMoveRows();
            }
        }
        if (i < m_rows.size() && convOf(m_rows[i]) == convOf(row)) {
            if (m_rows[i] != row) {
                m_rows[i] = row;
                emit dataChanged(index(i), index(i));
            }
            continue;
        }
        beginInsertRows({}, i, i);
        m_rows.insert(i, row);
        endInsertRows();
    }
    emit countChanged();
}

// ---- message view safety --------------------------------------------------------------

void MailScheme::requestStarted(QWebEngineUrlRequestJob *job) {
    const QByteArray images = remoteImages ? "data: https: http:" : "data:";
    const QByteArray head =
        "<!doctype html><meta charset=utf-8><meta http-equiv=Content-Security-Policy content=\""
        "default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src " + images +
        "; form-action 'none'; base-uri 'none'\"><meta name=referrer content=no-referrer>"
        "<style>html{background:#fff;color:#1b1d1f;font:15px/1.5 sans-serif}body{margin:20px 24px;"
        // Not "anywhere" or 100%: those let a table squeeze its columns to one letter and its icons to slivers.
        "overflow-wrap:break-word}img{max-width:calc(100vw - 48px)}table{max-width:100%}iframe,object,embed{display:none}" + style + "</style>";
    auto *buf = new QBuffer(job);
    buf->setData(head + html);
    buf->open(QIODevice::ReadOnly);
    job->reply("text/html; charset=utf-8", buf);
}
void MailFilter::interceptRequest(QWebEngineUrlRequestInfo &info) {
    const QString scheme = info.requestUrl().scheme();
    if (scheme == "lorikeet" || scheme == "data") return;
    const bool image = info.resourceType() == QWebEngineUrlRequestInfo::ResourceTypeImage
        && (scheme == "https" || scheme == "http");
    if (!(image && m_scheme->remoteImages)) info.block(true);
}

// ---- engine connection ----------------------------------------------------------------

Backend::Backend(QObject *parent) : QObject(parent) {
    qmlRegisterType<Editor>("Lorikeet", 1, 0, "Editor");
    connect(&m_socket, &QLocalSocket::connected, this, [this] {
        emit connectedChanged();
        request({{"cmd", "state"}}, [this](const QJsonValue &v, const QString &) {
            setState(v.toObject());
            // A package update replaces the files but leaves the old engine running.
            if (!m_updated && v["version"].toString() != version() && !qEnvironmentVariableIsSet("LORIKEET_SOCKET")) {
                m_updated = true;
                QProcess::startDetached("systemctl", {"--user", "restart", "lorikeet.service"});
            }
        });
        loadSettings();
        refresh();
    });
    connect(&m_socket, &QLocalSocket::readyRead, this, &Backend::onData);
    connect(&m_socket, &QLocalSocket::disconnected, this, [this] {
        m_buffer.clear();
        const auto waiting = std::exchange(m_waiting, {});
        for (const auto &r : waiting) r({}, tr("The mail service restarted. Try again."));
        emit connectedChanged();
        m_retry.start();
    });
    connect(&m_socket, &QLocalSocket::errorOccurred, this, [this] { m_retry.start(); });
    m_retry.setSingleShot(true);
    m_retry.setInterval(400);
    connect(&m_retry, &QTimer::timeout, this, &Backend::connectEngine);
    m_refresh.setSingleShot(true);
    m_refresh.setInterval(30);
    connect(&m_refresh, &QTimer::timeout, this, &Backend::refresh);
    connectEngine();
}

// The socket reports "disconnected" as it goes, when what that handler uses is already gone.
Backend::~Backend() { m_socket.disconnect(this); }

void Backend::connectEngine() {
    if (m_socket.state() != QLocalSocket::UnconnectedState) return;
    QString path = qEnvironmentVariable("LORIKEET_SOCKET");
    if (path.isEmpty())
        path = QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation) + "/lorikeet.sock";
    if (!m_started && !QFileInfo::exists(path)) {
        m_started = true;
        const QString engine = QCoreApplication::applicationDirPath() + "/lorikeet-engine";
        if (QProcess::execute("systemctl", {"--user", "start", "lorikeet.service"}) != 0)
            QProcess::startDetached(engine, {});
    }
    m_socket.connectToServer(path);
}

void Backend::request(QJsonObject q, Reply reply) {
    if (!connected()) {
        reply({}, tr("The mail service isn't running."));
        return;
    }
    const qint64 id = m_next++;
    q["id"] = id;
    m_waiting.insert(id, std::move(reply));
    m_socket.write(QJsonDocument(q).toJson(QJsonDocument::Compact) + '\n');
}

void Backend::onData() {
    m_buffer += m_socket.readAll();
    qsizetype from = 0, eol;
    while ((eol = m_buffer.indexOf('\n', from)) >= 0) {
        const auto o = QJsonDocument::fromJson(m_buffer.mid(from, eol - from)).object();
        from = eol + 1;
        const QString event = o["event"].toString();
        if (event == "changed") {
            if (!m_refresh.isActive()) m_refresh.start();
        } else if (event == "state") {
            setState(o);
        } else if (event == "settings") {
            loadSettings();
        } else if (event == "open") {
            // The desktop only lets a window come forward with the token of the click that asked for it.
            if (const auto token = o["token"].toString(); !token.isEmpty()) qputenv("XDG_ACTIVATION_TOKEN", token.toUtf8());
            if (o["compose"].toBool()) emit composeRequested({});
            else emit openRequested(o["id"].isNull() ? -1 : o["id"].toDouble());
        } else if (event == "sent") {
            emit sent(o["draft"].toDouble());
        } else if (event == "send_failed") {
            emit sendFailed(o["subject"].toString(), o["error"].toString());
        } else if (event == "no_reply") {
            emit noReply(o["subject"].toString());
        } else if (o.contains("id")) {
            if (auto reply = m_waiting.take(qint64(o["id"].toDouble()))) reply(o["ok"], o["error"].toString());
        }
    }
    m_buffer.remove(0, from);
}

void Backend::setState(const QJsonObject &o) {
    m_accounts = o["accounts"].toArray();
    m_update = o["update"].toObject();
    m_ready = true;
    emit stateChanged();
}

void Backend::refresh() {
    refreshFolders();
    reload(false);
}
void Backend::refreshFolders() {
    request({{"cmd", "folders"}}, [this](const QJsonValue &v, const QString &err) {
        if (!err.isEmpty() || v.toArray() == m_folders) return;
        m_folders = v.toArray();
        showBadge();
        emit foldersChanged();
    });
    request({{"cmd", "counts"}}, [this](const QJsonValue &v, const QString &err) {
        if (!err.isEmpty() || v.toObject() == m_counts) return;
        m_counts = v.toObject();
        emit foldersChanged();
    });
}
void Backend::loadSettings() {
    request({{"cmd", "settings"}}, [this](const QJsonValue &v, const QString &) {
        m_settings = v.toObject();
        translate(m_settings["language"].toString());
        sendWords();
        emit settingsChanged();
    });
}
void Backend::saveSettings(const QJsonObject &values) {
    request({{"cmd", "save_settings"}, {"values", values}}, [this](const QJsonValue &, const QString &) { loadSettings(); });
}
void Backend::showBadge() {
    int unread = 0;
    for (const auto &f : std::as_const(m_folders))
        if (f.toObject()["role"].toString() == "inbox") unread += f.toObject()["unread"].toInt();
    if (unread == m_badge) return;
    m_badge = unread;
    auto s = QDBusMessage::createSignal("/lorikeet", "com.canonical.Unity.LauncherEntry", "Update");
    s << "application://lorikeet.desktop" << QVariantMap{{"count", qlonglong(unread)}, {"count-visible", unread > 0}};
    QDBusConnection::sessionBus().send(s);
}
void Backend::call(const QString &cmd, const QJsonObject &args, QJSValue done) {
    QJsonObject q = args;
    q["cmd"] = cmd;
    request(q, [this, done](const QJsonValue &v, const QString &err) {
        auto *js = qjsEngine(this);
        if (js && done.isCallable()) done.call({js->toScriptValue(v), err});
    });
}
void Backend::hide(const QJsonArray &convs) {
    QSet<qint64> set;
    for (const auto &c : convs) set.insert(qint64(c.toDouble()));
    m_messages.hide(set);
}
QString Backend::fileName(const QString &path) const { return QFileInfo(path).fileName(); }

QJsonObject Backend::fileInfo(const QString &path) const {
    const QFileInfo f(path);
    const auto type = QMimeDatabase().mimeTypeForFile(f, QMimeDatabase::MatchExtension);
    return {{"name", f.fileName()}, {"bytes", double(f.size())}, {"icon", type.iconName()},
            {"picture", type.name().startsWith("image/") && f.size() < 18 << 20 ? QUrl::fromLocalFile(path).toString(QUrl::FullyEncoded) : QString()}};
}

void Backend::reload(bool reset) {
    if (reset) {
        ++m_view;
        m_end = false;
        m_loadingMore = false;
        m_loaded = false;
        emit loadedChanged();
    }
    const int view = m_view;
    QJsonObject q;
    if (!m_query.isEmpty()) {
        q = {{"cmd", "search"}, {"query", m_query}};
    } else {
        q = {{"cmd", "list"}, {"limit", kPage}};
        q["folder"] = m_folder;
        q["filter"] = m_filterName;
    }
    request(q, [this, view, reset](const QJsonValue &v, const QString &err) {
        if (view != m_view || !err.isEmpty()) return;
        const auto rows = v.toArray();
        if (reset) {
            m_messages.clear();
            m_messages.append(rows);
        } else {
            m_end = false; // a sync may have added older mail
            m_messages.sync(rows, !m_query.isEmpty() || unpinned(rows) < kPage || m_folder == -3);
        }
        if (!m_loaded) {
            m_loaded = true;
            emit loadedChanged();
        }
    });
}

void Backend::setFilter(const QString &name) {
    if (name == m_filterName) return;
    m_filterName = name;
    m_query.clear();
    emit viewChanged();
    reload(true);
}
void Backend::showFolder(double id) {
    m_filterName.clear();
    m_folder = qint64(id);
    m_query.clear();
    emit viewChanged();
    reload(true);
}
void Backend::search(const QString &text) {
    if (text.trimmed() == m_query) return;
    m_query = text.trimmed();
    emit viewChanged();
    reload(true);
}
void Backend::loadMore() {
    if (m_loadingMore || m_end || m_folder == -3 || !m_query.isEmpty() || m_messages.rows().isEmpty()) return;
    m_loadingMore = true;
    const auto last = m_messages.rows().last();
    if (last["pinned"].toBool()) { m_loadingMore = false; return; } // nothing but pinned rows
    QJsonObject q{{"cmd", "list"}, {"limit", kPage}, {"beforeDate", last["date"]}, {"beforeId", last["id"]}};
    q["folder"] = m_folder;
    q["filter"] = m_filterName;
    const int view = m_view;
    request(q, [this, view](const QJsonValue &v, const QString &err) {
        if (view != m_view) return;
        m_loadingMore = false;
        if (!err.isEmpty()) return;
        m_messages.append(v.toArray());
        m_end = v.toArray().size() < kPage;
    });
}

void Backend::removeAccount(double id) {
    request({{"cmd", "remove_account"}, {"account", id}}, [](const QJsonValue &, const QString &) {});
}
void Backend::retry() {
    request({{"cmd", "retry"}}, [](const QJsonValue &, const QString &) {});
}

// ---- helpers for the window -----------------------------------------------------------

void Backend::attachProfile(QObject *o) {
    if (auto *p = qobject_cast<QQuickWebEngineProfile *>(o)) {
        auto *scheme = new MailScheme(p);
        p->installUrlSchemeHandler("lorikeet", scheme);
        p->setUrlRequestInterceptor(new MailFilter(scheme, p));
    }
}
void Backend::fillPage(QObject *profile, const QString &html, bool images, const QString &style) {
    if (auto *scheme = profile->findChild<MailScheme *>()) {
        scheme->html = html.toUtf8();
        scheme->style = style.toUtf8();
        scheme->remoteImages = images;
    }
}
QString Backend::when(double secs, bool full) const {
    const auto d = QDateTime::fromSecsSinceEpoch(qint64(secs));
    const QLocale l;
    const QString time = l.toString(d.time(), QLocale::ShortFormat);
    if (full) return l.toString(d.date(), "dddd d MMMM yyyy") + ", " + time;
    const auto today = QDate::currentDate();
    if (d.date() == today) return time;
    if (d.date().daysTo(today) == 1) return tr("Yesterday");
    if (d.date().daysTo(today) < 7 && d.date() < today) return l.toString(d.date(), "dddd");
    return l.toString(d.date(), d.date().year() == today.year() ? "d MMM" : "d MMM yyyy");
}
QString Backend::soon(double secs) const {
    const auto d = QDateTime::fromSecsSinceEpoch(qint64(secs));
    const QLocale l;
    const QString time = l.toString(d.time(), QLocale::ShortFormat);
    const auto days = QDate::currentDate().daysTo(d.date());
    if (days == 0) return time;
    if (days == 1) return tr("tomorrow, %1").arg(time);
    return l.toString(d.date(), days > 1 && days < 7 ? "dddd" : "dddd d MMMM") + ", " + time;
}
QString Backend::size(double bytes) const { return QLocale().formattedDataSize(qint64(bytes), bytes < 10 << 20 && bytes >= 1 << 20 ? 1 : 0, QLocale::DataSizeTraditionalFormat); }
void Backend::openLink(const QUrl &url) {
    if (url.scheme() == "mailto")
        emit composeRequested(readMailto(url.toString(QUrl::FullyEncoded)));
    else if (url.scheme() == "https" || url.scheme() == "http")
        QDesktopServices::openUrl(url);
}
QJsonObject Backend::readMailto(const QString &link) {
    const QUrl url(link);
    if (url.scheme() != "mailto") return {};
    QJsonObject draft;
    auto add = [&](const QString &field, QString value) {
        if (field != "body") value.replace(QRegularExpression("[\\r\\n]+"), " ");
        const auto old = draft[field].toString();
        const bool people = field == "to" || field == "cc" || field == "bcc";
        draft[field] = people && !old.isEmpty() ? old + ", " + value : value.remove('\r');
    };
    const auto to = url.path(QUrl::FullyDecoded);
    if (!to.isEmpty()) add("to", to);
    for (const auto &[key, value] : QUrlQuery(url).queryItems(QUrl::FullyDecoded)) {
        const auto field = key.toLower();
        if (QStringList{"to", "cc", "bcc", "subject", "body"}.contains(field)) add(field, value);
    }
    return draft;
}
void Backend::showInFolder(const QString &path) {
    auto m = QDBusMessage::createMethodCall("org.freedesktop.FileManager1", "/org/freedesktop/FileManager1",
                                            "org.freedesktop.FileManager1", "ShowItems");
    m << QStringList{QUrl::fromLocalFile(path).toString()} << QString();
    QDBusConnection::sessionBus().asyncCall(m);
}
bool Backend::sameLink(const QString &a, const QString &b) const {
    // The page view adds the last slash and its own escapes.
    const auto plain = [](const QString &s) {
        QUrl u(s.trimmed());
        if (u.path().isEmpty()) u.setPath("/");
        return u.toString(QUrl::PrettyDecoded);
    };
    return !b.isEmpty() && plain(a) == plain(b);
}
QJsonObject Backend::openPdf(const QString &path, const QString &password) {
    return Pdf::open(qobject_cast<QQmlEngine *>(qjsEngine(this)), path, password);
}
void Backend::closePdf(const QString &key) { Pdf::close(key); }
bool Backend::openFile(const QString &path) {
    // Newer Qt hands files to a desktop service that asks which app to use, even when there is a default.
    return QProcess::startDetached("xdg-open", {path}) || QDesktopServices::openUrl(QUrl::fromLocalFile(path));
}

// ---- calendar times -------------------------------------------------------------------

// "20270105T120000" in a zone, "…Z" for UTC, or a bare date for a whole day.
static QDateTime eventPoint(const QJsonObject &o, bool *day, bool *known) {
    QString v = o["value"].toString();
    *day = v.size() == 8;
    if (*day) return QDate::fromString(v, "yyyyMMdd").startOfDay();
    const bool utc = v.endsWith('Z');
    auto t = QDateTime::fromString(v.left(15), "yyyyMMdd'T'HHmmss");
    const auto zone = o["zone"].toString().toUtf8();
    QTimeZone z = utc ? QTimeZone::utc() : QTimeZone(zone);
    // Outlook names zones the way Windows does, such as "AUS Eastern Standard Time".
    if (!z.isValid() && !zone.isEmpty()) z = QTimeZone(QTimeZone::windowsIdToDefaultIanaId(zone));
    *known = utc || zone.isEmpty() || z.isValid();
    if (z.isValid()) t.setTimeZone(z);
    return t.toLocalTime();
}
QString Backend::eventTime(const QJsonObject &event) const {
    const QLocale l;
    bool day = false, known = true, endDay = false, endKnown = true;
    const auto from = eventPoint(event["start"].toObject(), &day, &known);
    if (!from.isValid()) return {};
    QDateTime to = event["end"].isObject() ? eventPoint(event["end"].toObject(), &endDay, &endKnown) : QDateTime();
    if (!to.isValid()) {
        static const QRegularExpression span("^P(?:(\\d+)W)?(?:(\\d+)D)?(?:T(?:(\\d+)H)?(?:(\\d+)M)?(?:\\d+S)?)?$");
        const auto m = span.match(event["lasts"].toString());
        to = from.addDays(m.captured(1).toInt() * 7 + m.captured(2).toInt()).addSecs(m.captured(3).toInt() * 3600 + m.captured(4).toInt() * 60);
    }
    const auto date = [&](const QDateTime &t) { return l.toString(t.date(), "dddd d MMMM yyyy"); };
    const auto time = [&](const QDateTime &t) { return l.toString(t.time(), QLocale::ShortFormat); };
    if (day) {
        const auto last = to.addDays(-1); // the end is the day after
        return last.date() > from.date() ? tr("%1 to %2, all day").arg(date(from), date(last)) : tr("%1, all day").arg(date(from));
    }
    QString out = date(from) + ", " + time(from);
    if (to > from) out = to.date() == from.date() ? tr("%1 to %2").arg(out, time(to)) : tr("%1 to %2").arg(out, date(to) + ", " + time(to));
    if (!known) out += " (" + event["start"].toObject()["zone"].toString() + ")";
    return out;
}

// ---- printing -------------------------------------------------------------------------

QString Backend::printPage(const QJsonObject &mail) const {
    const auto t = [&](const char *k) { return mail.value(QLatin1String(k)).toString().toHtmlEscaped(); };
    const auto line = [](const QString &name, const QString &value) {
        return value.isEmpty() ? QString() : "<tr><td style=\"padding:1px 14px 1px 0;color:#555;vertical-align:top;white-space:nowrap\">" + name.toHtmlEscaped() + "</td><td style=\"padding:1px 0\">" + value + "</td></tr>";
    };
    QStringList files;
    for (const auto &f : mail["files"].toArray()) files << f.toObject().value("name").toString().toHtmlEscaped();
    const QString from = t("fromName").isEmpty() ? t("fromAddr") : t("fromName") + " &lt;" + t("fromAddr") + "&gt;";
    const QString html = mail["html"].toString();
    return "<div style=\"font:14px/1.4 sans-serif;color:#000;border-bottom:1px solid #999;margin-bottom:16px;padding-bottom:12px\"><div style=\"font-size:20px;font-weight:600;margin-bottom:8px\">"
        + (t("subject").isEmpty() ? tr("(no subject)") : t("subject")) + "</div><table style=\"font:inherit;border-collapse:collapse\">"
        + line(tr("From"), from) + line(tr("Date"), when(mail["date"].toDouble(), true).toHtmlEscaped()) + line(tr("To"), t("to")) + line(tr("Files"), files.join(", "))
        + "</table></div>" + (html.isEmpty() ? "<div style=\"white-space:pre-wrap\">" + t("text") + "</div>" : html);
}
QString Backend::printFile() const {
    const auto dir = QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation);
    return dir + "/lorikeet-print-" + QUuid::createUuid().toString(QUuid::WithoutBraces) + ".pdf";
}
static const char *kPortal = "org.freedesktop.portal.Desktop";
// The portal answers with a signal on an object whose name follows from the token.
void Backend::askPortal(const QString &method, const QVariantList &args, const QString &token) {
    auto bus = QDBusConnection::sessionBus();
    const auto path = "/org/freedesktop/portal/desktop/request/" + bus.baseService().mid(1).replace('.', '_') + "/" + token;
    bus.connect(kPortal, path, "org.freedesktop.portal.Request", "Response", this, SLOT(onPrintAnswer(uint, QVariantMap)));
    auto m = QDBusMessage::createMethodCall(kPortal, "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Print", method);
    m.setArguments(args);
    auto *wait = new QDBusPendingCallWatcher(bus.asyncCall(m), this);
    const auto heard = [this, wait] {
        wait->deleteLater();
        if (!wait->isError() || m_printing.isEmpty()) return;
        // No print window on this desktop, so a PDF viewer has to do it.
        const auto path = std::exchange(m_printing, {});
        emit printed(openFile(path) ? QString() : tr("There is no app to print with. Save it as a PDF instead."));
    };
    // Without a session bus the answer is there at once, and no signal follows.
    if (wait->isFinished()) heard(); else connect(wait, &QDBusPendingCallWatcher::finished, this, heard);
}
void Backend::printPdf(const QString &path, const QString &title) {
    if (!m_printing.isEmpty()) QFile::remove(m_printing);
    m_printing = path;
    m_printTitle = title;
    m_printAsked = false;
    const auto token = "lorikeet" + QString::number(QDateTime::currentMSecsSinceEpoch());
    askPortal("PreparePrint", {QString(), title, QVariantMap(), QVariantMap(), QVariantMap{{"handle_token", token}}}, token);
}
void Backend::onPrintAnswer(uint code, const QVariantMap &results) {
    if (m_printing.isEmpty()) return;
    QFile f(m_printing);
    if (m_printAsked || code != 0 || !f.open(QIODevice::ReadOnly)) {
        // Printed, cancelled or refused: either way the file has done its job.
        QFile::remove(std::exchange(m_printing, {}));
        emit printed(m_printAsked && code > 1 ? tr("It couldn't be printed.") : QString());
        return;
    }
    m_printAsked = true;
    const auto token = "lorikeet" + QString::number(QDateTime::currentMSecsSinceEpoch());
    askPortal("Print", {QString(), m_printTitle, QVariant::fromValue(QDBusUnixFileDescriptor(f.handle())),
                        QVariantMap{{"handle_token", token}, {"token", results["token"].toUInt()}}}, token);
}

// ---- languages ------------------------------------------------------------------------

QJsonArray Backend::languages() const {
    QJsonArray out{QJsonObject{{"id", "en"}, {"name", "English"}}};
    for (const auto &f : QDir(":/i18n").entryList({"*.qm"}, QDir::Files, QDir::Name)) {
        const auto id = f.chopped(3);
        auto name = QLocale(id).nativeLanguageName();
        if (!name.isEmpty()) name[0] = name[0].toUpper();
        out.append(QJsonObject{{"id", id}, {"name", name}});
    }
    return out;
}
void Backend::setLanguage(const QString &id) { saveSettings({{"language", id}}); }
// An empty choice follows the desktop.
void Backend::translate(const QString &choice) {
    QString id = choice.isEmpty() ? QLocale::system().name().section('_', 0, 0) : choice;
    if (id != "en" && !QFile::exists(":/i18n/" + id + ".qm")) id = "en";
    if (id == m_language || (m_language.isEmpty() && id == "en")) { m_language = id; return; }
    m_language = id;
    // Dates and numbers follow, unless the desktop already says how this language writes them.
    QLocale::setDefault(QLocale::system().name().section('_', 0, 0) == id ? QLocale::system() : QLocale(id));
    QCoreApplication::removeTranslator(&m_translator);
    if (id != "en" && m_translator.load(":/i18n/" + id + ".qm")) QCoreApplication::installTranslator(&m_translator);
    if (auto *engine = qobject_cast<QQmlEngine *>(qjsEngine(this))) engine->retranslate();
}
// The engine shows notifications and the tray menu, but only the window knows the languages.
void Backend::sendWords() {
    static const char *const all[] = {
        QT_TR_NOOP("New message"), QT_TR_NOOP("(no subject)"), QT_TR_NOOP("%1 new messages"), QT_TR_NOOP("Not sent: %1"),
        QT_TR_NOOP("Back in your inbox"), QT_TR_NOOP("No reply yet"), QT_TR_NOOP("Archive"), QT_TR_NOOP("Mark read"), QT_TR_NOOP("Open"),
        QT_TR_NOOP("No unread mail"), QT_TR_NOOP("1 unread message"), QT_TR_NOOP("%1 unread messages"), QT_TR_NOOP("Open Lorikeet"),
        QT_TR_NOOP("Check for new mail"), QT_TR_NOOP("Pause notifications"), QT_TR_NOOP("Hide this icon")};
    QJsonObject words;
    for (const char *w : all)
        if (const auto t = tr(w); t != QLatin1String(w)) words[QLatin1String(w)] = t;
    if (words == m_settings.value("words").toObject()) return;
    m_settings["words"] = words;
    request({{"cmd", "save_settings"}, {"values", QJsonObject{{"words", words}}}}, [](const QJsonValue &, const QString &) {});
}
