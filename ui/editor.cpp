#include "editor.h"
#include <QClipboard>
#include <QFileInfo>
#include <QGuiApplication>
#include <QImage>
#include <QImageReader>
#include <QMimeData>
#include <QNetworkAccessManager>
#include <QNetworkRequest>
#include <QQmlEngine>
#include <QQmlNetworkAccessManagerFactory>
#include <QRegularExpression>
#include <QTemporaryDir>
#include <QTextBlock>
#include <QTextDocument>
#include <QTextDocumentFragment>
#include <QTextList>
#include <QTextTable>

namespace {
struct Busy {
    int &n;
    explicit Busy(int &n) : n(n) { ++n; }
    ~Busy() { --n; }
};

class NoNetwork : public QNetworkAccessManager {
    using QNetworkAccessManager::QNetworkAccessManager;
    QNetworkReply *createRequest(Operation op, const QNetworkRequest &r, QIODevice *data) override {
        const auto scheme = r.url().scheme();
        const bool local = scheme == "file" || scheme == "qrc" || scheme == "data";
        return QNetworkAccessManager::createRequest(op, local ? r : QNetworkRequest(), data);
    }
};
class NoNetworkFactory : public QQmlNetworkAccessManagerFactory {
    QNetworkAccessManager *create(QObject *parent) override { return new NoNetwork(parent); }
};

bool safeLink(const QString &url) {
    static const QRegularExpression ok("^(https?://|mailto:|tel:)\\S+$", QRegularExpression::CaseInsensitiveOption);
    return ok.match(url).hasMatch();
}
bool isQuote(const QTextBlock &b) {
    const auto f = b.blockFormat();
    return f.intProperty(QTextFormat::BlockQuoteLevel) > 0 || (!b.textList() && f.leftMargin() >= 30);
}
bool isHeading(const QTextBlock &b) { return b.blockFormat().headingLevel() > 0; }
bool isNumbers(const QTextList *l) { return l && l->format().style() <= QTextListFormat::ListDecimal; }
QTextBlockFormat blockLook(bool quote = false, bool heading = false) {
    QTextBlockFormat f;
    if (quote) {
        f.setProperty(QTextFormat::BlockQuoteLevel, 1);
        f.setLeftMargin(20);
    }
    if (heading) f.setHeadingLevel(3);
    f.setLineHeight(118, QTextBlockFormat::ProportionalHeight);
    return f;
}
void setLook(QTextBlock b, bool quote, bool heading) {
    auto f = blockLook(quote, heading);
    f.setObjectIndex(b.blockFormat().objectIndex()); // stays in its list
    if (f != b.blockFormat()) QTextCursor(b).setBlockFormat(f);
}
QList<QTextBlock> blocksIn(const QTextCursor &c) {
    QList<QTextBlock> out;
    const auto *d = c.document();
    for (auto b = d->findBlock(c.selectionStart()); b.isValid() && b.position() <= c.selectionEnd(); b = b.next()) {
        // A selection that stops at the very start of a line doesn't include that line.
        if (!out.isEmpty() && b.position() == c.selectionEnd()) break;
        out << b;
    }
    return out;
}
void leaveList(QTextBlock b) {
    const bool q = isQuote(b), h = isHeading(b);
    if (auto *l = b.textList()) l->remove(b);
    QTextCursor(b).setBlockFormat(blockLook(q, h));
}
const int kWidest = 560; // pictures wider than this are shown smaller
QTextImageFormat picture(const QTextImageFormat &f) {
    QTextImageFormat n;
    n.setName(f.name());
    double w = f.width(), h = f.height();
    if (w <= 0 || h <= 0) {
        const auto size = QImageReader(QUrl(f.name()).toLocalFile()).size();
        w = size.width();
        h = size.height();
    }
    if (w > kWidest) { h = h * kWidest / w; w = kWidest; }
    if (w > 0 && h > 0) { n.setWidth(qRound(w)); n.setHeight(qRound(h)); }
    return n;
}
QString pictureName(const QTextCharFormat &f) { return QFileInfo(QUrl(f.toImageFormat().name()).toLocalFile()).fileName(); }
QString escaped(QString s) {
    s = s.toHtmlEscaped();
    s.replace(QChar::LineSeparator, "<br>");
    s.replace('\t', "\u00a0\u00a0 "); // HTML would shrink these to one space
    s.replace("  ", "\u00a0 ");
    s.replace(QChar::Nbsp, "&nbsp;");
    return s;
}
// Web addresses become links by themselves.
QString linked(const QString &s) {
    static const QRegularExpression url("https?://[^\\s<>\"]{3,}[^\\s<>\".,;:!?)\\]']");
    QString out;
    int from = 0;
    for (auto it = url.globalMatch(s); it.hasNext();) {
        const auto m = it.next();
        out += escaped(s.mid(from, m.capturedStart() - from));
        const auto u = m.captured().toHtmlEscaped();
        out += "<a href=\"" + u + "\">" + u + "</a>";
        from = m.capturedEnd();
    }
    return out + escaped(s.mid(from));
}
}

void Editor::stayOffline(QQmlEngine &engine) {
    static NoNetworkFactory factory;
    engine.setNetworkAccessManagerFactory(&factory);
}

void Editor::setDocument(QQuickTextDocument *d) {
    if (m_quick == d) return;
    m_quick = d;
    if (doc()) {
        doc()->setIndentWidth(24);
        connect(doc(), &QTextDocument::contentsChange, this, &Editor::changed);
    }
    emit documentChanged();
}

QTextCursor Editor::at() const {
    QTextCursor c(doc());
    const int end = doc()->characterCount() - 1;
    if (m_from != m_to) {
        c.setPosition(qBound(0, m_from, end));
        c.setPosition(qBound(0, m_to, end), QTextCursor::KeepAnchor);
    } else {
        c.setPosition(qBound(0, m_cursor, end));
    }
    return c;
}

void Editor::setCursor(int p) {
    m_cursor = p;
    if (!m_typed) m_hasNext = false; // moved away without typing
    m_typed = false;
    look();
}

void Editor::look() {
    if (!doc()) return;
    const auto c = at();
    const auto f = m_hasNext ? m_next : c.charFormat();
    const auto b = c.block();
    QStringList now;
    if (f.fontWeight() >= QFont::DemiBold && !isHeading(b)) now << "bold";
    if (f.fontItalic()) now << "italic";
    if (f.fontUnderline() && !f.isAnchor()) now << "underline";
    if (f.fontStrikeOut()) now << "strike";
    if (isHeading(b)) now << "heading";
    if (isQuote(b)) now << "quote";
    if (auto *l = b.textList()) now << (isNumbers(l) ? "numbers" : "bullets");
    const QString link = f.isAnchor() ? f.anchorHref() : QString();
    if (now != m_active || link != m_link) {
        m_active = now;
        m_link = link;
        emit activeChanged();
    }
    emit moved();
}

// ---- keeping the document simple

void Editor::changed(int pos, int removed, int added) {
    if (m_busy) return;
    emit edited();
    if (added < 1 || (removed && removed == added)) return;
    m_typed = true;
    if (m_dirtyFrom < 0) QTimer::singleShot(0, this, &Editor::settle); // the document can't be changed from here
    m_dirtyFrom = m_dirtyFrom < 0 ? pos : qMin(m_dirtyFrom, pos);
    m_dirtyTo = qMax(m_dirtyTo, pos + added);
    if (added > 1) m_pasted = true;
}

void Editor::settle() {
    if (!doc() || m_dirtyFrom < 0) return;
    const int from = m_dirtyFrom, to = qMin(m_dirtyTo, doc()->characterCount() - 1);
    m_dirtyFrom = m_dirtyTo = -1;
    Busy busy(m_busy);
    if (std::exchange(m_pasted, false)) {
        tidy(doc(), from, to);
    } else if (from < to) {
        QTextCursor c(doc());
        c.setPosition(from);
        c.setPosition(to, QTextCursor::KeepAnchor);
        if (m_hasNext) {
            c.joinPreviousEditBlock();
            c.setCharFormat(m_next);
            c.endEditBlock();
        } else if (c.charFormat().isAnchor()) {
            // Typing just after a link isn't part of the link.
            QTextCursor after(doc());
            after.setPosition(qMin(to + 1, doc()->characterCount() - 1));
            if (after.position() == to || after.charFormat().anchorHref() != c.charFormat().anchorHref() || after.atBlockStart()) {
                c.joinPreviousEditBlock();
                c.setCharFormat({});
                c.endEditBlock();
            }
        }
    }
    m_hasNext = false;
    look();
}

QTextCharFormat Editor::keep(const QTextCharFormat &f, bool heading) const {
    QTextCharFormat n;
    if (heading) {
        n.setFontWeight(QFont::Bold);
        n.setProperty(QTextFormat::FontSizeAdjustment, 1);
    } else if (f.fontWeight() >= QFont::DemiBold) {
        n.setFontWeight(QFont::Bold);
    }
    if (f.fontItalic()) n.setFontItalic(true);
    if (f.fontStrikeOut()) n.setFontStrikeOut(true);
    if (f.isAnchor() && safeLink(f.anchorHref())) {
        n.setAnchor(true);
        n.setAnchorHref(f.anchorHref());
        n.setFontUnderline(true);
        if (m_linkColor.isValid()) n.setForeground(m_linkColor);
    } else if (f.fontUnderline() && !f.isAnchor()) {
        n.setFontUnderline(true);
    }
    return n;
}

void Editor::tidy(QTextDocument *d, int from, int to) {
    QTextCursor edit(d);
    edit.joinPreviousEditBlock();
    // Tables become lines of text, and pictures in the text go.
    for (const auto frames = d->rootFrame()->childFrames(); auto *f : frames) {
        QStringList lines;
        if (auto *t = qobject_cast<QTextTable *>(f)) {
            for (int r = 0; r < t->rows(); ++r) {
                QStringList cells;
                for (int col = 0; col < t->columns(); ++col) {
                    const auto cell = t->cellAt(r, col);
                    if (cell.row() != r || cell.column() != col) continue;
                    auto c = cell.firstCursorPosition();
                    c.setPosition(cell.lastPosition(), QTextCursor::KeepAnchor);
                    cells << c.selection().toPlainText().simplified();
                }
                lines << cells.join('\t');
            }
        }
        QTextCursor c(d);
        c.setPosition(f->firstPosition() - 1);
        c.setPosition(f->lastPosition() + 1, QTextCursor::KeepAnchor);
        const auto inside = c.selection().toPlainText();
        if (lines.isEmpty() && inside.trimmed() == QString(QChar::ObjectReplacementCharacter)) continue; // a picture, handled below
        if (lines.isEmpty()) lines << QString(inside).remove(QChar::ObjectReplacementCharacter).trimmed();
        c.removeSelectedText();
        if (!lines.join(QString()).isEmpty()) c.insertText((c.atBlockStart() ? "" : "\n") + lines.join('\n'), QTextCharFormat());
        from = 0;
        to = d->characterCount();
    }
    for (auto b = d->findBlock(from); b.isValid() && b.position() <= to; b = b.next()) {
        const bool heading = isHeading(b);
        setLook(b, isQuote(b), heading);
        struct Span { int from, length; QTextCharFormat f; };
        QList<Span> spans;
        for (auto it = b.begin(); !it.atEnd(); ++it) spans.prepend({it.fragment().position(), it.fragment().length(), it.fragment().charFormat()});
        for (const auto &s : std::as_const(spans)) { // from the end, so removing a picture moves nothing still to do
            QTextCursor c(d);
            c.setPosition(s.from);
            c.setPosition(s.from + s.length, QTextCursor::KeepAnchor);
            if (s.f.isImageFormat()) {
                if (!m_pictures.contains(s.f.toImageFormat().name())) c.removeSelectedText();
                else if (const auto n = picture(s.f.toImageFormat()); n != s.f) c.setCharFormat(n);
            }
            else if (const auto n = keep(s.f, heading); n != s.f) c.setCharFormat(n);
        }
        for (int i = b.length() - 1; i-- > 0;) { // anything else that isn't text
            if (b.text().at(i) != QChar::ObjectReplacementCharacter) continue;
            QTextCursor c(d);
            c.setPosition(b.position() + i + 1);
            if (!c.charFormat().isImageFormat()) c.deletePreviousChar();
        }
        QTextCursor c(b);
        if (const auto n = keep(b.charFormat(), heading); n != b.charFormat()) c.setBlockCharFormat(n);
    }
    edit.endEditBlock();
}

// ---- in and out

void Editor::load(const QString &html, const QString &text) {
    if (!doc()) return;
    {
        Busy busy(m_busy);
        if (html.isEmpty()) {
            doc()->clear();
            QTextCursor c(doc());
            write(c, text);
        } else {
            auto h = html.trimmed(); // a last line break would become a space
            // Qt reads an empty line as two and loses all but the first line of a quote, so markers carry both.
            const QChar empty(0xE000), quoted(0xE001);
            h.replace("<div><br></div>", QString("<div>") + empty + "</div>");
            for (qsizetype a = 0; (a = h.indexOf("<blockquote", a)) >= 0;) {
                const auto b = h.indexOf("</blockquote>", a);
                if (b < 0) break;
                auto part = h.mid(a, b - a);
                static const QRegularExpression line("<(div|li|h3[^>]*)>");
                part.replace(line, QString("<\\1>") + quoted);
                h.replace(a, b - a, part);
                a += part.size();
            }
            static const QRegularExpression img("<img src=\"([^\"]+)\"");
            for (auto it = img.globalMatch(h); it.hasNext();) m_pictures << it.next().captured(1).replace("&amp;", "&");
            doc()->setHtml(h);
            for (auto b = doc()->begin(); b.isValid(); b = b.next()) setLook(b, b.text().startsWith(quoted), isHeading(b));
            for (const auto mark : {empty, quoted})
                for (auto c = doc()->find(mark); !c.isNull(); c = doc()->find(mark)) c.removeSelectedText();
        }
        tidy(doc(), 0, doc()->characterCount());
        doc()->clearUndoRedoStacks();
    }
    m_hasNext = m_pasted = false;
    m_dirtyFrom = m_dirtyTo = -1;
    look();
}

QString Editor::html() const {
    if (!doc()) return {};
    struct Open { const QTextList *list; int level; QString tag; };
    QList<Open> lists;
    QString out;
    bool quoted = false;
    const auto shut = [&](int level, const QTextList *l) {
        while (!lists.isEmpty() && (lists.last().level > level || (lists.last().level == level && lists.last().list != l)))
            out += "</" + lists.takeLast().tag + ">\n";
    };
    for (auto b = doc()->begin(); b.isValid(); b = b.next()) {
        const auto *l = b.textList();
        const int level = l ? qMax(1, l->format().indent()) : 0;
        if (isQuote(b) != quoted) {
            shut(0, nullptr);
            quoted = !quoted;
            out += quoted ? "<blockquote style=\"margin:0 0 0 8px;padding-left:12px;border-left:2px solid #bbb;color:#555\">\n" : "</blockquote>\n";
        }
        shut(level, l);
        if (l && (lists.isEmpty() || lists.last().level < level)) {
            lists.append({l, level, isNumbers(l) ? "ol" : "ul"});
            out += "<" + lists.last().tag + ">\n";
        }
        QString line;
        for (auto it = b.begin(); !it.atEnd(); ++it) {
            const auto f = it.fragment().charFormat();
            if (f.isImageFormat()) {
                const auto i = f.toImageFormat();
                // Each picture is one character, and equal ones side by side share a fragment.
                if (m_pictures.contains(i.name()))
                    line += QString("<img src=\"%1\" width=\"%2\" height=\"%3\">").arg(i.name().toHtmlEscaped()).arg(qRound(i.width())).arg(qRound(i.height())).repeated(it.fragment().length());
                continue;
            }
            const bool a = f.isAnchor() && safeLink(f.anchorHref());
            QString s = a ? escaped(it.fragment().text()) : linked(it.fragment().text());
            if (line.isEmpty() && s.startsWith(' ')) s.replace(0, 1, "&nbsp;"); // or it would disappear
            if (f.fontStrikeOut()) s = "<s>" + s + "</s>";
            if (f.fontUnderline() && !a) s = "<u>" + s + "</u>";
            if (f.fontItalic()) s = "<i>" + s + "</i>";
            if (f.fontWeight() >= QFont::DemiBold && !isHeading(b)) s = "<b>" + s + "</b>";
            if (a) s = "<a href=\"" + f.anchorHref().toHtmlEscaped() + "\">" + s + "</a>";
            line += s;
        }
        if (line.isEmpty()) line = "<br>";
        const QString tag = l ? "li" : isHeading(b) ? "h3" : "div";
        out += "<" + tag + (tag == "h3" ? " style=\"margin:0\">" : ">") + line + "</" + tag + ">\n";
    }
    shut(0, nullptr);
    if (quoted) out += "</blockquote>\n";
    return out;
}

QString Editor::text() const {
    if (!doc()) return {};
    QStringList lines;
    for (auto b = doc()->begin(); b.isValid(); b = b.next()) {
        QString line;
        for (auto it = b.begin(); !it.atEnd(); ++it) {
            const auto f = it.fragment().charFormat();
            if (f.isImageFormat()) { line += "[" + pictureName(f) + "]"; continue; }
            const auto t = it.fragment().text();
            line += t;
            const auto u = f.anchorHref();
            if (f.isAnchor() && safeLink(u) && u != t && u != "https://" + t && u != "mailto:" + t) line += " (" + u + ")";
        }
        line.replace(QChar::LineSeparator, '\n');
        line.replace(QChar::Nbsp, ' ');
        if (auto *l = b.textList())
            line = QString(2 * (qMax(1, l->format().indent()) - 1), ' ') + (isNumbers(l) ? QString::number(l->itemNumber(b) + 1) + ". " : "- ") + line;
        if (isQuote(b)) line = line.isEmpty() ? ">" : "> " + line;
        lines << line;
    }
    return lines.join('\n');
}

QString Editor::selected() const { return doc() ? at().selection().toPlainText() : QString(); }

// Text with simple marks. "links" also turns on __underline__, ~~strike~~, [text](link1) and (picture1).
void Editor::writeLine(QTextCursor &c, const QString &text, const QTextCharFormat &base, const QStringList *links) const {
    static const QRegularExpression few("(?<b>\\*\\*(?=\\S)(.+?)(?<=\\S)\\*\\*)|(?<i>\\*(?=[^\\s*])([^*]*?)(?<=\\S)\\*)");
    static const QRegularExpression all("\\[(?<shown>[^\\]]+)\\]\\((?<link>link|picture)(?<n>\\d+)\\)|\\((?<pic>picture)(?<m>\\d+)\\)"
                                        "|(?<u>__(?=\\S)(.+?)(?<=\\S)__)|(?<s>~~(?=\\S)(.+?)(?<=\\S)~~)|" + few.pattern());
    int from = 0;
    for (auto it = (links ? all : few).globalMatch(text); it.hasNext();) {
        const auto m = it.next();
        const auto inner = [&](const char *group, int mark) {
            const auto t = m.captured(QLatin1String(group));
            return t.mid(mark, t.size() - 2 * mark);
        };
        if (m.capturedStart() > from) c.insertText(text.mid(from, m.capturedStart() - from), base);
        from = int(m.capturedEnd());
        auto f = base;
        if (links && m.hasCaptured("pic")) {
            const auto name = links->value(m.captured("m").toInt() - 1);
            if (m_pictures.contains(name)) {
                QTextImageFormat i;
                i.setName(name);
                c.insertImage(picture(i));
            }
        } else if (links && m.hasCaptured("link")) {
            const auto url = links->value(m.captured("n").toInt() - 1);
            if (safeLink(url)) {
                f.setAnchor(true);
                f.setAnchorHref(url);
                f = keep(f, false);
            }
            writeLine(c, m.captured("shown"), f, links);
        } else if (links && m.hasCaptured("u")) {
            f.setFontUnderline(true);
            writeLine(c, inner("u", 2), f, links);
        } else if (links && m.hasCaptured("s")) {
            f.setFontStrikeOut(true);
            writeLine(c, inner("s", 2), f, links);
        } else if (m.hasCaptured("b")) {
            f.setFontWeight(QFont::Bold);
            writeLine(c, inner("b", 2), f, links);
        } else {
            f.setFontItalic(true);
            writeLine(c, inner("i", 1), f, links);
        }
    }
    if (from < text.size()) c.insertText(text.mid(from), base);
}

void Editor::write(QTextCursor &c, const QString &text, const QStringList *links, bool prefixes) const {
    static const QRegularExpression item("^( *)(-|\\d+\\.) (.*)$");
    const auto lines = QString(text).remove('\r').split('\n');
    QMap<int, QTextList *> open; // the list being written at each level
    for (int i = 0; i < lines.size(); ++i) {
        QString line = lines[i];
        if (i > 0) c.insertBlock();
        if (i > 0 || (prefixes && c.atBlockStart() && !c.currentList())) {
            if (c.currentList()) leaveList(c.block());
            const bool quote = line.startsWith('>');
            if (quote) line.remove(0, line.startsWith("> ") ? 2 : 1);
            const bool heading = line.startsWith("### ");
            if (heading) line.remove(0, 4);
            setLook(c.block(), quote, heading);
            c.setBlockCharFormat(keep({}, heading));
            if (const auto m = item.match(line); !heading && m.hasMatch()) {
                const int level = qMin(5, int(m.capturedLength(1)) / 2 + 1);
                QTextListFormat f;
                f.setIndent(level);
                f.setStyle(m.captured(2) == "-" ? QTextListFormat::ListDisc : QTextListFormat::ListDecimal);
                while (!open.isEmpty() && open.lastKey() > level) open.remove(open.lastKey());
                if (auto *l = open.value(level); l && l->format().style() == f.style()) l->add(c.block());
                else open[level] = c.createList(f);
                line = m.captured(3);
            } else {
                open.clear();
            }
        }
        writeLine(c, line, keep({}, isHeading(c.block())), links);
    }
}

void Editor::insertAt(int from, int to, const QString &text) {
    if (!doc()) return;
    {
        Busy busy(m_busy);
        QTextCursor c(doc());
        c.setPosition(from);
        c.setPosition(to, QTextCursor::KeepAnchor);
        c.beginEditBlock();
        c.removeSelectedText();
        write(c, text);
        c.endEditBlock();
    }
    look();
    emit edited();
}
void Editor::insert(const QString &text) {
    const auto c = at();
    insertAt(c.selectionStart(), c.selectionEnd(), text);
}

void Editor::addQuote(const QString &text) {
    if (!doc()) return;
    {
        Busy busy(m_busy);
        QTextCursor c(doc());
        c.movePosition(QTextCursor::End);
        c.beginEditBlock();
        c.insertBlock(blockLook(), {});
        for (const auto lines = QString(text).remove('\r').split('\n'); QString line : lines) {
            const bool quote = line.startsWith('>');
            if (quote) line.remove(0, line.startsWith("> ") ? 2 : 1);
            c.insertBlock(blockLook(quote, false), {});
            c.insertText(line, QTextCharFormat());
        }
        c.endEditBlock();
    }
    look();
    emit edited();
}

void Editor::swapEnd(const QString &before, const QString &after) {
    if (!doc() || before == after) return;
    const int end = doc()->characterCount() - 1, start = endBefore(before);
    if (before.isEmpty()) insertAt(end, end, "\n\n" + after);
    else if (start < end) insertAt(start, end, after);
}

// Where the signature starts, or the end of the message when it isn't there.
int Editor::endBefore(const QString &signature) const {
    const int end = doc()->characterCount() - 1;
    if (signature.isEmpty()) return end;
    QTextDocument old; // what the signature looks like once it's in the message
    QTextCursor c(&old);
    write(c, signature);
    const auto was = old.toPlainText();
    return !was.isEmpty() && doc()->toPlainText().endsWith(was) ? end - int(was.size()) : end;
}

// ---- pictures, quotes and rewriting

void Editor::insertPicture(const QString &path) {
    if (!doc()) return;
    const auto name = QString::fromUtf8(QUrl::fromLocalFile(path).toEncoded());
    m_pictures << name;
    {
        Busy busy(m_busy);
        auto c = at();
        QTextImageFormat f;
        f.setName(name);
        c.insertImage(picture(f));
    }
    look();
    emit edited();
}

QStringList Editor::pictures() const {
    QStringList out;
    if (!doc()) return out;
    for (auto b = doc()->begin(); b.isValid(); b = b.next())
        for (auto it = b.begin(); !it.atEnd(); ++it)
            if (const auto f = it.fragment().charFormat(); f.isImageFormat())
                if (const auto p = QUrl(f.toImageFormat().name()).toLocalFile(); !out.contains(p)) out << p;
    return out;
}

QVariantList Editor::quotes() const {
    QVariantList out;
    int from = -1, to = 0;
    for (auto b = doc() ? doc()->begin() : QTextBlock(); b.isValid(); b = b.next()) {
        if (isQuote(b)) {
            if (from < 0) from = b.position();
            to = b.position() + b.length() - 1;
        } else if (from >= 0) {
            out << QVariant(QVariantList{from, to});
            from = -1;
        }
    }
    if (from >= 0) out << QVariant(QVariantList{from, to});
    return out;
}

QVariantMap Editor::forRewrite(const QString &signature) const {
    if (!doc()) return {};
    auto c = at();
    if (!c.hasSelection()) {
        auto last = doc()->findBlock(endBefore(signature));
        if (last.position() == endBefore(signature) && last.position() > 0) last = last.previous();
        while (last.text().isEmpty() && last.previous().isValid()) last = last.previous();
        c.setPosition(0);
        c.setPosition(last.position() + last.length() - 1, QTextCursor::KeepAnchor);
    }
    auto blocks = blocksIn(c);
    int from = c.selectionStart(), to = c.selectionEnd();
    const bool whole = blocks.size() > 1 || (from == blocks.first().position() && to >= from + blocks.first().length() - 1);
    if (whole) { // whole lines, so lists and quotes stay what they are
        from = blocks.first().position();
        to = blocks.last().position() + blocks.last().length() - 1;
    }
    QStringList links, lines;
    const auto stand = [&](const QString &url) {
        if (!links.contains(url)) links << url;
        return QString::number(links.indexOf(url) + 1);
    };
    for (const auto &b : std::as_const(blocks)) {
        QString line;
        for (auto it = b.begin(); !it.atEnd(); ++it) {
            const auto part = it.fragment();
            const int a = qMax(from, part.position()), z = qMin(to, part.position() + part.length());
            if (a >= z) continue;
            const auto f = part.charFormat();
            if (f.isImageFormat()) { line += "(picture" + stand(f.toImageFormat().name()) + ")"; continue; }
            auto t = part.text().mid(a - part.position(), z - a).replace(QChar::LineSeparator, ' ').replace(QChar::Nbsp, ' ');
            const auto core = t.trimmed();
            if (core.isEmpty()) { line += t; continue; }
            QString marked = core;
            if (f.fontStrikeOut()) marked = "~~" + marked + "~~";
            if (f.fontUnderline() && !f.isAnchor()) marked = "__" + marked + "__";
            if (f.fontItalic()) marked = "*" + marked + "*";
            if (f.fontWeight() >= QFont::DemiBold && !isHeading(b)) marked = "**" + marked + "**";
            if (f.isAnchor() && safeLink(f.anchorHref())) marked = "[" + marked + "](link" + stand(f.anchorHref()) + ")";
            const auto at = t.indexOf(core);
            line += t.left(at) + marked + t.mid(at + core.size());
        }
        if (whole) {
            if (auto *l = b.textList())
                line = QString(2 * (qMax(1, l->format().indent()) - 1), ' ') + (isNumbers(l) ? QString::number(l->itemNumber(b) + 1) + ". " : "- ") + line;
            if (isHeading(b)) line = "### " + line;
            if (isQuote(b)) line = "> " + line;
        }
        lines << line;
    }
    return {{"from", from}, {"to", to}, {"whole", whole}, {"text", lines.join('\n')}, {"links", links}};
}

void Editor::loadMarked(const QString &text, const QVariantMap &from) {
    if (!doc()) return;
    Busy busy(m_busy);
    const auto links = from["links"].toStringList();
    for (const auto &l : links) if (l.startsWith("file:")) m_pictures << l;
    doc()->clear();
    QTextCursor c(doc());
    write(c, text, &links);
}

void Editor::useMarked(const QString &text, const QVariantMap &from) {
    if (!doc()) return;
    {
        Busy busy(m_busy);
        const auto links = from["links"].toStringList();
        const bool whole = from["whole"].toBool();
        QTextCursor c(doc());
        c.setPosition(from["from"].toInt());
        c.setPosition(from["to"].toInt(), QTextCursor::KeepAnchor);
        c.beginEditBlock();
        c.removeSelectedText();
        if (whole) {
            if (c.currentList()) leaveList(c.block());
            setLook(c.block(), false, false);
        }
        write(c, text, &links, whole);
        c.endEditBlock();
    }
    look();
    emit edited();
}

// ---- formatting

void Editor::toggle(const QString &what) {
    if (!doc()) return;
    settle();
    const bool on = !m_active.contains(what);
    auto c = at();
    {
        Busy busy(m_busy);
        QTextCharFormat f;
        if (what == "bold") f.setFontWeight(on ? QFont::Bold : QFont::Normal);
        else if (what == "italic") f.setFontItalic(on);
        else if (what == "underline") f.setFontUnderline(on);
        else if (what == "strike") f.setFontStrikeOut(on);
        if (!f.isEmpty()) {
            if (c.hasSelection()) {
                c.mergeCharFormat(f);
            } else {
                if (!m_hasNext) m_next = keep(c.charFormat(), false);
                m_next.merge(f);
                m_hasNext = true;
            }
        } else {
            c.beginEditBlock();
            const auto blocks = blocksIn(c);
            if (what == "heading" || what == "quote") {
                for (const auto &b : blocks) {
                    const bool h = what == "heading" ? on : isHeading(b);
                    setLook(b, what == "quote" ? on : isQuote(b), h);
                    if (what != "heading") continue;
                    QTextCursor line(b);
                    line.setBlockCharFormat(keep({}, h));
                    line.movePosition(QTextCursor::EndOfBlock, QTextCursor::KeepAnchor);
                    line.setCharFormat(keep({}, h));
                }
            } else if (on) {
                QTextCursor all(blocks.first());
                all.setPosition(blocks.last().position(), QTextCursor::KeepAnchor);
                all.createList(what == "numbers" ? QTextListFormat::ListDecimal : QTextListFormat::ListDisc);
            } else {
                for (const auto &b : blocks) leaveList(b);
            }
            c.endEditBlock();
        }
    }
    look();
    emit edited();
}

void Editor::clearFormat() {
    if (!doc()) return;
    auto c = at();
    {
        Busy busy(m_busy);
        c.beginEditBlock();
        for (const auto &b : blocksIn(c)) {
            if (auto *l = b.textList()) l->remove(b);
            QTextCursor(b).setBlockFormat(blockLook());
            if (c.hasSelection()) continue;
            QTextCursor line(b);
            line.movePosition(QTextCursor::EndOfBlock, QTextCursor::KeepAnchor);
            line.setCharFormat({});
        }
        if (c.hasSelection()) c.setCharFormat({});
        c.endEditBlock();
        m_hasNext = false;
    }
    look();
    emit edited();
}

bool Editor::setLink(const QString &text, const QString &url) {
    if (!doc()) return false;
    auto u = url.trimmed();
    static const QRegularExpression scheme("^[a-z][a-z0-9+.-]*:", QRegularExpression::CaseInsensitiveOption);
    if (!u.isEmpty() && !scheme.match(u).hasMatch()) u = (u.contains('@') && !u.contains('/') ? "mailto:" : "https://") + u;
    if (!u.isEmpty() && !safeLink(u)) return false;
    auto c = at();
    {
        Busy busy(m_busy);
        c.beginEditBlock();
        if (!c.hasSelection() && !m_link.isEmpty()) { // the whole link under the cursor
            for (auto it = c.block().begin(); !it.atEnd(); ++it) {
                const auto f = it.fragment();
                if (f.charFormat().anchorHref() != m_link || c.position() < f.position() || c.position() > f.position() + f.length()) continue;
                c.setPosition(f.position());
                c.setPosition(f.position() + f.length(), QTextCursor::KeepAnchor);
                break;
            }
        }
        auto f = keep(c.hasSelection() ? c.charFormat() : QTextCharFormat(), isHeading(c.block()));
        const bool was = f.isAnchor();
        f.setAnchor(!u.isEmpty());
        f.setAnchorHref(u);
        if (u.isEmpty() && was) f.setFontUnderline(false);
        f = keep(f, isHeading(c.block()));
        const auto shown = text.isEmpty() ? QString(url.trimmed()) : text;
        if (c.hasSelection() && (text.isEmpty() || text == c.selectedText())) c.setCharFormat(f);
        else if (!shown.isEmpty()) c.insertText(shown, f);
        c.endEditBlock();
    }
    look();
    emit edited();
    return true;
}

// ---- clipboard and keys

QStringList Editor::paste(bool plain) {
    const auto *mime = QGuiApplication::clipboard()->mimeData();
    if (!mime || !doc()) return {};
    if (!plain) {
        QStringList files;
        for (const auto urls = mime->urls(); const auto &u : urls)
            if (u.isLocalFile() && QFileInfo(u.toLocalFile()).isFile()) files << u.toLocalFile();
        if (!files.isEmpty()) return files;
        if (mime->hasImage() && !mime->hasText()) {
            static QTemporaryDir dir;
            static int n = 0;
            const auto path = dir.filePath(n ? QString("Pasted picture %1.png").arg(n + 1) : QString("Pasted picture.png"));
            if (!qvariant_cast<QImage>(mime->imageData()).save(path)) return {};
            ++n;
            return {path};
        }
    }
    auto c = at();
    c.beginEditBlock();
    c.removeSelectedText();
    if (!plain && mime->hasHtml()) {
        QTextDocument t;
        t.setHtml(mime->html());
        tidy(&t, 0, t.characterCount()); // before it gets near the window, so nothing in it is ever fetched
        c.insertFragment(QTextDocumentFragment(&t));
    } else {
        c.insertText(mime->text());
    }
    c.endEditBlock();
    settle();
    return {};
}

bool Editor::enter() {
    settle();
    auto c = at();
    if (!doc() || c.hasSelection()) return false;
    const auto b = c.block();
    Busy busy(m_busy);
    if (b.text().isEmpty() && b.textList()) leaveList(b);
    else if (b.text().isEmpty() && isQuote(b)) setLook(b, false, false);
    else if (isHeading(b) && c.atBlockEnd()) c.insertBlock(blockLook(), {});
    else return false;
    look();
    emit edited();
    return true;
}

bool Editor::backspace() {
    settle();
    auto c = at();
    if (!doc() || c.hasSelection() || !c.atBlockStart()) return false;
    const auto b = c.block();
    Busy busy(m_busy);
    if (b.textList()) leaveList(b);
    else if (isQuote(b)) setLook(b, false, isHeading(b));
    else return false;
    look();
    emit edited();
    return true;
}

bool Editor::tab(bool back) {
    if (!doc()) return false;
    auto c = at();
    const auto blocks = blocksIn(c);
    if (!blocks.first().textList()) return false;
    {
        Busy busy(m_busy);
        c.beginEditBlock();
        for (const auto &b : blocks) {
            auto *l = b.textList();
            if (!l) continue;
            auto f = l->format();
            f.setIndent(qMin(5, qMax(1, f.indent()) + (back ? -1 : 1)));
            if (f.indent() < 1) { leaveList(b); continue; }
            // Joins the list already at that level just above, so numbers carry on.
            QTextList *join = nullptr;
            for (auto p = b.previous(); p.isValid() && p.textList() && !join; p = p.previous()) {
                const int level = p.textList()->format().indent();
                if (level == f.indent()) join = p.textList();
                else if (level < f.indent()) break;
            }
            if (join) join->add(b); else QTextCursor(b).createList(f);
        }
        c.endEditBlock();
    }
    look();
    emit edited();
    return true;
}

// "- " or "1. " at the start of a line begins a list.
bool Editor::space() {
    settle();
    auto c = at();
    if (!doc() || c.hasSelection() || c.block().textList()) return false;
    const auto typed = c.block().text().left(c.positionInBlock());
    const bool number = typed == "1.";
    if (!number && typed != "-" && typed != "*") return false;
    {
        Busy busy(m_busy);
        c.beginEditBlock();
        c.setPosition(c.block().position(), QTextCursor::KeepAnchor);
        c.removeSelectedText();
        c.createList(number ? QTextListFormat::ListDecimal : QTextListFormat::ListDisc);
        c.endEditBlock();
    }
    look();
    emit edited();
    return true;
}
