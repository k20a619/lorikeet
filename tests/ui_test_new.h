#pragma once
// The second half of the window test: files, invitations, links, finding, printing, pins and rules.
// It runs as its own process, so both halves can run at the same time.

static int newFeatures(Backend &mail) {
    Desktop desktop;
    for (const char *s : {"file", "https", "http"}) QDesktopServices::setUrlHandler(s, &desktop, "open");
    auto *reader = win->findChild<QObject *>("reader");
    const auto subject = [&] { return reader->property("mail").value<QJSValue>().property("subject").toString(); };
    const auto wait = [](auto test, const char *what, int ms = 4000) { need(QTest::qWaitFor(test, ms), what); };
    const auto rowOf = [&](const QString &s) { for (int i = 0; i < mail.messages()->rowCount(); ++i) if (mail.messages()->at(i)["subject"] == s) return i; return -1; };
    const auto open = [&](const char *s) {
        const int row = rowOf(s);
        need(row >= 0, s);
        need(QMetaObject::invokeMethod(win, "openAt", Q_ARG(QVariant, row), Q_ARG(QVariant, false), Q_ARG(QVariant, false)), "openAt runs");
        wait([&] { return subject() == s; }, s);
        QTest::qWait(250);
    };
    std::function<QQuickItem *(QQuickItem *, const std::function<bool(QQuickItem *)> &)> seek = [&](QQuickItem *in, const std::function<bool(QQuickItem *)> &is) -> QQuickItem * {
        for (auto *c : in->childItems()) { if (c->isVisible() && is(c)) return c; if (auto *f = seek(c, is)) return f; }
        return nullptr;
    };
    const auto named = [&](const QString &n) { return seek(win->contentItem(), [&](QQuickItem *i) { return i->objectName() == n; }); };
    const auto titled = [&](const QString &t) { return seek(win->contentItem(), [&](QQuickItem *i) { return i->property("text").toString() == t && i->inherits("QQuickAbstractButton"); }); };
    const auto centre = [](QQuickItem *i) { return i->mapToScene(QPointF(i->width() / 2, i->height() / 2)).toPoint(); };
    const auto click = [&](QQuickItem *b, const char *what) { need(b, what); QTest::mouseClick(win, Qt::LeftButton, {}, centre(b)); QTest::qWait(250); };
    const auto type = [](const char *text) { for (char c : QByteArray(text)) QTest::keyClick(win, c); };
    const auto text = [&](const char *name) { auto *i = named(name); return i ? i->property("text").toString() : QString(); };
    const auto downloads = [] { return QDir(qEnvironmentVariable("LORIKEET_DOWNLOADS")).entryList(QDir::Files); };

    // Files go to xdg-open, which the test replaces with a script that writes down what it was given.
    const auto launched = [] {
        QFile f(qEnvironmentVariable("LORIKEET_OPENED"));
        return f.open(QIODevice::ReadOnly) ? QString::fromUtf8(f.readAll()).split('\n', Qt::SkipEmptyParts) : QStringList();
    };

    // ---- attachments
    open("Files for you");
    const auto chip = [&](const char *f) { return seek(win->contentItem(), [&](QQuickItem *i) { return i->property("text").toString().startsWith(f) && i->inherits("QQuickAbstractButton"); }); };
    shot("new-files");
    auto *looker = win->findChild<QObject *>("looker");
    click(chip("notes.txt"), "a file is listed");
    wait([&] { return looker->property("opened").toBool(); }, "a click previews it");
    need(launched().isEmpty(), "without starting another app");
    need(!win->findChild<QObject *>("caution")->property("opened").toBool() && subject() == "Files for you" && named("looker")->height() < win->height() && named("looker")->x() == 0, "in the reading area");
    click(titled("Open"), "the preview offers to open it");
    wait([&] { return launched().size() == 1; }, "in its usual app");
    QTest::qWait(300);
    QFile opened(launched()[0]);
    need(opened.open(QIODevice::ReadOnly) && opened.readAll().trimmed() == "remember the milk", "with what is in it");
    click(named("backToMessage"), "there is a way back to the message");
    need(!looker->property("opened").toBool() && chip("setup.sh"), "which shows it again");
    click(chip("setup.sh"), "a script is listed");
    auto *caution = win->findChild<QObject *>("caution");
    wait([&] { return caution->property("opened").toBool(); }, "a file that could run isn't opened");
    shot("new-unsafe");
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(300);
    need(launched().size() == 1 && downloads().isEmpty(), "Escape leaves it alone");
    QMetaObject::invokeMethod(win->findChild<QObject *>("mailTools"), "preview", Q_ARG(QVariant, QVariant::fromValue(QJsonObject{{"index", 1}, {"name", "sky.png"}})));
    wait([&] { return looker->property("opened").toBool(); }, "a picture can be previewed");
    QTest::qWait(900);
    const auto view = win->grabWindow();
    shot("new-preview");
    bool blue = false;
    for (int x = 0; x < view.width() && !blue; x += 8) for (int y = 0; y < view.height() && !blue; y += 8) blue = view.pixelColor(x, y) == QColor(0, 102, 204);
    need(blue, "and is really shown");
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(300);
    // Through the menu a person would use, because the menu has to offer it too.
    const auto look = [&](const char *f) {
        auto *c = chip(f);
        need(c, qPrintable(QString("a PDF is listed: ") + f));
        QTest::mouseClick(win, Qt::RightButton, {}, centre(c));
        QTest::qWait(400);
        click(titled("Preview"), "its menu offers a preview");
        wait([&] { return looker->property("opened").toBool(); }, "a PDF can be previewed");
    };
    const auto has = [&](QColor c) {
        const auto v = win->grabWindow();
        for (int x = 0; x < v.width(); x += 8) for (int y = 0; y < v.height(); y += 8) {
            const auto p = v.pixelColor(x, y);
            if (qAbs(p.red() - c.red()) + qAbs(p.green() - c.green()) + qAbs(p.blue() - c.blue()) < 12) return true;
        }
        return false;
    };
    need(!chip("bill #1.pdf"), "a long list of files is folded");
    click(named("moreFiles"), "and opens");
    click(chip("bill #1.pdf"), "a PDF is a click away");
    wait([&] { return looker->property("opened").toBool(); }, "and is previewed too");
    wait([&] { return has(QColor(0, 153, 51)); }, "its first page is really shown");
    need(named("pdfView")->property("pages").toInt() == 3, "all its pages are there");
    shot("new-pdf");
    QTest::keyClick(win, Qt::Key_End);
    wait([&] { return has(QColor(102, 0, 153)) && named("pdfView")->property("page").toInt() == 3; }, "End goes to the last page");
    QTest::keyClick(win, Qt::Key_Up);
    QTest::qWait(200);
    need(looker->property("opened").toBool() && subject() == "Files for you", "arrows stay in the PDF");
    QTest::keyClick(win, Qt::Key_Minus, Qt::ControlModifier);
    need(named("pdfView")->property("zoom").toReal() < 1, "Ctrl+minus zooms out");
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(300);
    look("locked.pdf");
    wait([&] { auto *i = named("pdfPassword"); return i && i->isVisible() && i->hasActiveFocus(); }, "a locked PDF asks for its password");
    type("wrong");
    QTest::keyClick(win, Qt::Key_Return);
    QTest::qWait(300);
    need(named("pdfPassword")->isVisible() && !has(QColor(0, 153, 51)), "a wrong password doesn't open it");
    shot("new-pdf-locked");
    type("open");
    QTest::keyClick(win, Qt::Key_Return);
    wait([&] { return has(QColor(0, 153, 51)); }, "the right one does");
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(300);
    look("broken.pdf");
    wait([&] { auto *i = named("pdfError"); return i && i->isVisible(); }, "a damaged PDF says so");
    shot("new-pdf-broken");
    QTest::keyClick(win, Qt::Key_Escape);
    QTest::qWait(300);
    // Closing or zooming while a page is being drawn used to crash inside Qt.
    const QVariantMap slow{{"name", "slow.pdf"}, {"pdf", qEnvironmentVariable("LORIKEET_SLOW_PDF")}};
    for (int i = 0; i < 120; i++) {
        QMetaObject::invokeMethod(looker, "show", Q_ARG(QVariant, QVariantMap()), Q_ARG(QVariant, slow));
        QTest::qWait(i * 7 % 40);
        if (i % 2) QMetaObject::invokeMethod(named("pdfView"), "setZoom", Q_ARG(QVariant, 0.5 + i % 5 * 0.3));
        QTest::qWait(i * 11 % 30);
        QMetaObject::invokeMethod(looker, "close");
    }
    // Moving on while a message is loading must not leave its text under the next one.
    auto *page = seek(win->contentItem(), [](QQuickItem *i) { return i->property("turn").isValid() && i->property("shown").isValid(); });
    need(page, "the page is there");
    for (int i = 0; i < 25; i++) {
        for (const char *s : {"Your account is locked", "Files for you"}) {
            QMetaObject::invokeMethod(win, "openAt", Q_ARG(QVariant, rowOf(s)), Q_ARG(QVariant, false), Q_ARG(QVariant, false));
            wait([&] { return subject() == s; }, s);
            QTest::qWait(i % 13);
        }
        wait([&] { return page->property("shown") == page->property("turn") && !page->property("loading").toBool(); }, "the text belongs to the open message");
    }
    QTest::qWait(400);
    shot("new-after-switching");
    if (auto *all = titled("Show all 6 files")) click(all, "a long list of files is folded");
    look("bill #1.pdf");
    QTest::keyClick(win, Qt::Key_J);
    wait([&] { return subject() != "Files for you"; }, "J still goes to the next message");
    need(!looker->property("opened").toBool(), "and leaves the file");
    open("Files for you");
    click(titled("Save all"), "Save all is offered");
    wait([&] { return downloads().size() == 6; }, "and saves every file");

    // ---- finding
    QTest::keyClick(win, Qt::Key_F, Qt::ControlModifier);
    QTest::qWait(200);
    need(named("findBar"), "Ctrl+F opens the find bar");
    type("paint");
    auto *bar = named("findBar");
    QTest::qWaitFor([&] { return bar->property("count").toInt() == 3; }, 6000);
    need(bar->property("count").toInt() == 3, qPrintable("words are found in a page: " + text("findText") + " " + QString::number(bar->property("count").toInt())));
    QTest::keyClick(win, Qt::Key_Return);
    wait([&] { return bar->property("at").toInt() == 2; }, "Enter goes to the next one");
    shot("new-find");
    QTest::keyClick(win, Qt::Key_Escape);
    need(!named("findBar") && subject() == "Files for you", "Escape closes it");
    open("Plain words");
    QTest::keyClick(win, Qt::Key_F, Qt::ControlModifier);
    type("needle");
    wait([&] { return bar->property("count").toInt() == 2; }, "words are found in plain text");
    QTest::keyClick(win, Qt::Key_Return);
    QTest::qWait(100);
    need(bar->property("at").toInt() == 2, "one after the other");
    QTest::qWait(300);
    {
        const auto page = win->grabWindow();
        const auto pick = bar->property("plain").value<QObject *>()->property("selectionColor").value<QColor>();
        int marked = 0;
        for (int x = page.width() / 2; x < page.width(); ++x) for (int y = 200; y < page.height(); ++y) marked += page.pixelColor(x, y) == pick;
        shot("new-find-plain");
        need(marked > 100, "and the match can be seen");
    }
    QTest::keyClick(win, Qt::Key_Escape);

    // ---- moving through a message
    {
        auto *about = win->findChild<QQuickItem *>("about");
        open("Files for you"); // finding has moved the message that is open
        for (const char *m : {"Plain words", "Long page"}) {
            open(m);
            QTest::qWait(500);
            need(about->y() == 0, "a message starts at its top");
            QTest::keyClick(win, Qt::Key_Space);
            wait([&] { return about->y() < -300; }, qPrintable(QString("Space scrolls ") + m + ", and what is above it goes along"));
            QTest::qWait(500);
            QTest::keyClick(win, Qt::Key_Home);
            wait([&] { return about->y() == 0; }, "Home goes back up");
            QTest::keyClick(win, Qt::Key_End);
            wait([&] { return about->y() < -300; }, "End goes to the end");
        }
        shot("new-scrolled");
        open("Files for you");
        wait([&] { return about->y() == 0; }, "the next message starts at its top again");
        win->resize(820, 480);
        QTest::qWait(400);
        need(about->parentItem()->height() > 400, "a small window leaves the message its room");
        shot("new-small");
        win->resize(1240, 780);
        QTest::qWait(400);
    }

    // ---- plain mail: links and copying
    {
        open("Plain words");
        auto *words = bar->property("plain").value<QQuickItem *>();
        const auto spot = [&](const QString &what) {
            QString all;
            QRectF r;
            QMetaObject::invokeMethod(words, "getText", Q_RETURN_ARG(QString, all), Q_ARG(int, 0), Q_ARG(int, words->property("length").toInt()));
            need(all.contains(what), "the words are there");
            QMetaObject::invokeMethod(words, "positionToRectangle", Q_RETURN_ARG(QRectF, r), Q_ARG(int, int(all.indexOf(what)) + 1));
            return words->mapToScene(r.center()).toPoint();
        };
        desktop.opened.clear();
        QTest::mouseClick(win, Qt::LeftButton, {}, spot("example.org"));
        wait([&] { return desktop.opened == QStringList{"https://example.org/a_b"}; }, "an address in plain mail opens, without the bracket after it");
        auto *clip = QGuiApplication::clipboard();
        clip->setText("nothing");
        const auto from = spot("needle");
        QTest::mousePress(win, Qt::LeftButton, {}, from);
        for (int i = 1; i <= 5; ++i) QTest::mouseMove(win, from + QPoint(i * 12, 0), 10);
        QTest::mouseRelease(win, Qt::LeftButton, {}, from + QPoint(60, 0));
        QTest::keyClick(win, Qt::Key_C, Qt::ControlModifier);
        need(clip->text() != "nothing" && QString("A needle here, and see").contains(clip->text()), qPrintable("Ctrl+C copies plain mail: " + clip->text()));
        const auto before = subject();
        QTest::keyClick(win, Qt::Key_J);
        wait([&] { return subject() != before; }, "and J still goes on");
    }

    // ---- printing
    desktop.opened.clear();
    open("Files for you");
    QTest::keyClick(win, Qt::Key_P, Qt::ControlModifier);
    wait([&] { return launched().size() == 2; }, "Ctrl+P makes a page", 15000);
    QFile pdf(launched()[1]);
    need(pdf.open(QIODevice::ReadOnly) && pdf.read(4) == "%PDF", "which is a PDF");
    pdf.close();
    QFile::copy(pdf.fileName(), qEnvironmentVariable("LORIKEET_SHOTS") + "/new-print.pdf");
    pdf.remove();
    QTest::qWait(300);

    // ---- who sent it and where links go
    open("Your account is locked");
    need(named("cautionBar") && text("cautionBar").contains("failed"), "a forged sender is pointed out");
    need(!named("alwaysImages"), "and can't be trusted for good");
    desktop.opened.clear();
    auto *tools = win->findChild<QObject *>("mailTools");
    reader->setProperty("hovered", "https://evil.example/login");
    QTest::qWait(150);
    shot("new-false-link");
    need(named("linkStrip"), "the address of a link is shown");
    QMetaObject::invokeMethod(tools, "follow", Q_ARG(QVariant, QUrl("https://evil.example/login")));
    wait([&] { return caution->property("opened").toBool(); }, "a link that lies asks first");
    need(desktop.opened.isEmpty(), "and isn't opened yet");
    click(titled("Open evil.example"), "it can still be opened");
    need(desktop.opened == QStringList{"https://evil.example/login"}, "by choosing to");
    QMetaObject::invokeMethod(tools, "follow", Q_ARG(QVariant, QUrl("https://example.org/ok")));
    need(desktop.opened.size() == 2, "an honest link just opens");

    // ---- an invitation
    open("Invitation: Harbour walk");
    wait([&] { return named("inviteCard"); }, "the event is shown");
    need(text("inviteTime").contains("2027") && text("inviteTime").contains(" to "), qPrintable("with its time: " + text("inviteTime")));
    QTest::qWait(200);
    shot("new-invite");
    click(named("acceptInvite"), "it can be accepted");
    wait([&] { return text("inviteState") == "You said yes."; }, "and remembers the answer");
    QTest::keyClick(win, Qt::Key_Z);
    wait([&] { return text("inviteState").isEmpty(); }, "until it is undone");
    click(named("acceptInvite"), "and accepted again");
    wait([&] { return text("inviteState") == "You said yes."; }, "for good");

    // ---- pins and mutes
    open("Plain words");
    const int home = rowOf("Plain words");
    need(home > 0, "it isn't at the top yet");
    QTest::keyClick(win, Qt::Key_P, Qt::ShiftModifier);
    wait([&] { return rowOf("Plain words") == 0; }, "Shift+P pins it to the top");
    QTest::qWait(200);
    shot("new-pinned");
    QTest::keyClick(win, Qt::Key_P, Qt::ShiftModifier);
    wait([&] { return rowOf("Plain words") == home; }, "and again puts it back");
    QTest::qWait(300);
    open("Chatter");
    QTest::keyClick(win, Qt::Key_M, Qt::ShiftModifier);
    wait([&] { return rowOf("Chatter") < 0; }, "muting takes it out of the inbox");
    QTest::qWait(600);
    QTest::keyClick(win, Qt::Key_Z);
    wait([&] { return rowOf("Chatter") >= 0 && !mail.messages()->at(rowOf("Chatter"))["muted"].toBool(); }, "Z brings it back");

    // ---- dragging onto a folder
    {
        auto *list = win->findChild<QQuickItem *>("messageList");
        const auto row = [&](const QString &s) { return seek(list, [&](QQuickItem *i) { return i->property("text").toString() == s; }); };
        const auto folder = [&](const QString &n) { return seek(win->findChild<QQuickItem *>("folderList"), [&](QQuickItem *i) { return i->property("text").toString() == n; }); };
        open("Chatter");
        need(row("Chatter"), "a message"); need(folder("Receipts") && folder("Sent"), "and two folders");
        const auto drag = [&](const QString &to, const char *picture) {
            const auto a = centre(row("Chatter")), b = centre(folder(to));
            const auto top = list->property("contentY").toReal();
            QTest::mousePress(win, Qt::LeftButton, {}, a);
            for (int i = 1; i <= 10; ++i) QTest::mouseMove(win, a + (b - a) * i / 10, 20);
            QTest::qWait(150);
            if (picture) shot(picture);
            QTest::mouseRelease(win, Qt::LeftButton, {}, b);
            QTest::qWait(400);
            need(rowOf("Chatter") < 0 || list->property("contentY").toReal() == top, "dragging doesn't scroll the list");
        };
        drag("Sent", nullptr);
        need(rowOf("Chatter") >= 0, "Sent takes nothing");
        drag("Receipts", "new-drag");
        wait([&] { return rowOf("Chatter") < 0; }, "Receipts takes it");
        QTest::keyClick(win, Qt::Key_Z);
        wait([&] { return rowOf("Chatter") >= 0; }, "and Z undoes that too");
    }

    // ---- saved searches
    mail.search("from:lena");
    wait([&] { return mail.loaded() && named("saveSearch"); }, "a search can be saved");
    click(named("saveSearch"), "with a button");
    auto *box = named("folderNameField");
    need(box, "it asks for a name");
    box->setProperty("text", "From Lena");
    QTest::keyClick(win, Qt::Key_Return);
    wait([&] { return mail.settings()["searches"].toArray().size() == 1; }, "and is kept");
    mail.showFolder(-1);
    win->findChild<QObject *>("folderMenu");
    QTest::qWait(400);
    auto *saved = seek(win->findChild<QQuickItem *>("folderList"), [&](QQuickItem *i) { return i->property("text").toString() == "From Lena"; });
    click(saved, "it is in the list on the left");
    wait([&] { return mail.query() == "from:lena"; }, "and searches again");
    shot("new-search");
    QTest::qWait(200);
    QMetaObject::invokeMethod(win, "goTo", Q_ARG(QVariant, -1));
    wait([&] { return mail.query().isEmpty() && mail.loaded(); }, "back to the inbox");

    // ---- pictures from one sender
    open("Shop news");
    need(!reader->property("imagesShown").toBool(), "images wait");
    click(named("alwaysImages"), "a sender can be trusted");
    wait([&] { return reader->property("imagesShown").toBool() && mail.settings()["imagesFrom"].toArray().size() == 1; }, "and is remembered");
    open("Files for you");
    open("Shop news");
    need(reader->property("imagesShown").toBool(), "the next time too");

    // ---- rules
    auto *settings = win->findChild<QObject *>("settings");
    QMetaObject::invokeMethod(settings, "show", Q_ARG(QVariant, "rules"), Q_ARG(QVariant, QVariant()));
    QTest::qWait(500);
    click(named("addRule"), "a rule can be added");
    named("ruleText")->forceActiveFocus();
    type("shop");
    auto *pick = named("ruleFolder");
    need(pick, "it asks for a folder");
    const auto places = pick->property("model").toList();
    int at = -1;
    for (int i = 0; i < places.size(); ++i) if (places[i].toString() == "Receipts") at = i;
    need(at >= 0, "Receipts is offered");
    QMetaObject::invokeMethod(pick, "activated", Q_ARG(int, at));
    wait([&] { const auto r = mail.settings()["rules"].toArray(); return r.size() == 1 && r[0].toObject()["folder"] == "Receipts" && r[0].toObject()["text"] == "shop"; }, "the rule is kept");
    QTest::qWait(300);
    shot("new-rules");
    click(named("runRules"), "it can run at once");
    wait([&] { return text("ruleResult").startsWith("1 "); }, "and sorts what is there");
    QMetaObject::invokeMethod(settings, "show", Q_ARG(QVariant, "accounts"), Q_ARG(QVariant, QVariant()));
    QTest::qWait(400);
    QMetaObject::invokeMethod(named("addAlias"), "click");
    QTest::qWait(300);
    auto *alias = named("aliasAddr");
    need(alias, "an address can be added");
    alias->forceActiveFocus();
    type("shop@test.local");
    shot("new-alias");
    QMetaObject::invokeMethod(settings, "close");
    wait([&] { return !mail.settings()["aliases"].toObject().isEmpty(); }, "and is kept");
    need(QTest::qWaitFor([&] { return rowOf("Shop news") < 0; }, 3000), "the sorted message left the inbox");
    QTest::qWait(600);
    QTest::keyClick(win, Qt::Key_C);
    QQuickWindow *w = nullptr;
    wait([&] { for (auto *x : QGuiApplication::allWindows()) if (x->objectName() == "compose" && x->isVisible()) w = qobject_cast<QQuickWindow *>(x); return w; }, "C opens a new message");
    auto *from = w->findChild<QObject *>("fromPick");
    need(from && from->property("count").toInt() == 2, "with both addresses under From");
    from->setProperty("currentIndex", 1);
    w->findChild<QObject *>("subject")->setProperty("text", "Half done");
    QMetaObject::invokeMethod(w, "close");
    wait([&] { return mail.counts()["outbox"].toInt() == 1; }, "it is kept as a draft");

    // ---- languages
    const auto all = mail.languages();
    for (const auto &l : all) {
        const auto id = l.toObject()["id"].toString();
        if (id == "en") continue;
        mail.setLanguage(id);
        wait([&] { return !titled("New message"); }, qPrintable("the window changes to " + id));
        QTest::qWait(300);
        shot(qPrintable("new-language-" + id));
        QMetaObject::invokeMethod(settings, "show", Q_ARG(QVariant, "notifications"), Q_ARG(QVariant, QVariant()));
        QTest::qWait(500);
        shot(qPrintable("new-language-settings-" + id));
        QMetaObject::invokeMethod(settings, "close");
        QTest::qWait(300);
    }
    if (all.size() > 1) {
        need(!mail.settings()["words"].toObject().isEmpty(), "notifications are translated too");
        mail.setLanguage("en");
        wait([&] { return titled("New message"); }, "and back to English");
    }
    printf("files, finding, printing, warnings, invitations, pins, mutes, dragging, searches, rules and %d languages\n", int(all.size()));
    fflush(stdout);
    _exit(0);
}
