// Loads the real window off screen, presses keys and saves screenshots.
#include "backend.h"
#include "desktop.h"
#include "editor.h"
#include <QDir>
#include <QElapsedTimer>
#include <QJSValue>
#include <QJsonDocument>
#include <QDesktopServices>
#include <QTemporaryDir>
#include <QTemporaryFile>
#include <functional>
#include <QClipboard>
#include <QGuiApplication>
#include <QMimeData>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickItem>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QStyleHints>
#include <QTest>
#include <QWebEngineUrlScheme>
#include <QtWebEngineQuick/qtwebenginequickglobal.h>
#include <cstdio>
#include <unistd.h>

static QQuickWindow *win;
static void need(bool ok, const char *what) {
    if (ok) return;
    printf("FAILED: %s\n", what);
    fflush(stdout);
    _exit(1);
}
static void shot(const char *name) {
    win->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/" + name + ".png");
}

#include "ui_test_new.h"

int main(int argc, char **argv) {
    QWebEngineUrlScheme scheme("lorikeet");
    scheme.setSyntax(QWebEngineUrlScheme::Syntax::Path);
    scheme.setFlags(QWebEngineUrlScheme::SecureScheme | QWebEngineUrlScheme::NoAccessAllowed);
    QWebEngineUrlScheme::registerScheme(scheme);
    QtWebEngineQuick::initialize();
    QGuiApplication app(argc, argv);
    QQuickStyle::setStyle("org.kde.desktop");
    Backend mail;
    QQmlApplicationEngine engine;
    Editor::stayOffline(engine);
    engine.rootContext()->setContextProperty("Mail", &mail);
    engine.rootContext()->setContextProperty("StartMessage", -1.0);
    QElapsedTimer t;
    t.start();
    engine.load(QUrl("qrc:/Main.qml"));
    need(!engine.rootObjects().isEmpty(), "the window loads");
    win = qobject_cast<QQuickWindow *>(engine.rootObjects().first());
    need(QTest::qWaitFor([&] { return mail.messages()->rowCount() == (qEnvironmentVariable("LORIKEET_PART") == "new" ? 13 : 100); }, 5000), "the first page appears");
    const auto start = t.elapsed();
    win->requestActivate();
    QTest::qWait(1500); // let the web view warm up

    if (qEnvironmentVariable("LORIKEET_PART") == "new") return newFeatures(mail);
    auto *reader = win->findChild<QObject *>("reader");
    const auto subject = [](QObject *r) { return r->property("mail").value<QJSValue>().property("subject").toString(); };
    QTest::keyClick(win, Qt::Key_J);
    need(QTest::qWaitFor([&] { return subject(reader) == "Your order has shipped"; }, 3000), "J opens the first message");
    QTest::qWait(2500);
    shot("html-blocked");
    printf("BLOCKED\n");
    fflush(stdout);
    QTest::keyClick(win, Qt::Key_I);
    QTest::qWait(1500);
    shot("html-images");

    t.restart();
    QTest::keyClick(win, Qt::Key_J);
    need(QTest::qWaitFor([&] { return subject(reader) == "Re: Weekend plans"; }, 3000), "J moves to the next conversation");
    const auto next = t.elapsed();
    need(mail.messages()->at(1)["count"].toInt() == 3, "three messages form one conversation");
    QTest::keyClick(win, Qt::Key_M);
    QTest::qWaitFor([&] { return !reader->property("summary").toString().isEmpty(); }, 20000);
    printf("local AI summary: %s\n", reader->property("summary").toString().isEmpty() ? "not available" : "shown");
    QTest::qWait(300);
    shot("conversation");

    const auto before = mail.messages()->rowCount();
    QTest::keyClick(win, Qt::Key_E);
    need(mail.messages()->rowCount() == before - 1, "E archives at once");
    need(QTest::qWaitFor([&] { return subject(reader) == "Lunch on Friday?"; }, 3000), "and opens the next one");
    QTest::qWait(300);
    shot("archived");
    need(mail.messages()->at(1)["subject"].toString() == "Lunch on Friday?", "it stays archived");
    QTest::keyClick(win, Qt::Key_Z);
    need(QTest::qWaitFor([&] { return mail.messages()->at(1)["subject"].toString() == "Re: Weekend plans"; }, 3000), "Z brings it back");

    auto composer = [&]() -> QQuickWindow * {
        for (auto *w : QGuiApplication::allWindows())
            if (w->objectName() == "compose" && w->isVisible()) return qobject_cast<QQuickWindow *>(w);
        return nullptr;
    };
    // Off screen there is no desktop to hand focus back when a closed window finally goes away.
    auto front = [&] {
        QTest::qWait(300);
        need(QTest::qWaitFor([&] { if (!win->isActive()) win->requestActivate(); return win->isActive(); }, 2000), "the main window is in front again");
    };
    auto type = [](QQuickWindow *w, const char *text) { for (char c : QByteArray(text)) QTest::keyClick(w, c); };
    auto written = [](QQuickWindow *w, const char *how = "text") { QString s; QMetaObject::invokeMethod(w->findChild<Editor *>(), how, Q_RETURN_ARG(QString, s)); return s; };
    QTest::keyClick(win, Qt::Key_R);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "R opens a reply");
    auto *w = composer();
    need(w->property("quote").toString().contains("> Hi there") && written(w).trimmed().isEmpty(), "the reply keeps the earlier message apart");
    qobject_cast<QQuickItem *>(w->findChild<QObject *>("earlier"))->setProperty("checked", true);
    QTest::qWait(300);
    w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/reply.png");
    {
        auto *flip = w->findChild<QQuickItem *>("replySwitch");
        auto *to = w->findChild<QObject *>("to"), *cc = w->findChild<QObject *>("cc");
        const auto people = [&] { return to->property("text").toString() + "|" + cc->property("text").toString(); };
        need(QTest::qWaitFor([&] { return flip->isVisible(); }, 2000), "a reply can go to everyone instead");
        const auto one = people();
        QMetaObject::invokeMethod(flip, "clicked");
        QTest::qWait(50);
        need(people().contains("me@test.local") && people().size() > one.size(), "which adds the others");
        QMetaObject::invokeMethod(flip, "clicked");
        QTest::qWait(50);
        need(people() == one, "and takes them out again");
        QMetaObject::invokeMethod(w, "discard");
    }
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "the reply closes");
    front();
    QTest::keyClick(win, Qt::Key_F);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "F forwards");
    w = composer();
    need(w->findChild<QObject *>("earlier")->property("text") == "Forwarded message" && !w->findChild<QQuickItem *>("replySwitch")->isVisible(), "a forward says so");
    QMetaObject::invokeMethod(w, "discard");
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "the forward closes");
    front();

    QTest::keyClick(win, Qt::Key_C);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "C opens a new message");
    for (int i = 0; i < 3; ++i) { engine.collectGarbage(); QTest::qWait(50); }
    need(composer(), "and it stays open when unused memory is cleaned up");
    w = composer();
    w->requestActivate();
    QTest::qWait(200);
    type(w, "priya");
    QTest::qWait(400);
    w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/suggest.png");
    QTest::keyClick(w, Qt::Key_Return);
    need(w->findChild<QObject *>("to")->property("text").toString().contains("priya@example.com"), "contacts are suggested");
    w->findChild<QObject *>("subject")->setProperty("text", "From the window");
    qobject_cast<QQuickItem *>(w->findChild<QObject *>("body"))->forceActiveFocus();
    type(w, "Hello! ;ty ");
    QTest::qWait(100);
    need(written(w).startsWith("Hello! Thank you, talk soon."), "a template is inserted");
    {
        auto *ed = w->findChild<Editor *>();
        auto *box = w->findChild<QObject *>("body");
        const auto key = [&](int k, Qt::KeyboardModifiers m = Qt::NoModifier) { QTest::keyClick(w, Qt::Key(k), m); QTest::qWait(10); };
        const auto has = [&](const char *want, const char *what) { if (!written(w, "html").contains(want)) printf("%s\n", qPrintable(written(w, "html"))); need(written(w, "html").contains(want), what); };
        key(Qt::Key_Return);
        key(Qt::Key_B, Qt::ControlModifier);
        need(ed->active().contains("bold"), "Ctrl+B lights the button before typing");
        type(w, "bold");
        key(Qt::Key_B, Qt::ControlModifier);
        type(w, " plain ");
        key(Qt::Key_I, Qt::ControlModifier);
        type(w, "leaning");
        key(Qt::Key_I, Qt::ControlModifier);
        has("<div><b>bold</b> plain <i>leaning</i></div>", "bold and italic are typed");
        key(Qt::Key_Return);
        type(w, "- one"); key(Qt::Key_Return); type(w, "two"); key(Qt::Key_Return); key(Qt::Key_Tab); type(w, "inner"); key(Qt::Key_Return); key(Qt::Key_Backtab); type(w, "three");
        key(Qt::Key_Return); key(Qt::Key_Return);
        has("<ul>\n<li>one</li>\n<li>two</li>\n<ul>\n<li>inner</li>\n</ul>\n<li>three</li>\n</ul>\n<div><br></div>", "a dash starts a list, Tab nests it and an empty line ends it");
        type(w, "1. first"); key(Qt::Key_Return); type(w, "second"); key(Qt::Key_Return); key(Qt::Key_Backspace);
        has("<ol>\n<li>first</li>\n<li>second</li>\n</ol>", "numbers work too");
        need(written(w).contains("- two\n  - inner\n- three") && written(w).contains("1. first\n2. second"), "plain text shows the lists");
        type(w, "the site");
        for (int i = 0; i < 4; ++i) key(Qt::Key_Left, Qt::ShiftModifier);
        bool ok = false;
        QMetaObject::invokeMethod(ed, "setLink", Q_RETURN_ARG(bool, ok), Q_ARG(QString, "site"), Q_ARG(QString, "example.org/a?b=1&c=2"));
        need(ok, "a link is added");
        QMetaObject::invokeMethod(ed, "setLink", Q_RETURN_ARG(bool, ok), Q_ARG(QString, "x"), Q_ARG(QString, "javascript:alert(1)"));
        need(!ok, "a script isn't a link");
        key(Qt::Key_End);
        type(w, " and https://example.net/x.");
        has("the <a href=\"https://example.org/a?b=1&amp;c=2\">site</a> and <a href=\"https://example.net/x\">https://example.net/x</a>.", "links stop where they end");
        key(Qt::Key_Return);
        auto *rich = new QMimeData;
        rich->setHtml("<p style='color:red;font-family:Comic Sans MS;font-size:30px'>Pasted <b>strong</b><img src='http://127.0.0.1:9/spy.png'><a href='javascript:x'>bad</a></p><table><tr><td>A</td><td>B</td></tr></table>");
        rich->setText("Pasted strongbad");
        QGuiApplication::clipboard()->setMimeData(rich);
        key(Qt::Key_V, Qt::ControlModifier);
        QTest::qWait(50);
        has("Pasted <b>strong</b>bad", "pasted text keeps only simple formatting");
        const auto raw = box->property("text").toString();
        need(!raw.contains("spy.png") && !raw.contains("Comic") && !raw.contains("30px") && !raw.contains("<table"), "in the box as well");
        const auto before = written(w, "html");
        QMetaObject::invokeMethod(ed, "load", Q_ARG(QString, before), Q_ARG(QString, ""));
        if (written(w, "html") != before) printf("%s\n---\n%s\n", qPrintable(before), qPrintable(written(w, "html")));
        need(written(w, "html") == before, "a saved draft opens exactly as it was");
        QImage picture(40, 30, QImage::Format_RGB32);
        picture.fill(Qt::darkCyan);
        QGuiApplication::clipboard()->setImage(picture);
        key(Qt::Key_V, Qt::ControlModifier);
        need(QTest::qWaitFor([&] { return ed->pictures().size() == 1; }, 3000), "a pasted picture goes into the text");
        const auto pictured = written(w, "html");
        need(pictured.contains("width=\"40\" height=\"30\"") && written(w).contains("[Pasted picture.png]"), "and is kept with the draft");
        ed->load(pictured, "");
        need(written(w, "html") == pictured, "and stays when the draft is opened again");
        key(Qt::Key_End, Qt::ControlModifier);
        QTemporaryFile note(QDir::tempPath() + "/lorikeet-XXXXXX.txt");
        need(note.open() && note.write("hello") == 5 && note.flush(), "a test file");
        QMetaObject::invokeMethod(w, "attach", Q_ARG(QVariant, QStringList{note.fileName()}));
        need(QTest::qWaitFor([&] { const auto f = w->property("files").toList(); return f.size() == 1 && f[0].toString().contains("/outbox/"); }, 3000), "a file is attached");
        const auto chips = [&] { return w->findChild<QObject *>("to")->property("people").value<QJSValue>().property("length").toInt(); };
        need(chips() == 1, "a chosen person becomes one recipient");
        QTest::qWait(600);
    }
    w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose.png");
    w->resize(480, 560);
    QTest::qWait(300);
    w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-small.png");
    QTest::keyClick(w, Qt::Key_Return, Qt::ControlModifier);
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "Ctrl+Enter sends and closes");
    front();

    mail.openLink(QUrl("mailto:ann@example.com?cc=bob@example.com&subject=Hi%20there%0D%0ABcc:%20x@example.com&body=One%0D%0ATwo%20%26%20three+four&attach=/etc/passwd"));
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "an address in an email starts a message");
    w = composer();
    auto field = [&](const char *name) { return w->findChild<QObject *>(name)->property("text").toString(); };
    need(field("to") == "ann@example.com" && field("subject") == "Hi there Bcc: x@example.com" && written(w).contains("One\nTwo & three+four"), "the link fills it in");
    need(w->property("files").toList().isEmpty(), "a link can't attach files");
    {
        auto *ed = w->findChild<Editor *>();
        auto *box = qobject_cast<QQuickItem *>(w->findChild<QObject *>("body"));
        const auto is = [&](const QString &want, const char *what) { const auto now = written(w, "html"); if (now != want) printf("%s\n", qPrintable(now)); need(now == want, what); };
        w->requestActivate();
        box->forceActiveFocus();
        QTest::qWait(100);
        ed->load("", "Hi **Bo**\n- a\n- b\nend\n\n*Me*");
        is("<div>Hi <b>Bo</b></div>\n<ul>\n<li>a</li>\n<li>b</li>\n</ul>\n<div>end</div>\n<div><br></div>\n<div><i>Me</i></div>\n", "templates and signatures are formatted");
        ed->swapEnd("*Me*", "**Work**");
        need(written(w).endsWith("end\n\nWork"), "another account brings its own signature");
        ed->load("", "Title\ntext");
        box->setProperty("cursorPosition", 0);
        QTest::qWait(20);
        ed->toggle("heading");
        QTest::keyClick(w, Qt::Key_End);
        QTest::keyClick(w, Qt::Key_Return);
        QTest::keyClick(w, 'x');
        QTest::qWait(20);
        is("<h3 style=\"margin:0\">Title</h3>\n<div>x</div>\n<div>text</div>\n", "a heading ends with its line");
        ed->toggle("quote");
        ed->addQuote("On Monday, Al wrote:\n> 2 * 3 * 4\n>\n> ok");
        const auto both = written(w, "html");
        need(both.contains("<div>x</div>\n</blockquote>\n<div>text</div>") && both.contains("<div>On Monday, Al wrote:</div>\n<blockquote") && both.contains("2 * 3 * 4") && written(w).endsWith("> 2 * 3 * 4\n>\n> ok"), "quotes can be made and answered between");
        ed->load(both, "");
        if (written(w, "html") != both) printf("%s\n---\n%s\n", qPrintable(both), qPrintable(written(w, "html")));
        need(written(w, "html") == both, "quotes and headings survive being saved");
        QTest::qWait(300);
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-quote.png");
        ed->load("", "a\n- b\n- c");
        QMetaObject::invokeMethod(box, "selectAll");
        QTest::qWait(20);
        ed->toggle("quote");
        const auto listed = written(w, "html");
        ed->load(listed, "");
        need(listed.contains("<blockquote") && written(w, "html") == listed, "and lists in quotes");
        ed->load("", "keep this");
        box->setProperty("cursorPosition", 9);
        QTest::qWait(20);
        QGuiApplication::clipboard()->setText(" and more");
        QTest::keyClick(w, Qt::Key_V, Qt::ControlModifier);
        QTest::qWait(30);
        need(written(w) == "keep this and more", "plain text is pasted");
        QTest::keyClick(w, Qt::Key_Z, Qt::ControlModifier);
        QTest::qWait(30);
        need(written(w) == "keep this", "Ctrl+Z takes it back");
        QMetaObject::invokeMethod(box, "selectAll");
        QTest::qWait(20);
        QTest::keyClick(w, Qt::Key_B, Qt::ControlModifier);
        is("<div><b>keep this</b></div>\n", "Ctrl+B works on a selection");
        QTest::keyClick(w, Qt::Key_K, Qt::ControlModifier);
        QTest::qWait(400);
        need(w->findChild<QObject *>("linkBox")->property("visible").toBool(), "Ctrl+K asks for a link");
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-link.png");
        type(w, "example.com");
        QTest::keyClick(w, Qt::Key_Return);
        QTest::qWait(300);
        is("<div><a href=\"https://example.com\"><b>keep this</b></a></div>\n", "and adds it");
        // The suggestion is shown first, and keeps the link and the list.
        ed->load("<div>i will <b>sned</b> <a href=\"https://example.org/p\">teh plan</a> tomorow</div><ul><li>bring cofee</li><li>and milk</li></ul>", "");
        const auto mine = written(w, "html");
        w->resize(820, 680);
        const auto idle = [&] { return QTest::qWaitFor([&] { return !w->property("rewriting").toBool(); }, 60000); };
        QMetaObject::invokeMethod(w, "rewrite", Q_ARG(QVariant, "fix"));
        need(idle(), "the local AI finishes");
        if (w->property("error").toString().isEmpty()) {
            need(w->property("reviewing").toBool() && written(w, "html") == mine, "nothing changes before it's accepted");
            QTest::qWait(300);
            w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-ai.png");
            QTest::keyClick(w, Qt::Key_Escape);
            need(!w->property("reviewing").toBool() && w->isVisible() && written(w, "html") == mine, "Esc keeps mine");
            QMetaObject::invokeMethod(w, "rewrite", Q_ARG(QVariant, "fix"));
            need(idle() && w->property("reviewing").toBool(), "a second suggestion");
            QTest::keyClick(w, Qt::Key_Return);
            const auto better = written(w, "html");
            printf("rewritten: %s\n", qPrintable(QString(better).replace("\n", "")));
            need(better.contains("send") && better.contains("<a href=\"https://example.org/p\">") && better.count("<li>") == 2 && better.contains("coffee") && better.contains("<b>"), "Enter uses it, with the link, the list and the bold text");
            QTest::keyClick(w, Qt::Key_Z, Qt::ControlModifier);
            QTest::qWait(50);
            need(written(w, "html") == mine, "Ctrl+Z brings mine back");
            QMetaObject::invokeMethod(w, "rewrite", Q_ARG(QVariant, "shorter"));
            QTest::keyClick(w, Qt::Key_Escape);
            need(!w->property("rewriting").toBool() && w->isVisible(), "Esc stops it");
            QTest::qWait(1500);
            need(!w->property("reviewing").toBool() && written(w, "html") == mine, "and a late answer is ignored");
            w->setProperty("asked", QVariantMap{{"text", "a [b](link1)\n- c"}});
            w->setProperty("suggestion", "a b c");
            QVariant lost;
            QMetaObject::invokeMethod(w, "lost", Q_RETURN_ARG(QVariant, lost));
            need(lost.toString().contains("a link and some formatting"), "anything left out is named");
        }
        // Buttons look pressed, in pixels.
        std::function<QQuickItem *(QQuickItem *, const char *, const QString &)> find = [&](QQuickItem *in, const char *prop, const QString &is) -> QQuickItem * {
            for (auto *c : in->childItems()) { if (c->isVisible() && c->property(prop).toString() == is) return c; if (auto *f = find(c, prop, is)) return f; }
            return nullptr;
        };
        const auto look = [&](QQuickItem *i) { const auto at = i->mapToScene({0, 0}); return w->grabWindow().copy(QRectF(at, i->size()).toRect()); };
        ed->load("<h3>Head</h3><div>plain <b>strong</b></div><blockquote><div>quoted</div></blockquote>", "");
        for (const auto &[what, off, on] : {std::tuple{"heading", 7, 2}, {"bold", 7, 15}, {"quote", 7, 21}}) {
            auto *b = find(w->contentItem(), "what", what);
            box->setProperty("cursorPosition", off); QTest::qWait(60);
            const auto before = look(b);
            box->setProperty("cursorPosition", on); QTest::qWait(60);
            need(look(b) != before, "a format button looks pressed");
        }
        need(w->property("bars").value<QJSValue>().property("length").toInt() == 1, "a quote has a line beside it");
        QTest::qWait(100);
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-pressed.png");
        // By keyboard alone.
        box->forceActiveFocus();
        QTest::keyClick(w, Qt::Key_Tab); QTest::qWait(20);
        need(w->activeFocusItem() != box && w->findChild<QQuickItem *>("strip"), "Tab leaves the message");
        QStringList seen;
        for (int n = 0; n < 24; ++n) { if (auto *f = w->activeFocusItem()) seen << f->property("text").toString().left(12); QTest::keyClick(w, Qt::Key_Tab); QTest::qWait(5); }
        for (const char *stop : {"Send", "Send later", "Attach", "Local AI", "Discard", "Bcc"}) { if (!seen.contains(stop)) printf("%s\n", qPrintable(seen.join(" > "))); need(seen.contains(stop), "Tab reaches every control"); }
        box->forceActiveFocus();
        QTest::keyClick(w, Qt::Key_Backtab); QTest::keyClick(w, Qt::Key_Right); QTest::keyClick(w, Qt::Key_Right); QTest::qWait(20);
        need(w->activeFocusItem() && w->activeFocusItem()->property("what") == "underline", "Shift+Tab and arrows reach the format buttons");
        // Menus stay clear of their button.
        const auto middle = [&](QQuickItem *i) { return i->mapToScene(QPointF(i->width() / 2, i->height() / 2)).toPoint(); };
        auto *help = w->findChild<QObject *>("help");
        QTest::mouseClick(w, Qt::LeftButton, {}, middle(w->findChild<QQuickItem *>("helper"))); QTest::qWait(400);
        need(help->property("visible").toBool(), "the local AI menu opens");
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-menu.png");
        QTest::mouseClick(w, Qt::LeftButton, {}, middle(w->findChild<QQuickItem *>("helper"))); QTest::qWait(300);
        need(!w->property("rewriting").toBool(), "a second click chooses nothing");
        if (help->property("visible").toBool()) { QMetaObject::invokeMethod(help, "close"); QTest::qWait(200); }
        // Recipients: long lists fold, wrong addresses are shown where they are.
        auto *to = w->findChild<QQuickItem *>("to");
        QStringList many;
        for (int n = 0; n < 20; ++n) many << QString("p%1@example.com").arg(n);
        QMetaObject::invokeMethod(to, "fill", Q_ARG(QVariant, many.join(", ") + ", broken@"));
        box->forceActiveFocus();
        QTest::qWait(200);
        need(to->property("folded").toBool() && to->height() < 80, "a long list folds");
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-many.png");
        QMetaObject::invokeMethod(w, "send", Q_ARG(QVariant, 0));
        QTest::qWait(200);
        need(to->property("problem").toString().contains("broken@") && to->property("chosen").toInt() == 20 && w->isVisible(), "Send goes to the wrong address");
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-broken.png");
        {
            auto *bad = find(to, "modelData", "20");
            const auto top = bad ? bad->mapToItem(to, {0, 0}).y() : -1;
            need(bad && top >= 0 && top + bad->height() <= to->height(), "and scrolls to it");
        }
        QTest::keyClick(w, Qt::Key_Delete); QTest::qWait(50);
        need(!to->property("text").toString().contains("broken") && to->property("problem").toString().isEmpty(), "Delete removes it");
        // Nothing odd is sent without asking, and too much is said early.
        ed->load("", "");
        QMetaObject::invokeMethod(w, "send", Q_ARG(QVariant, 0));
        QTest::qWait(400);
        auto *ask = w->findChild<QObject *>("missing");
        need(ask->property("visible").toBool() && ask->property("why").toString() == "Nothing is written in it.", "an empty message is questioned");
        QMetaObject::invokeMethod(ask, "close");
        QTemporaryDir big;
        for (const char *n : {"/a.bin", "/b.bin"}) { QFile f(big.path() + n); need(f.open(QIODevice::WriteOnly) && f.resize(10 << 20), "a big file"); }
        QMetaObject::invokeMethod(w, "attach", Q_ARG(QVariant, (QStringList{big.path() + "/a.bin", big.path() + "/b.bin"})));
        QTest::qWait(500);
        need(w->findChild<QObject *>("heavy")->property("over").toBool(), "too many megabytes are pointed out before sending");
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-heavy.png");
        const auto count = [&] { return w->property("files").toList().size(); };
        auto *cross = find(w->contentItem(), "text", "Remove");
        need(cross && count() == 2, "files can be removed");
        QMetaObject::invokeMethod(cross, "clicked");
        QTest::qWait(300);
        auto *undo = find(w->contentItem(), "text", "Undo");
        need(undo && count() == 1, "one is gone, with an Undo");
        QMetaObject::invokeMethod(undo, "clicked");
        need(count() == 2, "which brings it back");
        w->setProperty("files", QVariantList{});
        ed->load("", "Hezad wrold");
        box->forceActiveFocus();
        box->setProperty("cursorPosition", 3);
        QTest::qWait(700);
        w->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/compose-spelling.png");
        ed->load("", "Hello");
    }
    w->close();
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "it closes");
    const auto toast = [&] { return win->findChild<QObject *>("toast"); };
    need(toast()->property("action").toMap()["text"] == "Open" || !toast()->property("action").isNull(), "and says where the draft is");
    front();
    const auto drafted = [&] { return mail.counts()["drafts"].toInt() + mail.counts()["outbox"].toInt(); };
    QTest::qWait(300);
    const int had = drafted();
    QTest::keyClick(win, Qt::Key_C);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "another message");
    w = composer();
    w->requestActivate();
    qobject_cast<QQuickItem *>(w->findChild<QObject *>("body"))->forceActiveFocus();
    type(w, "a quick thought");
    QMetaObject::invokeMethod(w, "discard");
    need(QTest::qWaitFor([&] { return !composer() && toast()->property("offer").toBool(); }, 3000), "a quick discard offers Undo");
    front();
    QTest::keyClick(win, Qt::Key_Z);
    if (!QTest::qWaitFor([&] { return drafted() == had + 1; }, 3000)) printf("%s\n", QJsonDocument(mail.counts()).toJson().constData());
    need(drafted() == had + 1, "and Undo brings it back");
    front();

    QTest::keyClick(win, Qt::Key_K, Qt::ControlModifier);
    QTest::qWait(300);
    shot("palette");
    type(win, "snooze");
    QTest::keyClick(win, Qt::Key_Return);
    QTest::qWait(400);
    QTest::keyClick(win, Qt::Key_Return);
    need(QTest::qWaitFor([&] { return mail.counts()["snoozed"].toInt() == 1; }, 3000), "the palette snoozes a conversation");
    mail.setFilter("unread");
    need(QTest::qWaitFor([&] { return mail.loaded() && mail.messages()->rowCount() > 0 && mail.messages()->rowCount() < 5; }, 3000), "the unread filter works");
    mail.setFilter("");
    QTest::qWait(300);

    mail.loadMore();
    need(QTest::qWaitFor([&] { return mail.messages()->rowCount() == 200; }, 3000), "older mail loads");
    QTest::keyClick(win, Qt::Key_Slash);
    for (char c : QByteArray("from:harbour appoint")) QTest::keyClick(win, c);
    need(QTest::qWaitFor([&] { return mail.query() == "from:harbour appoint" && mail.loaded() && mail.messages()->rowCount() == 44; }, 3000),
         "typing searches");
    QTest::qWait(200);
    shot("search");
    QTest::keyClick(win, Qt::Key_Escape);
    need(QTest::qWaitFor([&] { return mail.query().isEmpty() && mail.messages()->rowCount() == 100; }, 3000), "Escape returns to the inbox");

    auto conversation = [&](int i) { return mail.messages()->at(i)["conv"].toDouble(); };
    auto openAt = [&](int i) { need(QMetaObject::invokeMethod(win, "openAt", Q_ARG(QVariant, i), Q_ARG(QVariant, false), Q_ARG(QVariant, false)), "openAt runs"); QTest::qWait(300); };
    openAt(0);
    const auto one = conversation(0), two = conversation(1), three = conversation(2);
    QTest::keyClick(win, Qt::Key_E);
    QTest::qWait(150);
    QTest::keyClick(win, Qt::Key_E);
    QTest::qWait(300);
    need(conversation(0) == three, "two are archived in a row");
    QTest::keyClick(win, Qt::Key_F5); // its notice must not cost the undo
    QTest::qWait(200);
    QTest::keyClick(win, Qt::Key_Z);
    need(QTest::qWaitFor([&] { return conversation(0) == two; }, 3000), "Z brings the last one back");
    shot("undo");
    QTest::keyClick(win, Qt::Key_Z);
    need(QTest::qWaitFor([&] { return conversation(0) == one && conversation(1) == two; }, 3000), "and again the one before");

    openAt(0);
    mail.search("from:priya");
    need(QTest::qWaitFor([&] { return mail.loaded() && mail.messages()->rowCount() > 0; }, 3000) && conversation(0) != one, "a search without the open message");
    QTest::keyClick(win, Qt::Key_S);
    QTest::qWait(400);
    need(reader->property("starred").toBool(), "S stars the open message even when it isn't listed");
    QTest::keyClick(win, Qt::Key_S);
    QTest::qWait(400);
    need(!reader->property("starred").toBool(), "and takes the star away");
    mail.showFolder(-1);
    need(QTest::qWaitFor([&] { return mail.loaded(); }, 3000), "back to the inbox");
    QTest::qWait(200);

    // A double click opens the conversation in a window of its own.
    auto apart = [&] {
        QList<QQuickWindow *> out;
        for (auto *w : QGuiApplication::allWindows())
            if (w->objectName() == "message" && w->isVisible()) out << qobject_cast<QQuickWindow *>(w);
        return out;
    };
    auto *inbox = win->findChild<QQuickItem *>("messageList");
    auto doubleClick = [&](int row) {
        QQuickItem *item = nullptr;
        QMetaObject::invokeMethod(inbox, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, row));
        need(item, "a row to double-click");
        const auto at = item->mapToScene(QPointF(60, item->height() / 2)).toPoint();
        QTest::qWait(600); // well clear of any click before
        QTest::mouseDClick(win, Qt::LeftButton, {}, at);
        QTest::qWait(400);
    };
    auto pageOf = [&](QQuickWindow *w) { return w->findChild<QObject *>("messageReader"); };
    auto rowNamed = [&](const char *what) {
        for (int i = 0; i < mail.messages()->rowCount(); ++i) if (mail.messages()->at(i)["subject"] == what) return i;
        need(false, what);
        return -1;
    };
    const int shop = rowNamed("Your order has shipped"), plans = rowNamed("Re: Weekend plans");
    doubleClick(plans);
    need(apart().size() == 1, "a double click opens one window");
    auto *early = apart()[0];
    need(QTest::qWaitFor([&] { return subject(pageOf(early)) == "Re: Weekend plans"; }, 3000) && early->title() == "Re: Weekend plans", "with that message");
    front();
    doubleClick(plans);
    need(apart().size() == 1, "and not a second one for the same message");
    front();
    doubleClick(shop);
    need(apart().size() == 2, "another message gets its own window");
    auto *late = apart()[0] == early ? apart()[1] : apart()[0];
    need(QTest::qWaitFor([&] { return subject(pageOf(late)) == "Your order has shipped"; }, 3000), "with its own text");
    need(subject(pageOf(early)) == "Re: Weekend plans", "and the first one keeps its own");
    QTest::qWait(2000);
    const auto drawn = late->grabWindow();
    drawn.save(qEnvironmentVariable("LORIKEET_SHOTS") + "/own-window-html.png");
    QRect icon;
    for (int y = 0; y < drawn.height(); ++y)
        for (int x = 0; x < drawn.width(); ++x)
            if (drawn.pixelColor(x, y) == QColor(255, 0, 255)) icon |= QRect(x, y, 1, 1);
    if (icon.size() != QSize(24, 24)) printf("icon %dx%d\n", icon.width(), icon.height());
    need(icon.size() == QSize(24, 24), "a table doesn't squash its icons");
    early->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/own-window.png");
    late->requestActivate();
    QTest::qWait(200);
    // Every address above the message can be copied, by selecting it or with a right click.
    pageOf(late)->setProperty("account", "me@test.local");
    QTest::qWait(200);
    need(!late->findChild<QQuickItem *>("receivedLine")->isVisible(), "who received it isn't said twice");
    pageOf(late)->setProperty("account", "other@test.local");
    QTest::qWait(200);
    auto line = [&](const char *name) { return late->findChild<QQuickItem *>(name); };
    auto spot = [&](QQuickItem *text, const QString &what) {
        QRectF r;
        const int at = text->property("text").toString().indexOf(what);
        need(at >= 0, "the address is shown");
        QMetaObject::invokeMethod(text, "positionToRectangle", Q_RETURN_ARG(QRectF, r), Q_ARG(int, at + 3));
        return text->mapToScene(r.center()).toPoint();
    };
    auto *clip = QGuiApplication::clipboard();
    const std::pair<const char *, const char *> addresses[] = {{"fromLine", "sender@example.com"}, {"toLine", "person1@example.org"}, {"receivedLine", "other@test.local"}};
    for (const auto &[name, address] : addresses) {
        auto *text = line(name);
        clip->setText("nothing");
        QTest::mouseClick(late, Qt::LeftButton, {}, spot(text, address));
        QTest::keyClick(late, Qt::Key_A, Qt::ControlModifier);
        QTest::keyClick(late, Qt::Key_C, Qt::ControlModifier);
        need(clip->text() == text->property("text").toString(), "Ctrl+A and Ctrl+C copy the line");
        QTest::mouseClick(late, Qt::RightButton, {}, spot(text, address));
        auto *menu = text->findChild<QObject *>("addressMenu");
        need(QTest::qWaitFor([&] { return menu->property("opened").toBool(); }, 2000), "a right click opens a menu");
        auto *item = text->findChild<QObject *>("copyAddress");
        if (!item) for (auto *w : QGuiApplication::allWindows()) if (!item) item = w->findChild<QObject *>("copyAddress");
        need(item && item->property("text").toString() == QString("Copy ") + address, "which offers the address");
        if (text == line("toLine")) late->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/copy-address.png");
        QMetaObject::invokeMethod(item, "triggered");
        need(clip->text() == address, "and copies only that");
        QMetaObject::invokeMethod(menu, "close");
        need(QTest::qWaitFor([&] { return !menu->property("visible").toBool(); }, 2000), "the menu closes");
        const auto from = spot(text, address);
        clip->setText("nothing");
        QTest::mousePress(late, Qt::LeftButton, {}, from);
        QTest::mouseMove(late, from + QPoint(25, 0));
        QTest::mouseMove(late, from + QPoint(50, 0));
        QTest::mouseRelease(late, Qt::LeftButton, {}, from + QPoint(50, 0));
        QTest::keyClick(late, Qt::Key_C, Qt::ControlModifier);
        need(clip->text().size() > 2 && QString(address).contains(clip->text()), "part of it can be dragged over and copied");
    }
    const auto folded = line("toLine")->height();
    auto *all = line("allRecipients");
    need(all->isVisible() && folded < 60, "a long list of people is folded");
    QTest::mouseClick(late, Qt::LeftButton, {}, all->mapToScene(QPointF(all->width() / 2, all->height() / 2)).toPoint());
    need(QTest::qWaitFor([&] { return line("toLine")->height() > folded * 2; }, 2000), "and opens");
    late->grabWindow().save(qEnvironmentVariable("LORIKEET_SHOTS") + "/all-recipients.png");
    QTest::keyClick(late, Qt::Key_I);
    QTest::qWait(300);
    need(pageOf(late)->property("imagesShown").toBool() && !reader->property("imagesShown").toBool(), "images are allowed in that window only");
    QTest::keyClick(late, Qt::Key_S);
    need(QTest::qWaitFor([&] { return pageOf(late)->property("starred").toBool(); }, 3000), "S stars it there");
    QTest::keyClick(late, Qt::Key_S);
    need(QTest::qWaitFor([&] { return !pageOf(late)->property("starred").toBool(); }, 3000), "and takes the star away");
    QTest::keyClick(late, Qt::Key_Escape);
    need(QTest::qWaitFor([&] { return apart().size() == 1; }, 3000), "Esc closes it");
    // The main window may be somewhere else by the time it's used.
    mail.showFolder(-3);
    need(QTest::qWaitFor([&] { return mail.loaded(); }, 3000), "drafts are shown meanwhile");
    early->requestActivate();
    QTest::qWait(200);
    QTest::keyClick(early, Qt::Key_R);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "R replies from there");
    need(composer()->property("quote").toString().contains("> "), "to that message");
    QMetaObject::invokeMethod(composer(), "discard");
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "the reply closes again");
    early->requestActivate();
    QTest::qWait(300);
    QTest::keyClick(early, Qt::Key_Delete);
    need(QTest::qWaitFor([&] { return apart().isEmpty(); }, 3000), "Del deletes it and closes the window");
    mail.showFolder(-1);
    need(QTest::qWaitFor([&] { return mail.loaded(); }, 3000), "the inbox once more");
    auto listed = [&](const char *what) {
        for (const auto &m : mail.messages()->rows()) if (m["subject"] == what) return true;
        return false;
    };
    need(QTest::qWaitFor([&] { return !listed("Re: Weekend plans"); }, 3000), "it is gone from the inbox");
    front();
    QTest::keyClick(win, Qt::Key_Z);
    need(QTest::qWaitFor([&] { return listed("Re: Weekend plans"); }, 3000), "and Z in the main window brings it back");
    // With only unread mail listed, reading a message takes it off the list. That waits for the second click.
    const auto unreadRow = mail.messages()->at(rowNamed("Re: Weekend plans"))["conv"].toDouble();
    mail.call("act", {{"action", "unread"}, {"convs", QJsonArray{unreadRow}}, {"folder", -1}});
    mail.setFilter("unread");
    need(QTest::qWaitFor([&] { return mail.loaded() && listed("Re: Weekend plans"); }, 3000), "an unread message");
    QTest::qWait(300);
    {
        QQuickItem *item = nullptr;
        QMetaObject::invokeMethod(inbox, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, rowNamed("Re: Weekend plans")));
        need(item, "its row");
        QTest::mouseClick(win, Qt::LeftButton, {}, item->mapToScene(QPointF(60, item->height() / 2)).toPoint());
        QTest::qWait(QGuiApplication::styleHints()->mouseDoubleClickInterval() - 150);
        need(listed("Re: Weekend plans"), "one click leaves it there for the second");
        need(QTest::qWaitFor([&] { return !listed("Re: Weekend plans"); }, 3000), "and without one it's read");
    }
    mail.call("act", {{"action", "unread"}, {"convs", QJsonArray{unreadRow}}, {"folder", -1}});
    need(QTest::qWaitFor([&] { return listed("Re: Weekend plans"); }, 3000), "unread again");
    QTest::qWait(300);
    doubleClick(rowNamed("Re: Weekend plans"));
    need(apart().size() == 1 && QTest::qWaitFor([&] { return subject(pageOf(apart()[0])) == "Re: Weekend plans"; }, 3000), "opens the one that was clicked");
    apart()[0]->close();
    mail.setFilter("");
    need(QTest::qWaitFor([&] { return mail.loaded() && listed("Your order has shipped"); }, 3000), "all mail again");
    front();
    openAt(rowNamed("Your order has shipped"));
    for (int i = 0; i < 5; ++i) { // the web view goes away with its window
        QTest::keyClick(win, Qt::Key_O);
        need(QTest::qWaitFor([&] { return apart().size() == 1; }, 3000), "O opens the message in its own window");
        QTest::qWait(900);
        apart()[0]->close();
        QTest::qWait(500);
        front();
    }
    openAt(0);

    auto *bar = win->findChild<QQuickItem *>("selectionBar");
    auto *messageList = win->findChild<QQuickItem *>("messageList");
    const auto top = messageList->y();
    QTest::keyClick(win, Qt::Key_A, Qt::ControlModifier);
    QTest::qWait(300);
    need(bar->isVisible() && win->property("pickedCount").toInt() == messageList->property("count").toInt(), "Ctrl+A selects everything loaded");
    need(messageList->y() == top, "the list stays where it is");
    shot("selected");
    QTest::keyClick(win, Qt::Key_Escape);
    need(win->property("pickedCount").toInt() == 0, "Escape clears the selection");

    mail.call("save_draft", {{"draft", QJsonObject{{"account", mail.accounts()[0].toObject()["id"]}, {"to", "x@example.com"}, {"cc", ""}, {"bcc", ""}, {"subject", "Keep me"}, {"body", "text"}, {"files", QJsonArray{}}, {"remindDays", 0}}}});
    mail.showFolder(-3);
    auto drafts = [&] { int n = 0; for (const auto &m : mail.messages()->rows()) n += m["subject"] == "Keep me"; return n; };
    need(QTest::qWaitFor([&] { return mail.loaded() && drafts() == 1; }, 3000), "the draft is listed");
    openAt(0);
    QTest::keyClick(win, Qt::Key_Delete);
    need(QTest::qWaitFor([&] { return drafts() == 0; }, 3000), "Del deletes a draft");
    QTest::keyClick(win, Qt::Key_Z);
    need(QTest::qWaitFor([&] { return drafts() == 1; }, 3000), "Z brings the draft back");
    mail.showFolder(-1);
    need(QTest::qWaitFor([&] { return mail.loaded(); }, 3000), "the inbox again");
    QTest::qWait(300);

    auto *dialog = win->findChild<QObject *>("signIn");
    need(dialog, "the sign-in dialog exists");
    QMetaObject::invokeMethod(dialog, "show", Q_ARG(QVariant, QString()));
    QTest::qWait(500);
    shot("sign-in");
    auto *provider = dialog->findChild<QObject *>("provider");
    need(provider, "the provider list exists");
    provider->setProperty("currentIndex", 1);
    QTest::qWait(400);
    shot("sign-in-outlook");
    auto *appId = dialog->findChild<QQuickItem *>("appId");
    auto *ownApp = dialog->findChild<QObject *>("ownApp");
    need(appId && ownApp && !appId->isVisible() && dialog->property("filled").toBool(), "Outlook needs no application ID");
    ownApp->setProperty("checked", true);
    QTest::qWait(300);
    need(appId->isVisible() && !dialog->property("filled").toBool(), "an own application ID can still be used");
    shot("sign-in-outlook-own");
    auto *trouble = dialog->findChild<QQuickItem *>("trouble");
    auto part = [&](QObject *in, const char *name) { auto *i = in->findChild<QQuickItem *>(name); need(i, name); return i; };
    auto enter = [&](QQuickItem *i, const char *text) { i->forceActiveFocus(); for (const char *c = text; *c; ++c) QTest::keyClick(win, *c); };
    enter(appId, "abc");
    need(trouble->isVisible() && trouble->property("text").toString().contains("application ID"), "a bad application ID is explained");
    provider->setProperty("currentIndex", 3);
    enter(part(dialog, "address"), "friend@example.com");
    enter(part(dialog, "password"), "secret");
    need(!dialog->property("filled").toBool() && trouble->property("text").toString().contains("incoming server"), "missing servers are named");
    QTest::mouseClick(win, Qt::LeftButton, {}, QPoint(8, win->height() / 2));
    QTest::qWait(400);
    need(dialog->property("visible").toBool() && part(dialog, "password")->property("text") == "secret", "a click beside sign-in keeps what was typed");
    enter(part(dialog, "incoming"), "127.0.0.1");
    enter(part(dialog, "outgoing"), "127.0.0.1");
    part(dialog, "details")->setProperty("checked", true);
    QTest::qWait(300);
    shot("sign-in-servers");
    {
        auto *box = part(dialog, "address");
        const auto left = box->mapToScene(QPointF(0, 0)).x() - dialog->property("x").toDouble();
        const auto right = dialog->property("width").toDouble() - left - box->width();
        need(left >= 12 && right >= 12, "the form keeps its margins");
    }
    const auto small = win->size();
    win->resize(820, 480);
    QTest::qWait(400);
    part(dialog, "login")->forceActiveFocus();
    QTest::qWait(300);
    auto inside = [&](QQuickItem *i) { const auto y = i->mapToScene(QPointF(0, 0)).y(); return y > 0 && y + i->height() < win->height() - 60; };
    need(inside(part(dialog, "login")) && part(dialog, "signInButton")->mapToScene(QPointF(0, 40)).y() < win->height(), "the longest form still fits a small window");
    shot("sign-in-small");
    win->resize(small);
    QTest::qWait(300);
    need(dialog->property("filled").toBool(), "everything is filled in");
    QMetaObject::invokeMethod(dialog, "submit");
    need(QTest::qWaitFor([&] { return dialog->property("error").toString().contains("port 993"); }, 12000), "an unreachable server is named");
    shot("sign-in-error");
    provider->setProperty("currentIndex", 0);
    need(dialog->property("error").toString().isEmpty(), "another provider clears the old error");
    QMetaObject::invokeMethod(dialog, "close");
    QTest::qWait(300);
    QMetaObject::invokeMethod(dialog, "show", Q_ARG(QVariant, mail.accounts()[0].toObject()["email"].toString()));
    QTest::qWait(300);
    need(dialog->property("title") == "Sign in again" && !provider->property("visible").toBool() && !part(dialog, "address")->isVisible(), "signing in again keeps the address");
    need(part(dialog, "incoming")->property("text") == "127.0.0.1" && part(dialog, "details")->property("checked").toBool(), "and the servers");
    shot("sign-in-again");
    QMetaObject::invokeMethod(dialog, "close");
    QTest::qWait(300);

    // Right-click a folder, as a person would.
    auto *folders = win->findChild<QQuickItem *>("folderList");
    auto rightClick = [&](QQuickItem *list, double y) {
        QTest::mouseClick(win, Qt::RightButton, {}, list->mapToScene(QPointF(60, y)).toPoint());
        QTest::qWait(400);
    };
    auto choose = [&](const char *menuName, const char *text) {
        auto *menu = win->findChild<QObject *>(menuName);
        need(menu && menu->property("visible").toBool(), "the menu opens");
        for (int i = 0; i < menu->property("count").toInt(); ++i) {
            QQuickItem *item = nullptr;
            QMetaObject::invokeMethod(menu, "itemAt", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, i));
            if (!item || !item->isVisible() || !item->property("text").toString().startsWith(text)) continue;
            auto *w = item->window(); // menus may be windows of their own
            QTest::mouseClick(w, Qt::LeftButton, {}, item->mapToScene(QPointF(item->width() / 2, item->height() / 2)).toPoint());
            QTest::qWait(400);
            return;
        }
        need(false, text);
    };
    auto rowOf = [&](const QString &name) {
        const auto rows = folders->property("model").toList();
        for (int i = 0; i < rows.size(); ++i)
            if (rows[i].toMap()["name"].toString() == name) {
                QQuickItem *item = nullptr;
                QMetaObject::invokeMethod(folders, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, i));
                if (item) return item->y() + item->height() / 2 - folders->property("contentY").toDouble();
            }
        return -1.0;
    };
    need(QTest::qWaitFor([&] { return rowOf("Receipts") > 0; }, 5000), "the Receipts folder is listed");
    rightClick(folders, rowOf("Receipts"));
    shot("folder-menu");
    choose("folderPopup", "Rename");
    shot("folder-rename");
    for (char c : QByteArray("Bills")) QTest::keyClick(win, c);
    QTest::keyClick(win, Qt::Key_Return);
    need(QTest::qWaitFor([&] { return rowOf("Bills") > 0 && rowOf("Receipts") < 0; }, 8000), "the menu renames a folder");
    QTest::qWait(400); // the dialog blocks clicks until it has faded out
    rightClick(folders, rowOf("Bills"));
    choose("folderPopup", "Hide");
    need(QTest::qWaitFor([&] { return rowOf("Bills") < 0; }, 3000), "the menu hides a folder");
    rightClick(folders, rowOf("Inbox"));
    choose("folderPopup", "Mark all as read");
    need(QTest::qWaitFor([&] {
        for (const auto &f : mail.folders()) if (f.toObject()["role"] == "inbox" && f.toObject()["unread"].toInt() > 0) return false;
        return true;
    }, 5000), "the menu marks a folder as read");
    auto *rows = win->findChild<QQuickItem *>("messageList");
    const auto conv = mail.messages()->at(1)["conv"].toDouble();
    rightClick(rows, rows->height() / 9);
    shot("message-menu");
    need(rows->y() == top && win->property("pickedCount").toInt() == 0, "a right-click leaves the list and the selection alone");
    choose("rowMenu", "Star");
    need(QTest::qWaitFor([&] {
        for (int i = 0; i < 3; ++i) if (mail.messages()->at(i)["flagged"].toBool()) return true;
        return false;
    }, 3000), "right-clicking a message stars it");
    Q_UNUSED(conv);

    auto *button = win->findChild<QQuickItem *>("settingsButton");
    QTest::mouseClick(win, Qt::LeftButton, {}, button->mapToScene(QPointF(button->width() / 2, button->height() / 2)).toPoint());
    QTest::qWait(900);
    auto *settings = win->findChild<QObject *>("settings");
    need(settings->property("visible").toBool(), "the settings button opens settings");
    auto *pages = win->findChild<QObject *>("settingsPages");
    for (int i = 0; i < pages->property("count").toInt(); ++i) {
        pages->setProperty("currentIndex", i);
        QTest::qWait(250);
        shot(qPrintable(QString("settings-%1").arg(i)));
    }
    auto *list = qobject_cast<QQuickItem *>(pages);
    auto page = [&](int i) { pages->setProperty("currentIndex", i); QTest::qWait(250); };
    page(0);
    bool reached = false;
    for (int i = 0; i < 12 && !reached; ++i) { QTest::keyClick(win, Qt::Key_Tab); reached = list->hasActiveFocus(); }
    QTest::keyClick(win, Qt::Key_Down);
    need(reached && pages->property("currentIndex").toInt() == 1, "Tab reaches the settings pages and the arrows move through them");
    page(3);
    auto *signature = part(settings, "signature");
    signature->forceActiveFocus();
    QTest::keyClick(win, Qt::Key_Tab);
    need(!signature->hasActiveFocus() && signature->property("text").toString().isEmpty(), "Tab leaves the signature");
    page(4);
    // Rows made by a repeater have no parent object, so they're found on screen.
    std::function<QQuickItem *(QQuickItem *, const char *, int &)> look = [&](QQuickItem *in, const char *name, int &nth) -> QQuickItem * {
        for (auto *c : in->childItems()) {
            if (c->isVisible() && c->objectName() == name && nth-- == 0) return c;
            if (auto *f = look(c, name, nth)) return f;
        }
        return nullptr;
    };
    auto shown = [&](const char *name, int nth) { return look(win->contentItem(), name, nth); };
    auto press = [&](QQuickItem *b) { need(b, "a button to press"); QMetaObject::invokeMethod(b, "click"); QTest::qWait(300); };
    auto saved = [&] { return mail.settings()["templates"].toArray(); };
    press(shown("addTemplate", 0));
    enter(shown("templateText", 1), "Something I wrote");
    need(shown("templateNote", 0) && shown("templateNote", 0)->property("text").toString().contains("name"), "a template without a name says so");
    shot("settings-template");
    QMetaObject::invokeMethod(settings, "close");
    need(QTest::qWaitFor([&] { return saved().size() == 2 && saved()[1].toObject()["text"] == "Something I wrote"; }, 3000), "and is kept");
    QMetaObject::invokeMethod(settings, "show", Q_ARG(QVariant, "writing"), Q_ARG(QVariant, QVariant()));
    QTest::qWait(500);
    enter(shown("templateName", 1), "t y");
    need(shown("templateName", 1)->property("text") == "ty" && shown("templateNote", 0)->property("text").toString().contains("already"), "names lose their spaces at once, and a repeated name is pointed out");
    press(shown("removeTemplate", 1));
    need(QTest::qWaitFor([&] { return saved().size() == 1; }, 3000), "a template can be removed");
    press(shown("undoRemove", 0));
    need(QTest::qWaitFor([&] { return saved().size() == 2 && saved()[1].toObject()["name"] == "ty"; }, 3000), "and brought back");
    press(shown("removeTemplate", 1));
    need(QTest::qWaitFor([&] { return saved().size() == 1; }, 3000), "and removed again");
    page(3);
    QMetaObject::invokeMethod(win, "addAccount");
    QTest::qWait(400);
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(400);
    need(!dialog->property("visible").toBool() && settings->property("visible").toBool(), "closing sign-in goes back to settings");
    mail.saveSettings({{"compact", true}, {"textSize", 130}, {"alwaysImages", true}, {"markReadAfter", 2}});
    QMetaObject::invokeMethod(settings, "close");
    QTest::qWait(500);
    shot("compact");
    mail.showFolder(-1);
    need(QTest::qWaitFor([&] { return mail.loaded(); }, 3000), "the inbox reloads");
    const auto first = mail.messages()->at(0);
    mail.call("act", {{"action", "unread"}, {"convs", QJsonArray{first["conv"]}}, {"folder", -1}});
    need(QTest::qWaitFor([&] { return !mail.messages()->at(0)["seen"].toBool(); }, 3000), "a message can be marked unread");
    openAt(1);
    openAt(0);
    need(QTest::qWaitFor([&] { return reader->property("imagesShown").toBool(); }, 3000), "images can be shown always");
    QTest::qWait(1000);
    need(!mail.messages()->at(0)["seen"].toBool(), "mail isn't marked as read too early");
    need(QTest::qWaitFor([&] { return mail.messages()->at(0)["seen"].toBool(); }, 3000), "and is marked after the chosen time");

    mail.saveSettings({{"compact", false}, {"textSize", 100}});
    printf("ACCOUNTS\n"); // the script adds two more accounts and then unplugs one
    fflush(stdout);
    need(QTest::qWaitFor([&] {
        QStringList states;
        for (const auto &a : mail.accounts()) states << a.toObject()["state"].toString();
        return states == QStringList{"live", "live", "offline"} && mail.messages()->at(0)["subject"] == "Second hello";
    }, 30000), "three accounts, one of them offline");
    QTest::qWait(500);
    QMetaObject::invokeMethod(settings, "show", Q_ARG(QVariant, "accounts"), Q_ARG(QVariant, mail.accounts()[2].toObject()["id"].toVariant()));
    QTest::qWait(500);
    need(shown("accountState", 0), "an account with trouble says so in settings");
    shot("settings-trouble");
    QMetaObject::invokeMethod(settings, "pickAccount", Q_ARG(QVariant, mail.accounts()[0].toObject()["id"].toVariant()));
    auto *keepBox = part(settings, "keepChoice");
    auto *storeLine = part(settings, "storeText");
    const auto me = QString::number(mail.accounts()[0].toObject()["id"].toInt());
    need(keepBox->property("displayText").toString().startsWith("Newest 5,000"), "the newest mail is kept until something else is chosen");
    need(QTest::qWaitFor([&] { return storeLine->property("text").toString().startsWith("Uses about"); }, 3000), "the space used is shown");
    keepBox->forceActiveFocus();
    QTest::keyClick(win, Qt::Key_Down);
    need(QTest::qWaitFor([&] { return mail.settings()["keep"].toObject()[me] == "all" && keepBox->property("displayText") == "Everything"; }, 3000), "the arrow keys choose how much to keep");
    part(settings, "keepFiles")->forceActiveFocus();
    QTest::keyClick(win, Qt::Key_Space);
    need(QTest::qWaitFor([&] { return mail.settings()["keepFiles"].toObject()[me].toBool() && part(settings, "keepFiles")->property("checked").toBool(); }, 3000), "attachments can be kept");
    QTest::qWait(600);
    shot("settings-keep");
    pages->setProperty("currentIndex", 5);
    QTest::qWait(300);
    shot("settings-folders");
    QMetaObject::invokeMethod(settings, "close");
    QTest::qWait(400);
    const auto names = win->property("accountNames").toMap();
    need(names.size() == 3 && names.values().contains("window") && names.values().contains("second"), "accounts at the same provider get different names");
    openAt(0);
    QTest::qWait(1200);
    shot("accounts");
    // Accounts are moved with the menu, or dragged by their heading.
    auto order = [&] {
        QString s;
        for (const auto &a : mail.accounts()) s += a.toObject()["email"].toString().at(0);
        return s;
    };
    auto head = [&](int n) { auto *h = shown("accountHead", n); need(h, "an account heading"); return h; };
    need(order() == "wst", "accounts start in the order they were added");
    QTest::mouseClick(win, Qt::RightButton, {}, head(0)->mapToScene(QPointF(60, 20)).toPoint());
    QTest::qWait(400);
    shot("account-menu");
    choose("accountPopup", "Move down");
    need(QTest::qWaitFor([&] { return order() == "swt"; }, 3000), "Move down moves an account");
    need(mail.settings()["defaultAccount"] == mail.accounts()[1].toObject()["id"], "new messages still come from the same account");
    QTest::qWait(300);
    auto drag = [&](int which, int past, bool below, const char *picture) {
        const auto start = head(which)->mapToScene(QPointF(60, 20)).toPoint();
        const auto end = head(past)->mapToScene(QPointF(60, below ? 300 : 2)).toPoint();
        QTest::mousePress(win, Qt::LeftButton, {}, start);
        for (int i = 1; i <= 10; ++i) QTest::mouseMove(win, start + (end - start) * i / 10, 20);
        QTest::qWait(150);
        const bool line = shown("dropLine", 0);
        if (picture) shot(picture);
        QTest::mouseRelease(win, Qt::LeftButton, {}, end);
        QTest::qWait(400);
        return line;
    };
    const int rowsBefore = folders->property("count").toInt();
    need(drag(2, 0, false, "account-drag") && order() == "tsw", "dragging a heading to the top moves the account there");
    need(folders->property("count").toInt() == rowsBefore, "and doesn't fold it");
    need(!drag(0, 0, false, nullptr) && order() == "tsw", "dropping it where it was changes nothing");
    need(drag(0, 2, true, nullptr) && order() == "swt", "and it can be dragged to the end");
    const auto lines = [&] { return folders->property("count").toInt(); };
    const int open3 = lines();
    QMetaObject::invokeMethod(folders, "fold", Q_ARG(QVariant, mail.accounts()[0].toObject()["id"].toDouble()));
    need(QTest::qWaitFor([&] { return lines() < open3; }, 3000), "an account can be folded away");
    QTest::keyClick(win, Qt::Key_V);
    QTest::qWait(300);
    shot("move");
    auto *palette = win->findChild<QObject *>("palette");
    for (const auto &e : palette->property("entries").toList()) need(!e.toMap()["name"].toString().contains("Bills"), "only the message's own account is offered");
    QTest::keyClick(win, Qt::Key_Escape);
    mail.showFolder(-2);
    QTest::qWait(500);
    shot("snoozed");
    mail.showFolder(-1);
    mail.setFilter("starred");
    QTest::qWait(500);
    front();
    QTest::keyClick(win, Qt::Key_C);
    need(QTest::qWaitFor([&] { return composer(); }, 3000), "a message during an outage");
    w = composer();
    w->requestActivate();
    printf("OUTAGE\n");
    fflush(stdout);
    QTest::qWait(1000);
    qobject_cast<QQuickItem *>(w->findChild<QObject *>("body"))->forceActiveFocus();
    type(w, "kept through an outage");
    need(QTest::qWaitFor([&] { return w->property("unsaved").toBool(); }, 3000), "it says when a draft isn't saved");
    w->close();
    QTest::qWait(300);
    need(w->isVisible(), "and doesn't close over unsaved work");
    need(QTest::qWaitFor([&] { return !w->property("unsaved").toBool() && w->property("draftId").toDouble() > 0; }, 15000), "and saves it once it can");
    need(w->property("error").toString().isEmpty(), "and drops the warning");
    w->close();
    need(QTest::qWaitFor([&] { return !composer(); }, 3000), "then it closes");
    win->resize(2000, 1000);
    QTest::qWait(900);
    shot("big");
    win->resize(820, 600);
    QTest::qWait(1500); // long enough for the size to be saved too
    shot("small");
    for (int i = 0; i < 20; ++i) { // closing the app while it's connected and waiting for answers
        Backend closing;
        need(QTest::qWaitFor([&] { return closing.ready(); }, 3000), "a second connection");
        closing.call("counts");
    }
    printf("window ready in %lld ms, next message in %lld ms\n", (long long)start, (long long)next);
    fflush(stdout);
    _exit(0); // skip the browser's slow shutdown
}
