#pragma once
#include <QColor>
#include <QObject>
#include <QQuickTextDocument>
#include <QSet>
#include <QTextCursor>
#include <QTimer>

class QQmlEngine;

// The formatting behind the message box: what you see is what gets sent. It keeps the document to the few
// things an email needs (bold, italic, underline, strike, headings, lists, quotes, links, pictures), whatever is pasted in.
class Editor : public QObject {
    Q_OBJECT
    Q_PROPERTY(QQuickTextDocument *document READ document WRITE setDocument NOTIFY documentChanged)
    Q_PROPERTY(int cursor MEMBER m_cursor WRITE setCursor NOTIFY moved)
    Q_PROPERTY(int selectionStart MEMBER m_from WRITE setFrom NOTIFY moved)
    Q_PROPERTY(int selectionEnd MEMBER m_to WRITE setTo NOTIFY moved)
    Q_PROPERTY(QColor linkColor MEMBER m_linkColor NOTIFY documentChanged)
    Q_PROPERTY(QStringList active READ active NOTIFY activeChanged)
    Q_PROPERTY(QString link READ link NOTIFY activeChanged)
public:
    using QObject::QObject;
    QQuickTextDocument *document() const { return m_quick; }
    void setDocument(QQuickTextDocument *d);
    void setCursor(int p);
    void setFrom(int p) { m_from = p; look(); }
    void setTo(int p) { m_to = p; look(); }
    // Which of bold, italic, underline, strike, heading, quote, bullets and numbers apply at the cursor.
    QStringList active() const { return m_active; }
    QString link() const { return m_link; }

    Q_INVOKABLE void load(const QString &html, const QString &text);
    Q_INVOKABLE QString html() const;
    Q_INVOKABLE QString text() const;
    Q_INVOKABLE QString selected() const;
    Q_INVOKABLE void toggle(const QString &what);
    Q_INVOKABLE void clearFormat();
    // Puts text at the cursor. **bold**, *italic* and "- " lists in signatures and templates are formatted.
    Q_INVOKABLE void insert(const QString &text);
    Q_INVOKABLE void insertAt(int from, int to, const QString &text);
    // Puts the earlier message at the end as it is, with its ">" lines as quotes.
    Q_INVOKABLE void addQuote(const QString &text);
    // Swaps the signature at the end when the sending account changes.
    Q_INVOKABLE void swapEnd(const QString &before, const QString &after);
    Q_INVOKABLE bool setLink(const QString &text, const QString &url);
    // Pastes, and returns any files that should be attached instead.
    Q_INVOKABLE QStringList paste(bool plain);
    // A picture the engine has kept with the draft, shown in the text.
    Q_INVOKABLE void insertPicture(const QString &path);
    Q_INVOKABLE QStringList pictures() const;
    // Start and end of each quote, so the window can draw a line beside it.
    Q_INVOKABLE QVariantList quotes() const;
    // What the local AI should rewrite: the selection, or everything above the signature. Formatting is
    // written as simple marks, and links and pictures as numbered stand-ins kept in "links".
    Q_INVOKABLE QVariantMap forRewrite(const QString &signature) const;
    Q_INVOKABLE void loadMarked(const QString &text, const QVariantMap &from);
    Q_INVOKABLE void useMarked(const QString &text, const QVariantMap &from);

    // Keys that behave differently inside lists, quotes and headings. True when handled.
    Q_INVOKABLE bool enter();
    Q_INVOKABLE bool backspace();
    Q_INVOKABLE bool tab(bool back);
    Q_INVOKABLE bool space();

    // The window itself never needs the internet, so pasted pictures can't load from it.
    static void stayOffline(QQmlEngine &engine);
signals:
    void documentChanged();
    void moved();
    void activeChanged();
    void edited();
private:
    QTextDocument *doc() const { return m_quick ? m_quick->textDocument() : nullptr; }
    QTextCursor at() const;
    void look();
    void changed(int pos, int removed, int added);
    void settle();
    void tidy(QTextDocument *d, int from, int to);
    QTextCharFormat keep(const QTextCharFormat &f, bool heading) const;
    void write(QTextCursor &c, const QString &text, const QStringList *links = nullptr, bool prefixes = true) const;
    void writeLine(QTextCursor &c, const QString &text, const QTextCharFormat &base, const QStringList *links) const;
    int endBefore(const QString &signature) const;
    QSet<QString> m_pictures; // the only pictures that may stay in the text

    QQuickTextDocument *m_quick = nullptr;
    QColor m_linkColor;
    int m_cursor = 0, m_from = 0, m_to = 0;
    QStringList m_active;
    QString m_link;
    int m_busy = 0;
    QTextCharFormat m_next; // chosen with nothing selected, for the next letter typed
    bool m_hasNext = false, m_typed = false;
    int m_dirtyFrom = -1, m_dirtyTo = -1;
    bool m_pasted = false;
};
