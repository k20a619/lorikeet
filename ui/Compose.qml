import QtCore
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import Lorikeet

QQC2.ApplicationWindow {
    id: root
    objectName: "compose"
    width: size.width
    height: size.height
    minimumWidth: 480
    minimumHeight: 400
    visible: true
    title: subject.text || (forward ? qsTr("Forward") : base.quote ? qsTr("Reply") : qsTr("New message"))
    color: Kirigami.Theme.backgroundColor

    property double draftId: -1
    property var base: ({})
    property var files: []
    property var kept: [] // attachments the engine has a copy of
    readonly property bool forward: /^-+ Forwarded/.test(base.quote ?? "")
    readonly property double limit: 18 * 1024 * 1024 // the engine refuses more
    property double weight: 0
    function weigh() { weight = files.concat(editor.pictures()).reduce((n, f) => n + Mail.fileInfo(f).bytes, 0) }
    onFilesChanged: Qt.callLater(weigh)
    property bool wrote: false // anything changed since it was opened
    property bool unsaved: false
    property var next: null // waits for a save to finish
    property var everyone: null // the other set of recipients for a reply
    property string quote: ""
    property bool changed: false
    property bool leaving: false
    property bool saving: false
    property bool rewriting: false
    property double savedAt: 0
    property string error: ""
    property string signed: "" // the signature now at the end
    signal sendQueued(double draft, double due)
    signal discarded(double draft)
    signal stored(double draft)
    signal finished()

    readonly property bool roomy: width >= 700
    readonly property int edge: Kirigami.Units.gridUnit
    readonly property var accounts: Mail.accounts
    // Everything a message can come from: each account, followed by its extra addresses.
    readonly property var senders: accounts.reduce((all, a) => all.concat([{account: a.id, addr: a.email, name: a.name, from: ""}],
        (Mail.settings.aliases?.[a.id] ?? []).filter(x => x.addr).map(x => ({account: a.id, addr: x.addr, name: x.name || a.name, from: x.addr}))), [])
    readonly property var chosenSender: senders[from.currentIndex] ?? null
    // While it's open here, its copy on the server waits for a pause, and isn't cleaned up.
    onDraftIdChanged: if (draftId >= 0) Mail.call("draft_open", {draftId: draftId, open: true})
    Component.onCompleted: if (draftId >= 0) Mail.call("draft_open", {draftId: draftId, open: true})
    function signature(id) { return Mail.settings.signatures?.[id] ?? "" }

    Settings {
        id: size
        location: StandardPaths.writableLocation(StandardPaths.StateLocation) + "/window.ini"
        category: "compose"
        property int width: 820
        property int height: 680
    }

    // For a reply, "source" is the message being answered and "mode" is reply or all.
    function load(draft, source, mode) {
        base = draft
        const account = draft.account || Mail.settings.defaultAccount
        const exact = senders.findIndex(s => s.account === account && s.from.toLowerCase() === (draft.from ?? "").toLowerCase())
        from.currentIndex = Math.max(0, exact >= 0 ? exact : senders.findIndex(s => s.account === account))
        to.fill(draft.to ?? "")
        cc.fill(draft.cc ?? "")
        bcc.fill(draft.bcc ?? "")
        ccRow.shown = !!draft.cc
        bccRow.shown = !!draft.bcc
        subject.text = draft.subject ?? ""
        files = draft.files ?? []
        kept = files
        quote = draft.quote ?? ""
        remind.days = draft.remindDays ?? 0
        const sig = signature(chosenSender?.account)
        // A draft that was saved before already has its signature.
        const old = draftId >= 0 && (draft.html || draft.body)
        signed = sig
        editor.load(draft.html ?? "", (draft.body ?? "") + (!old && sig ? "\n\n" + sig : ""))
        body.cursorPosition = 0
        changed = false
        wrote = false
        Qt.callLater(drawQuotes)
        if (source && (mode === "reply" || mode === "all")) {
            const other = mode === "all" ? "reply" : "all"
            Mail.call("reply", {message: source, mode: other}, (r, e) => {
                if (!e && (r.draft.to !== (draft.to ?? "") || r.draft.cc !== (draft.cc ?? ""))) everyone = {all: other === "all", to: r.draft.to, cc: r.draft.cc}
            })
        }
        if (to.text) body.forceActiveFocus(); else to.forceActiveFocus()
    }
    function draft() {
        return Object.assign({}, base, {account: chosenSender?.account ?? 0, from: chosenSender?.from ?? "", to: to.text, cc: cc.text, bcc: bcc.text,
            subject: subject.text, body: editor.text(), html: editor.html(), quote: quote, files: files, remindDays: remind.days})
    }
    function switchReply() {
        const was = {all: !everyone.all, to: to.text, cc: cc.text}
        const now = everyone
        to.fill(now.to); cc.fill(now.cc); ccRow.shown = !!now.cc
        everyone = was
        touch()
        note.say(now.all ? qsTr("Replying to everyone") : qsTr("Replying to the sender only"), () => switchReply())
    }
    readonly property bool blank: !to.text && !cc.text && !bcc.text && !subject.text && files.length === 0
    function empty() { return blank && editor.text().trim() === signedText() }
    function signedText() { return signed.replace(/\*/g, "").trim() }
    function touch() { changed = true; wrote = true; autosave.restart() }
    function save(then) {
        if (saving) { if (then) next = then; else autosave.restart(); return }
        saving = true
        changed = false
        const sent = files
        Mail.call("save_draft", {draft: draft(), draftId: draftId >= 0 ? draftId : null}, (r, e) => {
            saving = false
            const waiting = next
            next = null
            if (e) {
                changed = true
                const fresh = files.filter(f => !kept.includes(f))
                if (Mail.connected && fresh.length > 0) { // a file it can't take
                    error = e
                    files = kept
                    autosave.restart()
                } else {
                    unsaved = true
                    if (leaving) error = qsTr("This message couldn't be saved, so it's still open. %1").arg(e)
                    retry.restart()
                }
                leaving = false
                return
            }
            if (unsaved) { unsaved = false; error = "" }
            draftId = r.draftId
            savedAt = Date.now() / 1000
            if (files === sent) { kept = r.files; files = r.files }
            if (waiting) { if (changed) save(waiting); else waiting() }
            if (then) then()
        })
    }
    function send(at) {
        if (leaving || rewriting || reviewing) return
        if (!to.check(cc.text || bcc.text ? "" : qsTr("Add at least one person.")) || !cc.check() || !bcc.check()) return
        if (weight > limit) { error = qsTr("There are %1 of files and pictures. Remove some to get under %2, which most mail servers accept.").arg(Mail.size(weight)).arg(Mail.size(limit)); return }
        if (saving) { next = () => send(at); return }
        if (!missing.asked) {
            const text = editor.text().trim(), own = text === signedText() ? "" : text
            const odd = []
            if (!subject.text.trim()) odd.push(qsTr("It has no subject."))
            if (!own && files.length === 0 && !forward) odd.push(qsTr("Nothing is written in it."))
            if (/attach|anhang|anhäng|angehängt|pièces? jointes?|ci-joint|adjunt/i.test(own) && files.length === 0) odd.push(qsTr("It mentions an attachment, but nothing is attached."))
            if (odd.length > 0) { missing.asked = true; missing.at = at ?? 0; missing.why = odd.join("\n"); missing.open(); return }
        }
        autosave.stop()
        leaving = true
        error = ""
        Mail.call("send", {draft: draft(), draftId: draftId >= 0 ? draftId : null, sendAt: at || null}, (r, e) => {
            if (e) { leaving = false; error = e; return }
            root.sendQueued(r.draftId, r.due)
            root.close()
        })
    }
    // Here and not in the card, because the card is gone as soon as the list changes.
    function detach(path) {
        const was = files
        files = was.filter(f => f !== path)
        touch()
        note.say(qsTr("%1 removed").arg(Mail.fileName(path)), () => { files = was; touch() })
    }
    function attach(paths) {
        const fresh = paths.filter(f => f !== "" && !files.includes(f))
        if (fresh.length === 0) return
        files = files.concat(fresh)
        changed = true
        save()
    }
    // Pictures go into the text, once the draft has its own copy.
    function addPicture(path) {
        const put = () => Mail.call("keep_picture", {draftId: draftId, path: path}, (r, e) => {
            if (e) { error = e; return }
            editor.insertPicture(r.path)
            body.forceActiveFocus()
        })
        if (draftId >= 0) put(); else save(put)
    }
    // Saved first, so it can always be brought back.
    property bool pressed: false
    function discard() {
        if (leaving && !unsaved) return
        autosave.stop(); retry.stop()
        const gone = () => { leaving = true; if (draftId >= 0) root.discarded(draftId); root.close() }
        if (empty() || !changed && !saving || unsaved && pressed) { gone(); return }
        pressed = true
        leaving = true
        save(gone)
    }
    property var bars: []
    function drawQuotes() {
        bars = editor.quotes().map(q => { const a = body.positionToRectangle(q[0]), b = body.positionToRectangle(q[1]); return {y: a.y, h: b.y + b.height - a.y} })
    }
    function format(what) { body.forceActiveFocus(); editor.toggle(what) }

    // ---- local AI: suggests, and changes nothing until it's accepted
    property bool reviewing: false
    property var asked: ({}) // the part being rewritten
    property int turn: 0
    function rewrite(how) {
        if (rewriting || reviewing) return
        asked = editor.forRewrite(signed)
        const mine = ++turn
        rewriting = true
        error = ""
        Mail.call("rewrite", {how: how, text: asked.text}, (r, e) => {
            if (mine !== turn) return // stopped
            rewriting = false
            if (e) { error = e; return }
            suggestion = r.text
            if (r.text === asked.text) { note.say(qsTr("Nothing to change")); return }
            reviewing = true
            yours.show(asked.text)
            theirs.show(r.text)
            useIt.forceActiveFocus(Qt.TabFocusReason)
            useIt.Accessible.announce(qsTr("Suggestion ready"))
        })
    }
    property string suggestion: ""
    // Anything the suggestion leaves out that a quick read might miss.
    function lost() {
        const count = (t, re) => new Set(t.match(re) ?? []).size
        const out = []
        if (count(suggestion, /\(link\d+\)/g) < count(asked.text ?? "", /\(link\d+\)/g)) out.push(qsTr("a link"))
        if (count(suggestion, /\(picture\d+\)/g) < count(asked.text ?? "", /\(picture\d+\)/g)) out.push(qsTr("a picture"))
        if ([/\*\*/, /(^|[^*])\*[^*]/, /__/, /~~/, /^\s*(-|\d+\.) /m, /^> /m, /^### /m].some(re => re.test(asked.text ?? "") && !re.test(suggestion))) out.push(qsTr("some formatting"))
        return out.length ? qsTr("The new version leaves out %1.").arg(out.join(qsTr(" and "))) : ""
    }
    function stopRewrite() { ++turn; rewriting = false; note.say(qsTr("Stopped")) ; body.forceActiveFocus() }
    function answer(use) {
        reviewing = false
        if (use) { editor.useMarked(suggestion, asked); note.say(qsTr("Changed. Ctrl+Z brings yours back.")) }
        body.forceActiveFocus()
    }
    onClosing: event => {
        if (!leaving && changed && !empty()) {
            event.accepted = false
            leaving = true
            save(() => { root.stored(draftId); wrote = false; root.close() })
            return
        }
        if (!leaving && wrote && draftId >= 0) root.stored(draftId)
        if (visibility === Window.Windowed) { size.width = width; size.height = height }
        if (draftId >= 0) Mail.call("draft_open", {draftId: draftId, open: false})
        root.finished()
        root.destroy(200)
    }

    Editor {
        id: editor
        objectName: "editor"
        document: body.textDocument
        cursor: body.cursorPosition
        selectionStart: body.selectionStart
        selectionEnd: body.selectionEnd
        linkColor: Kirigami.Theme.linkColor
        onEdited: { root.touch(); Qt.callLater(root.weigh); Qt.callLater(root.drawQuotes) }
    }
    Timer { id: autosave; interval: 1500; onTriggered: if (root.changed && !root.leaving) root.save() }
    Timer { id: retry; interval: 5000; onTriggered: if (root.changed && !root.leaving) root.save() }
    Connections { target: Mail; function onConnectedChanged() { if (Mail.connected && root.unsaved) retry.triggered() } }
    Shortcut { sequences: ["Ctrl+Return", "Ctrl+Enter"]; onActivated: root.send() }
    Shortcut { sequence: "Esc"; onActivated: { if (root.rewriting) root.stopRewrite(); else if (root.reviewing) root.answer(false); else root.close() } }
    Shortcut { sequence: "Ctrl+Shift+C"; onActivated: { ccRow.shown = true; cc.forceActiveFocus() } }
    Shortcut { sequence: "Ctrl+Shift+B"; onActivated: { bccRow.shown = true; bcc.forceActiveFocus() } }
    Shortcut { sequence: "Ctrl+B"; onActivated: root.format("bold") }
    Shortcut { sequence: "Ctrl+I"; onActivated: root.format("italic") }
    Shortcut { sequence: "Ctrl+U"; onActivated: root.format("underline") }
    Shortcut { sequence: "Ctrl+Shift+X"; onActivated: root.format("strike") }
    Shortcut { sequences: ["Ctrl+Shift+7", "Ctrl+&"]; onActivated: root.format("numbers") }
    Shortcut { sequences: ["Ctrl+Shift+8", "Ctrl+*"]; onActivated: root.format("bullets") }
    Shortcut { sequences: ["Ctrl+Shift+9", "Ctrl+("]; onActivated: root.format("quote") }
    Shortcut { sequence: "Ctrl+K"; onActivated: linkBox.start() }
    Shortcut { sequence: "Ctrl+Shift+A"; onActivated: picker.open() }

    component Tool: QQC2.ToolButton {
        id: tool
        property string tip: text
        display: QQC2.AbstractButton.IconOnly
        focusPolicy: Qt.TabFocus // by keyboard only, so a click keeps the selection in the message
        Accessible.checkable: checked
        Accessible.checked: checked
        // The style only shows buttons that switch themselves as pressed. These follow the text.
        Rectangle {
            anchors { fill: parent; margins: 1 }
            visible: tool.checked
            radius: 4
            color: Qt.alpha(Kirigami.Theme.highlightColor, 0.3)
            border.color: Kirigami.Theme.highlightColor
        }
        QQC2.ToolTip.visible: hovered
        QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
        QQC2.ToolTip.text: tip
    }
    component FormatTool: Tool {
        property string what
        checked: editor.active.includes(what)
        onClicked: root.format(what)
    }
    component UpMenu: QQC2.Menu { y: -height - 6 } // clear of its button, so a second click can't choose something
    component Line: Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(Kirigami.Theme.textColor, 0.15) }
    component Field: RowLayout {
        id: field
        property string label
        property bool shown: true
        visible: shown
        Layout.fillWidth: true
        Layout.leftMargin: root.edge
        Layout.rightMargin: Kirigami.Units.largeSpacing
        Layout.topMargin: 5
        Layout.bottomMargin: 5
        spacing: Kirigami.Units.largeSpacing
        QQC2.Label {
            text: field.label
            opacity: 0.7
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 3)
            Layout.preferredHeight: Math.round(Kirigami.Units.gridUnit * 1.5)
            verticalAlignment: Text.AlignVCenter
            Accessible.ignored: true
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        Field {
            label: qsTr("From")
            shown: root.senders.length > 1
            QQC2.ComboBox {
                id: from
                Layout.fillWidth: true
                flat: true
                Accessible.name: qsTr("From")
                objectName: "fromPick"
                model: root.senders.map(s => s.name ? s.name + " <" + s.addr + ">" : s.addr)
                onActivated: {
                    const next = root.signature(root.chosenSender?.account)
                    editor.swapEnd(root.signed, next)
                    root.signed = next
                    root.touch()
                }
            }
        }
        Line { visible: root.senders.length > 1 }
        Field {
            label: qsTr("To")
            AddressField { id: to; objectName: "to"; label: qsTr("To"); Layout.fillWidth: true; onEdited: root.touch() }
            Tool { objectName: "replySwitch"; visible: !!root.everyone; display: QQC2.AbstractButton.TextOnly; text: root.everyone?.all ? qsTr("Reply to all") : qsTr("Only the sender"); tip: root.everyone?.all ? qsTr("Include everyone from the message") : qsTr("Leave the others out"); Layout.alignment: Qt.AlignTop; onClicked: root.switchReply() }
            Tool { objectName: "ccButton"; visible: !ccRow.shown; display: QQC2.AbstractButton.TextOnly; text: qsTr("Cc"); tip: qsTr("Send a copy to someone (Ctrl+Shift+C)"); Layout.alignment: Qt.AlignTop; onClicked: { ccRow.shown = true; cc.forceActiveFocus() } }
            Tool { visible: !bccRow.shown; display: QQC2.AbstractButton.TextOnly; text: qsTr("Bcc"); tip: qsTr("Send a copy the others can't see (Ctrl+Shift+B)"); Layout.alignment: Qt.AlignTop; onClicked: { bccRow.shown = true; bcc.forceActiveFocus() } }
        }
        Line {}
        Field { id: ccRow; label: qsTr("Cc"); shown: false; AddressField { id: cc; objectName: "cc"; label: qsTr("Cc"); Layout.fillWidth: true; onEdited: root.touch() } }
        Line { visible: ccRow.shown }
        Field { id: bccRow; label: qsTr("Bcc"); shown: false; AddressField { id: bcc; label: qsTr("Bcc"); Layout.fillWidth: true; onEdited: root.touch() } }
        Line { visible: bccRow.shown }
        Field {
            label: qsTr("Subject")
            QQC2.TextField {
                id: subject
                objectName: "subject"
                Layout.fillWidth: true
                leftPadding: 0
                font.bold: text !== ""
                background: Item { implicitHeight: Math.round(Kirigami.Units.gridUnit * 1.5) }
                Accessible.name: qsTr("Subject")
                onTextChanged: root.touch()
                Keys.onReturnPressed: body.forceActiveFocus()
                Keys.onTabPressed: body.forceActiveFocus(Qt.TabFocusReason)
            }
        }
        Line {}

        // ---- formatting
        Flow {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.largeSpacing
            Layout.rightMargin: Kirigami.Units.largeSpacing
            Layout.topMargin: 3
            Layout.bottomMargin: 3
            spacing: 2
            enabled: !root.rewriting && !root.reviewing
            // One stop for Tab; the arrow keys move along it.
            Keys.onPressed: event => {
                const step = event.key === Qt.Key_Right ? 1 : event.key === Qt.Key_Left ? -1 : 0
                if (!step) return
                const all = Array.from(children).filter(c => c.tip !== undefined)
                all[(all.findIndex(c => c.activeFocus) + step + all.length) % all.length].forceActiveFocus(Qt.TabFocusReason)
                event.accepted = true
            }
            id: strip
            objectName: "strip"
            component Gap: Item { width: 9; height: Kirigami.Units.gridUnit * 1.6; Rectangle { anchors.centerIn: parent; width: 1; height: parent.height * 0.6; color: Qt.alpha(Kirigami.Theme.textColor, 0.2) } }
            FormatTool { id: firstTool; what: "bold"; icon.name: "format-text-bold"; text: qsTr("Bold"); tip: qsTr("Bold (Ctrl+B)") }
            FormatTool { what: "italic"; focusPolicy: Qt.NoFocus; icon.name: "format-text-italic"; text: qsTr("Italic"); tip: qsTr("Italic (Ctrl+I)") }
            FormatTool { what: "underline"; focusPolicy: Qt.NoFocus; icon.name: "format-text-underline"; text: qsTr("Underline"); tip: qsTr("Underline (Ctrl+U)") }
            FormatTool { what: "strike"; focusPolicy: Qt.NoFocus; icon.name: "format-text-strikethrough"; text: qsTr("Strikethrough"); tip: qsTr("Strikethrough (Ctrl+Shift+X)") }
            Gap {}
            FormatTool { what: "heading"; focusPolicy: Qt.NoFocus; display: QQC2.AbstractButton.TextOnly; text: qsTr("Heading"); tip: qsTr("Make this line a heading") }
            FormatTool { what: "bullets"; focusPolicy: Qt.NoFocus; icon.name: "format-list-unordered"; text: qsTr("Bulleted list"); tip: qsTr("Bulleted list (Ctrl+Shift+8, or type - and a space)") }
            FormatTool { what: "numbers"; focusPolicy: Qt.NoFocus; icon.name: "format-list-ordered"; text: qsTr("Numbered list"); tip: qsTr("Numbered list (Ctrl+Shift+7, or type 1. and a space)") }
            FormatTool { what: "quote"; focusPolicy: Qt.NoFocus; icon.name: "format-text-blockquote"; text: qsTr("Quote"); tip: qsTr("Quote (Ctrl+Shift+9)") }
            Gap {}
            Tool { icon.name: "insert-image"; focusPolicy: Qt.NoFocus; text: qsTr("Picture"); tip: qsTr("Put a picture in the text. You can also paste one."); onClicked: picturePicker.open() }
            Tool { focusPolicy: Qt.NoFocus; icon.name: "insert-link"; text: qsTr("Link"); tip: qsTr("Link (Ctrl+K)"); checked: editor.link !== ""; onClicked: linkBox.start() }
            Tool { focusPolicy: Qt.NoFocus; icon.name: "draw-eraser"; text: qsTr("Remove formatting"); onClicked: { body.forceActiveFocus(); editor.clearFormat() } }
        }
        Line {}

        // ---- the message
        Item {
        id: page
        Layout.fillWidth: true
        Layout.fillHeight: true
        QQC2.ScrollView {
            anchors.fill: parent
            visible: !root.reviewing
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff
            QQC2.TextArea {
                id: body
                objectName: "body"
                enabled: !root.rewriting
                opacity: root.rewriting ? 0.5 : 1
                wrapMode: TextEdit.Wrap
                textFormat: TextEdit.RichText
                Kirigami.SpellCheck.enabled: true
                onContentHeightChanged: Qt.callLater(root.drawQuotes)
                onWidthChanged: Qt.callLater(root.drawQuotes)
                Repeater {
                    model: root.bars
                    Rectangle { required property var modelData; x: body.leftPadding + 5; y: modelData.y; width: 3; height: modelData.h; radius: 1.5; color: Qt.alpha(Kirigami.Theme.textColor, 0.4) }
                }
                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.1
                leftPadding: root.edge
                topPadding: Kirigami.Units.gridUnit * 0.8
                bottomPadding: Kirigami.Units.gridUnit
                // Long lines are hard to read, so a wide window keeps them to about 80 letters.
                rightPadding: Math.max(root.edge, width - root.edge - letters.advanceWidth * 80)
                TextMetrics { id: letters; font: body.font; text: "n" }
                placeholderText: qsTr("Write your message")
                background: Rectangle { Kirigami.Theme.colorSet: Kirigami.Theme.View; Kirigami.Theme.inherit: false; color: Kirigami.Theme.backgroundColor }
                Accessible.name: qsTr("Message")
                Keys.onPressed: event => {
                    const shift = event.modifiers & Qt.ShiftModifier
                    const plain = !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))
                    if (event.matches(StandardKey.Paste) || (event.key === Qt.Key_V && event.modifiers === (Qt.ControlModifier | Qt.ShiftModifier))) {
                        const files = editor.paste(!!shift && event.key === Qt.Key_V)
                        if (files.length === 1 && /\/Pasted picture[^/]*\.png$/.test(files[0])) root.addPicture(files[0]); else root.attach(files)
                        event.accepted = true
                    } else if (event.modifiers === Qt.ControlModifier && [Qt.Key_B, Qt.Key_I, Qt.Key_U].includes(event.key)) {
                        // Some Qt versions keep these for the text box, so the window's shortcuts never see them.
                        root.format(({[Qt.Key_B]: "bold", [Qt.Key_I]: "italic", [Qt.Key_U]: "underline"})[event.key])
                        event.accepted = true
                    } else if (!plain) return
                    else if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && !shift) event.accepted = editor.enter()
                    else if (event.key === Qt.Key_Backspace) event.accepted = editor.backspace()
                    else if (event.key === Qt.Key_Tab) { if (!editor.tab(false)) body.nextItemInFocusChain(true).forceActiveFocus(Qt.TabFocusReason); event.accepted = true }
                    else if (event.key === Qt.Key_Backtab) { if (!editor.tab(true)) firstTool.forceActiveFocus(Qt.BacktabFocusReason); event.accepted = true }
                    else if (event.key === Qt.Key_Space && !shift) event.accepted = editor.space()
                }
                // Typing ;name and a space inserts the template called "name".
                onCursorPositionChanged: {
                    const end = cursorPosition
                    const m = getText(Math.max(0, end - 40), end).match(/(^|\s);(\S+)\s$/)
                    const t = m && (Mail.settings.templates ?? []).find(t => t.text && t.name.toLowerCase() === m[2].toLowerCase())
                    if (t) Qt.callLater(() => editor.insertAt(end - m[2].length - 2, end, t.text))
                }
            }
        }
        // Yours and the suggestion together, so nothing changes unseen.
        component Version: ColumnLayout {
            id: version
            property string heading
            function show(text) { shownEditor.loadMarked(text, root.asked) }
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.preferredWidth: 1
            Layout.preferredHeight: 1
            QQC2.Label { text: version.heading; font.bold: true }
            QQC2.ScrollView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                QQC2.TextArea { id: shownText; readOnly: true; textFormat: TextEdit.RichText; wrapMode: TextEdit.Wrap; Accessible.name: version.heading }
            }
            Editor { id: shownEditor; document: shownText.textDocument; linkColor: Kirigami.Theme.linkColor }
        }
        ColumnLayout {
            anchors { fill: parent; margins: root.edge }
            visible: root.reviewing
            spacing: Kirigami.Units.largeSpacing
            GridLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                columns: root.roomy ? 2 : 1
                columnSpacing: Kirigami.Units.largeSpacing
                Version { id: yours; heading: qsTr("Yours") }
                Version { id: theirs; objectName: "theirs"; heading: qsTr("Suggested by local AI") }
            }
            RowLayout {
                visible: warn.text !== ""
                Kirigami.Icon { source: "data-warning"; implicitWidth: 16; implicitHeight: 16 }
                QQC2.Label { id: warn; objectName: "lost"; Layout.fillWidth: true; wrapMode: Text.Wrap; text: root.reviewing ? root.lost() : "" }
            }
            RowLayout {
                QQC2.Button { id: useIt; objectName: "useIt"; icon.name: "dialog-ok-apply"; text: qsTr("Use it"); Keys.onReturnPressed: clicked(); onClicked: root.answer(true) }
                QQC2.Button { text: qsTr("Keep mine"); Keys.onReturnPressed: clicked(); onClicked: root.answer(false) }
                QQC2.Label { Layout.fillWidth: true; elide: Text.ElideRight; opacity: 0.8; text: qsTr("Written on this PC. It can be wrong.") }
            }
        }
        // A short note at the foot of the message, never over an error, with an undo when there is one.
        Rectangle {
            id: note
            property var undo: null
            function say(text, back) { noteText.text = text; undo = back ?? null; visible = true; noteTimer.restart(); noteText.Accessible.announce(text) }
            visible: false
            anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.bottom; bottomMargin: Kirigami.Units.largeSpacing }
            z: 5
            width: Math.min(root.width - 24, noteRow.implicitWidth + 24)
            height: noteRow.implicitHeight + 14
            radius: 5
            color: Kirigami.Theme.alternateBackgroundColor
            border.color: Qt.alpha(Kirigami.Theme.textColor, 0.25)
            Timer { id: noteTimer; interval: note.undo ? 8000 : 4000; onTriggered: note.visible = false }
            RowLayout {
                id: noteRow
                anchors { fill: parent; leftMargin: 12; rightMargin: 12 }
                QQC2.Label { id: noteText; Layout.fillWidth: true; elide: Text.ElideRight }
                QQC2.ToolButton { visible: !!note.undo; text: qsTr("Undo"); onClicked: { note.undo(); note.visible = false } }
            }
        }
        }

        // ---- the earlier message, out of the way until it's wanted
        Line { visible: root.quote !== "" }
        ColumnLayout {
            visible: root.quote !== ""
            Layout.fillWidth: true
            spacing: 0
            RowLayout {
                Layout.leftMargin: Kirigami.Units.largeSpacing
                Layout.rightMargin: Kirigami.Units.largeSpacing
                QQC2.ToolButton {
                    id: earlier
                    objectName: "earlier"
                    checkable: true
                    icon.name: checked ? "arrow-down" : "arrow-right"
                    text: root.forward ? qsTr("Forwarded message") : qsTr("Earlier message")
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                    QQC2.ToolTip.text: qsTr("Sent below what you write")
                }
                Item { Layout.fillWidth: true }
                Tool { display: QQC2.AbstractButton.TextOnly; text: root.forward ? qsTr("Edit it") : qsTr("Reply between lines"); tip: root.forward ? qsTr("Moves it into your message, so you can change it") : qsTr("Moves it into your message, so you can answer part by part"); onClicked: { editor.addQuote(root.quote); root.quote = ""; body.forceActiveFocus() } }
                Tool { icon.name: "window-close"; text: root.forward ? qsTr("Leave out the forwarded message") : qsTr("Leave out the earlier message"); onClicked: { const q = root.quote; root.quote = ""; root.touch(); note.say(root.forward ? qsTr("The forwarded message is left out") : qsTr("The earlier message is left out"), () => { root.quote = q; root.touch() }) } }
            }
            QQC2.ScrollView {
                visible: earlier.checked
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(root.height * 0.3, was.implicitHeight)
                QQC2.TextArea {
                    id: was
                    readOnly: true
                    textFormat: TextEdit.PlainText
                    wrapMode: TextEdit.Wrap
                    text: root.quote
                    leftPadding: root.edge
                    opacity: 0.8
                    background: null
                    Accessible.name: qsTr("Earlier message")
                }
            }
        }

        // ---- attachments
        Line { visible: root.files.length > 0 || heavy.visible }
        RowLayout {
            id: heavy
            objectName: "heavy"
            readonly property bool over: root.weight > root.limit
            visible: over || root.files.length > 1
            Layout.leftMargin: root.edge
            Layout.topMargin: Kirigami.Units.largeSpacing
            Kirigami.Icon { visible: heavy.over; source: "data-warning"; implicitWidth: 16; implicitHeight: 16 }
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: heavy.over ? 1 : 0.8
                text: heavy.over ? qsTr("%1 altogether. Most mail servers refuse more than %2.").arg(Mail.size(root.weight)).arg(Mail.size(root.limit)) : qsTr("%1 files, %2").arg(root.files.length).arg(Mail.size(root.weight))
            }
        }
        QQC2.ScrollView {
            visible: root.files.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(shelf.implicitHeight, Kirigami.Units.gridUnit * 7)
            contentWidth: availableWidth
            Flow {
                id: shelf
                width: parent.width
                padding: Kirigami.Units.largeSpacing
                spacing: Kirigami.Units.largeSpacing
                Repeater {
                    model: root.files
                    Rectangle {
                        id: card
                        required property var modelData
                        readonly property var info: Mail.fileInfo(modelData)
                        width: Kirigami.Units.gridUnit * 13
                        height: Kirigami.Units.gridUnit * 2.6
                        radius: 5
                        color: Qt.alpha(Kirigami.Theme.textColor, cardHover.hovered ? 0.12 : 0.07)
                        HoverHandler { id: cardHover }
                        TapHandler { onDoubleTapped: Qt.openUrlExternally("file://" + encodeURI(card.modelData)) }
                        QQC2.ToolTip.visible: cardHover.hovered
                        QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                        QQC2.ToolTip.text: qsTr("%1. Double-click to open.").arg(info.name)
                        RowLayout {
                            anchors { fill: parent; margins: 5 }
                            spacing: Kirigami.Units.smallSpacing * 1.5
                            Item {
                                Layout.preferredWidth: height
                                Layout.fillHeight: true
                                Kirigami.Icon { anchors.fill: parent; anchors.margins: 2; visible: thumb.status !== Image.Ready; source: card.info.icon; fallback: "text-x-generic" }
                                Image { id: thumb; anchors.fill: parent; source: card.info.picture; sourceSize: Qt.size(96, 96); fillMode: Image.PreserveAspectCrop; clip: true; asynchronous: true }
                            }
                            ColumnLayout {
                                spacing: 0
                                QQC2.Label { Layout.fillWidth: true; text: card.info.name; textFormat: Text.PlainText; elide: Text.ElideMiddle }
                                QQC2.Label { Layout.fillWidth: true; text: Mail.size(card.info.bytes); font: Kirigami.Theme.smallFont; opacity: 0.75 }
                            }
                            Tool {
                                icon.name: "window-close"
                                text: qsTr("Remove")
                                Accessible.name: qsTr("Remove %1").arg(card.info.name)
                                onClicked: root.detach(card.modelData)
                            }
                        }
                    }
                }
            }
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            type: Kirigami.MessageType.Error
            visible: root.error !== ""
            text: root.error.replace(/&/g, "&amp;").replace(/</g, "&lt;")
            showCloseButton: true
            onVisibleChanged: if (!visible) root.error = ""
        }

        // ---- sending
        Line {}
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.smallSpacing
            SendButton {
                id: sender
                busy: root.leaving || root.rewriting || root.reviewing
                onSend: root.send()
                onMore: { laterItems.model = root.laterTimes(); later.open() }
                UpMenu {
                    id: later
                    objectName: "later"
                    Instantiator {
                        id: laterItems
                        model: []
                        QQC2.MenuItem { required property var modelData; text: modelData[0]; onTriggered: { if (modelData[1] > 0) root.send(modelData[1]); else pickTime.start() } }
                        onObjectAdded: (i, item) => later.insertItem(i, item)
                        onObjectRemoved: (i, item) => later.removeItem(item)
                    }
                }
            }
            Item { implicitWidth: Kirigami.Units.smallSpacing }
            component Action: Tool { focusPolicy: Qt.TabFocus; display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly }
            Action { icon.name: "mail-attachment"; text: qsTr("Attach"); tip: qsTr("Attach files (Ctrl+Shift+A). You can also drop or paste them."); onClicked: picker.open() }
            Action {
                id: remind
                property int days: 0
                icon.name: "appointment-reminder"
                text: days > 1 ? qsTr("Remind in %1 days").arg(days) : days === 1 ? qsTr("Remind in 1 day") : qsTr("Remind me")
                tip: qsTr("Tells you if nobody has answered by then")
                checked: days > 0
                onClicked: reminders.open()
                UpMenu {
                    id: reminders
                    Repeater {
                        model: [0, 1, 3, 7, 14]
                        QQC2.MenuItem {
                            required property int modelData
                            text: modelData === 0 ? qsTr("No reminder") : modelData === 1 ? qsTr("If no reply in 1 day") : qsTr("If no reply in %1 days").arg(modelData)
                            onTriggered: { remind.days = modelData; root.touch() }
                        }
                    }
                }
            }
            Action {
                id: templateButton
                icon.name: "insert-text"
                text: qsTr("Templates")
                visible: templates.usable.length > 0
                onClicked: templates.open()
                UpMenu {
                    id: templates
                    readonly property var usable: (Mail.settings.templates ?? []).filter(t => t.name && t.text)
                    Repeater {
                        model: templates.usable
                        QQC2.MenuItem { required property var modelData; text: modelData.name; onTriggered: { editor.insert(modelData.text); body.forceActiveFocus() } }
                    }
                }
            }
            Action {
                id: helper
                objectName: "helper"
                icon.name: "tools-wizard"
                text: qsTr("Local AI")
                tip: qsTr("Suggests a better version of what you wrote, or of the part you selected, on this PC")
                visible: !root.rewriting
                enabled: !root.reviewing
                onClicked: help.open()
                UpMenu {
                    id: help
                    objectName: "help"
                    QQC2.MenuItem { text: qsTr("Fix spelling and grammar"); onTriggered: root.rewrite("fix") }
                    QQC2.MenuItem { text: qsTr("Make it shorter"); onTriggered: root.rewrite("shorter") }
                    QQC2.MenuItem { text: qsTr("Make it friendlier"); onTriggered: root.rewrite("warmer") }
                    QQC2.MenuItem { text: qsTr("Make it more formal"); onTriggered: root.rewrite("formal") }
                }
            }
            QQC2.BusyIndicator { visible: root.rewriting; running: visible; implicitWidth: 22; implicitHeight: 22 }
            QQC2.Button { objectName: "stop"; visible: root.rewriting; icon.name: "process-stop"; text: qsTr("Stop"); onClicked: root.stopRewrite(); QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: qsTr("Stop rewriting (Esc)") }
            QQC2.Label {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignRight
                elide: Text.ElideRight
                opacity: root.unsaved ? 1 : 0.7
                font: Kirigami.Theme.smallFont
                text: root.unsaved ? qsTr("Not saved yet. Trying again.") : root.saving ? qsTr("Saving") : root.changed ? "" : root.savedAt > 0 ? qsTr("Draft saved %1").arg(Mail.when(root.savedAt)) : ""
            }
            Tool { icon.name: "edit-delete"; text: qsTr("Discard"); tip: qsTr("Discard this message"); focusPolicy: Qt.TabFocus; onClicked: root.discard() }
        }
    }

    // Files can be dropped anywhere. Text still goes to the box under the pointer.
    DropArea {
        id: drop
        anchors.fill: parent
        z: 10
        onEntered: drag => { drag.accepted = drag.hasUrls && drag.urls.some(u => Mail.localPath(u) !== "") }
        onDropped: drop => { root.attach(drop.urls.map(u => Mail.localPath(u))); drop.accept() }
        Rectangle {
            anchors.fill: parent
            visible: drop.containsDrag
            color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.9)
            Rectangle { anchors { fill: parent; margins: 12 } color: Qt.alpha(Kirigami.Theme.highlightColor, 0.15); radius: 8; border { width: 2; color: Kirigami.Theme.highlightColor } }
            Column {
                anchors.centerIn: parent
                spacing: Kirigami.Units.largeSpacing
                Kirigami.Icon { anchors.horizontalCenter: parent.horizontalCenter; width: 48; height: 48; source: "mail-attachment" }
                Kirigami.Heading { level: 2; text: qsTr("Drop to attach") }
            }
        }
    }

    function laterTimes() {
        const at = (days, hour) => { const d = new Date(); d.setDate(d.getDate() + days); d.setHours(hour, 0, 0, 0); return Math.floor(d / 1000) }
        const day = new Date().getDay()
        const times = [Math.floor(Date.now() / 1000) + 3600, at(1, 8), at(1, 13), at(((8 - day) % 7) || 7, 8)]
        return times.filter((t, i) => times.indexOf(t) === i).map((t, i) => [i === 0 ? qsTr("In 1 hour") : Mail.soon(t).replace(/^./, c => c.toUpperCase()), t])
            .concat([[qsTr("Pick a time…"), 0]])
    }
    component Ask: QQC2.Dialog {
        anchors.centerIn: parent
        width: Math.min(parent.width - 60, 400)
        modal: true
        popupType: QQC2.Popup.Item
    }
    Ask {
        id: pickTime
        title: qsTr("Send later")
        readonly property double at: { const d = new Date(); d.setDate(d.getDate() + day.currentIndex); d.setHours(0, clock.currentIndex * 30, 0, 0); return Math.floor(d / 1000) }
        function start() { day.currentIndex = 1; clock.currentIndex = 16; open() }
        RowLayout {
            width: parent.width
            QQC2.ComboBox {
                id: day
                Layout.fillWidth: true
                Accessible.name: qsTr("Day")
                model: Array.from({length: 60}, (x, i) => { const d = new Date(); d.setDate(d.getDate() + i); return i === 0 ? qsTr("Today") : i === 1 ? qsTr("Tomorrow") : Qt.formatDate(d, "dddd d MMMM") })
            }
            QQC2.ComboBox {
                id: clock
                Accessible.name: qsTr("Time")
                model: Array.from({length: 48}, (x, i) => new Date(2000, 0, 1, Math.floor(i / 2), i % 2 * 30).toLocaleTimeString(Qt.locale(), Locale.ShortFormat))
            }
        }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: qsTr("Send then"); enabled: pickTime.at * 1000 > Date.now(); onClicked: { const t = pickTime.at; pickTime.close(); root.send(t) } }
            QQC2.Button { text: qsTr("Cancel"); onClicked: pickTime.close() }
        }
    }
    Ask {
        id: linkBox
        objectName: "linkBox"
        title: editor.link ? qsTr("Change link") : qsTr("Add link")
        property bool bad: false
        function start() {
            bad = false
            linkText.text = editor.selected()
            linkUrl.text = editor.link
            open()
            linkUrl.forceActiveFocus()
        }
        function done() {
            if (!linkUrl.text.trim()) return
            bad = !editor.setLink(linkText.text, linkUrl.text)
            if (!bad) { close(); body.forceActiveFocus() }
        }
        ColumnLayout {
            width: parent.width
            QQC2.Label { text: qsTr("Address") }
            QQC2.TextField { id: linkUrl; Layout.fillWidth: true; placeholderText: "example.com"; Accessible.name: qsTr("Address"); onAccepted: linkBox.done() }
            QQC2.Label { visible: linkText.visible; text: qsTr("Text to show") }
            QQC2.TextField { id: linkText; visible: !editor.link || editor.selected() !== ""; Layout.fillWidth: true; placeholderText: qsTr("Same as the address"); Accessible.name: qsTr("Text to show"); onAccepted: linkBox.done() }
            QQC2.Label { Layout.fillWidth: true; visible: linkBox.bad; wrapMode: Text.Wrap; text: qsTr("That isn't a web or email address.") }
        }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: editor.link ? qsTr("Change") : qsTr("Add link"); enabled: linkUrl.text.trim() !== ""; onClicked: linkBox.done() }
            QQC2.Button { visible: editor.link !== ""; text: qsTr("Remove link"); onClicked: { editor.setLink("", ""); linkBox.close(); body.forceActiveFocus() } }
            QQC2.Button { text: qsTr("Cancel"); onClicked: { linkBox.close(); body.forceActiveFocus() } }
        }
    }
    FileDialog { id: picturePicker; nameFilters: [qsTr("Pictures") + " (*.png *.jpg *.jpeg *.gif *.webp)"]; onAccepted: root.addPicture(Mail.localPath(selectedFile)) }
    FileDialog { id: picker; fileMode: FileDialog.OpenFiles; onAccepted: root.attach(selectedFiles.map(u => Mail.localPath(u))) }
    Ask {
        id: missing
        property bool asked: false
        property double at: 0
        objectName: "missing"
        property string why: ""
        title: qsTr("Send it like this?")
        QQC2.Label { width: parent.width; wrapMode: Text.Wrap; text: missing.why }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: qsTr("Send anyway"); onClicked: { missing.close(); root.send(missing.at) } }
            QQC2.Button { text: qsTr("Go back"); onClicked: missing.close() }
        }
        onClosed: Qt.callLater(() => { if (!root.leaving) asked = false })
    }
}
