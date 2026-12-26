#pragma once
#include <QAbstractListModel>
#include <QCoreApplication>
#include <QHash>
#include <QJSValue>
#include <QJsonArray>
#include <QJsonObject>
#include <QLocalSocket>
#include <QTimer>
#include <QWebEngineUrlRequestInterceptor>
#include <QWebEngineUrlSchemeHandler>
#include <functional>

class MessageModel : public QAbstractListModel {
    Q_OBJECT
    Q_PROPERTY(int count READ rowCount NOTIFY countChanged)
public:
    using QAbstractListModel::QAbstractListModel;
    int rowCount(const QModelIndex & = {}) const override { return int(m_rows.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;
    // Merges a fresh first page into the list without losing scroll position.
    void sync(const QJsonArray &rows, bool complete);
    void append(const QJsonArray &rows);
    void clear();
    const QList<QJsonObject> &rows() const { return m_rows; }
    Q_INVOKABLE QJsonObject at(int row) const;
    Q_INVOKABLE int indexOf(double conv) const;
    void hide(const QSet<qint64> &convs);
signals:
    void countChanged();
private:
    QList<QJsonObject> m_rows;
};

// Serves message HTML from memory, with a policy that forbids scripts, forms and frames.
class MailScheme : public QWebEngineUrlSchemeHandler {
    Q_OBJECT
public:
    using QWebEngineUrlSchemeHandler::QWebEngineUrlSchemeHandler;
    void requestStarted(QWebEngineUrlRequestJob *job) override;
    QByteArray html;
    bool remoteImages = false;
};

// Second lock on the door: nothing leaves the message view unless images were allowed.
class MailFilter : public QWebEngineUrlRequestInterceptor {
    Q_OBJECT
public:
    MailFilter(MailScheme *s, QObject *parent) : QWebEngineUrlRequestInterceptor(parent), m_scheme(s) {}
    void interceptRequest(QWebEngineUrlRequestInfo &info) override;
private:
    MailScheme *m_scheme;
};

class Backend : public QObject {
    Q_OBJECT
    Q_PROPERTY(MessageModel *messages READ messages CONSTANT)
    Q_PROPERTY(QJsonArray accounts READ accounts NOTIFY stateChanged)
    Q_PROPERTY(QJsonArray folders READ folders NOTIFY foldersChanged)
    Q_PROPERTY(bool connected READ connected NOTIFY connectedChanged)
    Q_PROPERTY(bool ready READ ready NOTIFY stateChanged)
    Q_PROPERTY(double folder READ folder NOTIFY viewChanged)
    Q_PROPERTY(QString query READ query NOTIFY viewChanged)
    Q_PROPERTY(QString filter READ filter NOTIFY viewChanged)
    Q_PROPERTY(QJsonObject counts READ counts NOTIFY foldersChanged)
    Q_PROPERTY(QJsonObject settings READ settings NOTIFY settingsChanged)
    Q_PROPERTY(bool loaded READ loaded NOTIFY loadedChanged)
public:
    explicit Backend(QObject *parent = nullptr);
    ~Backend() override;
    MessageModel *messages() { return &m_messages; }
    QJsonArray accounts() const { return m_accounts; }
    QJsonArray folders() const { return m_folders; }
    bool connected() const { return m_socket.state() == QLocalSocket::ConnectedState; }
    bool ready() const { return m_ready; }
    double folder() const { return double(m_folder); }
    QString query() const { return m_query; }
    QString filter() const { return m_filterName; }
    QJsonObject counts() const { return m_counts; }
    QJsonObject settings() const { return m_settings; }
    bool loaded() const { return m_loaded; }

    Q_INVOKABLE void showFolder(double id); // -1 is every inbox combined
    Q_INVOKABLE void setFilter(const QString &name);
    // Any engine request; the callback gets (result, errorText).
    Q_INVOKABLE void call(const QString &cmd, const QJsonObject &args = {}, QJSValue done = {});
    // Takes rows off the screen at once; the engine confirms a moment later.
    Q_INVOKABLE void hide(const QJsonArray &convs);
    Q_INVOKABLE void reloadNow() { refresh(); }
    Q_INVOKABLE void saveSettings(const QJsonObject &values);
    Q_INVOKABLE void loadSettings();
    Q_INVOKABLE QString localPath(const QUrl &url) const { return url.toLocalFile(); }
    Q_INVOKABLE QString fileName(const QString &path) const;
    // Name, size, icon and whether it's a picture, for an attachment being added.
    Q_INVOKABLE QJsonObject fileInfo(const QString &path) const;
    Q_INVOKABLE void search(const QString &text);
    Q_INVOKABLE void loadMore();
    // Whether the list probably goes on below what has been loaded.
    Q_INVOKABLE bool more() const { return !m_end && m_folder != -3 && m_query.isEmpty() && m_messages.rowCount() >= 100; }
    Q_INVOKABLE void openMessage(double id);
    Q_INVOKABLE void saveFile(double id, int index);
    Q_INVOKABLE void removeAccount(double id);
    Q_INVOKABLE void retry();
    Q_INVOKABLE void allowImages(bool allow) { m_scheme->remoteImages = allow; }
    Q_INVOKABLE void attachProfile(QObject *profile);
    Q_INVOKABLE QString when(double secs, bool full = false) const;
    // A coming time, said the short way: "8:00 am", "tomorrow, 8:00 am", "Monday, 8:00 am".
    Q_INVOKABLE QString soon(double secs) const;
    Q_INVOKABLE QString size(double bytes) const;
    Q_INVOKABLE QString version() const { return QCoreApplication::applicationVersion(); }
    Q_INVOKABLE void openLink(const QUrl &url);
    Q_INVOKABLE void showInFolder(const QString &path);
    // Starts a message from a mailto: link. Links can't attach files.
    static QJsonObject readMailto(const QString &link);
signals:
    void composeRequested(const QJsonObject &draft);
    void stateChanged();
    void foldersChanged();
    void connectedChanged();
    void viewChanged();
    void loadedChanged();
    void messageLoaded(const QJsonObject &message);
    void messageFailed(double id, const QString &error);
    void fileSaved(const QString &path, const QString &error);
    void openRequested(double id);
    void settingsChanged();
    void sent(double draft);
    void sendFailed(const QString &subject, const QString &error);
    void noReply(const QString &subject);
private:
    using Reply = std::function<void(const QJsonValue &, const QString &)>;
    void request(QJsonObject q, Reply reply);
    void connectEngine();
    void onData();
    void refresh();
    void refreshFolders();
    void showBadge();
    void reload(bool reset);

    QLocalSocket m_socket;
    QByteArray m_buffer;
    QTimer m_retry, m_refresh;
    QHash<qint64, Reply> m_waiting;
    qint64 m_next = 1;
    MessageModel m_messages;
    QJsonArray m_accounts, m_folders;
    qint64 m_folder = -1, m_opening = -1;
    int m_view = 0;
    QString m_query, m_filterName;
    QJsonObject m_counts, m_settings;
    int m_badge = -1;
    bool m_ready = false, m_loaded = false, m_loadingMore = false, m_end = false, m_started = false, m_updated = false;
    MailScheme *m_scheme;
    MailFilter *m_filter;
};
